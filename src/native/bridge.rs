//! Optional duplex adapter. The radio thread only performs nonblocking I/O.
//! Frames are tagged with a tuning generation to discard delayed samples.
use super::*;
use std::{
    collections::VecDeque,
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
};
const CAP: usize = 262144;
pub(crate) struct Bridge {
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
}
impl Bridge {
    pub fn listen(mode: &str, child: &mut std::process::Command) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let audio = mode
            .strip_prefix("audio=")
            .is_some_and(|s| !s.trim().is_empty());
        ensure!(
            mode.is_empty() || mode == "iq" || audio,
            "Use iq or audio=STREAM"
        );
        child
            .env(
                "SDR_RS_BRIDGE_PORT",
                listener.local_addr()?.port().to_string(),
            )
            .env("SDR_RS_BRIDGE_RETURN", mode);
        Ok(Self {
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
        })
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
        if !self.primed {
            self.primed = self.samples.len() >= n.max(if audio { 2400 } else { 32768 });
        }
        if self.samples.len() < n {
            self.primed = false;
        }
        self.primed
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
    let mut b = Bridge::listen("audio=Voice", &mut std::process::Command::new("unused"))?;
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
