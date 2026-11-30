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
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.graphics.BitmapFactory;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.InsetDrawable;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.provider.Settings;
import android.database.Cursor;
import android.text.Editable;
import android.text.TextWatcher;
import android.webkit.MimeTypeMap;
import android.text.SpannableStringBuilder;
import android.text.TextUtils;
import android.text.method.TransformationMethod;
import android.text.style.ForegroundColorSpan;
import android.text.style.StyleSpan;
import android.util.LruCache;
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
import android.widget.HorizontalScrollView;
import android.widget.PopupWindow;
import android.view.MotionEvent;
import android.widget.ProgressBar;
import android.widget.RadioGroup;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;
import android.graphics.Bitmap;
import android.media.projection.MediaProjectionManager;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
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
    /** The offer to lighten the videos on a weak connection; not shown again before then (Ignorer). */
    private View trouble;
    private long troubleQuiet;
    /** Back closes the full screen video (Android 13+: onBackPressed is no longer called). */
    private android.window.OnBackInvokedCallback backCloses;
    /** Camera and screen sharing on, as the buttons show. */
    private boolean cameraShown, screenShown;
    private static final int ASK_CAMERA = 2, ASK_SCREEN = 3, PICK_FILES = 4, SAVE_FILE = 5, SAVE_IMAGE = 6;

    /** One video of the grid: its picture as a Bitmap, refreshed when its version changes. */
    private static final class Tile {
        View root;
        ImageView image;
        String label;
        Bitmap bitmap;
        long version;
        /** The sender's connection, on the label; null on ours. */
        SignalBars bars;
        String name;
        /** One we stopped receiving (Sight.setVideoPaused): no picture, a button to take it again. */
        boolean paused;
        /** Another's screen: its label, and its pill to take it light or as sent (Sight.reception, -1 before shown). */
        TextView labelView, mode;
        int reception = -1;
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
    /** Polls in a row our mic gave pure zeros; it is silenced for another app (checkPhoneCall). */
    private int silentPolls;
    private boolean silenced;
    /** Volumes set, in %, by player name (saved as "volumes"): set again at every call. */
    private final Map<String, Integer> volumes = new HashMap<>();
    /** Players we do not play, for us alone ("Couper pour moi"; saved as "silenced"): set again at every call. */
    private final Set<String> silencedPlayers = new HashSet<>();
    /**
     * The theme as drawn: 0 as the system, 1 light, 2 dark (saved as "theme", the desktop app's
     * numbers), and the system's night bit then. themeLater: another one is due, once joined.
     */
    private int theme, night;
    private boolean themeLater;
    /** setStatus' colour, kept with its text when the activity is made again (a new theme). */
    private int statusColor = R.color.muted;
    /** Sight.versionWarning() as last shown. */
    private String shownWarning = "";
    /**
     * The call's chat: its lines as drawn (Sight.chat fields, one child of `chat` each after
     * chatEmpty), at which chatVersion, whether its history was all in then; the field to write one.
     */
    private LinearLayout chat;
    private List<String[]> chatLines = new ArrayList<>();
    private long chatVersion = -1;
    private boolean chatSynced;
    private EditText chatText;
    /** The others' messages come while the chat was closed (its badge); one of them names us. */
    private int chatUnread;
    private boolean chatMention;
    /** The message answered by the next one sent (its index), -1 for none; its banner. */
    private int replyTo = -1;
    /** Our message the next one sent replaces (Modifier, its index), -1 for none; in the same banner. */
    private int editing = -1;
    private View replyBar;
    private TextView replyText;
    /** Names matching the "@…" being typed. */
    private HorizontalScrollView mentionBar;
    private LinearLayout mentionList;
    /** The reactions offered first until others are used (sight::REACTIONS). */
    private static final String[] EMOJIS = {"👍", "❤️", "😂", "😮", "😢", "🎉"};
    /** Sight.emojis() read once: each emoji, its words to search (searchable, " " before each), where groups start. */
    private static List<String> emojiList, emojiWords, groupNames;
    private static List<Integer> groupStarts;
    private static final java.util.regex.Pattern MARKS = java.util.regex.Pattern.compile("\\p{M}+");
    /** Sight.transfers() as last read, by file id; one still going (polled until none). */
    private String shownTransfers = "";
    private final Map<String, String[]> transfers = new HashMap<>();
    private boolean transferring;
    /** Our files being sent, a row each above the field; the failed ones crossed out. */
    private LinearLayout uploads;
    private final Map<String, View> uploadRows = new HashMap<>();
    private final Set<String> dismissed = new HashSet<>();
    /** By file id: where the player saved it, the Uri of ours (picked), the others' images fetched to show. */
    private final Map<String, Uri> saved = new HashMap<>(), picked = new HashMap<>();
    private final Map<String, File> previews = new HashMap<>();
    /** Thumbnails by file id, and those being decoded (off the UI thread, in `decoder`). */
    private final LruCache<String, Bitmap> thumbs = new LruCache<String, Bitmap>((int) (Runtime.getRuntime().maxMemory() / 8)) {
        @Override
        protected int sizeOf(String id, Bitmap b) {
            return b.getByteCount();
        }
    };
    private final Set<String> decoding = new HashSet<>();
    /**
     * Animated GIFs by file id (Android 9+), drawn running in their card: the last few only, each
     * holds its frames' memory. An older one turns still (its first image, see stillThumb).
     */
    private final LruCache<String, android.graphics.drawable.Drawable> anims = new LruCache<String, android.graphics.drawable.Drawable>(8) {
        @Override
        protected void entryRemoved(boolean evicted, String id, android.graphics.drawable.Drawable old, android.graphics.drawable.Drawable now) {
            FileCard c = cards.get(id); // none at hang-up: cleared before
            if (!evicted || c == null) return;
            ((android.graphics.drawable.Animatable) old).stop();
            if (c.thumb.getDrawable() == old) c.thumb.setImageDrawable(null);
            stillThumb(id);
        }
    };
    /** The video playing in the chat, one at a time, and its card. */
    private android.widget.VideoView player;
    private FileCard playing;
    /** Others' videos are fetched to play in the chat up to this size; past it, Télécharger only. */
    private static final long VIDEO_MAX = 200L << 20;
    /** Link previews: the images in their cards by file id; our messages whose page was read already (by index). */
    private final Map<String, ImageView> linkImages = new HashMap<>();
    private final Set<String> linkTried = new HashSet<>();
    /** Pages read for our links: the network may take seconds, never holding up files or images. */
    private final ExecutorService net = Executors.newSingleThreadExecutor();
    private final ExecutorService work = Executors.newSingleThreadExecutor();
    /** Images decoded and copied apart from `work`: a slow cloud file being sent must not hold them up. */
    private final ExecutorService decoder = Executors.newSingleThreadExecutor();
    /** The file cards drawn in the chat, by id: brought up to date as transfers move. */
    private final Map<String, FileCard> cards = new HashMap<>();
    /** The file a "save as" (CREATE_DOCUMENT) is for. */
    private String savingId;
    /** An image of the chat full screen, its file id. */
    private View imageFull;
    private ImageView imageFullImage;
    private String imageId, imageName;
    private android.window.OnBackInvokedCallback backClosesImage;
    /** Others' images up to this size are fetched on their own to show them (as on the desktop app). */
    private static final long PREVIEW_MAX = 25L << 20;
    /** Only the newest of them: a long chat full of photos would start as many downloads. */
    private static final int PREVIEW_NEWEST = 10;
    private Set<String> autoPreview = new HashSet<>();

    /** A file in a chat bubble: thumbnail (images), name, size, state, what can be done. */
    private static final class FileCard {
        String id, name;
        long size;
        boolean me;
        /** The thumbnail (a video's first image), and over it a video's play sign. */
        FrameLayout media;
        ImageView thumb, play;
        TextView detail, action;
        ImageButton cancel;
        ProgressBar progress;
    }
    private View chatEmpty;
    /** The pinned messages above the chat; who is writing, above the field. */
    private LinearLayout pins;
    private TextView typing;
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
    static final PathInterpolator EASE_OUT = new PathInterpolator(0.22f, 1f, 0.36f, 1f);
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
            float level = Sight.level(); // taken: read once per poll
            checkPhoneCall(level);
            showOff(Sight.muted(), Sight.deafened());
            String now = Sight.people();
            if (!now.equals(shownPeople)) {
                shownPeople = now;
                showPeople(people, now, false);
                if (overlay != null) showPeople(overlay, now, true);
                showTileBars();
            }
            syncOverlay();
            showSending();
            if (inFront) showVideos(Sight.videos()); // not seen: not copied (onResume's next poll catches up)
            trouble.setVisibility(Sight.videoTrouble() && System.currentTimeMillis() >= troubleQuiet ? View.VISIBLE : View.GONE);
            String problem = CallService.takeProblem();
            if (problem != null) setStatus(problem, R.color.hangup);
            // Synced first: a line read after it turned true is not taken for history.
            boolean synced = Sight.chatSynced();
            long version = Sight.chatVersion();
            if (version != chatVersion || synced != chatSynced) { // an older server: synced turns true on its own
                chatVersion = version;
                showChat(synced, Sight.chat(0));
            }
            if (sheet == chatSheet || transferring) showTransfers(Sight.transfers());
            if (sheet == chatSheet) showTypers(Sight.typers());
            String warning = Sight.versionWarning();
            if (!warning.equals(shownWarning)) {
                shownWarning = warning;
                setStatus(warning, R.color.hangup); // "" once everyone has the same version
            }
            recovered(true);
            recovered(false);
            boolean talking = Sight.talking();
            meter.show(level, threshold(), talking);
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
    private final Runnable settled = () -> {
        refreshDevices();
        carriedDevices = false;
    };
    /** Just made again with the call going on: the devices listed again are the same, none restarts. */
    private boolean carriedDevices;

    private void devicesChanged() {
        refreshDevices();
        ui.removeCallbacks(settled);
        ui.postDelayed(settled, 1500);
    }

    /** Light or dark when picked over the system's: the night bit of our resources, before anything reads them. */
    @Override
    protected void attachBaseContext(android.content.Context base) {
        super.attachBaseContext(base);
        // getPreferences' own file: it needs the activity's name, not set yet.
        theme = base.getSharedPreferences("MainActivity", MODE_PRIVATE).getInt("theme", 0);
        if (theme == 0) return;
        Configuration c = new Configuration();
        c.fontScale = 0; // a change to apply, not a whole configuration: the player's font size stays
        c.uiMode = theme == 1 ? Configuration.UI_MODE_NIGHT_NO : Configuration.UI_MODE_NIGHT_YES;
        applyOverrideConfiguration(c);
    }

    @Override
    protected void onCreate(Bundle savedState) {
        super.onCreate(savedState);
        setContentView(R.layout.main);
        night = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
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
        for (String n : prefs.getString("silenced", "").split("\t")) if (!n.isEmpty()) silencedPlayers.add(n);
        RadioGroup themes = findViewById(R.id.theme);
        themes.check(theme == 1 ? R.id.theme_light : theme == 2 ? R.id.theme_dark : R.id.theme_system);
        themes.setOnCheckedChangeListener((g, id) -> {
            int t = id == R.id.theme_light ? 1 : id == R.id.theme_dark ? 2 : 0;
            prefs.edit().putInt("theme", t).apply();
            themeLater = t != theme;
            if (themeLater && !join.isEnabled()) Toast.makeText(this, "Le thème changera une fois connecté.", Toast.LENGTH_SHORT).show();
            applyTheme();
        });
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
        trouble = findViewById(R.id.trouble);
        findViewById(R.id.trouble_ignore).setOnClickListener(v -> {
            troubleQuiet = System.currentTimeMillis() + 5 * 60_000;
            trouble.setVisibility(View.GONE);
        });
        findViewById(R.id.trouble_lighten).setOnClickListener(v -> {
            // Every screen received in its light version, every camera no more (Reprendre on its tile).
            for (String line : Sight.videos().split("\n")) {
                String[] f = line.split("\\|", 6);
                if (f.length == 6 && f[2].equals("0")) Sight.setReception(f[5], f[1].equals("c"), f[1].equals("c") ? 2 : 1);
            }
            trouble.setVisibility(View.GONE);
        });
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
        pins = findViewById(R.id.chat_pins);
        typing = findViewById(R.id.chat_typing);
        chatScroll = findViewById(R.id.chat_scroll);
        chatToggle = findViewById(R.id.chat_toggle);
        chatBadge = findViewById(R.id.chat_badge);
        replyBar = findViewById(R.id.chat_reply);
        replyText = findViewById(R.id.chat_reply_text);
        mentionBar = findViewById(R.id.chat_mentions);
        mentionList = findViewById(R.id.chat_mention_list);
        uploads = findViewById(R.id.chat_uploads);
        imageFull = findViewById(R.id.image_full);
        imageFullImage = findViewById(R.id.image_full_image);
        imageFull.setOnClickListener(v -> closeImage());
        findViewById(R.id.image_full_close).setOnClickListener(v -> closeImage());
        findViewById(R.id.image_full_save).setOnClickListener(v -> askSave(imageId, imageName, SAVE_IMAGE));
        findViewById(R.id.chat_reply_cancel).setOnClickListener(v -> reply(null));
        findViewById(R.id.chat_attach).setOnClickListener(v -> {
            if (!connected) return;
            startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                    .setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), PICK_FILES);
        });
        chatText.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence t, int start, int count, int after) {}

            @Override
            public void onTextChanged(CharSequence t, int start, int before, int count) {}

            @Override
            public void afterTextChanged(Editable e) {
                showMentions();
                // Not for the field emptied after sending, nor a message being changed.
                if (connected && e.length() > 0 && editing < 0) Sight.typing();
            }
        });
        // The keyboard, a reply banner, names or uploads take room from the messages: the bottom stays put.
        chatScroll.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            if (b - t < ob - ot) chatScroll.scrollBy(0, (ob - ot) - (b - t));
        });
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
        for (View s : new View[] {chatSheet, settingsSheet}) {
            ((Sheet) s).scrim = scrim;
            ((Sheet) s).close = this::closeSheet;
        }
        if (Build.VERSION.SDK_INT >= 31) receiveContent();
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
        if (savedState != null) { // made again (a new theme): as it was
            setStatus(String.valueOf(savedState.getCharSequence("status", "")), savedState.getInt("statusColor", R.color.muted));
            if (savedState.getBoolean("settings")) openSheet(settingsSheet);
        }
        Carried call = (Carried) getLastNonConfigurationInstance();
        if (call != null) carryOn(call);
        else deletePreviews(); // left by a call the app did not live to hang up
    }

    /**
     * A call going on while the activity is made again (a theme picked): what the poll does not
     * read again from Sight, handed from the old activity to the new one.
     */
    private static final class Carried {
        final Map<String, Uri> saved = new HashMap<>(), picked = new HashMap<>();
        final Map<String, File> previews = new HashMap<>();
        final Set<String> dismissed = new HashSet<>();
        Set<String> autoPreview;
        int mic, out, chatUnread, replyTo, editing;
        boolean ourCallMode, phoneCall, mutedBefore, deafenedBefore, silenced, chatMention;
        long troubleQuiet;
        CharSequence replyText;
    }

    @Override
    public Object onRetainNonConfigurationInstance() {
        if (!connected) return null;
        Carried c = new Carried();
        c.saved.putAll(saved);
        c.picked.putAll(picked);
        c.previews.putAll(previews);
        c.dismissed.addAll(dismissed);
        c.autoPreview = autoPreview;
        // Ours: the new activity must not take our call mode for another app's call.
        c.ourCallMode = ourCallMode;
        c.phoneCall = phoneCall;
        c.mutedBefore = mutedBefore;
        c.deafenedBefore = deafenedBefore;
        c.silenced = silenced;
        // The device lists pick them again as they are drawn: the same ones, nothing restarts.
        c.mic = mic;
        c.out = out;
        c.chatUnread = chatUnread;
        c.chatMention = chatMention;
        c.replyTo = replyTo;
        c.editing = editing;
        c.replyText = replyText.getText();
        c.troubleQuiet = troubleQuiet;
        return c;
    }

    /** The call as it was, in the activity made again: the rest (people, videos, chat) comes with the next polls. */
    private void carryOn(Carried c) {
        connected = true;
        saved.putAll(c.saved);
        picked.putAll(c.picked);
        previews.putAll(c.previews);
        dismissed.addAll(c.dismissed);
        autoPreview = c.autoPreview;
        ourCallMode = c.ourCallMode;
        phoneCall = c.phoneCall;
        mutedBefore = c.mutedBefore;
        deafenedBefore = c.deafenedBefore;
        silenced = c.silenced;
        mic = c.mic;
        out = c.out;
        carriedDevices = true;
        chatUnread = c.chatUnread;
        chatMention = c.chatMention;
        showChatButton();
        troubleQuiet = c.troubleQuiet;
        // The field's text comes back by itself (onRestoreInstanceState): its banner with it.
        replyTo = c.replyTo;
        editing = c.editing;
        if (replyTo >= 0 || editing >= 0) {
            replyBar.setVisibility(View.VISIBLE);
            replyText.setText(c.replyText);
            findViewById(R.id.chat_reply_cancel).setContentDescription(editing >= 0 ? "Annuler la modification" : "Ne plus répondre");
        }
        setVolumeControlStream(AudioManager.STREAM_VOICE_CALL);
        setEditable(false);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        joinBox.setVisibility(View.GONE);
        callBox.setVisibility(View.VISIBLE);
        callBar.setVisibility(View.VISIBLE);
        CallService.refresh(this);
        ui.post(poll);
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putBoolean("settings", sheet == settingsSheet);
        out.putCharSequence("status", status.getText());
        out.putInt("statusColor", statusColor);
    }

    /**
     * A theme picked, or the system's changed while it is followed: the activity made again in
     * it, as its colours are set as it is built. A call goes on (Carried); never while joining,
     * the join's answer would come to the old one. Called again once joined.
     */
    private void applyTheme() {
        if (themeLater && join.isEnabled()) recreate();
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
        use(true, fill(micList, micIds, AudioManager.GET_DEVICES_INPUTS, mic), !carriedDevices);
        use(false, fill(outList, outIds, AudioManager.GET_DEVICES_OUTPUTS, out), !carriedDevices);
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
        Uri uri = data == null ? null : data.getData();
        if (code == PICK_FILES) {
            if (result == RESULT_OK && data != null && connected) sendFiles(data);
            return;
        }
        if (code == SAVE_FILE || code == SAVE_IMAGE) {
            if (result != RESULT_OK || uri == null || savingId == null || !connected) return;
            if (code == SAVE_IMAGE) copyImage(savingId, uri);
            else {
                saved.put(savingId, uri);
                fetchInto(savingId, uri);
            }
            return;
        }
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
        if (imageId != null) closeImage();
        else if (sheet != null) closeSheet();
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
        // Then those we stopped receiving, as videos() fields: their key apart, their tile is another.
        String paused = Sight.pausedVideos();
        for (String line : paused.isEmpty() ? new String[0] : paused.split("\n")) {
            String[] p = line.split("\\|", 2);
            if (p.length == 2) now.put("p" + p[0] + p[1], new String[] {"0", p[0], "0", "0", "0", p[1]});
        }
        shownVideos = now;
        if (!new ArrayList<>(now.keySet()).equals(new ArrayList<>(tiles.keySet()))) layoutTiles(now);
        for (Map.Entry<String, String[]> e : now.entrySet()) {
            String[] f = e.getValue();
            Tile t = tiles.get(e.getKey());
            if (t != null && t.mode != null) showReception(t, Sight.reception(t.name, false));
            long version = Long.parseLong(f[0]);
            if (t == null || t.paused || t.version == version) continue;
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
                t.paused = e.getKey().startsWith("p");
                t.label = me ? (cam ? "Ta caméra" : "Ton écran") : (cam ? "Caméra " : "Écran ") + of(f[5]);
                label.setText(t.paused ? t.label + " · en pause" : t.label);
                label.setTextColor(getColor(R.color.text));
                label.setTextSize(12);
                label.setSingleLine(true);
                label.setEllipsize(TextUtils.TruncateAt.END);
                LinearLayout panel = new LinearLayout(this);
                panel.setGravity(Gravity.CENTER_VERTICAL);
                panel.setBackgroundResource(R.drawable.overlay_panel);
                panel.setPadding(dp(8), dp(2), dp(8), dp(2));
                panel.addView(label);
                t.name = f[5];
                if (!me && !t.paused) {
                    t.bars = new SignalBars(this);
                    LinearLayout.LayoutParams bp = new LinearLayout.LayoutParams(dp(12), dp(10));
                    bp.setMarginStart(dp(6));
                    panel.addView(t.bars, bp);
                }
                FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM | Gravity.START);
                lp.setMargins(dp(6), 0, 0, dp(6));
                box.addView(panel, lp);
                box.setContentDescription(t.paused ? t.label + ", en pause" : t.label);
                String who = f[5];
                if (t.paused) {
                    // Not received any more: no picture, a button to take it again.
                    TextView resume = new TextView(this);
                    resume.setText("Reprendre");
                    resume.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
                    resume.setTextColor(getColor(R.color.text));
                    resume.setGravity(Gravity.CENTER);
                    resume.setBackgroundResource(R.drawable.pill);
                    resume.setBackgroundTintList(ColorStateList.valueOf(getColor(R.color.line)));
                    resume.setPadding(dp(16), 0, dp(16), 0);
                    resume.setContentDescription("Recevoir à nouveau " + (cam ? "la caméra " : "l’écran ") + of(who));
                    resume.setOnClickListener(v -> Sight.setVideoPaused(who, cam, false));
                    box.addView(resume, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(40), Gravity.CENTER));
                } else if (cam || !me) {
                    // Our camera: flip it between the selfie one and the back one. Another's video:
                    // stop receiving it, for us alone (spares a weak connection; they are not told).
                    ImageButton corner = new ImageButton(this);
                    corner.setImageResource(me ? R.drawable.ic_flip_camera : R.drawable.ic_eye_off);
                    corner.setImageTintList(ColorStateList.valueOf(getColor(R.color.text)));
                    // A 40 dp disc in a 48 dp button: the size a finger needs, the look unchanged.
                    corner.setBackground(new InsetDrawable(getDrawable(R.drawable.circle), dp(4)));
                    corner.setBackgroundTintList(ColorStateList.valueOf(getColor(R.color.bg)));
                    corner.setContentDescription(me ? "Retourner la caméra" : "Ne plus recevoir " + (cam ? "la caméra " : "l’écran ") + of(who));
                    if (!me) corner.setTooltipText("Ne plus recevoir (ménage ta connexion, sans le dire)");
                    corner.setOnClickListener(v -> {
                        if (me) CallService.flipCamera(this);
                        else Sight.setVideoPaused(who, cam, true);
                    });
                    FrameLayout.LayoutParams fp = new FrameLayout.LayoutParams(dp(48), dp(48), Gravity.TOP | Gravity.END);
                    fp.setMargins(0, dp(2), dp(2), 0); // the disc stays 6 dp from the corner
                    box.addView(corner, fp);
                }
                if (!me && !cam && !t.paused) {
                    // Another's screen: its light version (960×540, 5 img/s, sound kept) or as sent.
                    t.labelView = label;
                    t.mode = new TextView(this);
                    t.mode.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
                    t.mode.setTextColor(getColor(R.color.text));
                    t.mode.setGravity(Gravity.CENTER);
                    t.mode.setBackgroundResource(R.drawable.pill);
                    t.mode.setBackgroundTintList(ColorStateList.valueOf(getColor(R.color.bg)));
                    t.mode.setPadding(dp(10), 0, dp(10), 0);
                    t.mode.setMinWidth(dp(48));
                    Tile tile = t;
                    t.mode.setOnClickListener(v -> Sight.setReception(who, false, tile.reception == 1 ? 0 : 1));
                    FrameLayout.LayoutParams mp = new FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(32), Gravity.TOP | Gravity.START);
                    mp.setMargins(dp(6), dp(10), 0, 0); // level with the corner's disc
                    box.addView(t.mode, mp);
                }
                String key = e.getKey();
                if (!t.paused) box.setOnClickListener(v -> openFull(key));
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
        showTileBars();
    }

    /** Another's screen taken light (1) or as sent (0): its pill and label say which, only on change. */
    private void showReception(Tile t, int r) {
        if (r == t.reception) return;
        t.reception = r;
        boolean light = r == 1;
        SpannableStringBuilder s = new SpannableStringBuilder();
        if (light) s.append("● ", new ForegroundColorSpan(getColor(R.color.fair)), 0);
        s.append(light ? "Économe" : "Normale");
        t.mode.setText(s);
        t.mode.setContentDescription((light ? "Qualité économe, touche pour la qualité normale" : "Qualité normale, touche pour la qualité économe")
                + " (petite image, 5 images par seconde, le son reste)");
        t.labelView.setText(light ? t.label + " · économe" : t.label);
        if (fullKey != null && tiles.get(fullKey) == t) fullLabel.setText(t.labelView.getText());
    }

    /** The others' tiles show their connection's bars, from Sight.people (hidden if not found). */
    private void showTileBars() {
        for (Tile t : tiles.values()) {
            if (t.bars == null) continue;
            int bars = -1;
            for (String l : shownPeople.split("\n")) {
                int tab = l.indexOf('\t');
                if (tab > 5 && l.substring(tab + 1).equals(t.name)) bars = l.charAt(5) - '0';
            }
            t.bars.setVisibility(bars < 0 ? View.GONE : View.VISIBLE);
            t.bars.set(Math.max(bars, 0));
        }
    }

    private void openFull(String key) {
        Tile t = tiles.get(key);
        if (t == null) return;
        fullKey = key;
        fullImage.setImageBitmap(t.bitmap);
        fullLabel.setText(t.labelView != null ? t.labelView.getText() : t.label); // "· économe" too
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
        if (editing >= 0) Sight.edit(editing, text);
        else if (replyTo >= 0) Sight.sendReply(replyTo, text);
        else Sight.sendChat(text);
        chatText.setText("");
        reply(null);
    }

    /**
     * Raises a sheet (chat, settings) from the bottom over a dimmed screen, closing the other.
     * Touched again while it moves, it goes on from where it is.
     */
    /** The share panel closes on a touch anywhere else, like a menu (its Écran button toggles it). */
    @Override
    public boolean dispatchTouchEvent(MotionEvent e) {
        if (e.getActionMasked() == MotionEvent.ACTION_DOWN && sharePanel != null && sharePanel.getVisibility() == View.VISIBLE
                && !inside(sharePanel, e) && !inside(screen, e)) sharePanel.setVisibility(View.GONE);
        return super.dispatchTouchEvent(e);
    }

    private static boolean inside(View v, MotionEvent e) {
        int[] at = new int[2];
        v.getLocationOnScreen(at);
        float x = e.getRawX(), y = e.getRawY();
        return x >= at[0] && x < at[0] + v.getWidth() && y >= at[1] && y < at[1] + v.getHeight();
    }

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
        ((Sheet) s).open = true;
        if (s == chatSheet) {
            showChatButton();
            scrollDown();
        }
    }

    /** Lowers the open sheet back out of the screen, and the keyboard with it. */
    private void closeSheet() {
        View s = sheet;
        if (s == null) return;
        sheet = null;
        stopVideo(); // not heard from a closed chat
        ((Sheet) s).open = false;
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
     * The chat's button: a green badge counts the messages that came while the chat was closed
     * (a red "@" when one is for us).
     * It pops in (a short overshoot) when the first one comes.
     */
    private void showChatButton() {
        if (sheet == chatSheet) {
            chatUnread = 0;
            chatMention = false;
        }
        int unread = chatUnread;
        boolean was = chatBadge.getVisibility() == View.VISIBLE;
        // Named (or answered): a red "@" rather than the count.
        chatBadge.setText(chatMention ? "@" : unread > 99 ? "99+" : String.valueOf(unread));
        chatBadge.setBackgroundTintList(ColorStateList.valueOf(getColor(chatMention ? R.color.hangup : R.color.voice)));
        chatBadge.setTextColor(getColor(chatMention ? R.color.on_hangup : R.color.bg));
        chatBadge.setVisibility(unread > 0 ? View.VISIBLE : View.GONE);
        chatToggle.setContentDescription(unread == 0 ? "Ouvrir le chat"
                : "Ouvrir le chat, " + unread + " message(s) non lu(s)" + (chatMention ? ", dont un pour toi" : ""));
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
     * Sight.chat(0), all of it: the new lines appended, an older one drawn again when it changed
     * (a reaction). Lines are never removed during a call: those past the ones drawn before are
     * news, unless they are the history sent as we joined (before `synced`).
     */
    private void showChat(boolean synced, String all) {
        List<String[]> lines = new ArrayList<>();
        if (!all.isEmpty()) {
            for (String l : all.split("\n")) {
                String[] f = l.split("\t", -1);
                if (f.length >= 12) lines.add(f);
            }
        }
        // Synced since the last draw too: the lines that came before it turned true are history.
        boolean history = !synced || !chatSynced;
        List<String> theirs = new ArrayList<>();
        for (String[] f : lines.subList(Math.min(chatLines.size(), lines.size()), lines.size())) {
            // Ours just sent with a link: our app reads its page for everyone.
            if (!history && f[0].equals("1") && !f[3].equals("-1") && f[9].equals("0") && f[11].isEmpty()) linkPreview(f);
            if (history || f[0].equals("1") || f[1].isEmpty()) continue; // ours, or sight's notes, are not news
            theirs.add(notice(f, lines));
            if (sheet != chatSheet) {
                chatUnread++;
                chatMention |= f[4].equals("1");
            }
        }
        boolean news = lines.size() > chatLines.size(), bottom = !chatScroll.canScrollVertically(1);
        // History comes in batches, each one's images the newest so far: none fetched before it is all in.
        autoPreview = new HashSet<>();
        for (int i = lines.size() - 1; synced && i >= 0 && autoPreview.size() < PREVIEW_NEWEST; i--) {
            String[] f = lines.get(i), file = f[6].split("\u001f", 3);
            if (!f[0].equals("1") && file.length == 3 && (image(file[2]) || video(file[2])) && Long.parseLong(file[1]) <= PREVIEW_MAX) autoPreview.add(file[0]);
        }
        if (lines.size() < chatLines.size()) { // never during a call; drawn again then
            chat.removeViews(1, chat.getChildCount() - 1); // chatEmpty stays
            cards.clear();
            chatLines = new ArrayList<>();
        }
        for (int i = 0; i < lines.size(); i++) {
            boolean drawn = i < chatLines.size();
            if (drawn && Arrays.equals(chatLines.get(i), lines.get(i))) continue;
            if (drawn) chat.removeViewAt(i + 1); // its file card, if any, is replaced in `cards` by the new one
            chat.addView(message(lines.get(i), i == 0 ? "" : author(lines.get(i - 1))), i + 1,
                    new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT));
        }
        chatLines = lines;
        chatEmpty.setVisibility(lines.isEmpty() ? View.VISIBLE : View.GONE);
        showPins();
        if (synced && !chatSynced) fetchNewest();
        chatSynced = synced;
        notifyChat(theirs);
        if (news || bottom) scrollDown();
        showChatButton();
    }

    /**
     * The pinned messages above the chat, newest last: "📌 Léa : text"; a tap brings it in view,
     * ✕ unpins it for everyone.
     * shortcut: the 3 newest only; the others stay pinned (Désépingler in their menu), scroll if calls pin more.
     */
    private void showPins() {
        pins.removeAllViews();
        List<Integer> pinned = new ArrayList<>();
        for (int i = 0; i < chatLines.size(); i++) if (chatLines.get(i)[10].equals("1")) pinned.add(i);
        for (int i : pinned.subList(Math.max(0, pinned.size() - 3), pinned.size())) {
            String[] f = chatLines.get(i);
            int index = Integer.parseInt(f[3]);
            LinearLayout row = new LinearLayout(this);
            row.setGravity(Gravity.CENTER_VERTICAL);
            TextView t = new TextView(this);
            SpannableStringBuilder s = new SpannableStringBuilder("📌 ");
            s.append(f[0].equals("1") ? "Toi" : f[1], new StyleSpan(Typeface.BOLD), 0);
            s.append(" : ").append(f[2]);
            t.setText(s);
            t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            t.setTextColor(getColor(R.color.text));
            t.setSingleLine(true);
            t.setEllipsize(TextUtils.TruncateAt.END);
            t.setGravity(Gravity.CENTER_VERTICAL);
            t.setPadding(dp(12), 0, dp(4), 0);
            t.setBackgroundResource(ripple());
            t.setContentDescription("Message épinglé de " + (f[0].equals("1") ? "toi" : f[1]) + " : " + f[2] + ", touche pour le voir");
            t.setOnClickListener(v -> {
                View m = chat.getChildAt(i + 1); // after chatEmpty
                if (m != null) chatScroll.smoothScrollTo(0, m.getTop());
            });
            row.addView(t, new LinearLayout.LayoutParams(0, dp(40), 1));
            ImageButton x = new ImageButton(this);
            x.setImageResource(R.drawable.ic_close);
            x.setImageTintList(ColorStateList.valueOf(getColor(R.color.muted)));
            x.setBackgroundResource(ripple());
            x.setContentDescription("Désépingler");
            x.setOnClickListener(v -> Sight.pin(index));
            row.addView(x, new LinearLayout.LayoutParams(dp(40), dp(40)));
            pins.addView(row);
        }
        pins.setVisibility(pinned.isEmpty() ? View.GONE : View.VISIBLE);
    }

    /** Sight.typers() above the field: "Léa écrit…", "Léa et Tom écrivent…", "Plusieurs personnes écrivent…". */
    private void showTypers(String all) {
        String[] n = all.isEmpty() ? new String[0] : all.split("\n");
        String text = n.length == 0 ? "" : n.length == 1 ? n[0] + " écrit…"
                : n.length == 2 ? n[0] + " et " + n[1] + " écrivent…" : "Plusieurs personnes écrivent…";
        setIfChanged(typing, text);
        typing.setVisibility(n.length == 0 ? View.GONE : View.VISIBLE);
    }

    /** The newest message in view (scrollTo: the field being typed in keeps the focus). */
    private void scrollDown() {
        chatScroll.post(() -> chatScroll.scrollTo(0, chat.getHeight()));
    }

    /** The history in: the newest images drawn so far fetched to show them (fileCard held them back). */
    private void fetchNewest() {
        for (String id : autoPreview) {
            FileCard c = cards.get(id);
            if (c == null || previews.containsKey(id)) continue;
            preview(id, c.name);
            refreshCard(c);
        }
    }

    /** Who wrote line f, as messages in a row are grouped: ours never mixed with someone named like us. */
    private static String author(String[] f) {
        return f[1].isEmpty() ? "" : f[0].equals("1") ? "\u0001" : f[1];
    }

    /** Someone's message as notified: "Léa : salut", "Léa t’a mentionné : @Tom salut". */
    private static String notice(String[] f, List<String[]> lines) {
        if (!f[4].equals("1")) return f[1] + " : " + f[2];
        boolean answersUs = false;
        if (!f[5].isEmpty()) {
            String to = f[5].split("\u001f", 2)[0];
            for (String[] l : lines) answersUs |= l[3].equals(to) && l[0].equals("1");
        }
        return f[1] + (answersUs ? " t’a répondu : " : " t’a mentionné : ") + f[2];
    }

    /**
     * One message: ours green on the right, the others' grey on the left under their name (once
     * for messages in a row; a tap on it writes "@name"), the names it mentions in bold. In the
     * bubble what it answers, its text ("(modifié)" after it if changed), its file; under it its
     * reactions. A long press reacts, answers, changes or deletes it. A deleted one, outlined:
     * "Message supprimé" in italics. A note from sight centered in red. `last`: who wrote the
     * line before (author).
     */
    private View message(String[] f, String last) {
        LinearLayout line = new LinearLayout(this); // the line's views, together to be replaced
        line.setOrientation(LinearLayout.VERTICAL);
        boolean me = f[0].equals("1"), edited = f[8].equals("1"), deleted = f[9].equals("1");
        String who = f[1], text = f[2];
        int index = Integer.parseInt(f[3]);
        int wrap = LinearLayout.LayoutParams.WRAP_CONTENT, inner = getResources().getDisplayMetrics().widthPixels * 3 / 4 - dp(28);
        if (who.isEmpty()) {
            TextView note = new TextView(this);
            note.setText(text);
            note.setTextColor(getColor(R.color.hangup));
            note.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            note.setGravity(Gravity.CENTER);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, wrap);
            lp.topMargin = dp(10);
            line.addView(note, lp);
            return line;
        }
        boolean sameAuthor = author(f).equals(last);
        if (!me && !sameAuthor) {
            TextView name = new TextView(this);
            name.setText(who);
            name.setTextColor(getColor(R.color.muted));
            name.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            name.setPadding(dp(12), dp(8), dp(12), dp(2)); // a bigger target than the text
            name.setContentDescription(who + ", touche pour le mentionner");
            name.setOnClickListener(v -> mention(who));
            LinearLayout.LayoutParams nlp = new LinearLayout.LayoutParams(wrap, wrap);
            nlp.topMargin = dp(4);
            line.addView(name, nlp);
        }
        int fg = getColor(deleted ? R.color.muted : me ? R.color.bg : R.color.text);
        LinearLayout bubble = new LinearLayout(this);
        bubble.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(18));
        bg.setColor(deleted ? 0 : getColor(me ? R.color.voice : R.color.line));
        if (deleted) bg.setStroke(dp(1), getColor(R.color.line));
        bubble.setBackground(bg);
        bubble.setPadding(dp(14), dp(8), dp(14), dp(8));
        if (!f[5].isEmpty() && !deleted) {
            // What it answers: its author in bold over its start, on a darker inset.
            String[] r = f[5].split("\u001f", 3);
            TextView q = new TextView(this);
            SpannableStringBuilder qs = new SpannableStringBuilder();
            if (r.length == 3) {
                qs.append(r[1], new StyleSpan(Typeface.BOLD), 0);
                qs.append("\n").append(r[2]);
            }
            q.setText(qs);
            q.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            q.setTextColor(me ? fg : getColor(R.color.muted));
            q.setMaxLines(3);
            q.setEllipsize(TextUtils.TruncateAt.END);
            q.setMaxWidth(inner);
            GradientDrawable qb = new GradientDrawable();
            qb.setCornerRadius(dp(10));
            qb.setColor(me ? 0x1F000000 : getColor(R.color.surface));
            q.setBackground(qb);
            q.setPadding(dp(10), dp(6), dp(10), dp(6));
            LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(wrap, wrap);
            l.topMargin = dp(2);
            l.bottomMargin = dp(6);
            bubble.addView(q, l);
        }
        String[] file = f[6].isEmpty() ? null : f[6].split("\u001f", 3);
        if (file != null && file.length < 3) file = null;
        if (file == null || !text.equals("📎 " + file[2])) { // a file's message is its name: the card has it
            TextView t = new TextView(this);
            SpannableStringBuilder body = new SpannableStringBuilder(withMentions(text, me));
            if (deleted) {
                body.append("Message supprimé");
                t.setTypeface(null, Typeface.ITALIC);
            } else if (edited) {
                int at = body.length();
                body.append("  (modifié)");
                body.setSpan(new android.text.style.RelativeSizeSpan(0.8f), at, body.length(), 0);
                body.setSpan(new ForegroundColorSpan(fg & 0x00FFFFFF | 0xB3000000), at, body.length(), 0); // 70 %
            }
            t.setText(body);
            t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
            t.setTextColor(fg);
            t.setMaxWidth(inner);
            // Not the default MATCH_PARENT: the bubble would squeeze it to the quote's width.
            bubble.addView(t, new LinearLayout.LayoutParams(wrap, wrap));
        }
        if (file != null) bubble.addView(fileCard(file[0], Long.parseLong(file[1]), file[2], me, inner), new LinearLayout.LayoutParams(wrap, wrap));
        String[] link = f[11].split("\u001f", -1);
        if (link.length == 6 && !deleted) {
            LinearLayout.LayoutParams klp = new LinearLayout.LayoutParams(inner, wrap);
            klp.topMargin = dp(6);
            klp.bottomMargin = dp(2);
            bubble.addView(linkCard(link, Sight.firstLink(text), me, inner), klp);
        }
        if (index >= 0 && !deleted) { // nothing left to react to, answer or copy
            bubble.setOnLongClickListener(v -> {
                showActions(v, f);
                return true;
            });
        }
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(wrap, wrap);
        lp.gravity = me ? Gravity.END : Gravity.START;
        lp.topMargin = dp(sameAuthor ? 3 : me ? 12 : 2);
        line.addView(bubble, lp);
        if (!f[7].isEmpty()) {
            // shortcut: one row, chips past the width are cut; wrap them if calls use more than ~6 emojis.
            LinearLayout row = new LinearLayout(this);
            for (String[] e : reactions(f)) {
                boolean mine = e[2].equals("1");
                TextView chip = new TextView(this);
                chip.setText(e[0] + " " + e[1]);
                chip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
                chip.setTextColor(getColor(R.color.text));
                chip.setGravity(Gravity.CENTER);
                chip.setMinHeight(dp(32));
                GradientDrawable cb = new GradientDrawable();
                cb.setCornerRadius(dp(16));
                cb.setColor(getColor(R.color.bg));
                cb.setStroke(dp(mine ? 2 : 1), getColor(mine ? R.color.voice : R.color.line));
                chip.setBackground(cb);
                chip.setPadding(dp(10), 0, dp(10), 0);
                chip.setContentDescription(e[0] + " de " + e[3] + (mine ? ", touche pour le retirer" : ", touche pour l’ajouter"));
                chip.setOnClickListener(v -> react(f, e[0]));
                chip.setOnLongClickListener(v -> { // who reacted
                    Toast.makeText(this, e[0] + " " + e[3], Toast.LENGTH_SHORT).show();
                    return true;
                });
                LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(wrap, wrap);
                clp.setMarginEnd(dp(4));
                row.addView(chip, clp);
            }
            LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(wrap, wrap);
            rlp.gravity = lp.gravity;
            rlp.topMargin = dp(4);
            line.addView(row, rlp);
        }
        return line;
    }

    /**
     * What a message's link leads to, under its text: the page's image (fetched like a shared
     * image), its title in bold, two lines of its description, its site. A tap opens the link.
     * `k`: title, description, site, image id, size, name (Sight.chat).
     * shortcut: every link image of the chat is fetched (2 MB at most each); hold back the older
     * ones as fileCard does (autoPreview) if calls share many links.
     */
    private View linkCard(String[] k, String url, boolean me, int width) {
        int fg = getColor(me ? R.color.bg : R.color.text), wrap = ViewGroup.LayoutParams.WRAP_CONTENT;
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(10));
        bg.setColor(me ? 0x1F000000 : getColor(R.color.surface)); // as an answer's quote
        card.setBackground(bg);
        card.setClipToOutline(true); // the image's corners rounded with the card's
        card.setPadding(0, 0, 0, dp(8));
        String id = k[3];
        if (!id.isEmpty()) {
            ImageView image = new ImageView(this);
            image.setAdjustViewBounds(true);
            image.setMaxHeight(dp(180));
            image.setScaleType(ImageView.ScaleType.CENTER_CROP);
            image.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            image.setVisibility(View.GONE); // until it is in
            linkImages.put(id, image);
            card.addView(image, new LinearLayout.LayoutParams(width, wrap));
            String[] t = transfers.get(id);
            Bitmap b = thumbs.get(id);
            if (b != null) {
                image.setImageBitmap(b);
                image.setVisibility(View.VISIBLE);
            } else if (!previews.containsKey(id)) preview(id, k[5]);
            else if (t != null && t[4].equals("ok")) decodeThumb(id); // the cache let it go
        }
        String[][] texts = {{k[0], "14", "2"}, {k[1], "13", "2"}, {k[2], "12", "1"}};
        for (String[] s : texts) {
            if (s[0].isEmpty()) continue;
            TextView v = new TextView(this);
            v.setText(s[0]);
            v.setTextSize(TypedValue.COMPLEX_UNIT_SP, Integer.parseInt(s[1]));
            v.setTextColor(s == texts[0] ? fg : me ? fg & 0x00FFFFFF | 0xB3000000 : getColor(R.color.muted));
            if (s == texts[0]) v.setTypeface(Typeface.DEFAULT_BOLD);
            v.setMaxLines(Integer.parseInt(s[2]));
            v.setEllipsize(TextUtils.TruncateAt.END);
            v.setPadding(dp(10), dp(s == texts[0] ? 8 : 2), dp(10), 0);
            card.addView(v, new LinearLayout.LayoutParams(width, wrap));
        }
        card.setContentDescription("Aperçu du lien : " + k[0] + ", " + k[2] + ", touche pour l’ouvrir");
        card.setOnClickListener(v -> {
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
            } catch (ActivityNotFoundException e) {
                Toast.makeText(this, "Aucun navigateur pour ouvrir ce lien.", Toast.LENGTH_LONG).show();
            }
        });
        return card;
    }

    /**
     * Our message `f` has a link: its page read off the UI thread (256 KB at most, as a desktop
     * browser), its image fetched (2 MB at most), then the preview goes to everyone with it.
     * Nothing is shown when the page cannot be read: the link stays as it is.
     */
    private void linkPreview(String[] f) {
        String url = Sight.firstLink(f[2]);
        if (url.isEmpty() || !linkTried.add(f[3])) return;
        int index = Integer.parseInt(f[3]);
        File dir = new File(getCacheDir(), "apercus"); // deleted at hang-up, as the others' images
        net.execute(() -> {
            String[] page;
            try {
                HttpURLConnection c = get(url);
                if (c == null) return;
                String type = String.valueOf(c.getContentType()).toLowerCase(Locale.ROOT);
                if (!type.contains("html")) {
                    c.disconnect();
                    return;
                }
                byte[] html = read(c, 256 << 10, false);
                java.util.regex.Matcher cs = java.util.regex.Pattern.compile("charset=\"?([\\w-]+)").matcher(type);
                java.nio.charset.Charset charset = java.nio.charset.StandardCharsets.UTF_8;
                try {
                    if (cs.find()) charset = java.nio.charset.Charset.forName(cs.group(1));
                } catch (RuntimeException ignored) { // an unknown one: UTF-8, as most pages
                }
                page = Sight.readPage(new String(html, charset), c.getURL().toString()).split("\t", -1);
            } catch (IOException | RuntimeException e) {
                return; // no page, no preview
            }
            if (page.length != 4) return; // no title
            File image = null;
            String name = "";
            try {
                HttpURLConnection i = page[3].isEmpty() ? null : get(page[3]);
                String type = i == null ? null : i.getContentType();
                String ext = type == null || !type.startsWith("image/") ? null
                        : MimeTypeMap.getSingleton().getExtensionFromMimeType(type.split(";")[0].trim());
                if (i != null && ext == null) i.disconnect();
                byte[] bytes = ext == null ? null : read(i, 2 << 20, true);
                if (bytes != null) {
                    dir.mkdirs();
                    File file = new File(dir, "lien-" + index);
                    try (OutputStream out = new java.io.FileOutputStream(file)) {
                        out.write(bytes);
                    }
                    image = file;
                    name = "apercu." + ext;
                }
            } catch (IOException | RuntimeException e) { // the preview goes without its image
            }
            String[] p = page;
            File img = image;
            String imgName = name;
            ui.post(() -> {
                if (!connected) return; // hung up meanwhile
                // On the UI thread: the new upload of ours in transfers() is surely this image.
                Set<String> before = new HashSet<>();
                for (String line : Sight.transfers().split("\n")) before.add(line.split("\t", 2)[0]);
                int fd = -1;
                try {
                    if (img != null) fd = ParcelFileDescriptor.open(img, ParcelFileDescriptor.MODE_READ_ONLY).detachFd();
                } catch (IOException ignored) { // sent without its image
                }
                Sight.attachPreview(index, p[0], p[1], p[2], fd, imgName);
                for (String line : Sight.transfers().split("\n")) {
                    String id = line.split("\t", 2)[0];
                    if (fd < 0 || id.isEmpty() || before.contains(id)) continue;
                    dismissed.add(id); // not a file of ours to show above the field
                    previews.put(id, img); // our card shows it from here, not fetched back
                }
                transferring = true;
            });
        });
    }

    /** `url` opened as a desktop browser would, up to 5 redirects (http to https too); null unless it answers 2xx. */
    private static HttpURLConnection get(String url) throws IOException {
        java.net.URL u = new java.net.URL(url);
        for (int hops = 0; hops < 5; hops++) {
            if (!u.getProtocol().equals("https") && !u.getProtocol().equals("http")) return null;
            HttpURLConnection c = (HttpURLConnection) u.openConnection();
            c.setInstanceFollowRedirects(false); // it would not follow http to https
            c.setConnectTimeout(5000);
            c.setReadTimeout(5000);
            // Some sites answer bots with an empty page or a refusal.
            c.setRequestProperty("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36");
            c.setRequestProperty("Accept-Language", "fr,en;q=0.8");
            int code = c.getResponseCode();
            String to = c.getHeaderField("Location");
            if (code >= 300 && code < 400 && to != null) {
                c.disconnect();
                u = new java.net.URL(u, to);
                continue;
            }
            if (code >= 200 && code < 300) return c;
            c.disconnect();
            return null;
        }
        return null;
    }

    /** At most `max` bytes of the answer: the rest is cut (`whole`: null if there is more). */
    private static byte[] read(HttpURLConnection c, int max, boolean whole) throws IOException {
        try (InputStream in = c.getInputStream()) {
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            byte[] buf = new byte[1 << 14];
            for (int n; out.size() <= max && (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
            if (out.size() > max && whole) return null;
            byte[] all = out.toByteArray();
            return all.length > max ? Arrays.copyOf(all, max) : all;
        } finally {
            c.disconnect();
        }
    }

    /** Line f's reactions: emoji, count, '1' if ours, names. */
    private static List<String[]> reactions(String[] f) {
        List<String[]> list = new ArrayList<>();
        for (String r : f[7].split("\u001e")) {
            String[] e = r.split("\u001f", -1);
            if (e.length >= 4) list.add(e);
        }
        return list;
    }

    /**
     * "@Léa", "@tous" (anyone in the call, any case, as sight's mentions) in bold, and green in the
     * others' bubbles (ours are green already).
     */
    private CharSequence withMentions(String text, boolean me) {
        SpannableStringBuilder s = new SpannableStringBuilder(text);
        if (text.indexOf('@') < 0) return s;
        List<String> names = new ArrayList<>();
        names.add("tous");
        for (String l : shownPeople.split("\n")) {
            int tab = l.indexOf('\t');
            if (tab > 5 && tab + 1 < l.length()) names.add(l.substring(tab + 1));
        }
        names.sort((a, b) -> b.length() - a.length()); // "@Jean Paul" before "@Jean"
        for (int i = text.indexOf('@'); i >= 0; i = text.indexOf('@', i + 1)) {
            if (i > 0 && Character.isLetterOrDigit(text.charAt(i - 1))) continue; // an address
            for (String n : names) {
                int end = i + 1 + n.length();
                if (end > text.length() || !text.regionMatches(true, i + 1, n, 0, n.length())) continue;
                if (end < text.length() && Character.isLetterOrDigit(text.charAt(end))) continue; // @Léanne
                s.setSpan(new StyleSpan(Typeface.BOLD), i, end, 0);
                if (!me) s.setSpan(new ForegroundColorSpan(getColor(R.color.voice)), i, end, 0);
                break;
            }
        }
        return s;
    }

    /**
     * A long press on a message: one of the 6 recent emojis under it (again: taken back), any other
     * (+), answer it, copy it.
     */
    private void showActions(View bubble, String[] f) {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(6), dp(6), dp(6), dp(6));
        PopupWindow popup = new PopupWindow(box, ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, true);
        LinearLayout emojis = new LinearLayout(this);
        for (String e : recents()) {
            TextView t = new TextView(this);
            t.setText(e);
            t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 24);
            t.setGravity(Gravity.CENTER);
            t.setBackgroundResource(ripple());
            t.setContentDescription("Réagir " + e);
            t.setOnClickListener(v -> {
                react(f, e);
                popup.dismiss();
            });
            emojis.addView(t, new LinearLayout.LayoutParams(dp(48), dp(48)));
        }
        ImageButton plus = new ImageButton(this);
        plus.setImageResource(R.drawable.ic_smile_plus);
        plus.setImageTintList(ColorStateList.valueOf(getColor(R.color.muted)));
        plus.setBackgroundResource(ripple());
        plus.setContentDescription("Réagir avec un autre emoji");
        plus.setOnClickListener(v -> {
            popup.dismiss();
            pickEmoji(f);
        });
        emojis.addView(plus, new LinearLayout.LayoutParams(dp(48), dp(48)));
        box.addView(emojis);
        LinearLayout more = null;
        List<String> acts = new ArrayList<>(Arrays.asList("Répondre", "Copier", f[10].equals("1") ? "Désépingler" : "Épingler"));
        // Ours: its text changed (not a file's: its text is the file's name), or taken back.
        if (f[0].equals("1") && f[6].isEmpty()) acts.add("Modifier");
        if (f[0].equals("1")) acts.add("Supprimer");
        for (int i = 0; i < acts.size(); i++) {
            String a = acts.get(i);
            if (i % 3 == 0) { // 3 a row: 5 would squeeze "Désépingler"
                more = new LinearLayout(this);
                box.addView(more, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
            }
            TextView t = new TextView(this);
            t.setText(a);
            t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
            t.setTextColor(getColor(a.equals("Supprimer") ? R.color.hangup : R.color.text));
            t.setGravity(Gravity.CENTER);
            t.setBackgroundResource(ripple());
            t.setOnClickListener(v -> {
                popup.dismiss();
                if (a.equals("Répondre")) reply(f);
                else if (a.equals("Modifier")) edit(f);
                else if (a.equals("Supprimer")) askDelete(f);
                else if (a.endsWith("pingler")) Sight.pin(Integer.parseInt(f[3]));
                else getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("message", f[2]));
            });
            more.addView(t, new LinearLayout.LayoutParams(0, dp(44), 1));
        }
        popup.setBackgroundDrawable(getDrawable(R.drawable.field));
        popup.setElevation(dp(8));
        popup.showAsDropDown(bubble, 0, dp(4), f[0].equals("1") ? Gravity.END : Gravity.START);
        popupShown = popup;
    }

    /** Puts `emoji` under message `f` (the same again: taken back); a used one goes first in the recents. */
    private void react(String[] f, String emoji) {
        Sight.react(Integer.parseInt(f[3]), emoji);
        for (String[] e : reactions(f)) if (e[0].equals(emoji) && e[2].equals("1")) return; // taken back: not a use
        // As sight::used_emoji: it first, then the recents, topped up with the defaults, 6 long.
        List<String> list = new ArrayList<>();
        list.add(emoji);
        for (String e : recents()) if (list.size() < EMOJIS.length && !list.contains(e)) list.add(e);
        prefs.edit().putString("reactions", String.join("\t", list)).apply();
    }

    /** The 6 reactions offered first: the last used first, then the defaults. */
    private List<String> recents() {
        List<String> list = new ArrayList<>();
        for (String e : prefs.getString("reactions", "").split("\t")) {
            if (!e.isEmpty() && list.size() < EMOJIS.length && !list.contains(e)) list.add(e);
        }
        for (String e : EMOJIS) if (list.size() < EMOJIS.length && !list.contains(e)) list.add(e);
        return list;
    }

    /** Lowercase, without accents nor ligatures: "coeur" finds "cœur". */
    static String searchable(String s) {
        String l = s.toLowerCase(Locale.ROOT).replace("œ", "oe").replace("æ", "ae");
        return MARKS.matcher(java.text.Normalizer.normalize(l, java.text.Normalizer.Form.NFD)).replaceAll("");
    }

    private static void loadEmojis() {
        if (emojiList != null) return;
        List<String> list = new ArrayList<>(), words = new ArrayList<>(), names = new ArrayList<>();
        List<Integer> starts = new ArrayList<>();
        for (String line : Sight.emojis().split("\n")) {
            int tab = line.indexOf('\t');
            if (tab < 0) { // "#Group"; "#️⃣\t…" is an emoji
                if (line.startsWith("#")) {
                    starts.add(list.size());
                    names.add(line.substring(1));
                }
                continue;
            }
            list.add(line.substring(0, tab));
            words.add(" " + searchable(line.substring(tab + 1)));
        }
        emojiWords = words;
        groupNames = names;
        groupStarts = starts;
        emojiList = list;
    }

    /**
     * Any emoji to react with, from the bottom: a search on their names (French or English), a
     * tab per group to jump to it, the grid.
     */
    private void pickEmoji(String[] f) {
        loadEmojis();
        android.app.Dialog dialog = new android.app.Dialog(this);
        dialog.requestWindowFeature(android.view.Window.FEATURE_NO_TITLE);
        int match = ViewGroup.LayoutParams.MATCH_PARENT, wrap = ViewGroup.LayoutParams.WRAP_CONTENT;
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(12), dp(16), dp(12), 0);
        EditText search = new EditText(this);
        search.setHint("Rechercher un emoji");
        search.setSingleLine(true);
        search.setImeOptions(EditorInfo.IME_ACTION_SEARCH);
        search.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        search.setTextColor(getColor(R.color.text));
        search.setHintTextColor(getColor(R.color.idle));
        search.setBackgroundResource(R.drawable.pill);
        search.setBackgroundTintList(ColorStateList.valueOf(getColor(R.color.line)));
        search.setPadding(dp(18), 0, dp(18), 0);
        box.addView(search, new LinearLayout.LayoutParams(match, dp(44)));
        HorizontalScrollView tabScroll = new HorizontalScrollView(this);
        tabScroll.setHorizontalScrollBarEnabled(false);
        LinearLayout tabs = new LinearLayout(this);
        tabScroll.addView(tabs);
        LinearLayout.LayoutParams slp = new LinearLayout.LayoutParams(match, wrap);
        slp.topMargin = dp(8);
        box.addView(tabScroll, slp);
        android.widget.GridView grid = new android.widget.GridView(this);
        grid.setNumColumns(8);
        grid.setStretchMode(android.widget.GridView.STRETCH_COLUMN_WIDTH);
        grid.setSelector(ripple());
        grid.setClipToPadding(false);
        grid.setPadding(0, 0, 0, dp(16)); // none on top: a row hidden there would count as the first in view
        grid.setAdapter(new ArrayAdapter<String>(this, 0, new ArrayList<>(emojiList)) {
            @Override
            public View getView(int pos, View old, ViewGroup parent) {
                TextView t = (TextView) old;
                if (t == null) {
                    t = new TextView(MainActivity.this);
                    t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 26);
                    t.setGravity(Gravity.CENTER);
                    t.setLayoutParams(new android.widget.AbsListView.LayoutParams(match, dp(48)));
                }
                t.setText(getItem(pos));
                return t;
            }
        });
        TextView none = new TextView(this);
        none.setText("Aucun emoji trouvé");
        none.setTextColor(getColor(R.color.idle));
        none.setGravity(Gravity.CENTER);
        FrameLayout gridBox = new FrameLayout(this);
        gridBox.addView(grid, new FrameLayout.LayoutParams(match, match));
        gridBox.addView(none, new FrameLayout.LayoutParams(match, dp(96)));
        grid.setEmptyView(none);
        box.addView(gridBox, new LinearLayout.LayoutParams(match, 0, 1));
        ArrayAdapter<String> adapter = (ArrayAdapter<String>) grid.getAdapter();
        for (int g = 0; g < groupStarts.size(); g++) {
            int start = groupStarts.get(g);
            TextView t = new TextView(this);
            t.setText(emojiList.get(start));
            t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 20);
            t.setGravity(Gravity.CENTER);
            t.setBackgroundResource(R.drawable.pill);
            t.setBackgroundTintList(ColorStateList.valueOf(getColor(android.R.color.transparent)));
            t.setContentDescription(groupNames.get(g));
            t.setOnClickListener(v -> grid.setSelection(start));
            tabs.addView(t, new LinearLayout.LayoutParams(dp(48), dp(40)));
        }
        // The group in view: its tab lit.
        grid.setOnScrollListener(new android.widget.AbsListView.OnScrollListener() {
            @Override
            public void onScrollStateChanged(android.widget.AbsListView v, int state) {}

            @Override
            public void onScroll(android.widget.AbsListView v, int first, int count, int total) {
                int g = 0, top = first + 7; // the top row's last: a group starting mid-row is the one in view
                while (g + 1 < groupStarts.size() && groupStarts.get(g + 1) <= top) g++;
                for (int i = 0; i < tabs.getChildCount(); i++) {
                    tabs.getChildAt(i).setBackgroundTintList(ColorStateList.valueOf(getColor(i == g ? R.color.line : android.R.color.transparent)));
                }
            }
        });
        search.addTextChangedListener(new TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence t, int start, int count, int after) {}

            @Override
            public void onTextChanged(CharSequence t, int start, int before, int count) {}

            @Override
            public void afterTextChanged(Editable e) {
                String[] typed = searchable(e.toString()).trim().split("\\s+");
                boolean all = typed[0].isEmpty();
                adapter.setNotifyOnChange(false);
                adapter.clear();
                if (all) adapter.addAll(emojiList);
                else {
                    for (int i = 0; i < emojiList.size(); i++) {
                        boolean found = true;
                        for (String w : typed) found &= emojiWords.get(i).contains(" " + w); // a word's start
                        if (found) adapter.add(emojiList.get(i));
                    }
                }
                adapter.notifyDataSetChanged();
                grid.setSelection(0);
                tabScroll.setVisibility(all ? View.VISIBLE : View.GONE); // groups mean nothing in results
            }
        });
        grid.setOnItemClickListener((parent, v, pos, row) -> {
            react(f, adapter.getItem(pos));
            dialog.dismiss();
        });
        dialog.setContentView(box);
        android.view.Window w = dialog.getWindow();
        w.setBackgroundDrawableResource(R.drawable.sheet);
        w.setGravity(Gravity.BOTTOM);
        w.setLayout(match, getResources().getDisplayMetrics().heightPixels * 3 / 5);
        w.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE | WindowManager.LayoutParams.SOFT_INPUT_STATE_HIDDEN);
        dialog.show();
        dialogShown = dialog;
    }

    /** The next message sent answers `f` (null: none), shown above the field until then. */
    private void reply(String[] f) {
        if (editing >= 0) { // the field held the text being changed: not an answer's
            editing = -1;
            chatText.setText("");
        }
        replyTo = f == null ? -1 : Integer.parseInt(f[3]);
        replyBar.setVisibility(f == null ? View.GONE : View.VISIBLE);
        if (f == null) return;
        replyText.setText("Réponse " + (f[0].equals("1") ? "à ton message" : "à " + f[1]) + " · " + f[2]);
        findViewById(R.id.chat_reply_cancel).setContentDescription("Ne plus répondre");
        chatText.requestFocus();
        getSystemService(InputMethodManager.class).showSoftInput(chatText, 0);
    }

    /** The next message sent replaces our `f`: its text in the field to change, the banner says so. */
    private void edit(String[] f) {
        reply(null);
        editing = Integer.parseInt(f[3]);
        replyBar.setVisibility(View.VISIBLE);
        replyText.setText("Modification de ton message");
        findViewById(R.id.chat_reply_cancel).setContentDescription("Annuler la modification");
        chatText.setText(f[2]);
        chatText.setSelection(chatText.length());
        chatText.requestFocus();
        getSystemService(InputMethodManager.class).showSoftInput(chatText, 0);
    }

    /** Supprimer asks first: it goes for everyone, with its file and reactions. */
    private void askDelete(String[] f) {
        int index = Integer.parseInt(f[3]);
        dialogShown = new AlertDialog.Builder(this)
                .setMessage("Supprimer ce message pour tout le monde ?")
                .setPositiveButton("Supprimer", (d, w) -> {
                    Sight.delete(index);
                    if (editing == index) reply(null);
                })
                .setNegativeButton("Annuler", null)
                .show();
    }

    /** Writes "@name " where the cursor is: that message will name them (a sound, a highlight). */
    private void mention(String name) {
        Editable t = chatText.getText();
        int at = Math.max(chatText.getSelectionStart(), 0);
        boolean glued = at > 0 && Character.isLetterOrDigit(t.charAt(at - 1));
        t.insert(at, (glued ? " @" : "@") + name + " ");
        chatText.requestFocus();
    }

    /** The '@' starting the word before the cursor, -1 if none. */
    private int mentionStart() {
        int cur = chatText.getSelectionStart();
        CharSequence t = chatText.getText();
        for (int i = cur - 1; i >= 0; i--) {
            char c = t.charAt(i);
            if (c == '@') return i == 0 || !Character.isLetterOrDigit(t.charAt(i - 1)) ? i : -1;
            if (Character.isWhitespace(c)) return -1;
        }
        return -1;
    }

    /** While "@xx" is typed: the others whose name starts with it, and "tous"; a tap completes it. */
    private void showMentions() {
        mentionList.removeAllViews();
        int at = mentionStart(), cur = chatText.getSelectionStart();
        if (at >= 0 && connected) {
            String typed = chatText.getText().subSequence(at + 1, cur).toString().toLowerCase(Locale.ROOT);
            List<String> names = new ArrayList<>();
            for (String l : shownPeople.split("\n")) {
                int tab = l.indexOf('\t');
                String n = tab > 5 ? l.substring(tab + 1) : "";
                if (l.length() > 3 && l.charAt(3) == '0' && !n.isEmpty() && !names.contains(n)) names.add(n);
            }
            names.add("tous");
            for (String n : names) {
                if (!n.toLowerCase(Locale.ROOT).startsWith(typed)) continue;
                TextView chip = new TextView(this);
                chip.setText("@" + n);
                chip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
                chip.setTextColor(getColor(R.color.text));
                chip.setGravity(Gravity.CENTER);
                chip.setBackgroundResource(R.drawable.pill);
                chip.setBackgroundTintList(ColorStateList.valueOf(getColor(R.color.line)));
                chip.setPadding(dp(14), 0, dp(14), 0);
                chip.setOnClickListener(v -> chatText.getText().replace(at, cur, "@" + n + " "));
                LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(36));
                clp.setMarginEnd(dp(6));
                mentionList.addView(chip, clp);
            }
        }
        mentionBar.setVisibility(mentionList.getChildCount() > 0 ? View.VISIBLE : View.GONE);
    }

    /**
     * A file in its message: thumbnail for images (ours from the picked Uri, the others' fetched
     * on their own up to PREVIEW_MAX, the newest only), name, size, and Télécharger / Afficher /
     * progress and ✕ / Ouvrir.
     */
    private View fileCard(String id, long size, String name, boolean me, int width) {
        FileCard c = new FileCard();
        c.id = id;
        c.name = name;
        c.size = size;
        c.me = me;
        int fg = getColor(me ? R.color.bg : R.color.text), wrap = ViewGroup.LayoutParams.WRAP_CONTENT;
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        if (playing != null && playing.id.equals(id)) stopVideo(); // its message drawn again: the old card is gone
        boolean vid = video(name);
        c.media = new FrameLayout(this);
        c.thumb = new ImageView(this);
        c.thumb.setAdjustViewBounds(true);
        c.thumb.setMaxHeight(dp(260));
        c.thumb.setScaleType(ImageView.ScaleType.FIT_CENTER);
        c.thumb.setContentDescription(vid ? "Vidéo " + name + ", touche pour la lire" : "Image " + name + ", touche pour l’agrandir");
        c.thumb.setOnClickListener(v -> {
            if (vid) play(c);
            else openImage(id, name);
        });
        c.media.addView(c.thumb, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, wrap));
        // Not clickable: a tap goes through to the thumbnail, or to the video playing under it.
        c.play = new ImageView(this);
        c.play.setImageResource(R.drawable.ic_play);
        c.play.setImageTintList(ColorStateList.valueOf(0xFFFFFFFF));
        c.play.setBackgroundResource(R.drawable.circle);
        c.play.setBackgroundTintList(ColorStateList.valueOf(0x99000000));
        c.play.setScaleType(ImageView.ScaleType.CENTER);
        c.play.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        c.play.setVisibility(View.GONE);
        c.media.addView(c.play, new FrameLayout.LayoutParams(dp(52), dp(52), Gravity.CENTER));
        LinearLayout.LayoutParams tlp = new LinearLayout.LayoutParams(width, wrap);
        tlp.topMargin = dp(4);
        tlp.bottomMargin = dp(6);
        box.addView(c.media, tlp);
        LinearLayout row = new LinearLayout(this);
        row.setGravity(Gravity.CENTER_VERTICAL);
        ImageView icon = new ImageView(this);
        icon.setImageResource(R.drawable.ic_file);
        icon.setImageTintList(ColorStateList.valueOf(fg));
        icon.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        row.addView(icon, new LinearLayout.LayoutParams(dp(22), dp(22)));
        LinearLayout texts = new LinearLayout(this);
        texts.setOrientation(LinearLayout.VERTICAL);
        TextView n = new TextView(this);
        n.setText(name);
        n.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        n.setTypeface(Typeface.DEFAULT_BOLD);
        n.setTextColor(fg);
        n.setSingleLine(true);
        n.setEllipsize(TextUtils.TruncateAt.MIDDLE);
        texts.addView(n);
        c.detail = new TextView(this);
        c.detail.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        texts.addView(c.detail);
        LinearLayout.LayoutParams xlp = new LinearLayout.LayoutParams(0, wrap, 1);
        xlp.setMarginStart(dp(10));
        row.addView(texts, xlp);
        c.action = new TextView(this);
        c.action.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        c.action.setTypeface(Typeface.DEFAULT_BOLD);
        c.action.setTextColor(getColor(me ? R.color.bg : R.color.voice));
        c.action.setGravity(Gravity.CENTER);
        c.action.setPadding(dp(10), 0, dp(4), 0);
        row.addView(c.action, new LinearLayout.LayoutParams(wrap, dp(40)));
        c.cancel = new ImageButton(this);
        c.cancel.setImageResource(R.drawable.ic_close);
        c.cancel.setImageTintList(ColorStateList.valueOf(fg));
        c.cancel.setBackgroundResource(ripple());
        c.cancel.setContentDescription("Arrêter le téléchargement");
        c.cancel.setOnClickListener(v -> {
            Sight.cancelFile(id);
            dropUnfinished(Arrays.asList(id));
        });
        row.addView(c.cancel, new LinearLayout.LayoutParams(dp(40), dp(40)));
        box.addView(row, new LinearLayout.LayoutParams(width, wrap));
        c.progress = progressBar();
        LinearLayout.LayoutParams plp = new LinearLayout.LayoutParams(width, dp(4));
        plp.topMargin = dp(4);
        box.addView(c.progress, plp);
        cards.put(id, c);
        if (image(name) || vid) {
            String[] t = transfers.get(id);
            // Decoded again if the cache let it go (a reaction redraws its message).
            if (me ? picked.containsKey(id) : previews.containsKey(id) && t != null && t[4].equals("ok") && !saved.containsKey(id)) decodeThumb(id);
            else if (!me && autoPreview.contains(id) && !previews.containsKey(id)) preview(id, name);
        }
        refreshCard(c);
        return box;
    }

    /** A card as its transfer (Sight.transfers) and its thumbnail stand now. */
    private void refreshCard(FileCard c) {
        String[] t = transfers.get(c.id);
        String end = t == null ? null : t[4];
        boolean going = "".equals(end), done = "ok".equals(end), failed = end != null && !going && !done;
        Bitmap b = thumbs.get(c.id);
        android.graphics.drawable.Drawable anim = anims.get(c.id);
        if (anim != null && c.thumb.getDrawable() != anim) {
            c.thumb.setImageDrawable(anim);
            ((android.graphics.drawable.Animatable) anim).start();
        } else if (anim == null && b != null) c.thumb.setImageBitmap(b);
        boolean shown = c.thumb.getDrawable() != null; // kept when the cache let it go
        c.media.setVisibility(shown ? View.VISIBLE : View.GONE);
        if (playing != c) c.play.setVisibility(shown && video(c.name) ? View.VISIBLE : View.GONE);
        String detail = size(c.size);
        if (going) {
            long all = Math.max(1, Long.parseLong(t[3])), part = Long.parseLong(t[2]);
            detail += " · " + part * 100 / all + " %";
            c.progress.setProgress((int) (part * 1000 / all));
        } else if (failed) detail = end;
        else if (done && saved.containsKey(c.id)) detail += " · enregistré";
        c.detail.setText(detail);
        c.detail.setTextColor(getColor(failed ? R.color.hangup : c.me ? R.color.bg : R.color.muted));
        c.progress.setVisibility(going ? View.VISIBLE : View.GONE);
        c.cancel.setVisibility(going ? View.VISIBLE : View.GONE);
        String act = going ? null
                : failed ? "Réessayer"
                : (c.me ? picked.containsKey(c.id) : done && saved.containsKey(c.id)) ? "Ouvrir"
                // An image coming as a thumbnail: a tap on it does the rest.
                : shown || decoding.contains(c.id) || (previews.containsKey(c.id) && !done) ? null
                // An older image (not fetched on its own), a bigger video: shown on a tap.
                : !c.me && image(c.name) && c.size <= PREVIEW_MAX && !previews.containsKey(c.id) ? "Afficher"
                : !c.me && video(c.name) && c.size <= VIDEO_MAX && !previews.containsKey(c.id) ? "Lire"
                : "Télécharger";
        c.action.setVisibility(act == null ? View.GONE : View.VISIBLE);
        c.action.setText(act);
        c.action.setOnClickListener(v -> {
            if ("Ouvrir".equals(act)) open(c.me ? picked.get(c.id) : saved.get(c.id), c.name);
            else if ("Réessayer".equals(act) && saved.containsKey(c.id)) fetchInto(c.id, saved.get(c.id));
            else if ("Réessayer".equals(act) && previews.containsKey(c.id)) preview(c.id, c.name);
            else if ("Afficher".equals(act) || "Lire".equals(act)) {
                preview(c.id, c.name);
                refreshCard(c);
            } else askSave(c.id, c.name, SAVE_FILE);
        });
    }

    private ProgressBar progressBar() {
        ProgressBar p = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        p.setMax(1000);
        p.setProgressTintList(ColorStateList.valueOf(getColor(R.color.voice)));
        p.setProgressBackgroundTintList(ColorStateList.valueOf(getColor(R.color.idle)));
        return p;
    }

    /** Asks where to save the file (Android's picker), then onActivityResult does it. */
    private void askSave(String id, String name, int code) {
        if (id == null) return;
        savingId = id;
        startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                .setType(mime(name)).putExtra(Intent.EXTRA_TITLE, name), code);
    }

    /** Fetches file `id` into `uri` (picked to save it): progress on its card. */
    private void fetchInto(String id, Uri uri) {
        transferring = true;
        work.execute(() -> { // a cloud provider may take its time opening it
            String err;
            try {
                ParcelFileDescriptor p = getContentResolver().openFileDescriptor(uri, "rw");
                err = p == null ? "fichier introuvable" : Sight.fetchFile(id, p.detachFd());
            } catch (IOException | RuntimeException e) {
                err = String.valueOf(e.getMessage());
            }
            String said = err;
            if (!said.isEmpty()) ui.post(() -> {
                Toast.makeText(this, "Téléchargement impossible : " + said, Toast.LENGTH_LONG).show();
                if (connected) dropUnfinished(Arrays.asList(id));
            });
        });
    }

    /**
     * The documents of our downloads `ids` (saved) that did not end "ok" deleted: the picker
     * created them, the download sized them, all zeros. Not after a network failure (Réessayer
     * writes there again): at ✕, at hang-up, when it could not start.
     */
    private void dropUnfinished(java.util.Collection<String> ids) {
        if (isDestroyed()) return; // its executor is shut down (made again for a theme)
        Set<String> ok = new HashSet<>();
        for (String line : Sight.transfers().split("\n")) {
            String[] t = line.split("\t", -1);
            if (t.length >= 6 && t[4].equals("ok")) ok.add(t[0]);
        }
        // Also as last polled: hung up from the notification, Sight.transfers() is "" already.
        for (String[] t : transfers.values()) if (t[4].equals("ok")) ok.add(t[0]);
        for (String id : ids) {
            if (ok.contains(id) || !saved.containsKey(id)) continue;
            Uri u = saved.remove(id);
            work.execute(() -> {
                try {
                    DocumentsContract.deleteDocument(getContentResolver(), u);
                } catch (Exception ignored) { // gone already, or a provider that cannot delete
                }
            });
        }
    }

    /** Fetches someone's image into the cache (deleted at hang-up) to show it. */
    private void preview(String id, String name) {
        File f = new File(new File(getCacheDir(), "apercus"), id); // not the name: it may pass 255 bytes
        previews.put(id, f);
        try {
            f.getParentFile().mkdirs();
            int fd = ParcelFileDescriptor.open(f, ParcelFileDescriptor.MODE_READ_WRITE | ParcelFileDescriptor.MODE_CREATE
                    | ParcelFileDescriptor.MODE_TRUNCATE).detachFd();
            if (!Sight.fetchFile(id, fd).isEmpty()) previews.remove(id);
        } catch (IOException e) {
            previews.remove(id); // the card offers Télécharger instead
        }
        transferring = true;
    }

    /** The file's thumbnail, decoded off the UI thread (none when it is not an image after all). */
    private void decodeThumb(String id) {
        if (thumbs.get(id) != null || anims.get(id) != null || !decoding.add(id)) return;
        Uri u = picked.get(id);
        File f = previews.get(id);
        FileCard card = cards.get(id);
        String name = card == null ? "" : card.name.toLowerCase(Locale.ROOT); // a link's image: a still one
        int max = getResources().getDisplayMetrics().widthPixels * 3 / 4;
        decoder.execute(() -> {
            boolean vid = video(name);
            android.graphics.drawable.Drawable a = name.endsWith(".gif") ? animated(u, f, max) : null;
            Bitmap b = vid ? poster(u, f, max) : a == null ? decode(u, f, max) : null;
            ui.post(() -> {
                if (!decoding.remove(id)) return; // hung up meanwhile
                if (b != null) thumbs.put(id, b);
                if (a != null) anims.put(id, a);
                ImageView link = linkImages.get(id);
                if (link != null && b != null) {
                    link.setImageBitmap(b);
                    link.setVisibility(View.VISIBLE);
                }
                FileCard c = cards.get(id);
                if (c == null) return;
                boolean bottom = !chatScroll.canScrollVertically(1);
                refreshCard(c);
                if (bottom) scrollDown();
            });
        });
    }

    /** A GIF no longer animated (see anims): its first image as its thumbnail. */
    private void stillThumb(String id) {
        if (isDestroyed()) return; // its executor is shut down (made again for a theme)
        Uri u = picked.get(id);
        File f = previews.get(id);
        int max = getResources().getDisplayMetrics().widthPixels * 3 / 4;
        decoder.execute(() -> {
            Bitmap b = decode(u, f, max);
            ui.post(() -> {
                FileCard c = cards.get(id);
                if (b == null || c == null) return; // hung up meanwhile
                thumbs.put(id, b);
                refreshCard(c);
            });
        });
    }

    /** An image at most `max` px on its longest side (inSampleSize: never all of a photo). */
    private Bitmap decode(Uri u, File f, int max) {
        try {
            BitmapFactory.Options o = new BitmapFactory.Options();
            o.inJustDecodeBounds = true;
            try (InputStream in = open(u, f)) {
                BitmapFactory.decodeStream(in, null, o);
            }
            if (o.outWidth <= 0 || o.outHeight <= 0) return null;
            o.inSampleSize = 1;
            while (Math.max(o.outWidth, o.outHeight) / o.inSampleSize > max) o.inSampleSize *= 2;
            o.inJustDecodeBounds = false;
            try (InputStream in = open(u, f)) {
                return BitmapFactory.decodeStream(in, null, o);
            }
        } catch (IOException | RuntimeException | OutOfMemoryError e) {
            return null;
        }
    }

    /** An animated GIF that plays (Android 9+, at most `max` px), null if still or older: decoded as any image then. */
    private android.graphics.drawable.Drawable animated(Uri u, File f, int max) {
        if (Build.VERSION.SDK_INT < 28) return null;
        try {
            android.graphics.ImageDecoder.Source s = u != null ? android.graphics.ImageDecoder.createSource(getContentResolver(), u)
                    : android.graphics.ImageDecoder.createSource(f);
            android.graphics.drawable.Drawable d = android.graphics.ImageDecoder.decodeDrawable(s, (dec, info, src) -> {
                int n = 1;
                while (Math.max(info.getSize().getWidth(), info.getSize().getHeight()) / n > max) n *= 2;
                dec.setTargetSampleSize(n);
            });
            return d instanceof android.graphics.drawable.AnimatedImageDrawable ? d : null;
        } catch (IOException | RuntimeException | OutOfMemoryError e) {
            return null;
        }
    }

    /**
     * A video's first image at most `max` px, to play it from; black 16:9 when Android cannot
     * read one (the play sign still shows).
     */
    private Bitmap poster(Uri u, File f, int max) {
        android.media.MediaMetadataRetriever r = new android.media.MediaMetadataRetriever();
        Bitmap b = null;
        try {
            if (u != null) r.setDataSource(this, u);
            else r.setDataSource(f.getPath());
            // Decoded at the size shown (Android 8.1+): a 4K video's whole image is 33 MB.
            if (Build.VERSION.SDK_INT >= 27) b = r.getScaledFrameAtTime(0, android.media.MediaMetadataRetriever.OPTION_CLOSEST_SYNC, max, max);
            else b = r.getFrameAtTime(0);
        } catch (RuntimeException | OutOfMemoryError ignored) { // the black poster then
        } finally {
            try {
                r.release();
            } catch (IOException | RuntimeException ignored) {
            }
        }
        if (b == null) return Bitmap.createBitmap(max, max * 9 / 16, Bitmap.Config.RGB_565); // black
        float s = Math.min(1f, max / (float) Math.max(b.getWidth(), b.getHeight()));
        if (s >= 1) return b;
        Bitmap small = Bitmap.createScaledBitmap(b, Math.round(b.getWidth() * s), Math.round(b.getHeight() * s), true);
        if (small != b) b.recycle();
        return small;
    }

    /**
     * Plays video card `c` in its bubble, over its thumbnail; the one playing before stops. A tap
     * pauses it or goes on; at its end the thumbnail is back.
     * shortcut: a VideoView (a SurfaceView): the bubble's rounded corners do not clip it; a TextureView if that shows.
     */
    private void play(FileCard c) {
        stopVideo();
        File f = previews.get(c.id);
        Uri src = c.me ? picked.get(c.id) : f == null ? null : Uri.fromFile(f);
        if (src == null) return;
        android.widget.VideoView v = new android.widget.VideoView(this);
        player = v;
        playing = c;
        v.setVideoURI(src);
        v.setContentDescription("Vidéo " + c.name + " en lecture, touche pour la mettre en pause");
        v.setOnCompletionListener(mp -> stopVideo());
        v.setOnErrorListener((mp, what, extra) -> {
            Toast.makeText(this, "Lecture impossible : " + c.name, Toast.LENGTH_LONG).show();
            stopVideo();
            return true;
        });
        v.setOnClickListener(x -> {
            if (v.isPlaying()) v.pause();
            else v.start();
            c.play.setVisibility(v.isPlaying() ? View.GONE : View.VISIBLE);
        });
        c.media.addView(v, 1, new FrameLayout.LayoutParams(c.thumb.getWidth(), c.thumb.getHeight(), Gravity.CENTER)); // under the play sign
        c.play.setVisibility(View.GONE);
        v.start(); // once ready
    }

    /** The video playing in the chat stops, its thumbnail back. */
    private void stopVideo() {
        if (player == null) return;
        player.stopPlayback();
        ViewGroup parent = (ViewGroup) player.getParent();
        if (parent != null) parent.removeView(player);
        if (playing != null) playing.play.setVisibility(View.VISIBLE);
        player = null;
        playing = null;
    }

    /** One of our files (its picked Uri), else someone's image fetched in the cache. */
    private InputStream open(Uri u, File f) throws IOException {
        return u != null ? getContentResolver().openInputStream(u) : new FileInputStream(f);
    }

    /** An image full screen, first its thumbnail, then sharper once decoded at the screen's size. */
    private void openImage(String id, String name) {
        imageId = id;
        imageName = name;
        imageFullImage.setImageBitmap(thumbs.get(id));
        imageFull.setVisibility(View.VISIBLE);
        Uri u = picked.get(id);
        File f = previews.get(id);
        int max = Math.max(getResources().getDisplayMetrics().widthPixels, getResources().getDisplayMetrics().heightPixels);
        decoder.execute(() -> {
            Bitmap b = decode(u, f, max);
            ui.post(() -> {
                if (b != null && id.equals(imageId)) imageFullImage.setImageBitmap(b);
            });
        });
        if (Build.VERSION.SDK_INT >= 33 && backClosesImage == null) {
            backClosesImage = this::closeImage;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, backClosesImage);
        }
    }

    private void closeImage() {
        imageId = null;
        imageFull.setVisibility(View.GONE);
        imageFullImage.setImageBitmap(null);
        if (Build.VERSION.SDK_INT >= 33 && backClosesImage != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backClosesImage);
            backClosesImage = null;
        }
    }

    /** "Enregistrer" on an image shown full screen: a copy of the one we have, to where it was asked. */
    private void copyImage(String id, Uri to) {
        Uri u = picked.get(id);
        File f = previews.get(id);
        decoder.execute(() -> {
            String done = "Image enregistrée";
            try (InputStream in = open(u, f); OutputStream out = getContentResolver().openOutputStream(to)) {
                byte[] buf = new byte[1 << 16];
                for (int n; (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
            } catch (IOException | RuntimeException e) {
                done = "Enregistrement impossible : " + e.getMessage();
            }
            String said = done;
            ui.post(() -> Toast.makeText(this, said, Toast.LENGTH_LONG).show());
        });
    }

    /** Opens a file with the app Android picks for it. */
    private void open(Uri uri, String name) {
        if (uri == null) return;
        try {
            startActivity(new Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime(name)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION));
        } catch (ActivityNotFoundException | SecurityException e) {
            Toast.makeText(this, "Aucune appli pour ouvrir ce fichier.", Toast.LENGTH_LONG).show();
        }
    }

    /** The files picked with the paperclip, sent one by one (Rust refuses those over 1 GB). */
    private void sendFiles(Intent data) {
        List<Uri> uris = new ArrayList<>();
        ClipData clip = data.getClipData();
        if (clip != null) {
            for (int i = 0; i < clip.getItemCount(); i++) uris.add(clip.getItemAt(i).getUri());
        } else if (data.getData() != null) uris.add(data.getData());
        for (Uri u : uris) sendFile(u);
    }

    /**
     * One file to share (picked, pasted, dropped or from the keyboard).
     * shortcut: a pasted or dropped Uri may stop being readable later (its grant is temporary):
     * its thumbnail is decoded at once, Ouvrir may fail; copy it into the cache if that matters.
     */
    private void sendFile(Uri u) {
        // Off the UI thread: a file only in the cloud (Drive) is downloaded whole to be opened.
        // On `work`, one at a time: the new transfer below is surely this one.
        work.execute(() -> {
            String name = displayName(u);
            Set<String> before = new HashSet<>();
            for (String line : Sight.transfers().split("\n")) before.add(line.split("\t", 2)[0]);
            String err;
            try {
                ParcelFileDescriptor p = getContentResolver().openFileDescriptor(u, "r");
                err = p == null ? "fichier illisible" : Sight.sendFile(p.detachFd(), name);
            } catch (IOException | RuntimeException e) {
                err = String.valueOf(e.getMessage());
            }
            // Its id only shows in transfers(): the new one of ours. Kept for its thumbnail and Ouvrir.
            List<String> ids = new ArrayList<>();
            if (err.isEmpty()) {
                for (String line : Sight.transfers().split("\n")) {
                    String[] t = line.split("\t", -1);
                    if (t.length >= 6 && t[1].equals("1") && !before.contains(t[0])) ids.add(t[0]);
                }
            }
            String said = err;
            ui.post(() -> {
                if (!said.isEmpty()) {
                    Toast.makeText(this, name + " : " + said, Toast.LENGTH_LONG).show();
                    return;
                }
                if (!connected) return; // hung up meanwhile
                for (String id : ids) {
                    picked.put(id, u);
                    FileCard c = cards.get(id); // its message may already be drawn
                    if (c == null) continue;
                    if (image(c.name) || video(c.name)) decodeThumb(id);
                    refreshCard(c);
                }
                transferring = true;
            });
        });
    }

    /**
     * Android 12+: images and files pasted, dropped on the field or put in by the keyboard (GIFs,
     * stickers) are shared as files, text goes in the field as usual. Dropped anywhere on the chat too.
     */
    @android.annotation.TargetApi(31)
    private void receiveContent() {
        // What keyboards may offer ("*/*" is refused); pastes and drops reach the listener whatever their type.
        chatText.setOnReceiveContentListener(new String[] {"image/*", "video/*", "audio/*", "application/*"}, (v, payload) -> {
            // ContentInfo.partition is hidden in the SDK: split by hand, the text goes back.
            ClipData clip = payload.getClip(), text = null;
            for (int i = 0; i < clip.getItemCount(); i++) {
                ClipData.Item item = clip.getItemAt(i);
                // A link (https…) is text: the field writes it out (coerceToText).
                String scheme = item.getUri() == null ? null : item.getUri().getScheme();
                if (!"content".equals(scheme) && !"file".equals(scheme)) {
                    if (text == null) text = new ClipData(clip.getDescription(), item);
                    else text.addItem(item);
                } else if (!connected) Toast.makeText(this, "Rejoins d’abord l’appel.", Toast.LENGTH_SHORT).show();
                else sendFile(item.getUri());
            }
            return text == null ? null : new android.view.ContentInfo.Builder(payload).setClip(text).build();
        });
        chatSheet.setOnDragListener((v, e) -> {
            if (e.getAction() != android.view.DragEvent.ACTION_DROP) return true; // any drag may end here
            requestDragAndDropPermissions(e); // released with the activity; the fds are taken at once
            chatText.performReceiveContent(new android.view.ContentInfo.Builder(e.getClipData(), android.view.ContentInfo.SOURCE_DRAG_AND_DROP).build());
            return true;
        });
    }

    private String displayName(Uri u) {
        try (Cursor c = getContentResolver().query(u, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst() && c.getString(0) != null) return c.getString(0);
        } catch (RuntimeException ignored) {
        }
        // Keyboard content often has no name: one from its type, for the thumbnail and the others.
        String type = null;
        try {
            type = getContentResolver().getType(u);
        } catch (RuntimeException ignored) {
        }
        String ext = type == null ? null : MimeTypeMap.getSingleton().getExtensionFromMimeType(type);
        boolean img = type != null && type.startsWith("image/");
        return (img ? "image" : "fichier") + (ext != null ? "." + ext : img ? ".png" : "");
    }

    /** Sight.transfers(): the cards and our uploads' rows brought up to date, only on change. */
    private void showTransfers(String all) {
        if (all.equals(shownTransfers)) return;
        shownTransfers = all;
        Map<String, String[]> before = new HashMap<>(transfers);
        transfers.clear();
        transferring = false;
        for (String line : all.isEmpty() ? new String[0] : all.split("\n")) {
            String[] t = line.split("\t", -1);
            if (t.length < 6) continue;
            transfers.put(t[0], t);
            String[] was = before.get(t[0]);
            if (t[4].isEmpty()) transferring = true;
            // Just done (not at every change: the cache would decode again what it let go).
            // Saved elsewhere instead (a retry): the cache file is not the one written.
            else if (t[4].equals("ok") && (was == null || !was[4].equals("ok")) && previews.containsKey(t[0]) && !saved.containsKey(t[0])) decodeThumb(t[0]);
        }
        for (FileCard c : cards.values()) refreshCard(c);
        showUploads();
    }

    /** Ours being sent, above the field: progress and ✕, or why it failed and ✕ to dismiss. Updated in place. */
    private void showUploads() {
        Set<String> now = new HashSet<>();
        for (String[] t : transfers.values()) {
            if (!t[1].equals("1") || t[4].equals("ok") || dismissed.contains(t[0])) continue;
            now.add(t[0]);
            View row = uploadRows.get(t[0]);
            if (row == null) {
                row = uploadRow(t[0], t[5]);
                uploadRows.put(t[0], row);
                uploads.addView(row);
            }
            View[] v = (View[]) row.getTag();
            boolean going = t[4].isEmpty();
            long all = Math.max(1, Long.parseLong(t[3])), done = Long.parseLong(t[2]);
            TextView status = (TextView) v[0];
            status.setText(going ? "Envoi · " + done * 100 / all + " %" : t[4]);
            status.setTextColor(getColor(going ? R.color.muted : R.color.hangup));
            ((ProgressBar) v[1]).setProgress((int) (done * 1000 / all));
            v[1].setVisibility(going ? View.VISIBLE : View.GONE);
            v[2].setContentDescription(going ? "Arrêter l’envoi" : "Retirer");
        }
        for (String id : new ArrayList<>(uploadRows.keySet())) if (!now.contains(id)) uploads.removeView(uploadRows.remove(id));
        boolean bottom = !chatScroll.canScrollVertically(1);
        uploads.setVisibility(uploadRows.isEmpty() ? View.GONE : View.VISIBLE);
        // The rows take room from the messages: the newest stays in view.
        if (bottom) scrollDown();
    }

    private View uploadRow(String id, String name) {
        int wrap = ViewGroup.LayoutParams.WRAP_CONTENT;
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.VERTICAL);
        row.setPadding(0, dp(6), 0, 0);
        LinearLayout line = new LinearLayout(this);
        line.setGravity(Gravity.CENTER_VERTICAL);
        ImageView icon = new ImageView(this);
        icon.setImageResource(R.drawable.ic_file);
        icon.setImageTintList(ColorStateList.valueOf(getColor(R.color.muted)));
        line.addView(icon, new LinearLayout.LayoutParams(dp(20), dp(20)));
        LinearLayout texts = new LinearLayout(this);
        texts.setOrientation(LinearLayout.VERTICAL);
        TextView n = new TextView(this);
        n.setText(name);
        n.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        n.setTextColor(getColor(R.color.text));
        n.setSingleLine(true);
        n.setEllipsize(TextUtils.TruncateAt.MIDDLE);
        texts.addView(n);
        TextView status = new TextView(this);
        status.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        texts.addView(status);
        LinearLayout.LayoutParams tlp = new LinearLayout.LayoutParams(0, wrap, 1);
        tlp.setMarginStart(dp(10));
        line.addView(texts, tlp);
        ImageButton x = new ImageButton(this);
        x.setImageResource(R.drawable.ic_close);
        x.setImageTintList(ColorStateList.valueOf(getColor(R.color.muted)));
        x.setBackgroundResource(ripple());
        x.setOnClickListener(v -> {
            Sight.cancelFile(id); // nothing if it already failed
            dismissed.add(id);
            uploads.removeView(uploadRows.remove(id));
            uploads.setVisibility(uploadRows.isEmpty() ? View.GONE : View.VISIBLE);
        });
        line.addView(x, new LinearLayout.LayoutParams(dp(40), dp(40)));
        row.addView(line);
        ProgressBar bar = progressBar();
        LinearLayout.LayoutParams blp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(4));
        blp.topMargin = dp(2);
        row.addView(bar, blp);
        row.setTag(new View[] {status, bar, x});
        return row;
    }

    /** The others' images fetched to show them: they last the call. */
    private void deletePreviews() {
        File[] files = new File(getCacheDir(), "apercus").listFiles();
        if (files != null) for (File f : files) f.delete();
    }

    /** "2,3 Mo", as the desktop app writes it. */
    static String size(long n) {
        if (n < 1 << 10) return n + " o";
        if (n < 1 << 20) return (n >> 10) + " Ko";
        if (n < 1 << 30) return String.format(Locale.FRANCE, "%.1f Mo", n / (double) (1 << 20));
        return String.format(Locale.FRANCE, "%.1f Go", n / (double) (1 << 30));
    }

    /** Images shown as thumbnails, as on the desktop app. */
    private static boolean image(String name) {
        String n = name.toLowerCase(Locale.ROOT);
        for (String e : new String[] {".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"}) if (n.endsWith(e)) return true;
        return false;
    }

    /** Videos played in the chat (the formats Android reads). */
    private static boolean video(String name) {
        String n = name.toLowerCase(Locale.ROOT);
        for (String e : new String[] {".mp4", ".m4v", ".mov", ".webm", ".3gp", ".mkv"}) if (n.endsWith(e)) return true;
        return false;
    }

    private static String mime(String name) {
        int dot = name.lastIndexOf('.');
        String m = dot < 0 ? null : MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substring(dot + 1).toLowerCase(Locale.ROOT));
        return m == null ? "application/octet-stream" : m;
    }

    /**
     * A phone call takes the mic and the earpiece: the call's sound would play into it and the
     * streams come out of it dead or on the wrong device. So mic and sound go off while it lasts
     * (the others see "micro coupé"), then the streams are rebuilt and both are back as they were.
     * Another app's call (WhatsApp, Meet) too: Android 11 and older by its call mode; 12+ the call
     * mode is ours all call long (route), so by our mic silenced for it (Android gives it zeros).
     */
    private void checkPhoneCall(float level) {
        if (level > 0) {
            silentPolls = 0;
            silenced = false;
        } else if (++silentPolls % 20 == 0 && Build.VERSION.SDK_INT >= 29) {
            silenced = captureSilenced(); // checked once a second of pure zeros
        }
        int mode = audio.getMode();
        boolean now = mode == AudioManager.MODE_IN_CALL || mode == AudioManager.MODE_CALL_SCREENING
                || (mode == AudioManager.MODE_IN_COMMUNICATION && !ourCallMode) || silenced;
        if (now == phoneCall) return;
        phoneCall = now;
        if (now) {
            mutedBefore = Sight.muted();
            deafenedBefore = Sight.deafened();
            Sight.setMuted(true);
            Sight.setDeafened(true);
            setStatus(silenced ? "Le micro est pris par une autre appli (un appel ?) : micro et son coupés jusqu’à ce qu’elle le rende."
                    : "Appel téléphonique : micro et son coupés jusqu’à la fin de l’appel.", R.color.muted);
        } else {
            Sight.setMuted(mutedBefore);
            Sight.setDeafened(deafenedBefore);
            refreshDevices(); // the call may have closed or moved our streams
            setStatus("", R.color.muted);
        }
        CallService.refresh(this);
    }

    /**
     * A recording on the phone is silenced: ours, as our level is pure zeros (a mic never is).
     * shortcut: the recordings of other apps are anonymous, so one of theirs that we silence
     * counts if our mic gives zeros meanwhile; and with echo cancellation on, a silenced mic may
     * not give pure zeros. Use our stream's session id if the native side ever exposes it.
     */
    @android.annotation.TargetApi(29)
    private boolean captureSilenced() {
        for (android.media.AudioRecordingConfiguration c : audio.getActiveRecordingConfigurations()) {
            if (c.isClientSilenced()) return true;
        }
        return false;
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
                    applyTheme(); // one picked while joining
                } else {
                    connected = true;
                    // The slider or the device lists may have changed while connecting.
                    Sight.setThreshold(threshold());
                    for (Map.Entry<String, Integer> v : volumes.entrySet()) Sight.setVolume(v.getKey(), v.getValue() / 100f);
                    for (String n : silencedPlayers) Sight.setSilenced(n, true);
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
                    applyTheme(); // one picked while joining
                }
            });
        }).start();
    }

    /** The last dialog and message menu shown: they go with the call, and with the activity. */
    private android.app.Dialog dialogShown;
    private PopupWindow popupShown;

    private void closeOverlays() {
        if (dialogShown != null) dialogShown.dismiss();
        if (popupShown != null) popupShown.dismiss();
        dialogShown = null;
        popupShown = null;
    }

    private void hangUp() {
        closeOverlays();
        dropUnfinished(new ArrayList<>(saved.keySet())); // before stop: transfers() goes with the call
        Sight.stop();
        phoneCall = false;
        silenced = false;
        silentPolls = 0;
        shownWarning = "";
        route(false);
        CallService.stop(this);
        connected = false;
        getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        shownPeople = "";
        people.removeAllViews();
        chat.removeViews(1, chat.getChildCount() - 1); // the chat lasts the call (chatEmpty stays)
        chatEmpty.setVisibility(View.VISIBLE);
        chatLines = new ArrayList<>();
        chatVersion = -1;
        chatSynced = false;
        autoPreview = new HashSet<>();
        chatUnread = 0;
        chatMention = false;
        reply(null);
        // Files too: what was fetched to show stays nowhere.
        shownTransfers = "";
        transfers.clear();
        transferring = false;
        uploads.removeAllViews();
        uploads.setVisibility(View.GONE);
        uploadRows.clear();
        dismissed.clear();
        saved.clear();
        picked.clear();
        previews.clear();
        thumbs.evictAll();
        decoding.clear();
        cards.clear();
        stopVideo();
        anims.evictAll();
        linkImages.clear();
        linkTried.clear();
        showPins();
        typing.setVisibility(View.GONE);
        trouble.setVisibility(View.GONE);
        troubleQuiet = 0;
        closeImage();
        deletePreviews();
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
        shownVideos = new LinkedHashMap<>();
        videos.removeAllViews();
        showSending();
        ui.removeCallbacks(poll);
        setEditable(true);
        setStatus("", R.color.muted);
        state.setText("○ silence");
        state.setTextColor(getColor(R.color.muted));
        meter.idle(threshold());
        applyTheme(); // one picked during the call; recreate waits, so a status set after this is kept
    }

    /** The phone turned (the activity stays, so the call does): tiles to the new width. */
    @Override
    public void onConfigurationChanged(Configuration c) {
        super.onConfigurationChanged(c);
        layoutTiles(shownVideos);
        // The system went dark or light (a theme picked over it keeps our night bit as is).
        int now = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        if (now != night) {
            themeLater = true;
            applyTheme();
        }
    }

    @Override
    protected void onDestroy() {
        ui.removeCallbacks(poll);
        ui.removeCallbacks(settled);
        audio.unregisterAudioDeviceCallback(devicesChanged);
        // Made again for a theme: the call goes on in the new activity (onRetainNonConfigurationInstance).
        boolean carried = connected && isChangingConfigurations();
        if (connected && !carried) { // closing the app hangs up
            dropUnfinished(new ArrayList<>(saved.keySet()));
            Sight.stop();
            CallService.stop(this);
            connected = false;
            syncOverlay();
        }
        work.shutdown(); // after dropUnfinished: what it queued still runs
        decoder.shutdown();
        net.shutdownNow();
        closeOverlays();
        if (carried) {
            connected = false; // the new activity has it: late callbacks here touch nothing
            syncOverlay(); // ours goes with this activity; the new one shows its own if needed
        } else {
            clearChatNotification();
            route(false);
        }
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
        mute.setImageTintList(ColorStateList.valueOf(getColor(mic ? R.color.on_hangup : R.color.text)));
        deafen.setImageTintList(ColorStateList.valueOf(getColor(sound ? R.color.on_hangup : R.color.text)));
        mute.setContentDescription(mic ? "Rétablir le micro" : "Couper le micro");
        deafen.setContentDescription(sound ? "Rétablir le son" : "Couper le son");
        muteLabel.setText(mic ? "Micro coupé" : "Micro");
        deafenLabel.setText(sound ? "Son coupé" : "Son");
    }

    /**
     * One row per player (see Sight.people): their initial in a disc, ringed in green while they
     * talk, their name, their connection (bars), red icons when muted or deaf. `small`: the overlay's rows.
     */
    private void showPeople(LinearLayout box, String list, boolean small) {
        String[] lines = list.isEmpty() ? new String[0] : list.split("\n");
        // Who talks and the pings change all the time: updated in place. The rows are built again
        // only when someone comes, goes, mutes… (a row replaced under a finger lost its tap).
        StringBuilder rows = new StringBuilder();
        for (String l : lines) {
            int tab = l.indexOf('\t');
            rows.append(l, 1, 4).append(tab > 6 ? 'q' : '-').append(l.substring(tab)).append('\n');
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
            String quality = line.substring(6, tab);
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

            // Signal bars, and in small words the ping, direct or through the server, voice lost.
            if (!small && !quality.isEmpty()) {
                TextView q = new TextView(this);
                q.setText(quality);
                q.setTextSize(11);
                q.setTextColor(getColor(line.charAt(4) == '1' ? R.color.hangup : R.color.idle));
                q.setPaddingRelative(0, 0, dp(8), 0);
                row.addView(q);
                SignalBars bars = new SignalBars(this);
                bars.set(line.charAt(5) - '0');
                LinearLayout.LayoutParams bp = new LinearLayout.LayoutParams(dp(15), dp(13));
                bp.setMarginEnd(dp(8));
                row.addView(bars, bp);
            }
            int volume = volumes.getOrDefault(who, 100);
            if (!small && volume != 100) {
                TextView v = new TextView(this);
                v.setText(volume + " %");
                v.setTextSize(13);
                v.setTextColor(getColor(R.color.muted));
                row.addView(v);
            }
            if (!small && named) {
                // Others: their volume, "Couper pour moi", their connection. Us: ours.
                String more = line.charAt(3) == '1' ? ", touche pour voir ta connexion" : ", volume " + volume + " %, touche pour le régler";
                row.setOnClickListener(x -> {
                    if (line.charAt(3) == '1') showConnection(who);
                    else askVolume(who);
                });
                label.setContentDescription(label.getContentDescription() + more);
                label.setTag(more); // kept by refreshRow
            }
            if (line.charAt(1) == '1') row.addView(mark(R.drawable.ic_mic_off, "micro coupé", small));
            if (line.charAt(2) == '1') row.addView(mark(R.drawable.ic_headphones_off, "son coupé", small));
            if (line.charAt(3) == '0' && silencedPlayers.contains(who)) row.addView(mark(R.drawable.ic_volume_off, "coupé pour toi", small));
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
        if (!small && tab > 6) {
            TextView q = (TextView) row.getChildAt(2);
            q.setText(line.substring(6, tab));
            q.setTextColor(getColor(line.charAt(4) == '1' ? R.color.hangup : R.color.idle));
            ((SignalBars) row.getChildAt(3)).set(line.charAt(5) - '0');
        }
    }

    /** The volumes, for the next calls (read back in onCreate). */
    private void saveVolumes() {
        StringBuilder b = new StringBuilder();
        for (Map.Entry<String, Integer> v : volumes.entrySet()) b.append(v.getKey()).append('\t').append(v.getValue()).append('\n');
        prefs.edit().putString("volumes", b.toString()).apply();
    }

    /** Sight.details for `who`, as the bars sum it up (Android has no hover to show it on them). */
    private static String connection(String who) {
        String d = Sight.details(who);
        return d.isEmpty() ? "Connexion : mesure en cours" : d;
    }

    /** Our own row touched: our connection, all we receive and send, and its last 5 minutes. */
    private void showConnection(String who) {
        dialogShown = new AlertDialog.Builder(this).setTitle("Ta connexion").setMessage(connection(who)).setView(history(who))
                .setPositiveButton("OK", null).show();
    }

    /** `who`'s ping over the last 5 minutes, under a line saying how to read it (in a dialog). */
    private LinearLayout history(String who) {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(24), dp(12), dp(24), 0);
        TextView caption = new TextView(this);
        caption.setText("Ping des 5 dernières minutes · orange : voix perdue (2 % et plus), rouge : 5 % et plus");
        caption.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        caption.setTextColor(getColor(R.color.muted));
        box.addView(caption);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(64));
        lp.topMargin = dp(6);
        box.addView(new PingChart(this, who), lp);
        return box;
    }

    /** Stops playing `who` for us alone (they are not told), or again; kept for the next calls. */
    private void silence(String who, boolean on) {
        if (on) silencedPlayers.add(who);
        else silencedPlayers.remove(who);
        Sight.setSilenced(who, on);
        prefs.edit().putString("silenced", String.join("\t", silencedPlayers)).apply();
    }

    /**
     * A slider for how loud `who` plays, 0 to 200 %, applied while it moves; their connection
     * above it; "Couper pour moi" (their volume is kept for when they are played again).
     */
    private void askVolume(String who) {
        SeekBar bar = new SeekBar(this);
        bar.setMax(200);
        bar.setKeyProgressIncrement(10);
        bar.setProgress(volumes.getOrDefault(who, 100));
        bar.setPadding(dp(8), dp(20), dp(8), dp(8)); // the box has the sides; room for the thumb at the ends
        boolean cut = silencedPlayers.contains(who);
        LinearLayout box = history(who);
        box.addView(bar);
        AlertDialog dialog = new AlertDialog.Builder(this)
                .setTitle("Volume " + of(who) + " : " + bar.getProgress() + " %")
                .setMessage(connection(who))
                .setView(box)
                .setPositiveButton("OK", null)
                .setNegativeButton(cut ? "Réactiver pour moi" : "Couper pour moi", (d, w) -> silence(who, !cut))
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
        dialogShown = dialog;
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
        // Not while made again for a theme: paused then, but still in front.
        boolean want = connected && !inFront && !isChangingConfigurations() && overlayOn.isChecked() && Settings.canDrawOverlays(this);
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
        stopVideo(); // its surface goes with the screen
        syncOverlay();
    }

    /** The theme's borderless ripple, as a background resource. */
    private int ripple() {
        TypedValue v = new TypedValue();
        getTheme().resolveAttribute(android.R.attr.selectableItemBackgroundBorderless, v, true);
        return v.resourceId;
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
        statusColor = color;
    }
}
