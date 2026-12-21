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
pub(crate) use bridge::Access;

#[cfg(target_os = "android")]
mod bridge {
    use super::*;
    use android_activity::AndroidApp;
    use jni::{JValue, jni_sig, jni_str, objects::JObject, refs::Global, vm::JavaVM};
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::time::{Duration, Instant};

    pub(crate) struct Access {
        activity: AndroidApp,
        pending: Option<Instant>,
    }

    impl Access {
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
