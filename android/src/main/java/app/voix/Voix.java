package app.voix;

import android.content.Context;

/**
 * The call itself runs in Rust: android/native/src/lib.rs. Devices are AudioDeviceInfo ids,
 * -1 = automatic. Methods returning a String return "" on success, else the error.
 */
final class Voix {
    static {
        System.loadLibrary("voix_jni");
    }

    static native void init(Context app);

    /** Blocks up to 5 s: call off the UI thread. `name` is shown to the others. */
    static native String start(String invite, String name, float threshold, int mic, int out);

    static native String setMic(int id);

    static native String setOutput(int id);

    static native void stop();

    /** Loudest mic RMS since the previous call. */
    static native float level();

    static native boolean talking();

    /** Players in the call, us included. */
    static native int players();

    /** The server stopped answering (new invite or unreachable): the call is over. */
    static native boolean lost();

    /** Rejoining after a network drop (up to 5 s). */
    static native boolean reconnecting();

    /** A dead mic or output stream moved to another device: its id (-1 = automatic), else -2. */
    static native int recover(boolean input);

    static native void setThreshold(float threshold);

    /** Noise reduction: +10 ms of latency. On by default. */
    static native void setNoiseReduction(boolean on);

    /** Echo cancellation, for the loudspeaker: +8 ms of latency. Off by default. */
    static native void setEchoCancellation(boolean on);

    /**
     * One line per player, us first: 4 flags '1'/'0' (talking, muted, deafened, me), then the
     * name ("" until it arrives).
     */
    static native String people();

    /** False once hung up, including from the notification. */
    static native boolean inCall();

    /** Mic off: nothing is sent. Until hang-up. */
    static native void setMuted(boolean on);

    static native boolean muted();

    /** Sound off: the others are not heard. Until hang-up. */
    static native void setDeafened(boolean on);

    static native boolean deafened();
}
