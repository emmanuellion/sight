package app.sight;

import android.app.Activity;
import android.app.PendingIntent;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.function.Consumer;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * New versions, from the project's GitHub releases (public: no account, no key). Checked when
 * the app opens; installed on a tap, by Android's installer, which asks the player to confirm.
 * Only APKs signed with the same key install over this one.
 */
final class Updater {
    static final String INSTALLED = "app.sight.INSTALLED";
    private static final String LATEST = "https://api.github.com/repos/emmanuellion/sight/releases/latest";
    private static final Handler UI = new Handler(Looper.getMainLooper());

    /** A newer release than `current` ("v0.11.1"): its tag and its APK's address, on the UI thread. */
    interface Found {
        void found(String tag, String apk);
    }

    static void check(String current, Found found) {
        new Thread(() -> {
            try {
                JSONObject release = new JSONObject(read(LATEST));
                String tag = release.getString("tag_name");
                if (!newer(tag, current)) return;
                JSONArray assets = release.getJSONArray("assets");
                for (int i = 0; i < assets.length(); i++) {
                    JSONObject a = assets.getJSONObject(i);
                    if (a.getString("name").equals("sight.apk")) {
                        String url = a.getString("browser_download_url");
                        UI.post(() -> found.found(tag, url));
                        return;
                    }
                }
            } catch (Exception ignored) {
                // Offline, GitHub unreachable or rate-limited: asked again at the next start.
            }
        }).start();
    }

    /**
     * Downloads the APK into an install session and hands it to Android, which asks the player
     * (the answer comes back to MainActivity as INSTALLED). The first time, Android wants the
     * player to allow sight to install apps: its settings open, then a second tap installs.
     */
    /**
     * An install handed to Android and not answered yet: MainActivity takes an INSTALLED intent
     * only then (it is exported, any app could send one).
     */
    static volatile boolean installing;

    static void install(Activity a, String apk, Consumer<String> problem) {
        if (Build.VERSION.SDK_INT >= 26 && !a.getPackageManager().canRequestPackageInstalls()) {
            a.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + a.getPackageName())));
            problem.accept("Autorise sight à installer des applis, puis touche à nouveau « Mettre à jour ».");
            return;
        }
        new Thread(() -> {
            PackageInstaller installer = a.getPackageManager().getPackageInstaller();
            int id = -1;
            try {
                id = installer.createSession(new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL));
                try (PackageInstaller.Session session = installer.openSession(id)) {
                    HttpURLConnection c = (HttpURLConnection) new URL(apk).openConnection();
                    // A stalled network fails instead of leaving "Téléchargement…" forever.
                    c.setConnectTimeout(10000);
                    c.setReadTimeout(30000);
                    try (InputStream in = c.getInputStream(); OutputStream out = session.openWrite("sight.apk", 0, c.getContentLengthLong())) {
                        byte[] buf = new byte[64 * 1024];
                        for (int n; (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
                        session.fsync(out);
                    }
                    // Mutable: the installer adds its answer to it.
                    int flags = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0);
                    Intent back = new Intent(a, MainActivity.class).setAction(INSTALLED);
                    installing = true;
                    session.commit(PendingIntent.getActivity(a, 0, back, flags).getIntentSender());
                }
            } catch (Exception e) {
                if (id >= 0) installer.abandonSession(id);
                UI.post(() -> problem.accept("Mise à jour impossible : " + e.getMessage()));
            }
        }).start();
    }

    /** `tag` comes after `current`: "v0.11.2" after "v0.11.1" or "v0.11.1-3-gabc" (a build after it). */
    static boolean newer(String tag, String current) {
        int[] t = numbers(tag), c = numbers(current);
        if (t == null || c == null) return false; // a build not made from a release: never offered
        for (int i = 0; i < 3; i++) {
            if (t[i] != c[i]) return t[i] > c[i];
        }
        return false;
    }

    private static int[] numbers(String v) {
        java.util.regex.Matcher m = java.util.regex.Pattern.compile("^v(\\d+)\\.(\\d+)\\.(\\d+)").matcher(v);
        if (!m.find()) return null;
        return new int[] {Integer.parseInt(m.group(1)), Integer.parseInt(m.group(2)), Integer.parseInt(m.group(3))};
    }

    private static String read(String url) throws Exception {
        HttpURLConnection c = (HttpURLConnection) new URL(url).openConnection();
        c.setRequestProperty("Accept", "application/vnd.github+json");
        c.setConnectTimeout(5000);
        c.setReadTimeout(5000);
        try (InputStream in = c.getInputStream()) {
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            for (int n; (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
            return out.toString("UTF-8");
        }
    }
}
