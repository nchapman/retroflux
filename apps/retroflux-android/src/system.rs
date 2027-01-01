//! Calls into MainActivity. Its methods return at once; answers are read when
//! the activity resumes.
use std::path::PathBuf;

use android_activity::AndroidApp;
use jni::errors::Result;
use jni::objects::{JObject, JString};
use jni::refs::Global;
use jni::{Env, JavaVM, jni_sig, jni_str};

fn with<T>(
    app: &AndroidApp,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> Result<T>,
) -> Option<T> {
    // android-activity initializes the VM before android_main. The attachment
    // scopes local references and catches and clears exceptions.
    JavaVM::singleton()
        .ok()?
        .attach_current_thread(|env| {
            let raw = app.activity_as_ptr() as jni::sys::jobject;
            #[allow(unsafe_code)]
            // SAFETY: AndroidApp owns this global reference throughout the borrow.
            let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
            call(env, activity.as_ref())
        })
        .map_err(|error: jni::errors::Error| eprintln!("Retroflux: system call: {error}"))
        .ok()
}

macro_rules! text {
    ($app:expr, $name:literal) => {
        with($app, |env, activity| {
            let value = env
                .call_method(
                    activity,
                    jni_str!($name),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if value.is_null() {
                return Ok(None);
            }
            let value = env.cast_local::<JString>(value)?;
            Ok(Some(value.try_to_string(env)?))
        })
        .flatten()
    };
}

macro_rules! flag {
    ($app:expr, $name:literal) => {
        with($app, |env, activity| {
            env.call_method(activity, jni_str!($name), jni_sig!("()Z"), &[])?
                .z()
        })
        .unwrap_or(false)
    };
}

macro_rules! show {
    ($app:expr, $name:literal) => {
        with($app, |env, activity| {
            env.call_method(activity, jni_str!($name), jni_sig!("()V"), &[])?
                .v()
        })
        .is_some()
    };
}

pub fn open_source(app: &AndroidApp, url: &str) {
    with(app, |env, activity| {
        let url = env.new_string(url)?;
        env.call_method(
            activity,
            jni_str!("openSource"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[(&url).into()],
        )?
        .v()
    });
}

pub fn ui_base(app: &AndroidApp) -> Option<String> {
    text!(app, "uiBase")
}

pub fn shared_storage(app: &AndroidApp) -> Option<PathBuf> {
    text!(app, "sharedStorage").map(PathBuf::from)
}

pub fn has_storage_access(app: &AndroidApp) -> bool {
    flag!(app, "hasStorageAccess")
}

/// False if the request never reached the system.
pub fn request_storage_access(app: &AndroidApp) -> bool {
    show!(app, "requestStorageAccess")
}

/// False if this device can't show a picker.
pub fn choose_folder(app: &AndroidApp) -> bool {
    flag!(app, "hasFolderPicker") && show!(app, "chooseFolder")
}

/// True from opening the picker until its answer is read, even if Android
/// recreated the activity or the process in between.
pub fn is_choosing(app: &AndroidApp) -> bool {
    flag!(app, "isChoosing")
}

/// The picker's unread answer, if it has closed since the last call.
pub fn take_folder(app: &AndroidApp) -> Option<String> {
    text!(app, "takeFolder")
}
