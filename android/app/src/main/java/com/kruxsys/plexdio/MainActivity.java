package com.kruxsys.plexdio;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.NativeActivity;
import android.content.pm.PackageManager;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Process;
import android.os.SystemClock;
import android.util.Log;
import android.view.View;
import android.view.WindowInsets;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

/**
 * The Rust app's activity. NativeActivity runs {@code android_main} on its own thread and hands it
 * the window; this class adds what native code cannot do on its own: edge-to-edge insets, the
 * Back gesture, opening links, and the methods {@code platform/android/jni_call.rs} calls.
 */
public class MainActivity extends NativeActivity {
    private static final String TAG = "Plexdio";

    static {
        // Loaded here (as well as by NativeActivity) so NativeBridge's native methods resolve.
        System.loadLibrary("plexdio_android");
    }

    private OnBackInvokedCallback backCallback;
    private boolean askedNotifications;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        NativeBridge.onActivity(this);
        super.onCreate(savedInstanceState);
        // Draw behind the status and navigation bars (the default from Android 15); the app keeps
        // its controls clear of them using the insets reported below.
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
        } else {
            getWindow().getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                            | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
        getWindow().getDecorView().setOnApplyWindowInsetsListener((v, insets) -> {
            reportInsets(insets);
            return v.onApplyWindowInsets(insets);
        });
        if (Build.VERSION.SDK_INT >= 33) {
            backCallback = NativeBridge::onBack;
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                    OnBackInvokedDispatcher.PRIORITY_DEFAULT, backCallback);
        }
    }

    private static void reportInsets(WindowInsets insets) {
        int l, t, r, b;
        if (Build.VERSION.SDK_INT >= 30) {
            Insets i = insets.getInsets(WindowInsets.Type.systemBars()
                    | WindowInsets.Type.displayCutout()
                    | WindowInsets.Type.ime());
            l = i.left;
            t = i.top;
            r = i.right;
            b = i.bottom;
        } else {
            l = insets.getSystemWindowInsetLeft();
            t = insets.getSystemWindowInsetTop();
            r = insets.getSystemWindowInsetRight();
            b = insets.getSystemWindowInsetBottom();
        }
        NativeBridge.onInsets(l, t, r, b);
    }

    // NativeActivity hands these to the native thread and waits for it to acknowledge; the
    // times show whether that ever stalls the main thread (docs/android-perf.md).
    @Override
    protected void onPause() {
        long start = SystemClock.uptimeMillis();
        super.onPause();
        Log.i(TAG, "onPause took " + (SystemClock.uptimeMillis() - start) + " ms");
    }

    @Override
    protected void onStop() {
        long start = SystemClock.uptimeMillis();
        super.onStop();
        Log.i(TAG, "onStop took " + (SystemClock.uptimeMillis() - start) + " ms");
    }

    @Override
    protected void onResume() {
        long start = SystemClock.uptimeMillis();
        super.onResume();
        Log.i(TAG, "onResume took " + (SystemClock.uptimeMillis() - start) + " ms");
    }

    @Override
    public void surfaceDestroyed(android.view.SurfaceHolder holder) {
        long start = SystemClock.uptimeMillis();
        super.surfaceDestroyed(holder);
        Log.i(TAG, "surfaceDestroyed took " + (SystemClock.uptimeMillis() - start) + " ms");
    }

    /**
     * Swiped away from Recents (or otherwise destroyed): quit. NativeActivity's onDestroy waits
     * until android_main returns, and winit neither ends its loop on destroy nor can start a
     * second one in this process, so the native side is told to quit first (it saves the session
     * and returns), a watchdog kills the process if that takes over 2 s, and once it is done the
     * process ends so the next launch is a clean cold start. Home, app switching and Back at the
     * root only pause or stop the activity and keep playing.
     */
    @Override
    protected void onDestroy() {
        if (Build.VERSION.SDK_INT >= 33 && backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback);
        }
        long start = SystemClock.uptimeMillis();
        NativeBridge.onDestroying();
        Thread watchdog = new Thread(() -> {
            try {
                Thread.sleep(2000);
            } catch (InterruptedException e) {
                return;
            }
            Log.w(TAG, "native shutdown took over 2 s: ending the process");
            Process.killProcess(Process.myPid());
        }, "plexdio-exit-watchdog");
        watchdog.setDaemon(true);
        watchdog.start();
        super.onDestroy(); // returns once android_main has returned
        watchdog.interrupt();
        Log.i(TAG, "onDestroy: native side finished in " + (SystemClock.uptimeMillis() - start) + " ms");
        PlaybackService.stop(this);
        Process.killProcess(Process.myPid());
    }

    /**
     * Before Android 13 there is no OnBackInvokedCallback, so Back arrives the old way. On 33+
     * the callback registered in onCreate handles it and this is never called; lint cannot see
     * the per-activity opt-in, hence the suppression.
     */
    @SuppressWarnings("deprecation")
    @SuppressLint("GestureBackNavigation")
    @Override
    public void onBackPressed() {
        NativeBridge.onBack();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
    }

    // ---- Called from Rust (platform/android/jni_call.rs) ----

    /** Opens the YouTube Music sign-in (YtLoginActivity). */
    public boolean startYtLogin() {
        try {
            startActivity(new Intent(this, YtLoginActivity.class));
            return true;
        } catch (ActivityNotFoundException | SecurityException e) {
            Log.w(TAG, "cannot open the YouTube sign-in", e);
            return false;
        }
    }

    /** Signed out of YouTube Music in the app: forget the WebView's session too. */
    public void clearYtLogin() {
        YtLoginActivity.clearCookies();
    }

    /** The sign-in WebView's current music.youtube.com cookie, read silently (no UI), or null. */
    public String readYtCookie() {
        return YtLoginActivity.currentCookie();
    }

    /** Write the app's rotated cookie back into the WebView's session so both stay current. */
    public void syncYtCookie(String cookie) {
        YtLoginActivity.syncCookies(cookie);
    }

    /** Opens a link in the browser. */
    public boolean openUrl(String url) {
        try {
            Intent i = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
            i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            startActivity(i);
            return true;
        } catch (ActivityNotFoundException | SecurityException e) {
            Log.w(TAG, "cannot open " + url, e);
            return false;
        }
    }

    /** A string extra of the launch intent (e.g. plex_tv_url for a test server). */
    public String launchExtra(String name) {
        Intent i = getIntent();
        return i == null ? null : i.getStringExtra(name);
    }

    /** A boolean extra of the launch intent (e.g. plexdio_profile for frame timings). */
    public boolean launchFlag(String name) {
        Intent i = getIntent();
        return i != null && i.getBooleanExtra(name, false);
    }

    /** The engine's state for the media session and its notification. */
    public void updatePlayback(String title, String artist, String album, long positionMs, long durationMs, boolean playing) {
        runOnUiThread(() -> {
            maybeAskNotifications();
            PlaybackService.updateOrStart(this, title, artist, album, positionMs, durationMs, playing);
        });
    }

    /** Playback ended: remove the notification and the foreground service. */
    public void stopPlayback() {
        runOnUiThread(() -> PlaybackService.stop(this));
    }

    /** Android 13+: the playback notification needs a runtime permission, asked once. */
    private void maybeAskNotifications() {
        if (Build.VERSION.SDK_INT >= 33 && !askedNotifications
                && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            askedNotifications = true;
            requestPermissions(new String[] { Manifest.permission.POST_NOTIFICATIONS }, 1);
        }
    }

    /** Back at the root of the app: leave it running in the background, like Home. */
    public void moveToBack() {
        runOnUiThread(() -> moveTaskToBack(true));
    }
}
