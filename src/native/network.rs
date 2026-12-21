//! Direct receive-only Metis, RFspace and Spectran transports.
use super::*;
use crate::source::Format;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket},
    time::{Duration, Instant},
};
const TIMEOUT: Duration = Duration::from_secs(3);
pub(super) fn supports(name: &str) -> bool {
    matches!(name, "hermes" | "rfspace" | "spectran")
}
fn connect(addr: SocketAddr) -> Result<TcpStream> {
    let s = TcpStream::connect_timeout(&addr, TIMEOUT)?;
    s.set_read_timeout(Some(TIMEOUT))?;
    s.set_write_timeout(Some(TIMEOUT))?;
    Ok(s)
}
fn request(addr: SocketAddr, data: Option<String>) -> Result<BufReader<TcpStream>> {
    let mut s = connect(addr)?;
    if let Some(body) = data {
        write!(
            s,
            "PUT /remoteconfig HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
    } else {
        write!(
            s,
            "GET /stream?format=float32 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        )?;
    }
    let mut r = BufReader::new(s);
    let mut headers = String::new();
    loop {
        let n = (&mut r).take(16385).read_line(&mut headers)?;
        ensure!(n > 0 && headers.len() <= 16384, "Bad HTTP header");
        if headers.ends_with("\r\n\r\n") {
            break;
        }
    }
    ensure!(
        headers
            .split_whitespace()
            .nth(1)
            .is_some_and(|s| s.starts_with('2')),
        "Spectran rejected request"
    );
    Ok(r)
}
fn config(addr: SocketAddr, hz: u64, rate: u32) -> Result<()> {
    request(addr,Some(serde_json::json!({"receiverName":"Block_IQDemodulator_0","simpleconfig":{"main":{"centerfreq":hz,"samplerate":rate,"spanfreq":rate}}}).to_string()))?;
    Ok(())
}
fn chunk(r: &mut impl BufRead, rate: u32, out: &mut Vec<C>) -> Result<()> {
    let mut line = String::new();
    r.take(128).read_line(&mut line)?;
    ensure!(line.ends_with("\r\n"), "Bad chunk size");
    let n = usize::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16)?;
    ensure!(
        (1..=16_777_216).contains(&n),
        "Invalid or finished Spectran stream"
    );
    let mut data = vec![0; n + 2];
    r.read_exact(&mut data)?;
    ensure!(&data[n..] == b"\r\n", "Bad chunk trailer");
    let split = data[..n]
        .iter()
        .position(|&b| b == 0x1e)
        .context("No Spectran separator")?;
    let header: serde_json::Value = serde_json::from_slice(&data[..split])?;
    if let Some(actual) = header["sampleFrequency"].as_f64() {
        ensure!(
            actual.round() as u32 == rate,
            "Set the receiver rate to {actual} Hz"
        );
    }
    let bytes = &data[split + 1..n];
    ensure!(
        !bytes.is_empty() && bytes.len().is_multiple_of(8),
        "Partial Spectran samples"
    );
    out.extend(
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|b| Format::Cf32.decode(b)),
    );
    Ok(())
}
fn metis(p: &[u8], out: &mut Vec<C>) -> Result<()> {
    ensure!(
        p.len() == 1032 && p[..4] == [0xef, 0xfe, 1, 6],
        "Invalid Metis datagram"
    );
    for frame in p[8..].as_chunks::<512>().0 {
        ensure!(frame[..3] == [127; 3], "Invalid frame sync");
        let signed = |s: &[u8]| i32::from_be_bytes([s[0], s[1], s[2], 0]) as f32 / 2147483648.;
        out.extend(
            frame[8..]
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| C::new(signed(&b[3..]), signed(b))),
        );
    }
    Ok(())
}
fn rfspace(p: &[u8], out: &mut Vec<C>) -> Result<()> {
    ensure!(
        p.len() >= 8
            && p.len().is_multiple_of(4)
            && (u16::from_le_bytes([p[0], p[1]]) as usize) == (0x8000 | p.len()),
        "Invalid RFspace datagram"
    );
    out.extend(
        p[4..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| Format::Cs16.decode(b)),
    );
    Ok(())
}
enum Link {
    Metis(UdpSocket, u32),
    Cloud(UdpSocket, TcpStream, Instant),
    Http(SocketAddr, BufReader<TcpStream>),
}
struct Radio {
    rate: u32,
    link: Link,
    buf: Vec<C>,
    pos: usize,
}
fn reg(s: &UdpSocket, seq: &mut u32, id: u8, value: u32) -> Result<()> {
    let mut p = [0u8; 1032];
    p[..4].copy_from_slice(&[239, 254, 1, 2]);
    p[4..8].copy_from_slice(&seq.to_be_bytes());
    *seq = seq.wrapping_add(1);
    for f in p[8..].as_chunks_mut::<512>().0 {
        f[..4].copy_from_slice(&[127, 127, 127, id << 1]);
        f[4..8].copy_from_slice(&value.to_be_bytes());
    }
    s.send(&p)?;
    Ok(())
}
fn state(s: &UdpSocket, on: bool) -> Result<()> {
    let mut p = [0; 64];
    p[..4].copy_from_slice(&[239, 254, 4, if on { 129 } else { 0 }]);
    s.send(&p)?;
    Ok(())
}
fn ctrl(s: &mut TcpStream, id: u8, payload: &[u8]) -> Result<()> {
    s.write_all(&[payload.len() as u8 + 4, 0, id, 0])?;
    s.write_all(payload)?;
    Ok(())
}
fn tune_cloud(s: &mut TcpStream, hz: u64) -> Result<()> {
    ensure!(hz < 1 << 40, "RFspace center out of range");
    ctrl(s, 0x20, &[&[0][..], &hz.to_le_bytes()[..5]].concat())
}
impl Source for Radio {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        self.buf.clear();
        self.pos = 0;
        match &mut self.link {
            Link::Metis(s, seq) => {
                let f = hz.try_into()?;
                reg(s, seq, 1, f)?;
                reg(s, seq, 2, f)
            }
            Link::Cloud(_, s, _) => tune_cloud(s, hz),
            Link::Http(a, _) => config(*a, hz, self.rate),
        }
    }
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        match &mut self.link {
            Link::Metis(s, seq) => reg(s, seq, 10, (c.gain.unwrap_or(0.) as u32).min(60) | 64),
            Link::Cloud(_, s, _) => {
                ctrl(s, 0x30, &[0, 1 + c.hardware.antenna.unwrap_or(0).min(1)])?;
                ctrl(s, 0x38, &[0, c.gain.unwrap_or(0.) as i8 as u8])
            }
            Link::Http(..) => bail!("HTTP receiver has no gain controls"),
        }
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        if self.pos == self.buf.len() {
            self.pos = 0;
            self.buf.clear();
            let mut packet = [0; 8192];
            match &mut self.link {
                Link::Http(_, r) => chunk(r, self.rate, &mut self.buf)?,
                Link::Metis(s, _) => {
                    let n = s.recv(&mut packet)?;
                    metis(&packet[..n], &mut self.buf)?;
                }
                Link::Cloud(u, s, last) => {
                    if last.elapsed() >= Duration::from_secs(1) {
                        s.write_all(&[4, 32, 24, 0])?;
                        s.set_nonblocking(true)?;
                        let res = s.read(&mut packet);
                        s.set_nonblocking(false)?;
                        match res {
                            Ok(0) => bail!("RFspace disconnected"),
                            Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => {
                                return Err(e.into());
                            }
                            _ => {}
                        }
                        *last = Instant::now();
                    }
                    let n = u.recv(&mut packet)?;
                    rfspace(&packet[..n], &mut self.buf)?;
                }
            }
        }
        let n = dst.len().min(self.buf.len() - self.pos);
        dst[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
impl Drop for Radio {
    fn drop(&mut self) {
        match &mut self.link {
            Link::Metis(s, _) => {
                let _ = state(s, false);
            }
            Link::Cloud(_, s, _) => {
                let _ = ctrl(s, 24, &[0, 1, 0, 0]);
            }
            _ => {}
        }
    }
}
pub(super) fn open(c: &SourceConfig) -> Result<Box<dyn Source>> {
    let a = c
        .hardware
        .endpoint
        .to_socket_addrs()
        .context("Set --endpoint host:port")?
        .next()
        .context("Missing receiver address")?;
    let rate = c.rate;
    let udp = |port| -> Result<UdpSocket> {
        let s = UdpSocket::bind((if a.is_ipv4() { "0.0.0.0" } else { "::" }, port))?;
        s.connect(a)?;
        s.set_read_timeout(Some(TIMEOUT))?;
        Ok(s)
    };
    let link = match c.address.as_str() {
        "hermes" => {
            let speed = [48000, 96000, 192000, 384000]
                .iter()
                .position(|v| *v == rate)
                .context("Select 48, 96, 192 or 384 kHz")?;
            let u = udp(0)?;
            let mut seq = 0;
            reg(&u, &mut seq, 0, (speed as u32) << 24)?;
            let hz = c.center.try_into()?;
            reg(&u, &mut seq, 1, hz)?;
            reg(&u, &mut seq, 2, hz)?;
            if let Some(g) = c.gain {
                reg(&u, &mut seq, 10, (g as u32).min(60) | 64)?;
            }
            state(&u, true)?;
            Link::Metis(u, seq)
        }
        "rfspace" => {
            let mut s = connect(a)?;
            let u = udp(a.port())?;
            u.send(&[90])?;
            ctrl(
                &mut s,
                0x30,
                &[0, 1 + c.hardware.antenna.unwrap_or(0).min(1)],
            )?;
            ctrl(&mut s, 0xb8, &[&[0][..], &rate.to_le_bytes()].concat())?;
            tune_cloud(&mut s, c.center)?;
            if let Some(g) = c.gain {
                ctrl(&mut s, 0x38, &[0, g as i8 as u8])?;
            }
            ctrl(&mut s, 24, &[128, 2, 0, 0])?;
            Link::Cloud(u, s, Instant::now())
        }
        _ => {
            config(a, c.center, rate)?;
            Link::Http(a, request(a, None)?)
        }
    };
    Ok(Box::new(Radio {
        rate,
        link,
        buf: vec![],
        pos: 0,
    }))
}
#[test]
fn packet_formats() {
    let mut p = [0; 1032];
    p[..4].copy_from_slice(&[239, 254, 1, 6]);
    p[8..11].fill(127);
    p[520..523].fill(127);
    p[16] = 128;
    p[19] = 64;
    let mut out = vec![];
    metis(&p, &mut out).unwrap();
    assert_eq!(out.len(), 126);
    assert_eq!(out[0], C::new(0.5, -1.));
    assert!(metis(&p[..1031], &mut out).is_err());
    rfspace(&[8, 128, 1, 0, 0, 64, 0, 128], &mut out).unwrap();
    assert_eq!(out[126], out[0]);
    let bytes = b"d\r\n{} \n\x1e\0\0\x80?\0\0\0\0\r\n";
    chunk(&mut bytes.as_slice(), 48000, &mut out).unwrap();
    assert_eq!(out[127], C::new(1., 0.));
}
