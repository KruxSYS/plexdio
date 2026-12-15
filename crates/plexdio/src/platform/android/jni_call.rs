//! Calls into `MainActivity` (android/app/src/main/java/com/kruxsys/plexdio/MainActivity.java)
//! over JNI. The activity registers itself at startup (`NativeBridge.onActivity`), and its own
//! methods are called so the app's classes resolve without class-loader trouble.

use std::sync::OnceLock;

use jni::objects::{GlobalRef, JObject, JValue};
use jni::{JNIEnv, JavaVM};

/// The activity, kept as a global reference: `MainActivity.onCreate` calls `NativeBridge.onActivity`
/// with itself, because `ndk_context` hands native code the Application, not the activity.
static ACTIVITY: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

/// Remember the activity (once); called from `NativeBridge.onActivity`.
pub fn set_activity(env: &mut JNIEnv, activity: &JObject) {
    if ACTIVITY.get().is_some() {
        return;
    }
    let vm = match env.get_java_vm() {
        Ok(vm) => vm,
        Err(e) => {
            log::warn!("setActivity: no JavaVM: {e}");
            return;
        }
    };
    match env.new_global_ref(activity) {
        Ok(r) => {
            let _ = ACTIVITY.set((vm, r));
        }
        Err(e) => log::warn!("setActivity: cannot keep the activity: {e}"),
    }
}

/// Run `f` with a JNI environment for this thread and the activity. Java exceptions are logged
/// and cleared; any failure gives `None`.
fn with_activity<R>(what: &str, f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
    let (vm, activity) = ACTIVITY.get()?;
    let mut env = vm.attach_current_thread().ok()?;
    let r = f(&mut env, activity);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    match r {
        Ok(v) => Some(v),
        Err(e) => {
            log::warn!("{what}: JNI call failed: {e}");
            None
        }
    }
}

/// Open `url` in the browser (an ACTION_VIEW intent).
pub fn open_url(url: &str) -> bool {
    with_activity("openUrl", |env, act| {
        let s = env.new_string(url)?;
        env.call_method(act, "openUrl", "(Ljava/lang/String;)Z", &[JValue::Object(&s)])?.z()
    })
    .unwrap_or(false)
}

/// A string extra of the intent that started the activity.
pub fn launch_extra(name: &str) -> Option<String> {
    with_activity("launchExtra", |env, act| {
        let n = env.new_string(name)?;
        let v = env.call_method(act, "launchExtra", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&n)])?.l()?;
        if v.is_null() {
            return Ok(None);
        }
        let s: String = env.get_string(&v.into())?.into();
        Ok(Some(s))
    })
    .flatten()
}

/// A boolean extra of the intent that started the activity (`am start --ez name true`).
pub fn launch_flag(name: &str) -> bool {
    with_activity("launchFlag", |env, act| {
        let n = env.new_string(name)?;
        env.call_method(act, "launchFlag", "(Ljava/lang/String;)Z", &[JValue::Object(&n)])?.z()
    })
    .unwrap_or(false)
}

/// The current track and state for the media session and its notification.
pub fn update_playback(title: &str, artist: &str, album: &str, position_ms: u64, duration_ms: u64, playing: bool) -> bool {
    with_activity("updatePlayback", |env, act| {
        let t = env.new_string(title)?;
        let a = env.new_string(artist)?;
        let al = env.new_string(album)?;
        env.call_method(
            act,
            "updatePlayback",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;JJZ)V",
            &[
                JValue::Object(&t),
                JValue::Object(&a),
                JValue::Object(&al),
                JValue::Long(position_ms.min(i64::MAX as u64) as i64),
                JValue::Long(duration_ms.min(i64::MAX as u64) as i64),
                JValue::Bool(playing as u8),
            ],
        )?;
        Ok(())
    })
    .is_some()
}

/// Nothing is playing any more: remove the notification.
pub fn stop_playback() {
    with_activity("stopPlayback", |env, act| env.call_method(act, "stopPlayback", "()V", &[]).map(|_| ()));
}

/// Send the app to the background (Back at the root): playback continues.
pub fn move_task_to_back() {
    with_activity("moveTaskToBack", |env, act| env.call_method(act, "moveToBack", "()V", &[]).map(|_| ()));
}

/// Open the YouTube Music sign-in activity.
pub fn start_ytm_login() -> bool {
    with_activity("startYtLogin", |env, act| env.call_method(act, "startYtLogin", "()Z", &[])?.z()).unwrap_or(false)
}

/// The sign-in WebView's cookie, read silently from CookieManager (no UI).
pub fn read_ytm_cookie() -> Option<String> {
    with_activity("readYtCookie", |env, act| {
        let o = env.call_method(act, "readYtCookie", "()Ljava/lang/String;", &[])?.l()?;
        if o.is_null() {
            return Ok(None);
        }
        let s: String = env.get_string(&jni::objects::JString::from(o))?.into();
        Ok(Some(s))
    })
    .flatten()
}

/// Put the app's (rotated) cookie back into the sign-in WebView's CookieManager.
pub fn sync_ytm_cookie(cookie: &str) {
    let _ = with_activity("syncYtCookie", |env, act| {
        let s = env.new_string(cookie)?;
        env.call_method(act, "syncYtCookie", "(Ljava/lang/String;)V", &[JValue::Object(&s)]).map(|_| ())
    });
}

/// Forget the sign-in WebView's cookies.
pub fn clear_ytm_login() {
    let _ = with_activity("clearYtLogin", |env, act| env.call_method(act, "clearYtLogin", "()V", &[]).map(|_| ()));
}
