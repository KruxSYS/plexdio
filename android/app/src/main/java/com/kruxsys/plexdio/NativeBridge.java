package com.kruxsys.plexdio;

/** Calls into the Rust app (crates/plexdio-android/src/lib.rs). */
final class NativeBridge {
    private NativeBridge() {}

    /** The activity, so native code can call its methods (insets, links, backgrounding). */
    static native void onActivity(MainActivity activity);

    /** System bars, display cutout and on-screen keyboard over the window, in pixels. */
    static native void onInsets(int left, int top, int right, int bottom);

    /** A notification, lock-screen or media-key command: "toggle", "play", "pause", "next",
     *  "prev" or "seek:<ms>". */
    static native void onMediaCommand(String command);

    /** The Back button or gesture. */
    static native void onBack();

    /** YouTube Music sign-in finished in YtLoginActivity: the music.youtube.com cookie. */
    static native void onYtCookie(String cookie);

    /** The activity is being destroyed: the native UI must quit now (see MainActivity.onDestroy). */
    static native void onDestroying();
}
