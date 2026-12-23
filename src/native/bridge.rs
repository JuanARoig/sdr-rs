//! Optional duplex adapter. The radio thread only performs nonblocking I/O.
//! Frames are tagged with a tuning generation to discard delayed samples.
use super::*;
use std::{
    collections::VecDeque,
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
};
const CAP: usize = 262144;
pub(super) const MAX_RETURNS: usize = 33;
// One socket per return keeps busy I/Q traffic out of the audio queues.
// Unnumbered audio destinations refer to successive VFOs, starting at 1.
pub(super) fn routes(mode: &str, channels: usize) -> Result<Vec<(usize, String)>> {
    if mode.trim().is_empty() {
        return Ok(vec![(0, String::new())]);
    }
    let mut slots = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    let mut n = 0;
    let mut routes = vec![];
    for s in mode.split(',').map(str::trim) {
        ensure!(routes.len() < MAX_RETURNS, "Too many return streams");
        if s == "iq" {
            ensure!(slots.insert(0), "Duplicate I/Q return");
            routes.push((0, s.to_owned()));
            continue;
        }
        let (key, name) = s
            .split_once('=')
            .context("Use iq, audio=Voice or audio2=Name")?;
        let index = key.strip_prefix("audio").context("Invalid return type")?;
        let id = if index.is_empty() {
            n += 1;
            n
        } else {
            index.parse::<usize>()?
        };
        ensure!(
            (1..=channels).contains(&id) && slots.insert(id),
            "Missing or duplicate audio VFO {id}"
        );
        ensure!(
            !name.trim().is_empty()
                && name.len() <= 256
                && !name.chars().any(char::is_control)
                && names.insert(name),
            "Empty or duplicate audio stream"
        );
        routes.push((id, format!("audio={name}")));
    }
    Ok(routes)
}
const AUDIO_PRIME: usize = 2400;
const IQ_PRIME: usize = 32768;
pub(crate) struct Bridge {
    pub(super) label: String,
    pub(super) mode: String,
    pub(super) disconnected: bool,
    listener: TcpListener,
    peer: Option<TcpStream>,
    tuning: Option<(u64, i32)>,
    generation: u32,
    sent: usize,
    command: [u8; 16],
    incoming: Vec<u8>,
    samples: VecDeque<[f32; 2]>,
    audio: bool,
    enabled: bool,
    primed: bool,
    last_frame: Option<std::time::Instant>,
}
impl Bridge {
    pub fn listen(slot: usize, mode: &str, child: &mut std::process::Command) -> Result<Self> {
        let mut stream = Self::bind(mode)?;
        let suffix = if slot == 0 {
            String::new()
        } else {
            format!("_{slot}")
        };
        stream.label = format!("sdr-rs bridge{suffix}");
        child
            .env(
                format!("SDR_RS_BRIDGE_PORT{suffix}"),
                stream.listener.local_addr()?.port().to_string(),
            )
            .env(format!("SDR_RS_BRIDGE_RETURN{suffix}"), mode);
        Ok(stream)
    }
    pub(super) fn live(dir: &std::path::Path, mode: &str) -> Result<Self> {
        let mut stream = Self::bind(mode)?;
        let port = stream.listener.local_addr()?.port();
        stream.label = format!("sdr-rs bridge@{port}");
        std::fs::write(dir.join(format!("route-{port}")), format!("{mode}\n"))?;
        Ok(stream)
    }
    fn bind(mode: &str) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let audio = mode
            .strip_prefix("audio=")
            .is_some_and(|s| !s.trim().is_empty());
        ensure!(
            mode.is_empty() || mode == "iq" || audio,
            "Use iq or audio=STREAM"
        );
        Ok(Self {
            label: String::new(),
            mode: mode.into(),
            disconnected: false,
            listener,
            peer: None,
            tuning: None,
            generation: 0,
            sent: 16,
            command: [0; 16],
            incoming: vec![],
            samples: VecDeque::new(),
            audio,
            enabled: !mode.is_empty(),
            primed: false,
            last_frame: None,
        })
    }
    pub(super) fn reassign(&mut self) {
        self.tuning = None;
        self.samples.clear();
        self.primed = false;
        self.last_frame = None;
        self.generation = self.generation.wrapping_add(1);
    }
    // Losing a single return must not bring down the module host or make
    // the recorder silently switch to local demodulation.
    pub fn advance(&mut self, hz: u64, offset: i32) -> Result<()> {
        if self.disconnected {
            return Ok(());
        }
        if let Err(e) = self.tick(hz, offset) {
            self.disconnected = true;
            self.reassign();
            self.peer = None;
            bail!(
                "Return {} disconnected ({e}). Reapply routes to reconnect.",
                self.mode
            );
        }
        Ok(())
    }
    pub fn tick(&mut self, hz: u64, offset: i32) -> Result<()> {
        if self.peer.is_none() {
            match self.listener.accept() {
                Ok((s, _)) => {
                    s.set_nonblocking(true)?;
                    s.set_nodelay(true)?;
                    self.peer = Some(s);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e.into()),
            }
        }
        if self.tuning != Some((hz, offset)) && self.sent == 16 {
            self.tuning = Some((hz, offset));
            self.generation = self.generation.wrapping_add(1);
            self.command[..8].copy_from_slice(&hz.to_le_bytes());
            self.command[8..12].copy_from_slice(&offset.to_le_bytes());
            self.command[12..].copy_from_slice(&self.generation.to_le_bytes());
            self.sent = 0;
            self.samples.clear();
            self.last_frame = None;
            self.primed = false;
        }
        let s = self.peer.as_mut().unwrap();
        if self.sent < 16 {
            match s.write(&self.command[self.sent..]) {
                Ok(0) => bail!("Bridge closed"),
                Ok(n) => self.sent += n,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            }
        }
        let mut buf = [0; 32768];
        for _ in 0..32 {
            match s.read(&mut buf) {
                Ok(0) => bail!("Bridge disconnected"),
                Ok(n) => self.incoming.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        self.parse()
    }
    fn parse(&mut self) -> Result<()> {
        let mut pos = 0;
        while self.incoming.len() - pos >= 8 {
            let data = &self.incoming[pos..];
            let tag = u32::from_le_bytes(data[..4].try_into()?);
            let count = u32::from_le_bytes(data[4..8].try_into()?) as usize;
            ensure!((1..=CAP).contains(&count), "Invalid bridge block");
            let end = 8 + count * 8;
            if data.len() < end {
                break;
            }
            if tag == self.generation && self.enabled {
                for pair in data[8..end].as_chunks::<8>().0 {
                    let a = f32::from_le_bytes(pair[..4].try_into()?);
                    let b = f32::from_le_bytes(pair[4..].try_into()?);
                    ensure!(a.abs() <= 16. && b.abs() <= 16., "Invalid bridge samples");
                    self.samples.push_back([a, b]);
                }
                self.last_frame = Some(std::time::Instant::now());
                let limit = if self.audio { 12000 } else { CAP };
                self.samples
                    .drain(..self.samples.len().saturating_sub(limit));
            }
            pos += end;
        }
        self.incoming.drain(..pos);
        Ok(())
    }
    fn available(&mut self, n: usize, audio: bool) -> bool {
        if !self.enabled || self.audio != audio || n == 0 {
            return false;
        }
        if self
            .last_frame
            .is_some_and(|t| t.elapsed() >= std::time::Duration::from_secs(1))
        {
            self.primed = false;
            self.samples.clear();
            self.last_frame = None;
        }
        if !self.primed {
            self.primed = self.samples.len() >= n.max(if audio { AUDIO_PRIME } else { IQ_PRIME });
        }
        if self.samples.len() < n {
            self.primed = false;
        }
        self.primed
    }
    pub fn buffering(&self) -> bool {
        self.enabled
            && (!self.primed
                || self
                    .last_frame
                    .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1)))
    }
    pub fn iq(&mut self, iq: &mut [C]) {
        if self.available(iq.len(), false) {
            let n = iq.len();
            for (x, [a, b]) in iq.iter_mut().zip(self.samples.drain(..n)) {
                *x = C::new(a, b);
            }
        }
    }
    pub fn audio(&mut self, out: &mut [[f32; 2]]) {
        if self.available(out.len(), true) {
            let n = out.len();
            for (x, y) in out.iter_mut().zip(self.samples.drain(..n)) {
                *x = y;
            }
        }
    }
}
#[test]
fn bridge_rejects_stale_and_partial_frames() -> Result<()> {
    let mut b = Bridge::listen(0, "audio=Voice", &mut std::process::Command::new("unused"))?;
    b.generation = 3;
    let frame = |tag: u32| {
        [
            tag.to_le_bytes(),
            1u32.to_le_bytes(),
            1f32.to_le_bytes(),
            (-0.5f32).to_le_bytes(),
        ]
        .concat()
    };
    b.incoming.extend(frame(2));
    b.incoming.extend(&frame(3)[..11]);
    b.parse()?;
    assert!(b.samples.is_empty());
    b.incoming.extend(&frame(3)[11..]);
    b.parse()?;
    assert_eq!(b.samples[0], [1., -0.5]);
    b.incoming
        .extend([3u32, u32::MAX].map(u32::to_le_bytes).concat());
    assert!(b.parse().is_err());
    Ok(())
}

#[test]
fn simultaneous_returns_are_independent() -> Result<()> {
    let map = routes("iq,audio=Voice,audio=Weather", 2)?;
    assert_eq!(
        map,
        [
            (0, "iq".into()),
            (1, "audio=Voice".into()),
            (2, "audio=Weather".into())
        ]
    );
    for bad in [
        "iq,iq",
        "audio=Voice,audio=Voice",
        "audio2=A,audio2=B",
        "audio3=B",
        "audio0=T",
        "audio=",
    ] {
        assert!(routes(bad, 2).is_err());
    }
    let mut child = std::process::Command::new("unused");
    let mut links = vec![];
    for (slot, (_, name)) in map.iter().enumerate() {
        let mut b = Bridge::listen(slot, name, &mut child)?;
        let mut peer = TcpStream::connect(b.listener.local_addr()?)?;
        let wait = Some(std::time::Duration::from_secs(2));
        peer.set_read_timeout(wait)?;
        peer.set_write_timeout(wait)?;
        // A completed connect need not be visible to nonblocking accept yet.
        for _ in 0..200 {
            b.tick(99900000, slot as i32 * 24000)?;
            if b.peer.is_some() && b.sent == 16 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let mut cmd = [0; 16];
        peer.read_exact(&mut cmd)?;
        assert_eq!(&cmd[8..12], &(slot as i32 * 24000).to_le_bytes());
        let mut bytes = [1u32, 2400].map(u32::to_le_bytes).concat();
        bytes.extend((slot as f32).to_le_bytes().repeat(4800));
        peer.write_all(&bytes)?;
        links.push((b, peer));
    }
    for (slot, (b, _)) in links.iter_mut().enumerate().skip(1) {
        for _ in 0..100 {
            b.tick(99900000, slot as i32 * 24000)?;
            if b.primed || b.samples.len() >= 2400 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(b.buffering());
        let mut out = [[0.; 2]; 16];
        b.audio(&mut out);
        assert_eq!(out, [[slot as f32; 2]; 16]);
        assert!(!b.buffering());
        let mut dry = vec![[0.25; 2]; 2400];
        b.audio(&mut dry);
        assert!(b.buffering());
        assert_eq!(dry, vec![[0.25; 2]; 2400]);
    }
    links[1].0.tick(99900000, 0)?;
    assert!(links[1].0.samples.is_empty());
    assert!(!links[2].0.samples.is_empty());
    Ok(())
}

#[test]
fn stale_return_is_not_recordable() -> Result<()> {
    let mut bridge = Bridge::listen(0, "audio=Radio", &mut std::process::Command::new("unused"))?;
    bridge.samples.resize(4800, [0.8; 2]);
    bridge.primed = true;
    bridge.last_frame = Some(std::time::Instant::now() - std::time::Duration::from_secs(2));
    assert!(bridge.buffering());
    let mut out = [[0.1; 2]; 32];
    bridge.audio(&mut out);
    assert!(bridge.samples.is_empty() && out == [[0.1; 2]; 32]);
    Ok(())
}

#[cfg(feature = "gui")]
pub(crate) fn impact(old: &str, next: &str, channels: usize) -> Result<String> {
    let before = routes(old, channels)?;
    let after = routes(next, channels)?;
    if before.contains(&(0, "iq".into())) != after.contains(&(0, "iq".into())) {
        return Ok("Changing the I/Q source affects all channels and recordings. Newly connected streams wait for samples.".into());
    }
    let mut changed = Vec::new();
    for row in before.iter().chain(&after) {
        if row.0 != 0 && !(before.contains(row) && after.contains(row)) && !changed.contains(&row.0)
        {
            changed.push(row.0);
        }
    }
    changed.sort_unstable();
    if changed.is_empty() {
        return Ok("All current stream assignments are unchanged.".into());
    }
    Ok(format!(
        "Audio changes on VFOs {}. Missing audio is silent while buffering. Other channels continue. I/Q capture continues.",
        changed
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    ))
}
#[cfg(feature = "gui")]
#[test]
fn route_preview_identifies_only_changed_channels() {
    let msg = impact("audio=A,audio2=B", "audio3=A,audio2=B", 3).unwrap();
    assert!(msg.contains("1, 3") && !msg.contains("2"));
    assert!(impact("", "iq", 2).unwrap().contains("all channels"));
    assert!(impact("", "audio=A,audio=A", 2).is_err());
}

#[test]
fn route_capacity_and_reassignment() -> Result<()> {
    let mut list = vec!["iq".to_string()];
    list.extend((1..=32).map(|i| format!("audio{i}=Name{i}")));
    assert_eq!(routes(&list.join(","), 32)?.len(), MAX_RETURNS);
    list.push("audio33=extra".into());
    assert!(routes(&list.join(","), 33).is_err());
    let mut a = Bridge::bind("audio=A")?;
    let mut b = Bridge::bind("audio=B")?;
    for q in [&mut a, &mut b] {
        q.primed = true;
        q.last_frame = Some(std::time::Instant::now());
        q.samples.push_back([0.25, 0.25]);
        q.tuning = Some((99900000, 0));
    }
    a.reassign();
    assert!(a.buffering() && a.samples.is_empty() && a.tuning.is_none());
    assert!(!b.buffering() && b.samples.len() == 1);
    Ok(())
}
