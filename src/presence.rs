//! Explicit opt-in. Only mode and channel count go to the local Discord app.
use anyhow::{Result, ensure};
use serde_json::json;
use std::{
    io::Write,
    sync::mpsc::{SyncSender, sync_channel},
};
pub struct Presence {
    tx: SyncSender<String>,
    last: String,
}
fn packet(op: u32, body: &serde_json::Value) -> Vec<u8> {
    let mut out = op.to_le_bytes().to_vec();
    let msg = body.to_string();
    out.extend((msg.len() as u32).to_le_bytes());
    out.extend(msg.as_bytes());
    out
}
#[cfg(unix)]
fn connect() -> Option<impl Write> {
    use std::os::unix::net::UnixStream;
    for name in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP", ""] {
        let dir = if name.is_empty() {
            "/tmp".into()
        } else if let Ok(d) = std::env::var(name) {
            d
        } else {
            continue;
        };
        for i in 0..10 {
            if let Ok(s) =
                UnixStream::connect(std::path::Path::new(&dir).join(format!("discord-ipc-{i}")))
            {
                s.set_write_timeout(Some(std::time::Duration::from_millis(250)))
                    .ok()?;
                return Some(s);
            }
        }
    }
    None
}
#[cfg(windows)]
fn connect() -> Option<impl Write> {
    (0..10).find_map(|i| {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\?\pipe\discord-ipc-{i}"))
            .ok()
    })
}
impl Presence {
    pub fn new(id: &str) -> Result<Option<Self>> {
        if id.is_empty() {
            return Ok(None);
        }
        ensure!(
            !cfg!(target_os = "android")
                && id.parse::<u64>().is_ok_and(|v| v > 0)
                && id.bytes().all(|b| b.is_ascii_digit()),
            "Enter a desktop Discord application ID"
        );
        let Some(mut ipc) = connect() else {
            eprintln!("Discord desktop client is unavailable");
            return Ok(None);
        };
        ipc.write_all(&packet(0, &json!({"v":1,"client_id":id})))?;
        let (tx, rx) = sync_channel::<String>(1);
        std::thread::spawn(move || {
            let mut n = 0u64;
            let mut send = |activity: serde_json::Value| {
                n += 1;
                ipc.write_all(&packet(1,&json!({"cmd":"SET_ACTIVITY","args":{"pid":std::process::id(),"activity":activity},"nonce":n.to_string()})))
            };
            for state in rx {
                if send(json!({"details":"Listening with sdr-rs","state":state})).is_err() {
                    return;
                }
            }
            let _ = send(serde_json::Value::Null);
        });
        Ok(Some(Self {
            tx,
            last: String::new(),
        }))
    }
    pub fn update(&mut self, tuning: &crate::engine::Tuning) {
        let msg = format!("{:?} · {} VFOs", tuning.vfos[0].mode, tuning.vfos.len());
        if msg != self.last && self.tx.try_send(msg.clone()).is_ok() {
            self.last = msg;
        }
    }
}
#[test]
fn byte_count() {
    let b = packet(1, &json!({"x":"é"}));
    assert_eq!(
        u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize,
        b.len() - 8
    );
}
