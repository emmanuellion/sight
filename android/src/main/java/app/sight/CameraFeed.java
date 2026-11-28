package app.sight;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.ImageFormat;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Size;
import android.view.OrientationEventListener;
import java.util.Collections;

/**
 * The front (selfie) or back camera, else the first one, in its smallest format at least
 * 640×360: each image goes to Sight.cameraFrame, turned upright there whatever way the phone is
 * held. Runs on its own thread.
 */
final class CameraFeed {
    private final HandlerThread thread = new HandlerThread("caméra");
    private final Handler handler;
    private final ImageReader reader;
    /** How the phone is held, from the accelerometer: 0, 90, 180 or 270 degrees clockwise. */
    private final OrientationEventListener tilt;
    private volatile int held;
    private CameraDevice device;
    private volatile boolean stopped;

    /** Starts the camera; `onError` (a message) if it fails or is taken by another app. */
    @SuppressLint("MissingPermission") // asked by the activity before starting
    CameraFeed(Context c, boolean front, java.util.function.Consumer<String> onError) throws CameraAccessException {
        CameraManager manager = c.getSystemService(CameraManager.class);
        int wanted = front ? CameraCharacteristics.LENS_FACING_FRONT : CameraCharacteristics.LENS_FACING_BACK;
        String id = null;
        boolean facesUser = false;
        for (String i : manager.getCameraIdList()) {
            Integer facing = manager.getCameraCharacteristics(i).get(CameraCharacteristics.LENS_FACING);
            boolean match = facing != null && facing == wanted;
            if (id == null || match) { // the wanted side, else the first camera
                id = i;
                facesUser = facing != null && facing == CameraCharacteristics.LENS_FACING_FRONT;
                if (match) break;
            }
        }
        if (id == null) throw new CameraAccessException(CameraAccessException.CAMERA_ERROR, "aucune caméra");
        CameraCharacteristics info = manager.getCameraCharacteristics(id);
        Size size = smallest(info.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP));
        Integer mount = info.get(CameraCharacteristics.SENSOR_ORIENTATION);
        int sensor = mount == null ? 0 : mount;
        boolean selfie = facesUser;
        tilt = new OrientationEventListener(c) {
            @Override
            public void onOrientationChanged(int degrees) {
                if (degrees != ORIENTATION_UNKNOWN) held = (degrees + 45) / 90 * 90 % 360;
            }
        };
        thread.start();
        handler = new Handler(thread.getLooper());
        reader = ImageReader.newInstance(size.getWidth(), size.getHeight(), ImageFormat.YUV_420_888, 3);
        reader.setOnImageAvailableListener(r -> {
            Image img = r.acquireLatestImage();
            if (img == null) return;
            try {
                Image.Plane[] p = img.getPlanes();
                long dims = ((long) img.getWidth() << 32) | img.getHeight();
                long strides = ((long) p[0].getRowStride() << 32) | ((long) p[1].getRowStride() << 16) | p[1].getPixelStride();
                // Android's formula (CaptureRequest.JPEG_ORIENTATION): the sensor's mounting angle,
                // plus how the phone is held, the other way round for the selfie camera.
                int rotation = (sensor + (selfie ? -held : held) + 360) % 360;
                Sight.cameraFrame(p[0].getBuffer(), p[1].getBuffer(), p[2].getBuffer(), dims, strides, rotation);
            } finally {
                img.close();
            }
        }, handler);
        try {
            openCamera(manager, id, onError);
        } catch (CameraAccessException | RuntimeException e) {
            // Refused at once (camera disabled by the phone's rules…): nothing left running.
            reader.close();
            thread.quitSafely();
            throw e;
        }
        if (tilt.canDetectOrientation()) tilt.enable();
    }

    @SuppressLint("MissingPermission") // asked by the activity before starting
    private void openCamera(CameraManager manager, String id, java.util.function.Consumer<String> onError) throws CameraAccessException {
        manager.openCamera(id, new CameraDevice.StateCallback() {
            @Override
            public void onOpened(CameraDevice d) {
                if (stopped) { // stopped while it was opening: stop() left this end to us
                    d.close();
                    end();
                    return;
                }
                device = d;
                try {
                    d.createCaptureSession(Collections.singletonList(reader.getSurface()), new CameraCaptureSession.StateCallback() {
                        @Override
                        public void onConfigured(CameraCaptureSession s) {
                            try {
                                CaptureRequest.Builder b = d.createCaptureRequest(CameraDevice.TEMPLATE_RECORD);
                                b.addTarget(reader.getSurface());
                                s.setRepeatingRequest(b.build(), null, handler);
                            } catch (CameraAccessException | IllegalStateException e) {
                                onError.accept("Caméra indisponible : " + e.getMessage());
                            }
                        }

                        @Override
                        public void onConfigureFailed(CameraCaptureSession s) {
                            onError.accept("La caméra refuse ce format d'image.");
                        }
                    }, handler);
                } catch (CameraAccessException e) {
                    onError.accept("Caméra indisponible : " + e.getMessage());
                }
            }

            @Override
            public void onDisconnected(CameraDevice d) {
                d.close();
                if (stopped && device == null) end(); // never opened, stop() waiting for this
                if (!stopped) onError.accept("Une autre appli a pris la caméra.");
            }

            @Override
            public void onError(CameraDevice d, int error) {
                d.close();
                if (stopped && device == null) end(); // never opened, stop() waiting for this
                if (!stopped) onError.accept("La caméra s'est arrêtée (erreur " + error + ").");
            }
        }, handler);
    }

    /** On the camera's thread, once the camera is closed: nothing more comes. */
    private void end() {
        reader.close();
        thread.quitSafely();
    }

    /** The smallest YUV size covering 640×360 (the video's size), else the largest. */
    private static Size smallest(StreamConfigurationMap map) {
        Size best = null, largest = new Size(640, 480);
        if (map == null) return largest;
        for (Size s : map.getOutputSizes(ImageFormat.YUV_420_888)) {
            long area = (long) s.getWidth() * s.getHeight();
            if (area > (long) largest.getWidth() * largest.getHeight()) largest = s;
            boolean enough = Math.max(s.getWidth(), s.getHeight()) >= 640 && Math.min(s.getWidth(), s.getHeight()) >= 360;
            if (enough && (best == null || area < (long) best.getWidth() * best.getHeight())) best = s;
        }
        return best != null ? best : largest;
    }

    /** Closes the camera before returning: some phones refuse to open another one meanwhile. */
    void stop() {
        stopped = true;
        tilt.disable();
        handler.post(() -> {
            // Still opening (camera turned off right after on): onOpened comes on this thread
            // and closes it. Ending the thread now would lose that call and leave it open.
            if (device == null) return;
            device.close();
            end();
        });
        try {
            thread.join(1000);
        } catch (InterruptedException ignored) {
        }
    }
}
