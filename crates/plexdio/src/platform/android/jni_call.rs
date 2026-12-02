//! Calls into `MainActivity` (android/app/src/main/java/com/kruxsys/plexdio/MainActivity.java)
//! over JNI. The activity is reached through `ndk_context` (set up by android-activity), and its
//! own methods are called so app classes resolve without class-loader trouble.

use jni::objects::{JObject, JValue};
use jni::{JNIEnv, JavaVM};

/// Run `f` with a JNI environment for this thread and the activity. Java exceptions are logged
/// and cleared; any failure gives `None`.
fn with_activity<R>(what: &str, f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
    let ctx = ndk_context::android_context();
    // SAFETY: android-activity stores the process's JavaVM and a global reference to the
    // activity in ndk_context; both stay valid while the app runs.
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let r = f(&mut env, &activity);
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

/// Send the app to the background (Back at the root): playback continues.
pub fn move_task_to_back() {
    with_activity("moveTaskToBack", |env, act| env.call_method(act, "moveToBack", "()V", &[]).map(|_| ()));
}
