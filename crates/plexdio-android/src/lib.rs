//! Android entry point. `android_main` is called by android-activity (NativeActivity) on its
//! own thread; the `Java_…` functions are the `native` methods of
//! `com.kruxsys.plexdio.NativeBridge` (android/app/src/main/java), kept in this crate so they are
//! exported from the shared library the app loads.
#![cfg(target_os = "android")]

use jni::objects::{JClass, JObject};
use jni::sys::jint;
use jni::JNIEnv;
use plexdio::platform::android::{self, AndroidApp};

#[no_mangle]
fn android_main(app: AndroidApp) {
    android::run(app);
}

/// `MainActivity.onCreate` hands over the activity so the Rust side can call its methods.
#[no_mangle]
pub extern "system" fn Java_com_kruxsys_plexdio_NativeBridge_onActivity(mut env: JNIEnv, _class: JClass, activity: JObject) {
    android::set_activity(&mut env, &activity);
}

/// System bars and keyboard over the window changed (physical pixels).
#[no_mangle]
pub extern "system" fn Java_com_kruxsys_plexdio_NativeBridge_onInsets(_env: JNIEnv, _class: JClass, left: jint, top: jint, right: jint, bottom: jint) {
    android::set_insets_px(left, top, right, bottom);
}

/// A notification, lock-screen or media-key command: "toggle", "next", "prev", "seek:<ms>".
#[no_mangle]
pub extern "system" fn Java_com_kruxsys_plexdio_NativeBridge_onMediaCommand(mut env: JNIEnv, _class: JClass, command: jni::objects::JString) {
    let text: String = match env.get_string(&command) {
        Ok(s) => s.into(),
        Err(e) => {
            plexdio::platform::android::logcat_warn(&format!("onMediaCommand: bad argument: {e}"));
            return;
        }
    };
    android::media::push(&text);
}

/// `MainActivity.onDestroy`: leave the event loop so `android_main` returns.
#[no_mangle]
pub extern "system" fn Java_com_kruxsys_plexdio_NativeBridge_onDestroying(_env: JNIEnv, _class: JClass) {
    android::request_quit();
}

/// The Back button or gesture (OnBackInvokedCallback; Android 16 no longer sends KEYCODE_BACK).
#[no_mangle]
pub extern "system" fn Java_com_kruxsys_plexdio_NativeBridge_onBack(_env: JNIEnv, _class: JClass) {
    plexdio::ui::app::platform_back();
}

/// `YtLoginActivity` captured the YouTube Music cookie. It is a secret: never logged.
#[no_mangle]
pub extern "system" fn Java_com_kruxsys_plexdio_NativeBridge_onYtCookie(mut env: JNIEnv, _class: JClass, cookie: jni::objects::JString) {
    if let Ok(s) = env.get_string(&cookie) {
        android::set_ytm_cookie(s.into());
    }
}
