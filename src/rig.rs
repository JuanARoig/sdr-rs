//! Small, nonblocking subset of Hamlib rigctld for the first receiver.
use crate::{
    dsp::Mode,
    engine::{Tuning, select_frequency},
};
use anyhow::Result;
use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
};

pub struct Rig {
    listener: TcpListener,
    client: Option<TcpStream>,
    input: Vec<u8>,
}
impl Rig {
    pub fn bind(addr: &str) -> Result<Option<Self>> {
        if addr.is_empty() {
            return Ok(None);
        }
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        Ok(Some(Self {
            listener,
            client: None,
            input: vec![],
        }))
    }
    pub fn poll(&mut self, t: &mut Tuning, rate: u32, can_tune: bool) -> bool {
        if self.client.is_none()
            && let Ok((client, _)) = self.listener.accept()
            && client.set_nonblocking(true).is_ok()
        {
            self.client = Some(client);
            self.input.clear();
        }
        let Some(c) = &mut self.client else {
            return false;
        };
        let mut buf = [0; 512];
        let n = match c.read(&mut buf) {
            Err(e) if e.kind() == ErrorKind::WouldBlock => return false,
            Ok(n) if n > 0 => n,
            _ => {
                self.client = None;
                return false;
            }
        };
        let before = t.clone();
        self.input.extend_from_slice(&buf[..n]);
        while let Some(pos) = self.input.iter().position(|&b| b == b'\n') {
            let line: Vec<_> = self.input.drain(..=pos).collect();
            let request = String::from_utf8_lossy(&line);
            if request.trim() == "q"
                || c.write_all(answer(request.trim(), t, rate, can_tune).as_bytes())
                    .is_err()
            {
                self.client = None;
                break;
            }
        }
        if self.input.len() > 1024 {
            self.client = None;
        }
        before != *t
    }
}
fn answer(request: &str, t: &mut Tuning, rate: u32, can_tune: bool) -> String {
    let mut args = request.split_whitespace();
    match args.next() {
        Some("f" | "\\get_freq") => {
            return format!(
                "{}\n",
                t.center.saturating_add_signed(t.vfos[0].offset as i64)
            );
        }
        Some("F" | "\\set_freq") => {
            if let Some(hz) = args.next().and_then(|s| s.parse().ok())
                && select_frequency(t, 0, hz, rate, can_tune)
            {
                return "RPRT 0\n".into();
            }
        }
        Some("m" | "\\get_mode") => {
            let v = &t.vfos[0];
            let mode = if v.mode == Mode::NFM {
                "FM".into()
            } else {
                format!("{:?}", v.mode)
            };
            return format!("{mode}\n{}\n", v.bandwidth);
        }
        Some("M" | "\\set_mode") => {
            let mode = args.next().unwrap_or_default();
            if let Some(found) = Mode::ALL
                .into_iter()
                .find(|m| format!("{m:?}") == mode || (*m == Mode::NFM && mode == "FM"))
            {
                t.vfos[0].set_mode(found);
                if let Some(bw) = args.next().and_then(|s| s.parse::<u32>().ok())
                    && (100..=350000).contains(&bw)
                {
                    t.vfos[0].bandwidth = bw;
                }
                return "RPRT 0\n".into();
            }
        }
        Some("v") => return "VFOA\n".into(),
        _ => {}
    }
    "RPRT -1\n".into()
}

#[test]
fn tune_inside_band() {
    let mut t = Tuning::default();
    assert_eq!(answer("F 100005000", &mut t, 48000, false), "RPRT 0\n");
    assert_eq!(answer("f", &mut t, 48000, false), "100005000\n");
    assert_eq!(answer("F 105000000", &mut t, 48000, false), "RPRT -1\n");
    assert_eq!(answer("M USB 2300", &mut t, 48000, false), "RPRT 0\n");
    assert_eq!(answer("m", &mut t, 48000, false), "USB\n2300\n");
}
