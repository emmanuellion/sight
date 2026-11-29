package app.sight;

import android.annotation.SuppressLint;
import android.content.Context;
import android.graphics.PixelFormat;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioPlaybackCaptureConfiguration;
import android.media.AudioRecord;
import android.media.Image;
import android.media.ImageReader;
import android.media.projection.MediaProjection;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;
import android.util.DisplayMetrics;
import android.view.Display;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

/**
 * The shared screen: a virtual display copying it, at most maxW×maxH turned the screen's way
 * (and turned again when the phone is: a landscape game after a portrait start), each image to
 * Sight.screenFrame; and, from Android 10 on, the sound of the other apps (not sight: the call's
 * voices would go back to the others) to Sight.screenSound.
 */
final class ScreenFeed {
    private final HandlerThread thread = new HandlerThread("écran");
    private final Handler handler;
    private final MediaProjection projection;
    private final DisplayManager displays;
    private final Display screen;
    private final DisplayManager.DisplayListener turned;
    private final int maxLong, maxShort;
    /** Swapped for one of the new size when the phone turns; only touched on `thread`. */
    private ImageReader reader;
    private final VirtualDisplay display;
    private AudioRecord sound;
    private Thread soundThread;
    private volatile boolean stopped;
    /** Why the sound could not be captured (the screen is shared without it), else null. */
    String soundError;

    /** `onEnd`: Android stopped the sharing (the player did, from the system's own control). */
    ScreenFeed(Context c, MediaProjection mp, int maxW, int maxH, boolean withSound, Runnable onEnd) {
        projection = mp;
        maxLong = Math.max(maxW, maxH);
        maxShort = Math.min(maxW, maxH);
        thread.start();
        handler = new Handler(thread.getLooper());
        displays = c.getSystemService(DisplayManager.class);
        screen = displays.getDisplay(Display.DEFAULT_DISPLAY);
        int[] size = size();
        reader = reader(size);
        // Android 14 wants this callback before the display is created.
        mp.registerCallback(new MediaProjection.Callback() {
            @Override
            public void onStop() {
                if (!stopped) onEnd.run();
            }
        }, handler);
        display = mp.createVirtualDisplay("sight", size[0], size[1], size[2], DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, reader.getSurface(), null, handler);
        turned = new DisplayManager.DisplayListener() {
            @Override
            public void onDisplayChanged(int id) {
                if (id != Display.DEFAULT_DISPLAY || stopped) return;
                int[] now = size();
                if (now[0] == reader.getWidth() && now[1] == reader.getHeight()) return;
                ImageReader old = reader;
                reader = reader(now);
                display.setSurface(reader.getSurface());
                display.resize(now[0], now[1], now[2]);
                old.close();
            }

            @Override
            public void onDisplayAdded(int id) {
            }

            @Override
            public void onDisplayRemoved(int id) {
            }
        };
        displays.registerDisplayListener(turned, handler);
        if (withSound && Build.VERSION.SDK_INT >= 29) {
            try {
                startSound();
            } catch (RuntimeException e) { // the display above would leak if this threw
                if (sound != null) sound.release();
                sound = null;
                soundError = String.valueOf(e.getMessage());
            }
        }
    }

    /** The virtual display's width, height and density: the whole screen as it is turned now,
     *  shrunk into the box turned the same way. */
    @SuppressWarnings("deprecation") // getRealMetrics: the whole screen, status bar included
    private int[] size() {
        DisplayMetrics m = new DisplayMetrics();
        screen.getRealMetrics(m);
        boolean landscape = m.widthPixels > m.heightPixels;
        int boxW = landscape ? maxLong : maxShort, boxH = landscape ? maxShort : maxLong;
        double scale = Math.min(1.0, Math.min((double) boxW / m.widthPixels, (double) boxH / m.heightPixels));
        return new int[] {(int) (m.widthPixels * scale) & ~1, (int) (m.heightPixels * scale) & ~1, m.densityDpi};
    }

    private ImageReader reader(int[] size) {
        ImageReader r = ImageReader.newInstance(size[0], size[1], PixelFormat.RGBA_8888, 2);
        r.setOnImageAvailableListener(ir -> {
            Image img = ir.acquireLatestImage();
            if (img == null) return;
            try {
                Image.Plane p = img.getPlanes()[0];
                Sight.screenFrame(p.getBuffer(), img.getWidth(), img.getHeight(), p.getRowStride());
            } finally {
                img.close();
            }
        }, handler);
        return r;
    }

    @SuppressLint("MissingPermission") // RECORD_AUDIO: granted before joining the call
    private void startSound() {
        AudioPlaybackCaptureConfiguration config = new AudioPlaybackCaptureConfiguration.Builder(projection)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                .excludeUid(Process.myUid())
                .build();
        int frame = 480 * 4; // 10 ms of mono float at 48 kHz
        sound = new AudioRecord.Builder()
                .setAudioFormat(new AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_FLOAT)
                        .setSampleRate(48000)
                        .setChannelMask(AudioFormat.CHANNEL_IN_MONO)
                        .build())
                .setBufferSizeInBytes(frame * 8)
                .setAudioPlaybackCaptureConfig(config)
                .build();
        sound.startRecording();
        soundThread = new Thread(() -> {
            ByteBuffer buf = ByteBuffer.allocateDirect(frame).order(ByteOrder.nativeOrder());
            while (!stopped) {
                buf.clear();
                int n = sound.read(buf, frame, AudioRecord.READ_BLOCKING);
                if (n > 0) Sight.screenSound(buf, n);
            }
        }, "son de l'écran");
        soundThread.start();
    }

    void stop() {
        stopped = true;
        displays.unregisterDisplayListener(turned);
        display.release();
        projection.stop();
        if (sound != null) {
            sound.stop(); // unblocks the read
            try {
                soundThread.join(500);
            } catch (InterruptedException ignored) {
            }
            sound.release();
        }
        // On its own thread: an image may be in its listener right now.
        handler.post(() -> {
            reader.close();
            thread.quitSafely();
        });
    }
}
