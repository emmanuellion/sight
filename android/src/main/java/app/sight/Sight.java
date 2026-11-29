package app.sight;

import android.content.Context;
import java.nio.ByteBuffer;

/**
 * The call itself runs in Rust: android/native/src/lib.rs. Devices are AudioDeviceInfo ids,
 * -1 = automatic. Methods returning a String return "" on success, else the error.
 */
final class Sight {
    static {
        System.loadLibrary("sight_jni");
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

    /** How loud the player named `name` plays: 0 to 2, 1 as sent. Until hang-up (the app saves it). */
    static native void setVolume(String name, float volume);

    /** Noise reduction: +10 ms of latency. On by default. */
    static native void setNoiseReduction(boolean on);

    /** Echo cancellation, for the loudspeaker: +8 ms of latency. Off by default. */
    static native void setEchoCancellation(boolean on);

    /**
     * One line per player, us first: 5 flags '1'/'0' (talking, muted, deafened, me, poor
     * connection), the signal bars ('0' while measured, '1' poor to '3' good), the connection in
     * words ("42 ms · relais", "" until known), a tab, then the name ("" until it arrives).
     */
    static native String people();

    /**
     * The connection of the player named `name` (ours too), one line each ("Ping (serveur) :
     * 42 ms", "Gigue : 3 ms", "Reçu : 850 kb/s"…); "" while measured.
     */
    static native String details(String name);

    /**
     * The connection of the player named `name` (ours too) over the last 5 minutes, oldest first,
     * one sample every 2 s: a line each, "ping loss" (ms, %), -1 while unknown.
     */
    static native String history(String name);

    /** Stops playing the player named `name` for us alone (they are not told), or again. Until hang-up. */
    static native void setSilenced(String name, boolean on);

    /** Who in the call has another version than ours, as a sentence; "" when all agree. */
    static native String versionWarning();

    /** This build's version: the release tag ("v0.11.1"), else what git describes. */
    static native String version();

    /** Sends a message to the call's chat: it shows in chat() once the server has it. */
    static native void sendChat(String text);

    /** Answers message `to` (its index in chat()). */
    static native void sendReply(int to, String text);

    /**
     * Every emoji reactions can use, by group: a line "#Group name" starts one, then a line per
     * emoji, "emoji\twords" (French names and keywords, then English) to search it by.
     */
    static native String emojis();

    /** Puts `emoji` under message `to`; the same again takes it back. */
    static native void react(int to, String emoji);

    /** Changes our message `to` (its index in chat()) to `text`. */
    static native void edit(int to, String text);

    /** Takes back our message `to`: it shows as deleted to everyone. */
    static native void delete(int to);

    /** Pins message `to` at the top of everyone's chat, or unpins it (anyone can). */
    static native void pin(int to);

    /** We are writing in the chat: at each change of the field (sent at most every 2 s). */
    static native void typing();

    /** Who is writing in the chat now: a name per line, "" if nobody. */
    static native String typers();

    /** The first http(s) link of `text`, "" if none. */
    static native String firstLink(String text);

    /** What the start of a page says of itself: title, description, site, image address split by tabs; "" without a title. */
    static native String readPage(String html, String url);

    /**
     * Shows under our message `to` what its link leads to; fd (taken over, -1 for none) is its
     * image, `name` that image's name: sent like a file first.
     */
    static native void attachPreview(int to, String title, String description, String site, int fd, String name);

    /** Changes with every message, reaction and note: read chat(0) again then. */
    static native long chatVersion();

    /**
     * The chat's history is all in since we joined (the server says so; 10 s after joining with
     * an older one): lines before that are not news.
     */
    static native boolean chatSynced();

    /**
     * The chat from message `from` on, one line each, 10 fields split by tabs: '1' if ours else
     * '0'; the name ("" for a note from sight); the text; its index (-1 for a note); '1' if it
     * names us or answers ours; what it answers ("" or index, name, excerpt split by \x1f); its
     * file ("" or id hex, size, name split by \x1f); its reactions split by \x1e, each emoji,
     * count, '1' if ours, names (", ") split by \x1f; '1' if edited; '1' if deleted (text, file
     * and reactions then empty); '1' if pinned; its link's preview ("" or title, description,
     * site, image id, size, name split by \x1f, the image's 3 empty if none). "" if nothing new.
     */
    static native String chat(int from);

    /** Shares a file in the chat (1 GB at most): fd is taken over (detachFd). "" or the error. */
    static native String sendFile(int fd, String name);

    /** Fetches the chat's file `id` into fd (taken over, opened "rw"). "" or the error. */
    static native String fetchFile(String id, int fd);

    static native void cancelFile(String id);

    /**
     * Files sent and fetched, one line each, split by tabs: id, '1' if ours being sent, bytes
     * done, size, "" while it goes on else "ok" or why it stopped, the name.
     */
    static native String transfers();

    /** False once hung up, including from the notification. */
    static native boolean inCall();

    /** Mic off: nothing is sent. Until hang-up. */
    static native void setMuted(boolean on);

    static native boolean muted();

    /** Sound off: the others are not heard. Until hang-up. */
    static native void setDeafened(boolean on);

    static native boolean deafened();

    /** Starts sending the camera; images then come through cameraFrame. "" or the error. */
    static native String cameraStart();

    static native void cameraStop();

    /**
     * One camera image, YUV_420_888 planes. size = width << 32 | height; strides = Y row stride
     * << 32 | chroma row stride << 16 | chroma pixel stride; rotation: degrees clockwise to upright.
     */
    static native void cameraFrame(ByteBuffer y, ByteBuffer u, ByteBuffer v, long size, long strides, int rotation);

    /** Starts sharing the screen, at most width×height and fps images/s, its sound too if asked. */
    static native String screenStart(int width, int height, int fps, boolean sound);

    static native void screenStop();

    /** One screen image: RGBA rows of rowStride bytes (direct buffer). */
    static native void screenFrame(ByteBuffer pixels, int width, int height, int rowStride);

    /** The screen's sound: bytes of mono float samples at 48 kHz (direct buffer). */
    static native void screenSound(ByteBuffer samples, int bytes);

    /**
     * The videos to show, ours first, one line each: "version|kind|me|width|height|name", kind c
     * (camera) or s (screen). version changes with each new image.
     */
    static native String videos();

    /**
     * Stops receiving player `name`'s camera (`camera`) or screen, for us alone: the server no
     * longer sends it to us, sparing a weak connection; they are not told. Or takes it again.
     * A paused video is no longer in videos().
     */
    static native void setVideoPaused(String name, boolean camera, boolean paused);

    /**
     * Takes player `name`'s camera or screen as `reception`: 0 as sent, 1 light (a screen at
     * 960×540 and 5 img/s, its sound kept; a camera stays as sent), 2 not at all. For us alone.
     */
    static native void setReception(String name, boolean camera, int reception);

    /** How we take player `name`'s camera or screen: 0, 1 or 2 as in setReception. */
    static native int reception(String name, boolean camera);

    /** Our connection cannot keep up with the videos we take as sent (images or voice lost). */
    static native boolean videoTrouble();

    /** The videos paused, of players still in the call: one line each, "kind|name" (c or s). */
    static native String pausedVideos();

    /** Copies image `version` into dst (RGBA, width×height×4, a Bitmap's layout). */
    static native boolean videoCopy(long version, android.graphics.Bitmap dst);
}
