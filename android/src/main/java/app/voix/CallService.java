package app.voix;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.IBinder;

/**
 * Keeps the call alive with the screen off or another app in front: Android lets a background
 * app use the mic only from a "foreground service", which must show a notification. That
 * notification mutes the mic and hangs up. The call itself stays in Rust (Voix); this only
 * keeps the process allowed to record.
 */
public class CallService extends Service {
    private static final String MUTE = "app.voix.MUTE", HANG_UP = "app.voix.HANG_UP", CHANNEL = "call";
    private static final int ID = 1;

    /** From the activity in front only: Android refuses a mic service started from the background. */
    static void start(Context c) {
        c.startForegroundService(new Intent(c, CallService.class));
    }

    static void stop(Context c) {
        c.stopService(new Intent(c, CallService.class));
    }

    /** After a mute change: the notification's text and button follow. */
    static void refresh(Context c) {
        if (Voix.inCall()) c.getSystemService(NotificationManager.class).notify(ID, notification(c));
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String action = intent == null ? null : intent.getAction();
        if (HANG_UP.equals(action)) {
            Voix.stop(); // the activity sees it at its next poll and resets its screen
            stopSelf();
        } else if (MUTE.equals(action)) {
            Voix.setMuted(!Voix.muted());
            refresh(this);
        } else if (Build.VERSION.SDK_INT >= 30) { // the "microphone" type exists since Android 11
            startForeground(ID, notification(this), ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE);
        } else {
            startForeground(ID, notification(this));
        }
        return START_NOT_STICKY; // killed by the system: the call is gone too, nothing to restart
    }

    private static Notification notification(Context c) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        // Low importance: shown in the shade and the status bar, without sound or pop-up.
        nm.createNotificationChannel(new NotificationChannel(CHANNEL, "Appel en cours", NotificationManager.IMPORTANCE_LOW));
        boolean muted = Voix.muted();
        PendingIntent open = PendingIntent.getActivity(c, 0, new Intent(c, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder n = new Notification.Builder(c, CHANNEL)
                .setSmallIcon(R.drawable.ic_call)
                .setContentTitle("Appel voix en cours")
                .setContentIntent(open)
                .setOngoing(true)
                .setCategory(Notification.CATEGORY_CALL);
        // Started at the tap on Rejoindre: no buttons until the call is up (refresh() adds them).
        if (!Voix.inCall()) return n.setContentText("Connexion…").build();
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
