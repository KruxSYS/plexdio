package com.kruxsys.plexdio;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.os.Bundle;
import android.webkit.CookieManager;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;

/**
 * YouTube Music sign-in (Settings → YouTube Music → Sign in): Google's own sign-in page in a
 * framework WebView. Once the session cookie (SAPISID) for music.youtube.com exists, the cookie
 * goes to the Rust app (NativeBridge.onYtCookie) and this activity closes. Nothing else is read
 * from the page. If Google refuses the embedded sign-in, the app's paste dialog still works.
 */
public final class YtLoginActivity extends Activity {
    private static final String MUSIC = "https://music.youtube.com";
    private static final String START = "https://accounts.google.com/ServiceLogin?service=youtube&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2F";
    private boolean delivered;

    @SuppressLint("SetJavaScriptEnabled")
    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        WebView web = new WebView(this);
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        // The plain mobile Chrome user agent, without the WebView marker.
        s.setUserAgentString(s.getUserAgentString().replace("; wv", ""));
        CookieManager cookies = CookieManager.getInstance();
        cookies.setAcceptCookie(true);
        cookies.setAcceptThirdPartyCookies(web, true);
        web.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                return false;
            }

            @Override
            public void onPageFinished(WebView view, String url) {
                check();
            }
        });
        setContentView(web);
        web.loadUrl(START);
    }

    /** Hand the cookie over once the signed-in session exists. */
    private void check() {
        if (delivered) {
            return;
        }
        String cookie = CookieManager.getInstance().getCookie(MUSIC);
        if (cookie != null && (cookie.contains("SAPISID=") || cookie.contains("__Secure-3PAPISID="))) {
            delivered = true;
            CookieManager.getInstance().flush();
            NativeBridge.onYtCookie(cookie);
            finish();
        }
    }

    /** The WebView's signed-in music.youtube.com cookie (CookieManager, no UI), or null. */
    static String currentCookie() {
        try {
            String cookie = CookieManager.getInstance().getCookie(MUSIC);
            if (cookie != null && (cookie.contains("SAPISID=") || cookie.contains("__Secure-3PAPISID="))) {
                return cookie;
            }
        } catch (RuntimeException e) {
            // No WebView provider (being updated): nothing to read.
        }
        return null;
    }

    /** Store each name=value of the app's cookie for .youtube.com, so a later re-read is fresh. */
    static void syncCookies(String cookie) {
        try {
            CookieManager cm = CookieManager.getInstance();
            for (String kv : cookie.split(";")) {
                String s = kv.trim();
                if (s.indexOf('=') > 0) {
                    cm.setCookie(MUSIC, s + "; Domain=.youtube.com; Path=/; Secure");
                }
            }
            cm.flush();
        } catch (RuntimeException e) {
            // No WebView provider: the app's own copy still works.
        }
    }

    /** Forget the WebView's Google session (after signing out in the app). */
    static void clearCookies() {
        CookieManager.getInstance().removeAllCookies(null);
        CookieManager.getInstance().flush();
    }
}
