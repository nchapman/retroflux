fn millihertz(hz: f32) -> Option<u32> {
    let rate = (hz * 1000.0).round();
    (1.0..u32::MAX as f32)
        .contains(&rate)
        .then_some(rate as u32)
}

#[cfg(target_os = "android")]
pub fn display_rate(app: &android_activity::AndroidApp) -> Option<u32> {
    use jni::{JavaVM, jni_sig, jni_str, objects::JObject, refs::Global};

    // android-activity initializes the VM before android_main. The attachment
    // scopes local references and catches and clears exceptions from the query.
    JavaVM::singleton()
        .ok()?
        .attach_current_thread(|env| -> jni::errors::Result<f32> {
            let raw = app.activity_as_ptr() as jni::sys::jobject;
            #[allow(unsafe_code)]
            // SAFETY: AndroidApp owns this global reference throughout the borrow.
            let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
            // Activity.getDisplay() requires API 30; WindowManager works on 26.
            let manager = env
                .call_method(
                    activity,
                    jni_str!("getWindowManager"),
                    jni_sig!("()Landroid/view/WindowManager;"),
                    &[],
                )?
                .l()?;
            let display = env
                .call_method(
                    manager,
                    jni_str!("getDefaultDisplay"),
                    jni_sig!("()Landroid/view/Display;"),
                    &[],
                )?
                .l()?;
            env.call_method(display, jni_str!("getRefreshRate"), jni_sig!("()F"), &[])?
                .f()
        })
        .ok()
        .and_then(millihertz)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_fractional_refresh_and_rejects_unavailable_rates() {
        assert_eq!(millihertz(59.93994), Some(59_940));
        assert_eq!(millihertz(120.0), Some(120_000));
        for hz in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::MAX] {
            assert_eq!(millihertz(hz), None);
        }
    }
}
