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

    /** Blocks up to 5 s: call off the UI thread. */
    static native String start(String invite, float threshold, int mic, int out);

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
}
