//! Hamlib rigctld server and external dial follower.
use crate::{
    dsp::Mode,
    engine::{Tuning, select_frequency},
};
use anyhow::Result;
use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
};

#[derive(Default)]
struct Locks {
    freq: bool,
    center: bool,
    mode: bool,
    power: bool,
}
impl Locks {
    fn denies(&self, cmd: &str) -> bool {
        match cmd.split_whitespace().next().unwrap_or("") {
            "F" | "\\set_freq" => self.freq,
            "M" | "\\set_mode" | "N" | "\\set_ts" => self.mode && !cmd.ends_with(" ?"),
            "\\start" | "\\stop" | "\\set_powerstat" => self.power,
            _ => false,
        }
    }
}
pub(crate) enum Target<'a> {
    Wave(&'a mut crate::sink::Recorders),
    Meteor(Option<&'a mut crate::decoder::Decoder>),
}
impl<'a> Target<'a> {
    pub fn select(
        rec: &'a mut crate::sink::Recorders,
        index: Option<usize>,
        decoders: &'a mut [(usize, crate::decoder::Decoder)],
    ) -> Self {
        match index {
            None => Self::Wave(rec),
            Some(id) => Self::Meteor(decoders.iter_mut().find(|(i, _)| *i == id).map(|(_, d)| d)),
        }
    }
    fn stop(&mut self, rate: u32) -> Result<()> {
        match self {
            Self::Wave(rec) => rec.set(Default::default(), rate),
            Self::Meteor(Some(d)) => d.control(crate::decoder::LiveControl::Meteor(None)),
            Self::Meteor(None) => anyhow::bail!("Meteor decoder unavailable"),
        }
    }
}
pub struct Rig {
    record_iq: bool,
    record_audio: bool,
    locks: Locks,
    listener: TcpListener,
    client: Option<TcpStream>,
    input: Vec<u8>,
    selected: usize,
    initial: usize,
    remote_file: bool,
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
            locks: Locks::default(),
            client: None,
            input: vec![],
            selected: 0,
            initial: 0,
            remote_file: false,
            record_iq: false,
            record_audio: true,
        }))
    }
    pub fn select(&mut self, vfo: usize) {
        self.initial = vfo.saturating_sub(1);
        self.selected = self.initial;
    }
    pub fn permissions(&mut self, o: &crate::options::Options) {
        self.select(o.rig_vfo);
        let job = o
            .rig_recorder
            .checked_sub(1)
            .and_then(|i| o.recorders.get(i));
        self.record_iq = job.is_some_and(|j| !j.iq.is_empty());
        self.record_audio = !self.record_iq || job.is_some_and(|j| !j.audio.is_empty());
        self.idle_permissions(o);
    }
    pub fn idle_permissions(&mut self, o: &crate::options::Options) {
        if self.initial != o.rig_vfo.saturating_sub(1) {
            self.select(o.rig_vfo);
        }
        self.locks = Locks {
            freq: o.rig_lock_frequency,
            center: o.rig_lock_center,
            mode: o.rig_lock_mode,
            power: o.rig_lock_power,
        };
    }
    pub fn poll(
        &mut self,
        t: &mut Tuning,
        rate: u32,
        can_tune: bool,
        mut recorder: Target<'_>,
        dir: &str,
        paused: &mut bool,
    ) -> bool {
        if self.selected >= t.vfos.len() {
            self.selected = 0;
        }
        if self.client.is_none()
            && let Ok((client, _)) = self.listener.accept()
            && client.set_nonblocking(true).is_ok()
        {
            self.client = Some(client);
            self.selected = if self.initial < t.vfos.len() {
                self.initial
            } else {
                0
            };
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
                self.disconnect(recorder, rate);
                return false;
            }
        };
        let before = t.clone();
        self.input.extend_from_slice(&buf[..n]);
        while let Some(pos) = self.input.iter().position(|&b| b == b'\n') {
            let line: Vec<_> = self.input.drain(..=pos).collect();
            let request = String::from_utf8_lossy(&line);
            let cmd = request.trim();
            let report = |ok| {
                if ok {
                    "RPRT 0\n".to_owned()
                } else {
                    "RPRT -1\n".to_owned()
                }
            };
            let reply = match cmd {
                _ if self.locks.denies(cmd) => report(false),
                "M ?" | "\\set_mode ?" => "FM WFM AM USB LSB DSB CW RAW\n".into(),
                "V ?" | "\\set_vfo ?" => {
                    let names = (0..t.vfos.len())
                        .map(|i| answer("v", t, rate, false, i).trim().to_owned())
                        .collect::<Vec<_>>();
                    format!("{}\n", names.join(" "))
                }
                "\\set_powerstat 1" | "\\set_powerstat 0" => {
                    *paused = cmd.ends_with('0');
                    report(true)
                }
                "s" | "\\get_split_vfo" => {
                    format!("0\n{}", answer("v", t, rate, false, self.selected))
                }
                "t" | "\\get_ptt" => "0\n".into(),
                "_" | "\\get_info" => format!("sdr-rs {}\n", env!("CARGO_PKG_VERSION")),
                "n" | "\\get_ts" => format!("{}\n", t.vfos[self.selected].snap_hz),
                _ if cmd.starts_with("N ") || cmd.starts_with("\\set_ts ") => {
                    if let Some(step @ 0..=1_000_000) =
                        cmd.split_whitespace().nth(1).and_then(|n| n.parse().ok())
                    {
                        t.vfos[self.selected].snap_hz = step;
                        report(true)
                    } else {
                        report(false)
                    }
                }

                "\\get_powerstat" => format!("{}\n", u8::from(!*paused)),
                "\\start" | "\\stop" => {
                    *paused = cmd == "\\stop";
                    report(true)
                }
                "\\chk_vfo" => "0\n".into(),
                "\\get_lock_mode" => format!("{}\nRPRT 0\n", u8::from(self.locks.mode)),
                "AOS" | "\\recorder_start" if !dir.is_empty() && !self.remote_file => {
                    let now = chrono::Utc::now().format("%Y%m%d-%H%M%S-%f").to_string();
                    let folder = std::path::Path::new(dir);
                    let paths = crate::sink::Paths {
                        audio: self
                            .record_audio
                            .then(|| folder.join(format!("rig-{now}.wav"))),
                        iq: self
                            .record_iq
                            .then(|| folder.join(format!("rig-iq-{now}.wav"))),
                    };
                    self.remote_file = match &mut recorder {
                        Target::Wave(r) => !r.active() && r.set(paths, rate).is_ok(),
                        Target::Meteor(Some(d)) => d
                            .control(crate::decoder::LiveControl::Meteor(Some(
                                folder.join(format!("meteor-{now}.s")),
                            )))
                            .is_ok(),
                        Target::Meteor(None) => false,
                    };
                    report(self.remote_file)
                }
                "LOS" | "\\recorder_stop" if self.remote_file => {
                    self.remote_file = false;
                    report(recorder.stop(rate).is_ok())
                }
                _ if cmd.starts_with("V ") || cmd.starts_with("\\set_vfo ") => {
                    let idx = match cmd.split_whitespace().nth(1).unwrap_or("") {
                        "VFOA" | "Main" | "VFO" => Some(0),
                        "VFOB" | "Sub" => Some(1),
                        s => s
                            .strip_prefix("VFO")
                            .and_then(|n| n.parse::<usize>().ok())
                            .and_then(|v| v.checked_sub(1)),
                    };
                    if let Some(i) = idx.filter(|&i| i < t.vfos.len()) {
                        self.selected = i;
                        report(true)
                    } else {
                        report(false)
                    }
                }
                _ => answer(cmd, t, rate, can_tune && !self.locks.center, self.selected),
            };
            if matches!(cmd, "q" | "\\quit") || c.write_all(reply.as_bytes()).is_err() {
                self.disconnect(recorder, rate);
                return before != *t;
            }
        }
        if self.input.len() > 1024 {
            self.disconnect(recorder, rate);
        }
        before != *t
    }
    pub(crate) fn disconnect(&mut self, mut recorder: Target<'_>, rate: u32) {
        self.client = None;
        self.input.clear();
        if std::mem::take(&mut self.remote_file) {
            let _ = recorder.stop(rate);
        }
    }
}
// Hamlib NET rigctl opens with get_powerstat, chk_vfo and dump_state.
// Revision 0 has two terminated range lists and twelve fixed capability lines.
fn dump_state(t: &Tuning, rate: u32, can_tune: bool) -> String {
    use std::fmt::Write;
    let (lo, hi) = if can_tune {
        (0, 10_000_000_000u64)
    } else {
        (
            t.center.saturating_sub(u64::from(rate / 2)),
            t.center.saturating_add(u64::from(rate / 2)),
        )
    };
    let mask = if t.vfos.len() > 1 { 3 } else { 1 };
    let modes = [
        (1, Mode::AM),
        (2, Mode::CW),
        (4, Mode::USB),
        (8, Mode::LSB),
        (32, Mode::NFM),
        (64, Mode::WFM),
        (1 << 19, Mode::DSB),
    ];
    let bits = modes.iter().fold(0, |m, (bit, _)| m | bit);
    let mut s = format!("0\n2\n1\n{lo} {hi} 0x{bits:x} -1 -1 0x{mask:x} 0x0\n");
    s.push_str("0 0 0 0 0 0 0\n0 0 0 0 0 0 0\n");
    writeln!(&mut s, "0x{bits:x} 1\n0 0").unwrap();
    for (bit, mode) in modes {
        writeln!(&mut s, "0x{bit:x} {}", mode.bandwidth()).unwrap();
    }
    s.push_str("0 0\n");
    s.push_str(&"0\n".repeat(12));
    s
}
#[test]
fn hamlib_state_describes_rx_only() {
    let mut t = Tuning::default();
    let s = dump_state(&t, 48000, false);
    let lines = s.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 28);
    assert_eq!(lines[3], "99976000 100024000 0x8006f -1 -1 0x1 0x0");
    assert_eq!(lines[5], "0 0 0 0 0 0 0");
    t.vfos.push(Default::default());
    assert!(
        dump_state(&t, 48000, true)
            .lines()
            .nth(3)
            .unwrap()
            .ends_with("0x3 0x0")
    );
}

// Hamlib formats frequency as decimal Hz. Round once, without converting the
// integer part through floating point or accepting NaN, infinity or exponents.
fn frequency(s: &str) -> Option<u64> {
    let Some((integer, fraction)) = s.split_once('.') else {
        return s.parse().ok();
    };
    if fraction.is_empty() || !fraction.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    integer
        .parse::<u64>()
        .ok()?
        .checked_add(u64::from(fraction.as_bytes()[0] >= b'5'))
}
#[test]
fn netrigctl_decimal_hz() {
    for (s, hz) in [
        ("99900000.000000", 99900000),
        ("42.50", 43),
        ("0.499", 0),
        ("42", 42),
    ] {
        assert_eq!(frequency(s), Some(hz));
    }
    for s in ["-1", "NaN", "1e9", "1..1", "2.", "18446744073709551615.5"] {
        assert_eq!(frequency(s), None);
    }
}

fn answer(request: &str, t: &mut Tuning, rate: u32, can_tune: bool, index: usize) -> String {
    let mut args = request.split_whitespace();
    match args.next() {
        Some("\\dump_state") => return dump_state(t, rate, can_tune),
        Some("f" | "\\get_freq") => {
            return format!(
                "{}\n",
                t.center.saturating_add_signed(t.vfos[index].offset as i64)
            );
        }
        Some("F" | "\\set_freq") => {
            if let Some(hz) = args.next().and_then(frequency)
                && select_frequency(t, index, hz, rate, can_tune)
            {
                return "RPRT 0\n".into();
            }
        }
        Some("m" | "\\get_mode") => {
            let v = &t.vfos[index];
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
                let old = t.vfos[index].clone();
                let hz = t.center.saturating_add_signed(old.offset.into());
                t.vfos[index].set_mode(found);
                if let Some(value) = args.next()
                    && !matches!(value, "0" | "-1")
                {
                    let Ok(bw) = value.parse::<u32>() else {
                        t.vfos[index] = old;
                        return "RPRT -1\n".into();
                    };
                    t.vfos[index].bandwidth = bw;
                }
                if !(found.min_bandwidth()..=found.max_bandwidth())
                    .contains(&t.vfos[index].bandwidth)
                {
                    t.vfos[index] = old;
                    return "RPRT -1\n".into();
                }
                t.vfos[index].sync_raw_width();
                if select_frequency(t, index, hz, rate, can_tune) {
                    return "RPRT 0\n".into();
                }
                t.vfos[index] = old;
            }
        }
        Some("v" | "\\get_vfo") => {
            return match index {
                0 => "VFOA\n".into(),
                1 => "VFOB\n".into(),
                _ => format!("VFO{}\n", index + 1),
            };
        }
        _ => {}
    }
    "RPRT -1\n".into()
}

#[test]
fn separate_locks() {
    let l = Locks {
        freq: true,
        power: true,
        ..Default::default()
    };
    assert!(l.denies("F 1") && l.denies("\\set_freq 100000") && l.denies("\\start"));
    assert!(!l.denies("M USB 2300") && !l.denies("f"));
}
#[test]
fn tune_inside_band() {
    let mut t = Tuning::default();
    assert_eq!(answer("F 100005000", &mut t, 48000, false, 0), "RPRT 0\n");
    assert_eq!(answer("f", &mut t, 48000, false, 0), "100005000\n");
    assert_eq!(answer("F 105000000", &mut t, 48000, false, 0), "RPRT -1\n");
    assert_eq!(answer("M USB 2300", &mut t, 48000, false, 0), "RPRT 0\n");
    assert_eq!(answer("m", &mut t, 48000, false, 0), "USB\n2300\n");
}
impl Rig {
    pub fn detach_recorder(&mut self) {
        self.remote_file = false;
    }
}
/// A single outstanding dial change. Network waits stay off the sample thread.
pub(crate) struct Follower {
    state: std::sync::Arc<std::sync::Mutex<Dial>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
#[derive(Default)]
struct Dial {
    write: Option<u64>,
    read: Option<u64>,
    error: Option<String>,
    stop: bool,
}
impl Follower {
    pub fn new(address: &str) -> Result<Option<Self>> {
        if address.is_empty() {
            return Ok(None);
        }
        let mut stream = crate::source::connect(address)?;
        stream.set_read_timeout(Some(std::time::Duration::from_millis(500)))?;
        let state = std::sync::Arc::new(std::sync::Mutex::new(Dial::default()));
        let shared = state.clone();
        let thread = std::thread::spawn(move || {
            use std::io::BufRead;
            let run = || -> Result<()> {
                let mut input = std::io::BufReader::new(stream.try_clone()?);
                let mut prev = None;
                loop {
                    let write = {
                        let mut d = shared.lock().unwrap();
                        if d.stop {
                            return Ok(());
                        }
                        d.write.take()
                    };
                    let cmd = write.map_or_else(|| "f\n".to_string(), |f| format!("F {f}\n"));
                    stream.write_all(cmd.as_bytes())?;
                    let mut line = String::new();
                    input.by_ref().take(128).read_line(&mut line)?;
                    anyhow::ensure!(line.ends_with('\n'), "Invalid rigctld reply");
                    if let Some(w) = write {
                        anyhow::ensure!(line.trim() == "RPRT 0", "Rig rejected tuning");
                        prev = Some(w);
                    } else {
                        let hz = frequency(line.trim())
                            .ok_or_else(|| anyhow::anyhow!("Invalid rig frequency"))?;
                        let mut d = shared.lock().unwrap();
                        if d.write.is_none() && prev != Some(hz) {
                            d.read = Some(hz);
                        }
                        prev = Some(hz);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
            };
            let mut run = run;
            if let Err(e) = run() {
                shared.lock().unwrap().error = Some(e.to_string());
            }
        });
        Ok(Some(Self {
            state,
            thread: Some(thread),
        }))
    }
    pub fn tune(&self, freq: u64) {
        let mut d = self.state.lock().unwrap();
        d.write = Some(freq);
        d.read = None;
    }
    pub fn latest(&self) -> Result<Option<u64>> {
        let mut d = self.state.lock().unwrap();
        if let Some(e) = d.error.take() {
            anyhow::bail!("Rig client: {e}")
        }
        Ok(d.read.take())
    }
}
impl Drop for Follower {
    fn drop(&mut self) {
        self.state.lock().unwrap().stop = true;
        // A pending socket timeout must not block the receiver thread.
        if let Some(t) = self.thread.take()
            && t.is_finished()
        {
            let _ = t.join();
        }
    }
}
#[test]
fn remote_selection_and_recording() -> Result<()> {
    use crate::sink::Recorders;
    let dir = std::env::temp_dir().join(format!("sdr-rs-rig-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    let mut r = Rig::bind("127.0.0.1:0")?.unwrap();
    let mut socket = TcpStream::connect(r.listener.local_addr()?)?;
    socket.set_read_timeout(Some(std::time::Duration::from_secs(1)))?;
    let mut rec = Recorders::default();
    let mut t = Tuning::default();
    t.vfos.push(Default::default());
    let mut paused = false;
    for (cmd, expected, enabled, recording, stopped) in [
        (
            "\\get_lock_mode\nV VFOB\nv\nF 100005000.000000\nAOS\n",
            "0\nRPRT 0\nRPRT 0\nVFOB\nRPRT 0\nRPRT -1\n",
            false,
            false,
            false,
        ),
        ("AOS\n\\stop\n", "RPRT 0\nRPRT 0\n", true, true, true),
        ("\\get_powerstat\n", "0\n", true, false, true),
        (
            "LOS\n\\start\nV VFO9\n",
            "RPRT -1\nRPRT 0\nRPRT -1\n",
            true,
            false,
            false,
        ),
    ] {
        if cmd == "\\get_powerstat\n" {
            drop(socket);
            socket = TcpStream::connect(r.listener.local_addr()?)?;
            socket.set_read_timeout(Some(std::time::Duration::from_secs(1)))?;
        }
        socket.write_all(cmd.as_bytes())?;
        let mut buf = vec![0; expected.len()];
        for _ in 0..100 {
            r.poll(
                &mut t,
                48000,
                false,
                Target::Wave(&mut rec),
                if enabled { dir.to_str().unwrap() } else { "" },
                &mut paused,
            );
            socket.set_nonblocking(true)?;
            if socket.peek(&mut buf).is_ok_and(|n| n >= expected.len()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        socket.set_nonblocking(false)?;
        socket.read_exact(&mut buf)?;
        assert_eq!(buf, expected.as_bytes());
        assert_eq!((rec.active(), paused), (recording, stopped));
    }
    assert_eq!((t.vfos[0].offset, t.vfos[1].offset), (0, 5000));
    r.disconnect(Target::Wave(&mut rec), 48000);
    assert!(r.client.is_none());
    let paths = std::fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(paths.len(), 1);
    std::fs::remove_file(paths[0].path())?;
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn reject_unsupported_filters_before_retuning() {
    let mut t = Tuning::default();
    let before = t.clone();
    for cmd in ["M FM 50001", "M WFM 250001", "M CW 49", "M AM invalid"] {
        assert_eq!(answer(cmd, &mut t, 1024000, true, 0), "RPRT -1\n");
        assert_eq!(t, before);
    }
    assert_eq!(answer("M WFM 250000", &mut t, 1024000, true, 0), "RPRT 0\n");
    assert_eq!(t.vfos[0].bandwidth, 250000);
}
