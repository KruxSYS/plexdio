package com.kruxsys.plexdio;

import android.annotation.SuppressLint;
import android.app.NativeActivity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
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

    @Override
    protected void onDestroy() {
        if (Build.VERSION.SDK_INT >= 33 && backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback);
        }
        super.onDestroy();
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

    /** Back at the root of the app: leave it running in the background, like Home. */
    public void moveToBack() {
        runOnUiThread(() -> moveTaskToBack(true));
    }
}
