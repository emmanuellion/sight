package app.voix;

import android.Manifest;
import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.content.res.ColorStateList;
import android.media.AudioDeviceCallback;
import android.media.AudioDeviceInfo;
import android.media.AudioManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.Button;
import android.widget.EditText;
import android.widget.SeekBar;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;
import java.util.ArrayList;
import java.util.List;

public class MainActivity extends Activity {
    private EditText invite;
    private Button paste, join, mute, deafen;
    private View toggles;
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
    private final Handler ui = new Handler(Looper.getMainLooper());

    private final Runnable poll = new Runnable() {
        @Override
        public void run() {
            if (Voix.lost()) {
                hangUp();
                setStatus("Le serveur ne répond plus (nouvelle invitation ?)", R.color.hangup);
                return;
            }
            if (!Voix.inCall()) { // hung up from the notification
                hangUp();
                return;
            }
            showOff(Voix.muted(), Voix.deafened());
            recovered(true);
            recovered(false);
            boolean talking = Voix.talking();
            meter.show(Voix.level(), threshold(), talking);
            state.setText(muted ? "✕ micro coupé" : talking ? "● voix envoyée" : "○ silence");
            state.setTextColor(getColor(muted ? R.color.hangup : talking ? R.color.voice : R.color.muted));
            int n = Voix.players();
            if (Voix.reconnecting()) setStatus("Reconnexion…", R.color.muted);
            else setStatus(n <= 1 ? "Connecté · seul pour l’instant" : "Connecté · " + n + " personnes", R.color.muted);
            ui.postDelayed(this, 50);
        }
    };

    /** Called at registration with the current devices, then on every plug/unplug. */
    private final AudioDeviceCallback devicesChanged = new AudioDeviceCallback() {
        @Override
        public void onAudioDevicesAdded(AudioDeviceInfo[] added) {
            refreshDevices();
        }

        @Override
        public void onAudioDevicesRemoved(AudioDeviceInfo[] removed) {
            refreshDevices();
        }
    };

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        setContentView(R.layout.main);
        Voix.init(getApplicationContext());
        invite = findViewById(R.id.invite);
        paste = findViewById(R.id.paste);
        join = findViewById(R.id.join);
        mute = findViewById(R.id.mute);
        deafen = findViewById(R.id.deafen);
        toggles = findViewById(R.id.toggles);
        status = findViewById(R.id.status);
        state = findViewById(R.id.state);
        meter = findViewById(R.id.meter);
        seek = findViewById(R.id.threshold);
        micList = findViewById(R.id.mic);
        outList = findViewById(R.id.out);
        audio = getSystemService(AudioManager.class);
        prefs = getPreferences(MODE_PRIVATE);

        invite.setText(prefs.getString("invite", ""));
        seek.setProgress(prefs.getInt("threshold", 20)); // -40 dB, the terminal client's 0.01
        meter.idle(threshold());

        seek.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override
            public void onProgressChanged(SeekBar s, int p, boolean fromUser) {
                prefs.edit().putInt("threshold", p).apply();
                if (connected) Voix.setThreshold(threshold());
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
        join.setOnClickListener(v -> {
            if (connected) hangUp();
            else if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) connect();
            else if (Build.VERSION.SDK_INT >= 33) {
                // The notification of a running call needs its own permission since Android 13.
                requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS}, 1);
            } else requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, 1);
        });
        mute.setOnClickListener(v -> {
            Voix.setMuted(!Voix.muted());
            CallService.refresh(this);
            showOff(Voix.muted(), Voix.deafened());
        });
        deafen.setOnClickListener(v -> {
            Voix.setDeafened(!Voix.deafened());
            showOff(Voix.muted(), Voix.deafened());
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
        int id = Voix.recover(input);
        if (id == -2) return;
        if (input) {
            mic = id;
            route(id);
        } else out = id; // before the selection, so its listener does not rebuild the stream again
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
        if (input) route(id);
        String err = input ? Voix.setMic(id) : Voix.setOutput(id);
        if (!err.isEmpty()) Toast.makeText(this, err, Toast.LENGTH_LONG).show();
    }

    @Override
    public void onRequestPermissionsResult(int code, String[] perms, int[] results) {
        if (results.length > 0 && results[0] == PackageManager.PERMISSION_GRANTED) connect();
        else setStatus("Sans accès au micro, impossible de parler.", R.color.hangup);
    }

    /**
     * A Bluetooth mic only sends sound in the headset's call mode, which Android switches on for the
     * "communication device" (Android 12+; older versions do not list Bluetooth mics). The headset
     * then also plays in call mode, mono and in lower quality, until another mic is chosen.
     * Any other id (-1 at hang-up) gives the headset back its normal mode.
     */
    private void route(int micId) {
        if (Build.VERSION.SDK_INT < 31) return;
        for (AudioDeviceInfo m : audio.getDevices(AudioManager.GET_DEVICES_INPUTS)) {
            int type = m.getType();
            if (m.getId() != micId || (type != AudioDeviceInfo.TYPE_BLUETOOTH_SCO && type != AudioDeviceInfo.TYPE_BLE_HEADSET)) continue;
            for (AudioDeviceInfo d : audio.getAvailableCommunicationDevices()) {
                if (d.getType() == type && audio.setCommunicationDevice(d)) return;
            }
        }
        audio.clearCommunicationDevice();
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
        prefs.edit().putString("invite", inv).apply();
        getSystemService(InputMethodManager.class).hideSoftInputFromWindow(invite.getWindowToken(), 0);
        setEditable(false);
        join.setEnabled(false);
        join.setAlpha(0.5f);
        setStatus("Connexion…", R.color.muted);
        float t = threshold();
        int m = mic, o = out;
        route(m);
        new Thread(() -> {
            String err = Voix.start(inv, t, m, o);
            ui.post(() -> {
                join.setEnabled(true);
                join.setAlpha(1f);
                if (isDestroyed()) {
                    Voix.stop();
                } else if (!err.isEmpty()) {
                    route(-1);
                    setEditable(true);
                    setStatus(err, R.color.hangup);
                } else {
                    connected = true;
                    // The slider or the device lists may have changed while connecting.
                    Voix.setThreshold(threshold());
                    if (mic != m) use(true, mic, true);
                    if (out != o) use(false, out, true);
                    // Android cuts the mic of background apps unless a service with a notification runs.
                    CallService.start(this);
                    setJoin("Raccrocher", R.color.hangup, R.color.text);
                    toggles.setVisibility(View.VISIBLE);
                    ui.post(poll);
                }
            });
        }).start();
    }

    private void hangUp() {
        Voix.stop();
        route(-1);
        CallService.stop(this);
        connected = false;
        showOff(false, false);
        toggles.setVisibility(View.GONE);
        ui.removeCallbacks(poll);
        setJoin("Rejoindre", R.color.voice, R.color.bg);
        setEditable(true);
        setStatus("", R.color.muted);
        state.setText("○ silence");
        state.setTextColor(getColor(R.color.muted));
        meter.idle(threshold());
    }

    @Override
    protected void onDestroy() {
        ui.removeCallbacks(poll);
        audio.unregisterAudioDeviceCallback(devicesChanged);
        if (connected) { // closing the app hangs up
            Voix.stop();
            CallService.stop(this);
        }
        route(-1);
        super.onDestroy();
    }

    private void setJoin(String text, int color, int textColor) {
        join.setText(text);
        join.setBackgroundTintList(ColorStateList.valueOf(getColor(color)));
        join.setTextColor(getColor(textColor));
    }

    /** Shows mic muted / sound off on the buttons, only on change (polled every 50 ms). */
    private void showOff(boolean mic, boolean sound) {
        if (mic == muted && sound == deafened) return;
        muted = mic;
        deafened = sound;
        mute.setText(mic ? "Rétablir le micro" : "Couper le micro");
        deafen.setText(sound ? "Rétablir le son" : "Couper le son");
        mute.setBackgroundTintList(ColorStateList.valueOf(getColor(mic ? R.color.hangup : R.color.surface)));
        deafen.setBackgroundTintList(ColorStateList.valueOf(getColor(sound ? R.color.hangup : R.color.surface)));
    }

    private void setEditable(boolean on) {
        invite.setEnabled(on);
        paste.setEnabled(on);
    }

    /** Only on change, so screen readers don't re-announce the live region every 50 ms. */
    private void setStatus(String text, int color) {
        if (!text.contentEquals(status.getText())) status.setText(text);
        status.setTextColor(getColor(color));
    }
}
