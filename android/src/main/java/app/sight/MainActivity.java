package app.sight;

import android.Manifest;
import android.animation.ObjectAnimator;
import android.animation.ValueAnimator;
import android.app.Activity;
import android.app.AlertDialog;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.graphics.drawable.InsetDrawable;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import android.text.SpannableStringBuilder;
import android.text.TextUtils;
import android.text.method.TransformationMethod;
import android.text.style.ForegroundColorSpan;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.animation.AccelerateDecelerateInterpolator;
import android.view.animation.OvershootInterpolator;
import android.view.animation.PathInterpolator;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.CompoundButton;
import android.widget.EditText;
import android.widget.ImageButton;
import android.widget.FrameLayout;
import android.widget.RadioGroup;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;
import android.graphics.Bitmap;
import android.media.projection.MediaProjectionManager;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.List;

public class MainActivity extends Activity {
    private EditText invite, name;
    /** Who is in the call: in the app, and floating over other apps (overlay, while away). */
    private LinearLayout people, overlay;
    private CompoundButton overlayOn, denoise, unecho;
    /** Sight.people() as shown, to rebuild the rows only when it changes. */
    private String shownPeople = "";
    private boolean inFront;
    private Button paste, join;
    private ImageButton mute, deafen, camera, screen;
    /** The screen sharing panel and its choices; the video grid and the one shown full screen. */
    private View sharePanel, videoFull;
    private RadioGroup shareSize, shareFps;
    private CompoundButton shareSound;
    private LinearLayout videos;
    private ImageView fullImage;
    private TextView fullLabel;
    /** Shown tiles by key (kind, ours or not, name), in grid order; the full screen one. */
    private final Map<String, Tile> tiles = new LinkedHashMap<>();
    /** The videos the grid shows now: laid out again when the phone turns. */
    private Map<String, String[]> shownVideos = new LinkedHashMap<>();
    private String fullKey;
    /** Back closes the full screen video (Android 13+: onBackPressed is no longer called). */
    private android.window.OnBackInvokedCallback backCloses;
    /** Camera and screen sharing on, as the buttons show. */
    private boolean cameraShown, screenShown;
    private static final int ASK_CAMERA = 2, ASK_SCREEN = 3;

    /** One video of the grid: its picture as a Bitmap, refreshed when its version changes. */
    private static final class Tile {
        View root;
        ImageView image;
        String label;
        Bitmap bitmap;
        long version;
    }
    private TextView muteLabel, deafenLabel, summary, stateText;
    /** Before the call (invite, name, join) and during it (players, call buttons). */
    private View joinBox, callBox, callState, stateDot;
    /** Mic and sound off as shown; the call holds the truth (the notification can mute too). */
    private boolean muted, deafened;
    private TextView status, state;
    private LevelMeter meter;
    private SeekBar seek;
    private Spinner micList, outList;
    private final List<Integer> micIds = new ArrayList<>(), outIds = new ArrayList<>();
    /** Devices in use, as AudioDeviceInfo ids; -1 = automatic (Android picks, e.g. the plugged headset). */
    private int mic = -1, out = -1;
    private AudioManager audio;
    private SharedPreferences prefs;
    private boolean connected;
    /** A phone call (or another app's call) is on: mic and sound off until it ends, then back as they were. */
    private boolean phoneCall, mutedBefore, deafenedBefore;
    /** We put the phone in call mode ourselves (see route()): not someone else's call. */
    private boolean ourCallMode;
    /** Volumes set, in %, by player name (saved as "volumes"): set again at every call. */
    private final Map<String, Integer> volumes = new HashMap<>();
    /** Sight.versionWarning() as last shown. */
    private String shownWarning = "";
    /** The call's chat: its messages as shown (how many), the field to write one. */
    private LinearLayout chat;
    private int chatShown;
    private EditText chatText;
    /** The others' messages come while the chat was closed (its badge), the author of the last one. */
    private int chatUnread;
    private String chatLast = "";
    private View chatEmpty;
    private android.widget.ScrollView chatScroll;
    private ImageButton chatToggle;
    private TextView chatBadge;
    /** The others' messages that came while sight was not in front, as notified ("Léa : salut"). */
    private final List<String> notified = new ArrayList<>();
    private static final String CHAT_CHANNEL = "chat", OPEN_CHAT = "app.sight.OPEN_CHAT";
    private static final int CHAT_NOTIFICATION = 2; // the call's own is 1
    /** The chat and the settings rise from the bottom as sheets over a dimmed screen; the open one. */
    private View chatSheet, settingsSheet, scrim, callBar, sheet;
    /** Back closes the open sheet (Android 13+, as backCloses for the full screen video). */
    private android.window.OnBackInvokedCallback backClosesSheet;
    /** Coming in decelerates, leaving accelerates and is shorter. */
    private static final PathInterpolator EASE_OUT = new PathInterpolator(0.22f, 1f, 0.36f, 1f);
    private static final PathInterpolator EASE_IN = new PathInterpolator(0.55f, 0f, 1f, 0.45f);
    private final Handler ui = new Handler(Looper.getMainLooper());

    private final Runnable poll = new Runnable() {
        @Override
        public void run() {
            if (Sight.lost()) {
                hangUp();
                setStatus("Le serveur ne répond plus (nouvelle invitation ?)", R.color.hangup);
                return;
            }
            if (!Sight.inCall()) { // hung up from the notification
                hangUp();
                return;
            }
            checkPhoneCall();
            showOff(Sight.muted(), Sight.deafened());
            String now = Sight.people();
            if (!now.equals(shownPeople)) {
                shownPeople = now;
                showPeople(people, now, false);
                if (overlay != null) showPeople(overlay, now, true);
            }
            syncOverlay();
            showSending();
            showVideos(Sight.videos());
            String problem = CallService.takeProblem();
            if (problem != null) setStatus(problem, R.color.hangup);
            String said = Sight.chat(chatShown);
            if (!said.isEmpty()) {
                List<String> theirs = new ArrayList<>();
                for (String line : said.split("\n")) {
                    showChat(line);
                    // The others' messages only: not ours, not sight's notes ("" as name).
                    int tab = line.indexOf('\t');
                    if (tab > 1 && line.charAt(0) != '1') theirs.add(line.substring(1, tab) + " : " + line.substring(tab + 1));
                }
                notifyChat(theirs);
                if (sheet != chatSheet) chatUnread += theirs.size(); // ours, or sight's notes, are not news
                // The newest at the bottom, in view (scrollTo: the field being typed in keeps the focus).
                chatScroll.post(() -> chatScroll.scrollTo(0, chat.getHeight()));
                showChatButton();
            }
            String warning = Sight.versionWarning();
            if (!warning.equals(shownWarning)) {
                shownWarning = warning;
                setStatus(warning, R.color.hangup); // "" once everyone has the same version
            }
            recovered(true);
            recovered(false);
            boolean talking = Sight.talking();
            meter.show(Sight.level(), threshold(), talking);
            setIfChanged(state, muted ? "✕ micro coupé" : talking ? "● voix envoyée" : "○ silence");
            state.setTextColor(getColor(muted ? R.color.hangup : talking ? R.color.voice : R.color.muted));
            // The server's count: someone unexpected shows up there.
            int others = Sight.players() - 1;
            setIfChanged(summary, others <= 0 ? "Personne d’autre pour l’instant"
                    : others == 1 ? "1 autre personne dans l’appel" : others + " autres personnes dans l’appel");
            if (Sight.reconnecting()) showCallState("Reconnexion…", R.color.idle);
            else showCallState("En appel", R.color.voice);
            ui.postDelayed(this, 50);
        }
    };

    /** Called at registration with the current devices, then on every plug/unplug. */
    private final AudioDeviceCallback devicesChanged = new AudioDeviceCallback() {
        @Override
        public void onAudioDevicesAdded(AudioDeviceInfo[] added) {
            devicesChanged();
        }

        @Override
        public void onAudioDevicesRemoved(AudioDeviceInfo[] removed) {
            devicesChanged();
        }
    };

    /**
     * Now, and once more when things settled: a Bluetooth headset shows up as a music device
     * first, its call mode a moment later. Without the second pass the call stayed on the
     * loudspeaker until the player picked another output and back.
     */
    private final Runnable settled = this::refreshDevices;

    private void devicesChanged() {
        refreshDevices();
        ui.removeCallbacks(settled);
        ui.postDelayed(settled, 1500);
    }

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        setContentView(R.layout.main);
        Sight.init(getApplicationContext());
        // First: the switches below read their saved state from it.
        audio = getSystemService(AudioManager.class);
        prefs = getPreferences(MODE_PRIVATE);
        invite = findViewById(R.id.invite);
        name = findViewById(R.id.name);
        people = findViewById(R.id.people);
        overlayOn = findViewById(R.id.overlay);
        denoise = findViewById(R.id.denoise);
        unecho = findViewById(R.id.unecho);
        // "name\tpercent" per line: names have no tab or line break.
        for (String line : prefs.getString("volumes", "").split("\n")) {
            String[] nv = line.split("\t");
            if (nv.length == 2) {
                try {
                    volumes.put(nv[0], Integer.parseInt(nv[1]));
                } catch (NumberFormatException ignored) {
                }
            }
        }
        denoise.setChecked(prefs.getBoolean("denoise", true));
        unecho.setChecked(prefs.getBoolean("unecho", false));
        denoise.setOnCheckedChangeListener((box, on) -> applyProcessing());
        unecho.setOnCheckedChangeListener((box, on) -> applyProcessing());
        paste = findViewById(R.id.paste);
        join = findViewById(R.id.join);
        mute = findViewById(R.id.mute);
        deafen = findViewById(R.id.deafen);
        muteLabel = findViewById(R.id.mute_label);
        deafenLabel = findViewById(R.id.deafen_label);
        summary = findViewById(R.id.summary);
        joinBox = findViewById(R.id.join_box);
        callBox = findViewById(R.id.call_box);
        callState = findViewById(R.id.call_state);
        stateDot = findViewById(R.id.state_dot);
        stateText = findViewById(R.id.state_text);
        status = findViewById(R.id.status);
        state = findViewById(R.id.state);
        meter = findViewById(R.id.meter);
        seek = findViewById(R.id.threshold);
        micList = findViewById(R.id.mic);
        outList = findViewById(R.id.out);

        invite.setTransformationMethod(HIDE_KEY);
        invite.setText(prefs.getString("invite", ""));
        name.setText(prefs.getString("name", ""));
        overlayOn.setChecked(prefs.getBoolean("overlay", false));
        overlayOn.setOnCheckedChangeListener((box, on) -> {
            prefs.edit().putBoolean("overlay", on).apply();
            // Android asks the player in its settings; the overlay appears once allowed.
            if (on && !Settings.canDrawOverlays(this)) {
                startActivity(new Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, Uri.parse("package:" + getPackageName())));
            }
        });
        seek.setProgress(prefs.getInt("threshold", 20)); // -40 dB, the terminal client's 0.01
        meter.idle(threshold());

        seek.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar s, int p, boolean fromUser) {
                prefs.edit().putInt("threshold", p).apply();
                if (connected) Sight.setThreshold(threshold());
                else meter.idle(threshold());
            }

            @Override
            public void onStartTrackingTouch(SeekBar s) {}

            @Override
            public void onStopTrackingTouch(SeekBar s) {}
        });
        paste.setOnClickListener(v -> {
            ClipData clip = getSystemService(ClipboardManager.class).getPrimaryClip();
            if (clip != null && clip.getItemCount() > 0) {
                invite.setText(clip.getItemAt(0).coerceToText(this).toString().trim());
            }
        });
        invite.setImeOptions(EditorInfo.IME_ACTION_GO);
        invite.setOnEditorActionListener((v, action, e) -> join.performClick());
        findViewById(R.id.hang_up).setOnClickListener(v -> hangUp());
        camera = findViewById(R.id.camera);
        screen = findViewById(R.id.screen);
        sharePanel = findViewById(R.id.share_panel);
        shareSize = findViewById(R.id.share_size);
        shareFps = findViewById(R.id.share_fps);
        shareSound = findViewById(R.id.share_sound);
        videos = findViewById(R.id.videos);
        videoFull = findViewById(R.id.video_full);
        fullImage = findViewById(R.id.video_full_image);
        fullLabel = findViewById(R.id.video_full_label);
        shareSize.check(prefs.getInt("share_size", R.id.size_720));
        shareFps.check(prefs.getInt("share_fps", R.id.fps_30));
        shareSound.setChecked(prefs.getBoolean("share_sound", true));
        // Other apps' sound can be captured from Android 10 on.
        if (Build.VERSION.SDK_INT < 29) findViewById(R.id.share_sound_row).setVisibility(View.GONE);
        camera.setOnClickListener(v -> {
            if (CallService.cameraOn()) CallService.camera(this, false);
            else if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) CallService.camera(this, true);
            else requestPermissions(new String[] {Manifest.permission.CAMERA}, ASK_CAMERA);
        });
        screen.setOnClickListener(v -> {
            if (CallService.screenOn()) CallService.stopScreen(this);
            else sharePanel.setVisibility(sharePanel.getVisibility() == View.VISIBLE ? View.GONE : View.VISIBLE);
        });
        findViewById(R.id.share_cancel).setOnClickListener(v -> sharePanel.setVisibility(View.GONE));
        findViewById(R.id.share_go).setOnClickListener(v -> {
            prefs.edit().putInt("share_size", shareSize.getCheckedRadioButtonId())
                    .putInt("share_fps", shareFps.getCheckedRadioButtonId())
                    .putBoolean("share_sound", shareSound.isChecked()).apply();
            sharePanel.setVisibility(View.GONE);
            // Android asks the player; the answer comes back in onActivityResult.
            startActivityForResult(getSystemService(MediaProjectionManager.class).createScreenCaptureIntent(), ASK_SCREEN);
        });
        videoFull.setOnClickListener(v -> closeFull());
        join.setOnClickListener(v -> {
            if (connected) return;
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) connect();
            else if (Build.VERSION.SDK_INT >= 33) {
                // The notification of a running call needs its own permission since Android 13.
                requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS}, 1);
            } else requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, 1);
        });
        mute.setOnClickListener(v -> {
            Sight.setMuted(!Sight.muted());
            CallService.refresh(this);
            showOff(Sight.muted(), Sight.deafened());
        });
        deafen.setOnClickListener(v -> {
            Sight.setDeafened(!Sight.deafened());
            showOff(Sight.muted(), Sight.deafened());
        });
        chat = findViewById(R.id.chat);
        chatText = findViewById(R.id.chat_text);
        chatSheet = findViewById(R.id.chat_sheet);
        settingsSheet = findViewById(R.id.settings_sheet);
        scrim = findViewById(R.id.scrim);
        callBar = findViewById(R.id.call_bar);
        chatEmpty = findViewById(R.id.chat_empty);
        chatScroll = findViewById(R.id.chat_scroll);
        chatToggle = findViewById(R.id.chat_toggle);
        chatBadge = findViewById(R.id.chat_badge);
        Button update = findViewById(R.id.update);
        Updater.check(Sight.version(), (tag, apk) -> {
            update.setText("Mettre à jour (" + tag + ")");
            update.setVisibility(View.VISIBLE);
            update.setOnClickListener(v -> {
                update.setText("Téléchargement…");
                update.setEnabled(false);
                Updater.install(this, apk, problem -> {
                    setStatus(problem, R.color.hangup);
                    update.setText("Mettre à jour (" + tag + ")");
                    update.setEnabled(true);
                });
            });
        });
        chatToggle.setOnClickListener(v -> openSheet(chatSheet));
        findViewById(R.id.settings).setOnClickListener(v -> openSheet(settingsSheet));
        findViewById(R.id.chat_close).setOnClickListener(v -> closeSheet());
        findViewById(R.id.settings_close).setOnClickListener(v -> closeSheet());
        scrim.setOnClickListener(v -> closeSheet());
        findViewById(R.id.chat_send).setOnClickListener(v -> sendChat());
        chatText.setOnEditorActionListener((v, action, e) -> {
            sendChat();
            return true;
        });
        micList.setOnItemSelectedListener(onPick(true));
        outList.setOnItemSelectedListener(onPick(false));
        audio.registerAudioDeviceCallback(devicesChanged, ui);
    }

    private AdapterView.OnItemSelectedListener onPick(boolean input) {
        return new AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(AdapterView<?> list, View v, int pos, long row) {
                use(input, (input ? micIds : outIds).get(pos), false);
            }

            @Override
            public void onNothingSelected(AdapterView<?> list) {}
        };
    }

    /**
     * A device that vanished falls back to automatic. During a call both streams are rebuilt
     * either way: Android may just have rerouted, or closed, the ones in use.
     */
    private void refreshDevices() {
        use(true, fill(micList, micIds, AudioManager.GET_DEVICES_INPUTS, mic), true);
        use(false, fill(outList, outIds, AudioManager.GET_DEVICES_OUTPUTS, out), true);
    }

    /** Fills a device list, keeps `current` selected if still there, returns the selected id. */
    private int fill(Spinner list, List<Integer> ids, int kind, int current) {
        List<String> names = new ArrayList<>();
        ids.clear();
        ids.add(-1);
        names.add("Automatique");
        for (AudioDeviceInfo d : audio.getDevices(kind)) {
            String name = name(d);
            if (name != null && !names.contains(name)) { // phones list several built-in mics
                ids.add(d.getId());
                names.add(name);
            }
        }
        ArrayAdapter<String> a = new ArrayAdapter<>(this, android.R.layout.simple_spinner_item, names);
        a.setDropDownViewResource(android.R.layout.simple_spinner_dropdown_item);
        list.setAdapter(a);
        int pos = Math.max(0, ids.indexOf(current));
        list.setSelection(pos);
        return ids.get(pos);
    }

    /** Devices a call can use; null hides the rest (telephony, HDMI…). */
    private static String name(AudioDeviceInfo d) {
        switch (d.getType()) {
            // A Bluetooth headset's mic (its call mode, see route()). Its call-mode output is hidden:
            // the headset is already listed by its normal entry.
            case AudioDeviceInfo.TYPE_BLUETOOTH_SCO:
                return d.isSource() && Build.VERSION.SDK_INT >= 31 ? "Bluetooth : " + d.getProductName() : null;
            case AudioDeviceInfo.TYPE_BLE_HEADSET: return "Bluetooth : " + d.getProductName(); // LE Audio
            case AudioDeviceInfo.TYPE_BUILTIN_MIC: return "Micro du téléphone";
            case AudioDeviceInfo.TYPE_BUILTIN_SPEAKER: return "Haut-parleur du téléphone";
            case AudioDeviceInfo.TYPE_BUILTIN_EARPIECE: return "Écouteur du téléphone (à l’oreille)";
            case AudioDeviceInfo.TYPE_WIRED_HEADSET: return "Casque filaire";
            case AudioDeviceInfo.TYPE_WIRED_HEADPHONES: return "Écouteurs filaires";
            case AudioDeviceInfo.TYPE_USB_HEADSET: return "Casque USB";
            case AudioDeviceInfo.TYPE_USB_DEVICE: return "USB : " + d.getProductName();
            case AudioDeviceInfo.TYPE_BLUETOOTH_A2DP: return "Bluetooth : " + d.getProductName();
            default: return null;
        }
    }

    /** The call moved a dead stream (e.g. a USB headset that crashed) to another device: show it. */
    private void recovered(boolean input) {
        int id = Sight.recover(input);
        if (id == -2) return;
        if (input) mic = id;
        else out = id; // before the selection, so its listener does not rebuild the stream again
        route(true);
        Spinner list = input ? micList : outList;
        int pos = Math.max(0, (input ? micIds : outIds).indexOf(id));
        list.setSelection(pos);
        String what = input ? "Micro" : "Sortie audio";
        Toast.makeText(this, what + " indisponible : passage sur " + list.getItemAtPosition(pos), Toast.LENGTH_LONG).show();
    }

    private void use(boolean input, int id, boolean force) {
        if (!force && id == (input ? mic : out)) return;
        if (input) mic = id;
        else out = id;
        if (!connected) return;
        route(true);
        String err = input ? Sight.setMic(id) : Sight.setOutput(outputId());
        if (!err.isEmpty()) Toast.makeText(this, err, Toast.LENGTH_LONG).show();
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] perms, int[] results) {
        boolean granted = results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED;
        if (code == ASK_CAMERA) {
            if (granted && connected) CallService.camera(this, true);
            else if (!granted) setStatus("Sans accès à la caméra, impossible de la montrer.", R.color.hangup);
        } else if (granted) connect();
        else setStatus("Sans accès au micro, impossible de parler.", R.color.hangup);
    }

    /** Android's installer answering Updater.install: it asks the player, or tells what failed. */
    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        if (OPEN_CHAT.equals(intent.getAction())) { // a tap on the chat's notification
            if (connected) openSheet(chatSheet);
            return;
        }
        // Only while our own install waits for its answer: this activity is exported, and another
        // app's fake "installed" would make us start whatever activity it put in (or crash).
        if (!Updater.INSTALLED.equals(intent.getAction()) || !Updater.installing) return;
        // No status: not from the installer (-1, the default before, is "pending user action").
        int status = intent.getIntExtra(android.content.pm.PackageInstaller.EXTRA_STATUS, Integer.MIN_VALUE);
        if (status == Integer.MIN_VALUE) return;
        if (status == android.content.pm.PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm = Build.VERSION.SDK_INT >= 33
                    ? intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent.class)
                    : intent.getParcelableExtra(Intent.EXTRA_INTENT);
            try {
                if (confirm != null) startActivity(confirm);
            } catch (RuntimeException e) { // never worth the call
                setStatus("Mise à jour impossible : " + e.getMessage(), R.color.hangup);
            }
            return;
        }
        Updater.installing = false; // answered
        if (status != android.content.pm.PackageInstaller.STATUS_SUCCESS) {
            String why = intent.getStringExtra(android.content.pm.PackageInstaller.EXTRA_STATUS_MESSAGE);
            setStatus("Mise à jour non installée" + (why == null ? "." : " : " + why), R.color.hangup);
            Button update = findViewById(R.id.update);
            update.setEnabled(true);
            update.setText("Mettre à jour");
        }
    }

    @Override
    protected void onActivityResult(int code, int result, Intent data) {
        if (code != ASK_SCREEN || result != RESULT_OK || data == null || !connected) return;
        int size = shareSize.getCheckedRadioButtonId();
        int fps = shareFps.getCheckedRadioButtonId() == R.id.fps_15 ? 15 : shareFps.getCheckedRadioButtonId() == R.id.fps_60 ? 60 : 30;
        // The largest image sent: 720p, 1080p, or the screen's own size ("Natif").
        int w = size == R.id.size_1080 ? 1920 : size == R.id.size_native ? 7680 : 1280;
        int h = size == R.id.size_1080 ? 1080 : size == R.id.size_native ? 4320 : 720;
        CallService.shareScreen(this, result, data, w, h, fps, shareSound.isChecked());
    }

    @Override
    @SuppressWarnings("deprecation") // Android 12 and older; 13+ uses backCloses
    public void onBackPressed() {
        if (sheet != null) closeSheet();
        else if (fullKey != null) closeFull();
        else super.onBackPressed();
    }

    /** Camera and screen buttons green while on. */
    private void showSending() {
        boolean cam = CallService.cameraOn(), scr = CallService.screenOn();
        if (cam == cameraShown && scr == screenShown) return;
        cameraShown = cam;
        screenShown = scr;
        for (ImageButton b : new ImageButton[] {camera, screen}) {
            boolean on = b == camera ? cam : scr;
            b.setBackgroundTintList(ColorStateList.valueOf(getColor(on ? R.color.voice : R.color.surface)));
            b.setImageTintList(ColorStateList.valueOf(getColor(on ? R.color.bg : R.color.text)));
        }
        camera.setContentDescription(cam ? "Éteindre la caméra" : "Allumer la caméra");
        screen.setContentDescription(scr ? "Arrêter le partage d’écran" : "Partager l’écran");
    }

    /**
     * The video grid from Sight.videos(): tiles made or removed when videos start or stop, a
     * picture copied only when its version changed.
     */
    private void showVideos(String list) {
        Map<String, String[]> now = new LinkedHashMap<>();
        if (!list.isEmpty()) {
            for (String line : list.split("\n")) {
                String[] f = line.split("\\|", 6);
                if (f.length == 6) now.put(f[1] + f[2] + f[5], f);
            }
        }
        shownVideos = now;
        if (!new ArrayList<>(now.keySet()).equals(new ArrayList<>(tiles.keySet()))) layoutTiles(now);
        for (Map.Entry<String, String[]> e : now.entrySet()) {
            String[] f = e.getValue();
            Tile t = tiles.get(e.getKey());
            long version = Long.parseLong(f[0]);
            if (t == null || t.version == version) continue;
            int w = Integer.parseInt(f[3]), h = Integer.parseInt(f[4]);
            if (t.bitmap == null || t.bitmap.getWidth() != w || t.bitmap.getHeight() != h) {
                t.bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
                t.image.setImageBitmap(t.bitmap);
                if (e.getKey().equals(fullKey)) fullImage.setImageBitmap(t.bitmap);
            }
            // Behind the full screen one: not seen, not copied.
            if (fullKey != null && !e.getKey().equals(fullKey)) continue;
            if (!Sight.videoCopy(version, t.bitmap)) continue;
            t.version = version;
            t.image.invalidate();
            if (e.getKey().equals(fullKey)) fullImage.invalidate();
        }
        if (fullKey != null && !tiles.containsKey(fullKey)) closeFull();
    }

    /** Rebuilds the grid: two tiles a row (one alone takes the width), 16:9, labelled. */
    private void layoutTiles(Map<String, String[]> now) {
        Map<String, Tile> kept = new LinkedHashMap<>(tiles);
        tiles.clear();
        videos.removeAllViews();
        int width = getResources().getDisplayMetrics().widthPixels - dp(40);
        int perRow = now.size() == 1 ? 1 : 2;
        int tileW = (width - dp(8) * (perRow - 1)) / perRow;
        LinearLayout row = null;
        for (Map.Entry<String, String[]> e : now.entrySet()) {
            String[] f = e.getValue();
            Tile t = kept.containsKey(e.getKey()) ? kept.get(e.getKey()) : new Tile();
            if (t.root == null) {
                FrameLayout box = new FrameLayout(this);
                box.setBackgroundResource(R.drawable.field);
                t.image = new ImageView(this);
                t.image.setScaleType(ImageView.ScaleType.FIT_CENTER);
                box.addView(t.image, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
                TextView label = new TextView(this);
                boolean me = f[2].equals("1"), cam = f[1].equals("c");
                t.label = me ? (cam ? "Ta caméra" : "Ton écran") : (cam ? "Caméra " : "Écran ") + of(f[5]);
                label.setText(t.label);
                label.setTextColor(getColor(R.color.text));
                label.setTextSize(12);
                label.setBackgroundResource(R.drawable.overlay_panel);
                label.setPadding(dp(8), dp(2), dp(8), dp(2));
                FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM | Gravity.START);
                lp.setMargins(dp(6), 0, 0, dp(6));
                box.addView(label, lp);
                box.setContentDescription(t.label);
                if (me && cam) {
                    // Our camera: flip it between the selfie one and the back one.
                    ImageButton flip = new ImageButton(this);
                    flip.setImageResource(R.drawable.ic_flip_camera);
                    flip.setImageTintList(ColorStateList.valueOf(getColor(R.color.text)));
                    // A 40 dp disc in a 48 dp button: the size a finger needs, the look unchanged.
                    flip.setBackground(new InsetDrawable(getDrawable(R.drawable.circle), dp(4)));
                    flip.setBackgroundTintList(ColorStateList.valueOf(getColor(R.color.bg)));
                    flip.setContentDescription("Retourner la caméra");
                    flip.setOnClickListener(v -> CallService.flipCamera(this));
                    FrameLayout.LayoutParams fp = new FrameLayout.LayoutParams(dp(48), dp(48), Gravity.TOP | Gravity.END);
                    fp.setMargins(0, dp(2), dp(2), 0); // the disc stays 6 dp from the corner
                    box.addView(flip, fp);
                }
                String key = e.getKey();
                box.setOnClickListener(v -> openFull(key));
                t.root = box;
            }
            ViewGroup parent = (ViewGroup) t.root.getParent();
            if (parent != null) parent.removeView(t.root);
            if (row == null || row.getChildCount() == perRow) {
                row = new LinearLayout(this);
                row.setOrientation(LinearLayout.HORIZONTAL);
                LinearLayout.LayoutParams rp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                rp.topMargin = videos.getChildCount() == 0 ? 0 : dp(8);
                videos.addView(row, rp);
            }
            LinearLayout.LayoutParams tp = new LinearLayout.LayoutParams(tileW, tileW * 9 / 16);
            if (row.getChildCount() > 0) tp.setMarginStart(dp(8));
            row.addView(t.root, tp);
            tiles.put(e.getKey(), t);
        }
    }

    private void openFull(String key) {
        Tile t = tiles.get(key);
        if (t == null) return;
        fullKey = key;
        fullImage.setImageBitmap(t.bitmap);
        fullLabel.setText(t.label);
        videoFull.setVisibility(View.VISIBLE);
        if (Build.VERSION.SDK_INT >= 33 && backCloses == null) {
            backCloses = this::closeFull;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, backCloses);
        }
    }

    private void closeFull() {
        fullKey = null;
        videoFull.setVisibility(View.GONE);
        if (Build.VERSION.SDK_INT >= 33 && backCloses != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCloses);
            backCloses = null;
        }
    }

    /** "de Léa", "d'Alice": elided before a vowel or a mute h. */
    private static String of(String name) {
        if (name.isEmpty()) return "de …";
        char c = Character.toLowerCase(name.charAt(0));
        return "aeiouyhàâéèêîôû".indexOf(c) >= 0 ? "d’" + name : "de " + name;
    }

    /**
     * The call goes the way phone calls go (its sound plays as a call, see call_out.rs): on the
     * call volume, apart from the game's, which the volume keys then change. Android 12+: the
     * phone in call mode, the sound and the mic on the "communication device": the output
     * picked, or the Bluetooth headset whose mic is picked (its mic only works in its call mode,
     * which carries its sound too), else a Bluetooth headset, a wired or USB one, the loudspeaker.
     * The earpiece only when picked. Older versions: the phone stays in normal mode (in call mode
     * a Bluetooth headset would go silent), the loudspeaker unless a headset or the earpiece.
     * `on` false (hang-up) gives the phone, and the headset, back their normal mode.
     */
    private void route(boolean on) {
        if (!on) {
            if (Build.VERSION.SDK_INT >= 31) audio.clearCommunicationDevice();
            else audio.setSpeakerphoneOn(false);
            if (ourCallMode) audio.setMode(AudioManager.MODE_NORMAL);
            ourCallMode = false;
            setVolumeControlStream(AudioManager.USE_DEFAULT_STREAM_TYPE);
            return;
        }
        setVolumeControlStream(AudioManager.STREAM_VOICE_CALL);
        if (phoneCall) return; // never take the call mode from a phone call: set again once it ends
        AudioDeviceInfo want = find(mic, AudioManager.GET_DEVICES_INPUTS);
        if (want == null || !bluetooth(want.getType())) want = find(out, AudioManager.GET_DEVICES_OUTPUTS);
        if (Build.VERSION.SDK_INT < 31) {
            int type = want == null ? -1 : want.getType();
            audio.setSpeakerphoneOn(type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER || (want == null && !headset()));
            return;
        }
        audio.setMode(AudioManager.MODE_IN_COMMUNICATION);
        ourCallMode = true;
        AudioDeviceInfo best = null;
        int bestRank = Integer.MAX_VALUE;
        for (AudioDeviceInfo d : audio.getAvailableCommunicationDevices()) {
            // The one picked first, else by kind (a Bluetooth headset picked but not ready yet too).
            boolean picked = want != null && (d.getType() == want.getType()
                    || (bluetooth(d.getType()) && bluetooth(want.getType()) && d.getAddress().equals(want.getAddress())));
            int rank = picked ? -1 : autoRank(d.getType());
            if (rank < bestRank) {
                best = d;
                bestRank = rank;
            }
        }
        if (best == null || !audio.setCommunicationDevice(best)) audio.clearCommunicationDevice();
    }

    /** Where the call goes on its own: a headset first, the loudspeaker last, never the earpiece. */
    private static int autoRank(int type) {
        switch (type) {
            case AudioDeviceInfo.TYPE_BLE_HEADSET: return 0;
            case AudioDeviceInfo.TYPE_BLUETOOTH_SCO: case AudioDeviceInfo.TYPE_HEARING_AID: return 1;
            case AudioDeviceInfo.TYPE_WIRED_HEADSET: case AudioDeviceInfo.TYPE_WIRED_HEADPHONES:
            case AudioDeviceInfo.TYPE_USB_HEADSET: return 2;
            case AudioDeviceInfo.TYPE_BUILTIN_SPEAKER: return 3;
            default: return Integer.MAX_VALUE;
        }
    }

    private static boolean bluetooth(int type) {
        return type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO || type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP
                || type == AudioDeviceInfo.TYPE_BLE_HEADSET;
    }

    /** A headset of any kind plugged or paired: the loudspeaker stays off (Android 11 and older). */
    private boolean headset() {
        for (AudioDeviceInfo d : audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
            if (autoRank(d.getType()) < 3 || d.getType() == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP) return true;
        }
        return false;
    }

    /** The device with this id, null for -1 (automatic) or if it is gone. */
    private AudioDeviceInfo find(int id, int kind) {
        for (AudioDeviceInfo d : audio.getDevices(kind)) {
            if (d.getId() == id) return d;
        }
        return null;
    }

    /** The output the call's stream opens: Android 12+ follows the communication device (route). */
    private int outputId() {
        return Build.VERSION.SDK_INT >= 31 ? -1 : out;
    }

    /** Sends what was typed to the call's chat; it shows once the server has it. */
    private void sendChat() {
        String text = chatText.getText().toString().trim();
        if (text.isEmpty() || !connected) return;
        Sight.sendChat(text);
        chatText.setText("");
    }

    /**
     * Raises a sheet (chat, settings) from the bottom over a dimmed screen, closing the other.
     * Touched again while it moves, it goes on from where it is.
     */
    private void openSheet(View s) {
        if (sheet == s) return;
        if (sheet != null) closeSheet();
        sheet = s;
        s.animate().cancel();
        if (s.getVisibility() != View.VISIBLE) {
            s.setTranslationY(s.getHeight() > 0 ? s.getHeight() : getResources().getDisplayMetrics().heightPixels);
            s.setVisibility(View.VISIBLE);
        }
        s.animate().translationY(0).setDuration(320).setInterpolator(EASE_OUT).start();
        scrim.animate().cancel();
        scrim.setVisibility(View.VISIBLE);
        scrim.animate().alpha(1).setDuration(320).setInterpolator(EASE_OUT).start();
        if (Build.VERSION.SDK_INT >= 33 && backClosesSheet == null) {
            backClosesSheet = this::closeSheet;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, backClosesSheet);
        }
        if (s == chatSheet) {
            showChatButton();
            chatScroll.post(() -> chatScroll.scrollTo(0, chat.getHeight()));
        }
    }

    /** Lowers the open sheet back out of the screen, and the keyboard with it. */
    private void closeSheet() {
        View s = sheet;
        if (s == null) return;
        sheet = null;
        getSystemService(InputMethodManager.class).hideSoftInputFromWindow(s.getWindowToken(), 0);
        s.animate().translationY(s.getHeight()).setDuration(220).setInterpolator(EASE_IN)
                .withEndAction(() -> s.setVisibility(View.INVISIBLE)).start();
        scrim.animate().alpha(0).setDuration(220).setInterpolator(EASE_IN)
                .withEndAction(() -> { if (sheet == null) scrim.setVisibility(View.GONE); }).start();
        if (Build.VERSION.SDK_INT >= 33 && backClosesSheet != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backClosesSheet);
            backClosesSheet = null;
        }
    }

    /**
     * The chat's button: a green badge counts the messages that came while the chat was closed.
     * It pops in (a short overshoot) when the first one comes.
     */
    private void showChatButton() {
        if (sheet == chatSheet) chatUnread = 0;
        int unread = chatUnread;
        boolean was = chatBadge.getVisibility() == View.VISIBLE;
        chatBadge.setText(unread > 99 ? "99+" : String.valueOf(unread));
        chatBadge.setVisibility(unread > 0 ? View.VISIBLE : View.GONE);
        chatToggle.setContentDescription(unread > 0 ? "Ouvrir le chat, " + unread + " message(s) non lu(s)" : "Ouvrir le chat");
        if (unread > 0 && !was) {
            chatBadge.setScaleX(0);
            chatBadge.setScaleY(0);
            chatBadge.animate().scaleX(1).scaleY(1).setDuration(220).setInterpolator(new OvershootInterpolator(2f)).start();
        }
    }

    /**
     * sight is not in front: the others' new messages go in a notification (with sound, popping
     * up), one for them all, updated as more come. A tap opens the chat.
     */
    private void notifyChat(List<String> lines) {
        if (inFront || lines.isEmpty()) return;
        notified.addAll(lines);
        NotificationManager nm = getSystemService(NotificationManager.class);
        nm.createNotificationChannel(new NotificationChannel(CHAT_CHANNEL, "Messages du chat", NotificationManager.IMPORTANCE_HIGH));
        int n = notified.size();
        Notification.InboxStyle inbox = new Notification.InboxStyle();
        for (String l : notified.subList(Math.max(0, n - 5), n)) inbox.addLine(l);
        Intent open = new Intent(this, MainActivity.class).setAction(OPEN_CHAT);
        nm.notify(CHAT_NOTIFICATION, new Notification.Builder(this, CHAT_CHANNEL)
                .setSmallIcon(R.drawable.ic_chat)
                .setContentTitle(n == 1 ? "Nouveau message" : n + " nouveaux messages")
                .setContentText(notified.get(n - 1))
                .setStyle(inbox)
                .setNumber(n)
                .setCategory(Notification.CATEGORY_MESSAGE)
                .setColor(getColor(R.color.voice))
                .setAutoCancel(true)
                .setContentIntent(PendingIntent.getActivity(this, 1, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT))
                .build());
    }

    /** Back in front, or the call over: the chat's notification goes. */
    private void clearChatNotification() {
        notified.clear();
        getSystemService(NotificationManager.class).cancel(CHAT_NOTIFICATION);
    }

    /**
     * One line of Sight.chat(): '1' if ours, the name ("" for a note from sight), a tab, the text.
     * A bubble: ours green on the right, the others' grey on the left under their name (once
     * for messages in a row); a note from sight centered in red.
     */
    private void showChat(String line) {
        chatShown++;
        chatEmpty.setVisibility(View.GONE);
        int tab = line.indexOf('\t');
        if (tab < 1) return;
        boolean me = line.charAt(0) == '1';
        String who = line.substring(1, tab), text = line.substring(tab + 1);
        String author = me ? "\u0001" : who; // ours never mixed with someone named like us
        boolean sameAuthor = author.equals(chatLast);
        chatLast = author;
        TextView bubble = new TextView(this);
        bubble.setText(text);
        bubble.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        bubble.setTextIsSelectable(true);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        if (who.isEmpty()) {
            bubble.setTextColor(getColor(R.color.hangup));
            bubble.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            bubble.setGravity(Gravity.CENTER);
            lp.width = LinearLayout.LayoutParams.MATCH_PARENT;
            lp.topMargin = dp(10);
            chat.addView(bubble, lp);
            return;
        }
        if (!me && !sameAuthor) {
            TextView name = new TextView(this);
            name.setText(who);
            name.setTextColor(getColor(R.color.muted));
            name.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            LinearLayout.LayoutParams nlp = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT);
            nlp.topMargin = dp(12);
            nlp.setMarginStart(dp(12));
            chat.addView(name, nlp);
        }
        bubble.setBackgroundResource(R.drawable.bubble);
        bubble.setBackgroundTintList(ColorStateList.valueOf(getColor(me ? R.color.voice : R.color.line)));
        bubble.setTextColor(getColor(me ? R.color.bg : R.color.text));
        bubble.setPadding(dp(14), dp(8), dp(14), dp(8));
        bubble.setMaxWidth(getResources().getDisplayMetrics().widthPixels * 3 / 4);
        lp.gravity = me ? Gravity.END : Gravity.START;
        lp.topMargin = dp(sameAuthor ? 3 : me ? 12 : 4);
        chat.addView(bubble, lp);
    }

    /**
     * A phone call takes the mic and the earpiece: the call's sound would play into it and the
     * streams come out of it dead or on the wrong device. So mic and sound go off while it lasts
     * (the others see "micro coupé"), then the streams are rebuilt and both are back as they were.
     */
    private void checkPhoneCall() {
        int mode = audio.getMode();
        boolean now = mode == AudioManager.MODE_IN_CALL || mode == AudioManager.MODE_CALL_SCREENING
                || (mode == AudioManager.MODE_IN_COMMUNICATION && !ourCallMode);
        if (now == phoneCall) return;
        phoneCall = now;
        if (now) {
            mutedBefore = Sight.muted();
            deafenedBefore = Sight.deafened();
            Sight.setMuted(true);
            Sight.setDeafened(true);
            setStatus("Appel téléphonique : micro et son coupés jusqu’à la fin de l’appel.", R.color.muted);
        } else {
            Sight.setMuted(mutedBefore);
            Sight.setDeafened(deafenedBefore);
            refreshDevices(); // the call may have closed or moved our streams
            setStatus("", R.color.muted);
        }
        CallService.refresh(this);
    }

    /** Slider 0..60 = threshold -60..0 dB, as RMS. */
    private float threshold() {
        return (float) Math.pow(10, (seek.getProgress() - 60) / 20.0);
    }

    private void connect() {
        String inv = invite.getText().toString().trim();
        if (inv.isEmpty()) {
            setStatus("Colle d’abord l’invitation.", R.color.hangup);
            return;
        }
        String who = name.getText().toString().trim();
        if (who.isEmpty()) {
            setStatus("Écris d’abord ton nom.", R.color.hangup);
            return;
        }
        prefs.edit().putString("invite", inv).putString("name", who).apply();
        getSystemService(InputMethodManager.class).hideSoftInputFromWindow(invite.getWindowToken(), 0);
        setEditable(false);
        join.setEnabled(false);
        join.setAlpha(0.5f);
        join.setText("Connexion…");
        showCallState("Connexion…", R.color.idle);
        setStatus("", R.color.muted);
        float t = threshold();
        int m = mic, o = out, oid = outputId();
        route(true);
        // Started now, while the app is surely in front: Android 12+ refuses (and crashes the app)
        // once the player went back to the game during a slow connection.
        CallService.start(this);
        new Thread(() -> {
            String err = Sight.start(inv, who, t, m, oid);
            ui.post(() -> {
                join.setEnabled(true);
                join.setAlpha(1f);
                join.setText("Rejoindre");
                if (isDestroyed()) {
                    Sight.stop();
                    CallService.stop(this);
                } else if (!err.isEmpty()) {
                    CallService.stop(this);
                    callState.setVisibility(View.GONE);
                    pulse(false);
                    route(false);
                    setEditable(true);
                    setStatus(err, R.color.hangup);
                } else {
                    connected = true;
                    // The slider or the device lists may have changed while connecting.
                    Sight.setThreshold(threshold());
                    for (Map.Entry<String, Integer> v : volumes.entrySet()) Sight.setVolume(v.getKey(), v.getValue() / 100f);
                    applyProcessing();
                    if (mic != m) use(true, mic, true);
                    if (out != o) use(false, out, true);
                    CallService.refresh(this); // its buttons, now that the call is up
                    // The screen stays on while sight is in front: a call (a video) without touching it.
                    getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
                    joinBox.setVisibility(View.GONE);
                    callBox.setVisibility(View.VISIBLE);
                    callBar.setVisibility(View.VISIBLE);
                    ui.post(poll);
                }
            });
        }).start();
    }

    private void hangUp() {
        Sight.stop();
        phoneCall = false;
        shownWarning = "";
        route(false);
        CallService.stop(this);
        connected = false;
        getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        shownPeople = "";
        people.removeAllViews();
        chat.removeViews(1, chat.getChildCount() - 1); // the chat lasts the call (chatEmpty stays)
        chatEmpty.setVisibility(View.VISIBLE);
        chatShown = 0;
        chatUnread = 0;
        chatLast = "";
        clearChatNotification();
        if (sheet == chatSheet) closeSheet();
        showChatButton();
        chatText.setText("");
        syncOverlay();
        showOff(false, false);
        callBox.setVisibility(View.GONE);
        callBar.setVisibility(View.GONE);
        callState.setVisibility(View.GONE);
        pulse(false);
        joinBox.setVisibility(View.VISIBLE);
        sharePanel.setVisibility(View.GONE);
        closeFull();
        tiles.clear();
        videos.removeAllViews();
        showSending();
        ui.removeCallbacks(poll);
        setEditable(true);
        setStatus("", R.color.muted);
        state.setText("○ silence");
        state.setTextColor(getColor(R.color.muted));
        meter.idle(threshold());
    }

    /** The phone turned (the activity stays, so the call does): tiles to the new width. */
    @Override
    public void onConfigurationChanged(Configuration c) {
        super.onConfigurationChanged(c);
        layoutTiles(shownVideos);
    }

    @Override
    protected void onDestroy() {
        ui.removeCallbacks(poll);
        ui.removeCallbacks(settled);
        audio.unregisterAudioDeviceCallback(devicesChanged);
        if (connected) { // closing the app hangs up
            Sight.stop();
            CallService.stop(this);
            connected = false;
            syncOverlay();
        }
        route(false);
        super.onDestroy();
    }

    /**
     * Shows the invite's address, never its key: it is the call's secret, and screens get shared
     * and streamed. Same length as the text, as Android requires (one dot per hidden character).
     */
    private static final TransformationMethod HIDE_KEY = new TransformationMethod() {
        @Override
        public CharSequence getTransformation(CharSequence source, View view) {
            // A live view of the text being typed, not a copy: a copy keeps its old length while
            // the player edits, and the field crashes measuring it.
            return new CharSequence() {
                @Override
                public int length() {
                    return source.length();
                }

                @Override
                public char charAt(int i) {
                    int slash = TextUtils.lastIndexOf(source, '/');
                    return slash >= 0 && i > slash ? '•' : source.charAt(i);
                }

                @Override
                public CharSequence subSequence(int start, int end) {
                    return toString().substring(start, end);
                }

                @Override
                public String toString() {
                    StringBuilder b = new StringBuilder(length());
                    for (int i = 0; i < length(); i++) b.append(charAt(i));
                    return b.toString();
                }
            };
        }

        @Override
        public void onFocusChanged(View view, CharSequence source, boolean focused, int direction, Rect previous) {}
    };

    /** The header's dot and words: Connexion…, En appel, Reconnexion…. */
    private void showCallState(String text, int color) {
        callState.setVisibility(View.VISIBLE);
        stateDot.setBackgroundTintList(ColorStateList.valueOf(getColor(color)));
        setIfChanged(stateText, text);
        pulse(color == R.color.idle); // still connecting
    }

    /** The dot breathing while a connection is on its way (up to 5 s): the wait shows it goes on. */
    private ObjectAnimator pulse;

    private void pulse(boolean on) {
        if (on && pulse == null) {
            // Ends on full: with animations off in Android's settings, the dot just stays lit.
            pulse = ObjectAnimator.ofFloat(stateDot, View.ALPHA, 0.3f, 1f);
            pulse.setDuration(600);
            pulse.setRepeatMode(ValueAnimator.REVERSE);
            pulse.setRepeatCount(ValueAnimator.INFINITE);
            pulse.setInterpolator(new AccelerateDecelerateInterpolator());
            pulse.start();
        } else if (!on && pulse != null) {
            pulse.cancel();
            pulse = null;
            stateDot.setAlpha(1f);
        }
    }

    /** Polled every 50 ms: setting the same text again would relayout the screen each time. */
    private static void setIfChanged(TextView v, String text) {
        if (!text.contentEquals(v.getText())) v.setText(text);
    }

    /** Saves the mic processing switches and applies them to the call (no call: nothing to do). */
    private void applyProcessing() {
        prefs.edit().putBoolean("denoise", denoise.isChecked()).putBoolean("unecho", unecho.isChecked()).apply();
        Sight.setNoiseReduction(denoise.isChecked());
        Sight.setEchoCancellation(unecho.isChecked());
    }

    /** Shows mic muted / sound off on the buttons, only on change (polled every 50 ms). */
    private void showOff(boolean mic, boolean sound) {
        if (mic == muted && sound == deafened) return;
        muted = mic;
        deafened = sound;
        mute.setImageResource(mic ? R.drawable.ic_mic_off : R.drawable.ic_mic);
        deafen.setImageResource(sound ? R.drawable.ic_headphones_off : R.drawable.ic_headphones);
        mute.setBackgroundTintList(ColorStateList.valueOf(getColor(mic ? R.color.hangup : R.color.surface)));
        deafen.setBackgroundTintList(ColorStateList.valueOf(getColor(sound ? R.color.hangup : R.color.surface)));
        mute.setContentDescription(mic ? "Rétablir le micro" : "Couper le micro");
        deafen.setContentDescription(sound ? "Rétablir le son" : "Couper le son");
        muteLabel.setText(mic ? "Micro coupé" : "Micro");
        deafenLabel.setText(sound ? "Son coupé" : "Son");
    }

    /**
     * One row per player (see Sight.people): their initial in a disc, ringed in green while they
     * talk, their name, red icons when muted or deaf. `small`: the overlay's rows.
     */
    private void showPeople(LinearLayout box, String list, boolean small) {
        String[] lines = list.isEmpty() ? new String[0] : list.split("\n");
        // Who talks and the pings change all the time: updated in place. The rows are built again
        // only when someone comes, goes, mutes… (a row replaced under a finger lost its tap).
        StringBuilder rows = new StringBuilder();
        for (String l : lines) {
            int tab = l.indexOf('\t');
            rows.append(l, 1, 4).append(tab > 5 ? 'q' : '-').append(l.substring(tab)).append('\n');
        }
        if (rows.toString().equals(box.getTag()) && box.getChildCount() == lines.length) {
            for (int i = 0; i < lines.length; i++) refreshRow((LinearLayout) box.getChildAt(i), lines[i], small);
            return;
        }
        box.setTag(rows.toString());
        box.removeAllViews();
        int disc = dp(small ? 24 : 36);
        for (String line : lines) {
            boolean talking = line.charAt(0) == '1';
            int tab = line.indexOf('\t');
            boolean named = tab + 1 < line.length();
            String who = named ? line.substring(tab + 1) : "…";
            String quality = line.substring(5, tab);
            LinearLayout row = new LinearLayout(this);
            row.setOrientation(LinearLayout.HORIZONTAL);
            row.setGravity(Gravity.CENTER_VERTICAL);

            TextView avatar = new TextView(this);
            avatar.setText(who.substring(0, who.offsetByCodePoints(0, 1)).toUpperCase());
            avatar.setGravity(Gravity.CENTER);
            avatar.setTextColor(getColor(R.color.text));
            avatar.setTextSize(TypedValue.COMPLEX_UNIT_PX, disc * 0.42f);
            avatar.setTypeface(Typeface.DEFAULT_BOLD);
            avatar.setBackgroundResource(talking ? R.drawable.avatar_talking : R.drawable.avatar);
            avatar.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            row.addView(avatar, new LinearLayout.LayoutParams(disc, disc));

            SpannableStringBuilder text = new SpannableStringBuilder(who);
            if (line.charAt(3) == '1') {
                int at = text.length();
                text.append(" (toi)");
                text.setSpan(new ForegroundColorSpan(getColor(R.color.muted)), at, text.length(), SpannableStringBuilder.SPAN_EXCLUSIVE_EXCLUSIVE);
            }
            TextView label = new TextView(this);
            label.setText(text);
            // The ring is only visual: screen readers hear it.
            label.setContentDescription(talking ? text + ", parle" : text);
            label.setSingleLine(true);
            label.setEllipsize(TextUtils.TruncateAt.END);
            label.setTextSize(small ? 13 : 15);
            // In the overlay the talker's name also brightens: easier to spot over a game.
            label.setTextColor(getColor(small && !talking ? R.color.muted : R.color.text));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1);
            lp.setMarginStart(dp(small ? 8 : 12));
            row.addView(label, lp);

            // Ping, direct or through the server, voice lost: red when it hurts.
            if (!small && !quality.isEmpty()) {
                TextView q = new TextView(this);
                q.setText(quality);
                q.setTextSize(12);
                q.setTextColor(getColor(line.charAt(4) == '1' ? R.color.hangup : R.color.muted));
                q.setPaddingRelative(0, 0, dp(8), 0);
                row.addView(q);
            }
            int volume = volumes.getOrDefault(who, 100);
            if (!small && volume != 100) {
                TextView v = new TextView(this);
                v.setText(volume + " %");
                v.setTextSize(13);
                v.setTextColor(getColor(R.color.muted));
                row.addView(v);
            }
            if (!small && line.charAt(3) == '0' && named) {
                row.setOnClickListener(x -> askVolume(who));
                label.setContentDescription(label.getContentDescription() + ", volume " + volume + " %, touche pour le régler");
                label.setTag(", volume " + volume + " %, touche pour le régler"); // kept by refreshRow
            }
            if (line.charAt(1) == '1') row.addView(mark(R.drawable.ic_mic_off, "micro coupé", small));
            if (line.charAt(2) == '1') row.addView(mark(R.drawable.ic_headphones_off, "son coupé", small));
            box.addView(row, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(small ? 30 : 48)));
        }
    }

    /** A row as built by showPeople, its talking ring and ping brought up to date. */
    private void refreshRow(LinearLayout row, String line, boolean small) {
        boolean talking = line.charAt(0) == '1';
        row.getChildAt(0).setBackgroundResource(talking ? R.drawable.avatar_talking : R.drawable.avatar);
        TextView label = (TextView) row.getChildAt(1);
        if (small) label.setTextColor(getColor(talking ? R.color.text : R.color.muted));
        Object volume = label.getTag();
        label.setContentDescription(label.getText() + (talking ? ", parle" : "") + (volume == null ? "" : (String) volume));
        int tab = line.indexOf('\t');
        if (!small && tab > 5) {
            TextView q = (TextView) row.getChildAt(2);
            q.setText(line.substring(5, tab));
            q.setTextColor(getColor(line.charAt(4) == '1' ? R.color.hangup : R.color.muted));
        }
    }

    /** The volumes, for the next calls (read back in onCreate). */
    private void saveVolumes() {
        StringBuilder b = new StringBuilder();
        for (Map.Entry<String, Integer> v : volumes.entrySet()) b.append(v.getKey()).append('\t').append(v.getValue()).append('\n');
        prefs.edit().putString("volumes", b.toString()).apply();
    }

    /** A slider for how loud `who` plays, 0 to 200 %, applied while it moves. */
    private void askVolume(String who) {
        SeekBar bar = new SeekBar(this);
        bar.setMax(200);
        bar.setKeyProgressIncrement(10);
        bar.setProgress(volumes.getOrDefault(who, 100));
        bar.setPadding(dp(24), dp(20), dp(24), dp(8));
        AlertDialog dialog = new AlertDialog.Builder(this)
                .setTitle("Volume " + of(who) + " : " + bar.getProgress() + " %")
                .setView(bar)
                .setPositiveButton("OK", null)
                .setNeutralButton("100 %", null) // its listener is set below: this one would close
                .setOnDismissListener(d -> {
                    people.setTag(null); // its volume shows: built again
                    showPeople(people, shownPeople, false);
                })
                .create();
        bar.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar s, int p, boolean fromUser) {
                if (p == 100) volumes.remove(who);
                else volumes.put(who, p);
                Sight.setVolume(who, p / 100f);
                saveVolumes();
                dialog.setTitle("Volume " + of(who) + " : " + p + " %");
            }

            @Override
            public void onStartTrackingTouch(SeekBar s) {}

            @Override
            public void onStopTrackingTouch(SeekBar s) {}
        });
        dialog.show();
        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(x -> bar.setProgress(100));
    }

    /** A red icon at the end of a player's row. */
    private ImageView mark(int icon, String meaning, boolean small) {
        ImageView v = new ImageView(this);
        v.setImageResource(icon);
        v.setImageTintList(ColorStateList.valueOf(getColor(R.color.hangup)));
        v.setContentDescription(meaning);
        int size = dp(small ? 14 : 18);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(size, size);
        lp.setMarginStart(dp(6));
        v.setLayoutParams(lp);
        return v;
    }

    /**
     * The floating list over other apps: during a call, when ticked and allowed, while the app
     * itself is not in front. It never takes a touch: the game underneath gets them all.
     */
    private void syncOverlay() {
        boolean want = connected && !inFront && overlayOn.isChecked() && Settings.canDrawOverlays(this);
        WindowManager wm = getSystemService(WindowManager.class);
        if (want && overlay == null) {
            overlay = new LinearLayout(this);
            overlay.setOrientation(LinearLayout.VERTICAL);
            overlay.setBackgroundResource(R.drawable.overlay_panel);
            overlay.setPadding(dp(6), dp(6), dp(6), dp(6));
            WindowManager.LayoutParams lp = new WindowManager.LayoutParams(
                    dp(200), ViewGroup.LayoutParams.WRAP_CONTENT,
                    WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE,
                    PixelFormat.TRANSLUCENT);
            lp.gravity = Gravity.TOP | Gravity.START;
            lp.x = dp(8);
            lp.y = dp(40);
            // Android 12+ blocks touches under another app's window unless it is at most 80% opaque.
            lp.alpha = 0.8f;
            wm.addView(overlay, lp);
            showPeople(overlay, shownPeople, true);
        } else if (!want && overlay != null) {
            wm.removeView(overlay);
            overlay = null;
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        inFront = true;
        clearChatNotification();
        syncOverlay();
    }

    @Override
    protected void onPause() {
        super.onPause();
        inFront = false;
        syncOverlay();
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    private void setEditable(boolean on) {
        name.setEnabled(on);
        invite.setEnabled(on);
        paste.setEnabled(on);
    }

    /** Only on change, so screen readers don't re-announce the live region every 50 ms. */
    private void setStatus(String text, int color) {
        if (!text.contentEquals(status.getText())) status.setText(text);
        status.setTextColor(getColor(color));
    }
}
