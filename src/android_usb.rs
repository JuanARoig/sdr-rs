//! UsbActivity returns either a negative status or a fresh, caller-owned descriptor.
//! Keep the dialog asynchronous so Android can suspend and resume the activity.
use anyhow::{Result, bail};

#[derive(Debug, PartialEq)]
enum Reply {
    Waiting,
    Granted(i32),
}

fn decode(status: i32) -> Result<Reply> {
    match status {
        0.. => Ok(Reply::Granted(status)),
        -1 => Ok(Reply::Waiting),
        -2 => bail!("USB host unavailable on this Android device"),
        -3 => bail!("USB receiver not found. Check USB host mode, cable and device index."),
        -4 => bail!("USB permission denied. Press Start to retry."),
        -5 => bail!("USB receiver disconnected. Reconnect and press Start."),
        _ => bail!("Could not open USB receiver. Check the connection and close other radio apps."),
    }
}

#[cfg(target_os = "android")]
pub use bridge::Background;
#[cfg(target_os = "android")]
pub(crate) use bridge::{Access, create_wav, current_folder, set_folder};

#[derive(Debug, PartialEq)]
pub(crate) enum Media {
    Stop,
    Idle,
    Audio(bool),
}
pub(crate) fn media(status: i32) -> Media {
    match status {
        1 => Media::Idle,
        2 => Media::Audio(false),
        3 => Media::Audio(true),
        _ => Media::Stop,
    }
}
#[test]
fn notifications_stop_for_stale_or_failed_sessions() {
    assert_eq!(media(1), Media::Idle);
    assert_eq!(media(2), Media::Audio(false));
    assert_eq!(media(3), Media::Audio(true));
    for status in [-1, 0, 4] {
        assert_eq!(media(status), Media::Stop);
    }
}

#[cfg(target_os = "android")]
mod bridge {
    use super::*;
    use android_activity::AndroidApp;
    use jni::{JValue, jni_sig, jni_str, objects::JObject, refs::Global, vm::JavaVM};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::time::{Duration, Instant};

    thread_local! {
        // Bound to this receiver thread. A session has a single destination.
        static FOLDER: std::cell::RefCell<Option<(Access, std::path::PathBuf)>> =
            const { std::cell::RefCell::new(None) };
    }
    pub(crate) fn current_folder() -> Option<(Access, std::path::PathBuf)> {
        FOLDER.with_borrow(|f| {
            f.as_ref()
                .map(|(api, dir)| (Access::new(api.activity.clone()), dir.clone()))
        })
    }
    pub(crate) fn set_folder(dest: Option<(Access, std::path::PathBuf)>) {
        FOLDER.with_borrow_mut(|f| *f = dest);
    }
    pub(crate) fn create_wav(path: &std::path::Path) -> Result<std::fs::File> {
        FOLDER.with_borrow(|dest| {
            if let Some((api, dir)) = dest
                && path.parent() == Some(dir.as_path())
            {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(|| anyhow::anyhow!("Invalid WAV filename"))?;
                let fd = JavaVM::singleton()?.attach_current_thread(|env| -> Result<i32> {
                    let raw = api.activity.activity_as_ptr() as jni::sys::jobject;
                    // SAFETY: Access holds the activity for this call.
                    let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
                    let value = env.new_string(name)?;
                    let result = env.call_method(
                        activity,
                        jni_str!("newWav"),
                        jni_sig!((java.lang.String) -> int),
                        &[JValue::Object(&value)],
                    );
                    if env.exception_check() {
                        env.exception_clear();
                        bail!("Android file provider unavailable");
                    }
                    Ok(result?.i()?)
                })?;
                if fd < 0 {
                    bail!("Cannot create WAV. Choose a writable local folder in Recorder.")
                }
                // SAFETY: newWav detaches one fresh descriptor and transfers ownership here.
                return Ok(unsafe { std::fs::File::from_raw_fd(fd) });
            }
            Ok(std::fs::File::create_new(path)?)
        })
    }
    pub struct Access {
        activity: AndroidApp,
        pending: Option<Instant>,
    }

    pub struct Background {
        api: Access,
        token: i32,
        last: Instant,
    }
    impl Background {
        pub(crate) fn poll(&mut self) -> Media {
            if self.last.elapsed() < Duration::from_millis(120) {
                return Media::Idle;
            }
            self.last = Instant::now();
            media(self.api.media_call(2, self.token).unwrap_or(0))
        }
        pub(crate) fn audio(&self, on: bool) {
            let _ = self.api.media_call(if on { 6 } else { 5 }, self.token);
        }
    }
    impl Drop for Background {
        fn drop(&mut self) {
            let _ = self.api.media_call(3, self.token);
        }
    }
    impl Access {
        pub(crate) fn request_notifications(&self) -> Result<i32> {
            self.media_call(4, 0)
        }
        pub(crate) fn foreground(&self, audio: bool, usb: bool) -> Result<Background> {
            let token = self.media_call(1, i32::from(audio) + 2 * i32::from(usb))?;
            if token == -1 {
                bail!("Allow notifications in Android settings for background reception");
            }
            if token <= 0 {
                bail!("Background reception requires USB or audio playback");
            }
            Ok(Background {
                api: Access::new(self.activity.clone()),
                token,
                last: Instant::now(),
            })
        }
        fn media_call(&self, op: i32, value: i32) -> Result<i32> {
            JavaVM::singleton()?.attach_current_thread(|env| -> Result<i32> {
                let raw = self.activity.activity_as_ptr() as jni::sys::jobject;
                // SAFETY: AndroidApp owns the activity reference during this call.
                let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
                let result = env.call_method(
                    activity,
                    jni_str!("mediaStep"),
                    jni_sig!((int,int) -> int),
                    &[JValue::Int(op), JValue::Int(value)],
                );
                if env.exception_check() {
                    env.exception_clear();
                    bail!("Background service unavailable");
                }
                Ok(result?.i()?)
            })
        }
        pub(crate) fn folder(&self, path: &str) -> Option<(Self, std::path::PathBuf)> {
            self.documents(95)
                .ok()
                .filter(|s| !s.is_empty())
                .map(|_| (Self::new(self.activity.clone()), path.into()))
        }
        pub(crate) fn documents(&self, op: i32) -> Result<String> {
            JavaVM::singleton()?.attach_current_thread(|env| -> Result<String> {
                let raw = self.activity.activity_as_ptr() as jni::sys::jobject;
                // SAFETY: AndroidApp owns the activity reference during this call.
                let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
                let result = env.call_method(
                    activity,
                    jni_str!("documents"),
                    jni_sig!((int) -> java.lang.String),
                    &[JValue::Int(op)],
                );
                if env.exception_check() {
                    env.exception_clear();
                    bail!("Android file picker unavailable");
                }
                Ok(jni::objects::JString::cast_local(env, result?.l()?)?.try_to_string(env)?)
            })
        }

        pub(crate) fn new(activity: AndroidApp) -> Self {
            Self {
                activity,
                pending: None,
            }
        }

        pub(crate) fn waiting(&self) -> bool {
            self.pending.is_some()
        }

        fn call(&self, command: i32, family: i32) -> Result<i32> {
            JavaVM::singleton()?.attach_current_thread(|env| -> Result<i32> {
                let raw = self.activity.activity_as_ptr() as jni::sys::jobject;
                // SAFETY: AndroidApp owns the global ref for the lifetime of this call.
                let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
                let reply = env.call_method(
                    activity,
                    jni_str!("usbStep"),
                    jni_sig!((int,int) -> int),
                    &[JValue::Int(command), JValue::Int(family)],
                );
                if env.exception_check() {
                    env.exception_clear();
                    bail!("Android USB service failed")
                }
                Ok(reply?.i()?)
            })
        }

        pub(crate) fn devices(&self, family: i32) -> Result<Vec<String>> {
            JavaVM::singleton()?.attach_current_thread(|env| -> Result<Vec<String>> {
                let raw = self.activity.activity_as_ptr() as jni::sys::jobject;
                // SAFETY: AndroidApp retains the activity during this call.
                let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
                let reply = env.call_method(
                    activity,
                    jni_str!("usbNames"),
                    jni_sig!((int) -> java.lang.String),
                    &[JValue::Int(family)],
                );
                if env.exception_check() {
                    env.exception_clear();
                    bail!("USB discovery failed");
                }
                let names = jni::objects::JString::cast_local(env, reply?.l()?)?;
                Ok(serde_json::from_str(&names.try_to_string(env)?)?)
            })
        }
        pub(crate) fn cancel(&mut self) {
            if self.pending.take().is_some() {
                let _ = self.call(-2, 0);
            }
        }

        pub(crate) fn step(&mut self, index: usize, family: i32) -> Result<Option<OwnedFd>> {
            let command = if let Some(started) = self.pending {
                if started.elapsed() >= Duration::from_secs(60) {
                    self.cancel();
                    bail!("USB permission timed out. Press Start to retry.")
                }
                -1
            } else {
                i32::try_from(index)?
            };
            let status = self.call(command, family);
            match status.and_then(decode) {
                Ok(Reply::Waiting) => {
                    self.pending.get_or_insert_with(Instant::now);
                    Ok(None)
                }
                Ok(Reply::Granted(fd)) => {
                    self.pending = None;
                    // SAFETY: usbStep transfers a unique dup via detachFd exactly once.
                    Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) }))
                }
                Err(e) => {
                    self.cancel();
                    Err(e)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nonnegative_replies_transfer_ownership() {
        for n in [0, 1, 128, i32::MAX] {
            assert_eq!(decode(n).unwrap(), Reply::Granted(n));
        }
        assert_eq!(decode(-1).unwrap(), Reply::Waiting);
        for n in [-2, -3, -4, -5, -6, -7, i32::MIN] {
            assert!(decode(n).is_err());
        }
    }
}
