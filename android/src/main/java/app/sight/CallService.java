package app.sight;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;

/**
 * Keeps the call alive with the screen off or another app in front: Android lets a background
 * app use the mic (and the camera, and capture the screen) only from a "foreground service",
 * which must show a notification. That notification mutes the mic and hangs up. The call itself
 * stays in Rust (Sight); this keeps the process allowed to record, and runs the camera and the
 * screen sharing so they go on while a game is in front.
 */
public class CallService extends Service {
    private static final String MUTE = "app.sight.MUTE", HANG_UP = "app.sight.HANG_UP", STOP = "app.sight.STOP", CHANNEL = "call";
    private static final String CAMERA_ON = "app.sight.CAMERA_ON", CAMERA_OFF = "app.sight.CAMERA_OFF";
    private static final String CAMERA_FLIP = "app.sight.CAMERA_FLIP";
    /** The selfie camera, or the back one: the player flips it. */
    private static boolean front = true;
    private static final String SCREEN_ON = "app.sight.SCREEN_ON", SCREEN_OFF = "app.sight.SCREEN_OFF";
    private static final int ID = 1;
    /** Our camera and screen sharing while on (main thread only). */
    private static CameraFeed camera;
    private static ScreenFeed screen;
    /** A failure for the activity to show (camera taken…), taken once by takeProblem. */
    private static volatile String problem;
    private final Handler main = new Handler(Looper.getMainLooper());

    static boolean cameraOn() {
        return camera != null;
    }

    static boolean screenOn() {
        return screen != null;
    }

    static String takeProblem() {
        String p = problem;
        problem = null;
        return p;
    }

    /** Camera on or off. On: CAMERA permission already granted, the activity in front. */
    static void camera(Context c, boolean on) {
        c.startService(new Intent(c, CallService.class).setAction(on ? CAMERA_ON : CAMERA_OFF));
    }

    /** Front camera to back one, or back: the video the others see goes on. */
    static void flipCamera(Context c) {
        c.startService(new Intent(c, CallService.class).setAction(CAMERA_FLIP));
    }

    /** Shares the screen the player just allowed (`code`, `data`: the system dialog's answer). */
    static void shareScreen(Context c, int code, Intent data, int width, int height, int fps, boolean sound) {
        c.startService(new Intent(c, CallService.class).setAction(SCREEN_ON)
                .putExtra("code", code).putExtra("data", data)
                .putExtra("width", width).putExtra("height", height)
                .putExtra("fps", fps).putExtra("sound", sound));
    }

    static void stopScreen(Context c) {
        c.startService(new Intent(c, CallService.class).setAction(SCREEN_OFF));
    }

    /** From the activity in front only: Android refuses a mic service started from the background. */
    static void start(Context c) {
        c.startForegroundService(new Intent(c, CallService.class));
    }

    /**
     * Through onStartCommand, after the start's own: stopService right after a fast failure of
     * Sight.start could come before startForeground, and Android then crashes the app.
     */
    static void stop(Context c) {
        try {
            c.startService(new Intent(c, CallService.class).setAction(STOP));
        } catch (IllegalStateException e) { // in the background with no service running: nothing to order
            c.stopService(new Intent(c, CallService.class));
        }
    }

    /** After a mute change: the notification's text and button follow. */
    static void refresh(Context c) {
        if (Sight.inCall()) c.getSystemService(NotificationManager.class).notify(ID, notification(c));
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String action = intent == null ? null : intent.getAction();
        if (STOP.equals(action)) {
            stopSelf(startId); // not if Rejoindre started it again meanwhile
        } else if (HANG_UP.equals(action)) {
            stopFeeds();
            Sight.stop(); // the activity sees it at its next poll and resets its screen
            stopSelf();
        } else if (MUTE.equals(action)) {
            Sight.setMuted(!Sight.muted());
            refresh(this);
        } else if (CAMERA_ON.equals(action)) {
            startCamera();
        } else if (CAMERA_OFF.equals(action)) {
            endCamera(null);
        } else if (CAMERA_FLIP.equals(action)) {
            flipCamera();
        } else if (SCREEN_ON.equals(action)) {
            startScreen(intent);
        } else if (SCREEN_OFF.equals(action)) {
            endScreen(null);
        } else {
            foreground(false, false);
        }
        return START_NOT_STICKY; // killed by the system: the call is gone too, nothing to restart
    }

    /**
     * Tells Android what the service uses: the mic, and the camera, the screen capture while on.
     * Android 14 checks it before giving the camera or the screen.
     */
    private void foreground(boolean withCamera, boolean withScreen) {
        if (Build.VERSION.SDK_INT >= 30) { // the "microphone" and "camera" types exist since Android 11
            int types = ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE;
            if (withCamera) types |= ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA;
            if (withScreen) types |= ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION;
            startForeground(ID, notification(this), types);
        } else {
            startForeground(ID, notification(this));
        }
    }

    private void startCamera() {
        if (camera != null) return;
        foreground(true, screen != null);
        String err = Sight.cameraStart();
        if (err.isEmpty()) {
            try {
                camera = openCamera();
                return;
            } catch (Exception e) {
                err = "Caméra indisponible : " + e.getMessage();
            }
        }
        endCamera(err);
    }

    private CameraFeed openCamera() throws Exception {
        return new CameraFeed(this, front, msg -> main.post(() -> endCamera(msg)));
    }

    private void flipCamera() {
        if (camera == null) return;
        camera.stop(); // closed first: some phones refuse two open cameras
        front = !front;
        try {
            camera = openCamera();
        } catch (Exception e) {
            camera = null;
            endCamera("Impossible de passer à l'autre caméra : " + e.getMessage());
        }
    }

    private void endCamera(String why) {
        if (camera != null) camera.stop();
        camera = null;
        Sight.cameraStop();
        if (why != null) problem = why;
        if (Sight.inCall()) foreground(false, screen != null);
    }

    private void startScreen(Intent i) {
        if (screen != null) endScreen(null);
        Intent data = Build.VERSION.SDK_INT >= 33 ? i.getParcelableExtra("data", Intent.class) : i.getParcelableExtra("data");
        if (data == null) return;
        foreground(camera != null, true); // before getMediaProjection: Android 14 requires it
        MediaProjection mp = getSystemService(MediaProjectionManager.class).getMediaProjection(i.getIntExtra("code", 0), data);
        int width = i.getIntExtra("width", 1280), height = i.getIntExtra("height", 720);
        boolean sound = i.getBooleanExtra("sound", true);
        String err = mp == null ? "Partage d'écran refusé." : Sight.screenStart(width, height, i.getIntExtra("fps", 30), sound);
        if (err.isEmpty()) {
            try {
                screen = new ScreenFeed(this, mp, width, height, sound, () -> main.post(() -> endScreen(null)));
                if (screen.soundError != null) problem = "Écran partagé sans son : " + screen.soundError;
                return;
            } catch (Exception e) {
                err = "Partage d'écran impossible : " + e.getMessage();
            }
        }
        if (mp != null) mp.stop();
        endScreen(err);
    }

    private void endScreen(String why) {
        if (screen != null) screen.stop();
        screen = null;
        Sight.screenStop();
        if (why != null) problem = why;
        if (Sight.inCall()) foreground(camera != null, false);
    }

    private static void stopFeeds() {
        if (camera != null) camera.stop();
        if (screen != null) screen.stop();
        camera = null;
        screen = null;
    }

    @Override
    public void onDestroy() {
        stopFeeds(); // hung up: the call is gone, its video with it
        super.onDestroy();
    }

    private static Notification notification(Context c) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        // Low importance: shown in the shade and the status bar, without sound or pop-up.
        nm.createNotificationChannel(new NotificationChannel(CHANNEL, "Appel en cours", NotificationManager.IMPORTANCE_LOW));
        boolean muted = Sight.muted();
        PendingIntent open = PendingIntent.getActivity(c, 0, new Intent(c, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder n = new Notification.Builder(c, CHANNEL)
                .setSmallIcon(R.drawable.ic_call)
                .setContentTitle("Appel sight en cours")
                .setContentIntent(open)
                .setOngoing(true)
                .setCategory(Notification.CATEGORY_CALL);
        // Started at the tap on Rejoindre: no buttons until the call is up (refresh() adds them).
        if (!Sight.inCall()) return n.setContentText("Connexion…").build();
        return n.setContentText(muted ? "Micro coupé" : "Micro ouvert")
                .addAction(action(c, MUTE, muted ? "Rétablir le micro" : "Couper le micro"))
                .addAction(action(c, HANG_UP, "Raccrocher"))
                .build();
    }

    private static Notification.Action action(Context c, String what, String label) {
        PendingIntent pi = PendingIntent.getService(c, what.hashCode(), new Intent(c, CallService.class).setAction(what), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Action.Builder(null, label, pi).build();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
