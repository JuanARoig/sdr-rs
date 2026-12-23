//! Pluto over the IIOD text protocol. A network interface needs no USB driver.
//! Protocol reference: Analog Devices libiio v0.26 iiod-client.c.
use super::*;
use quick_xml::{Reader, events::Event};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

const PLUTO_SAMPLES: usize = 8192;
pub(super) const MAX_BANDWIDTH: u32 = 52_000_000;

pub(super) fn bandwidth(rate: u32, filter: Option<u32>) -> u32 {
    filter.unwrap_or(rate).min(MAX_BANDWIDTH)
}
const PLUTO_BYTES: usize = 4 * PLUTO_SAMPLES;

struct Pluto {
    link: BufReader<TcpStream>,
    phy: String,
    rx: String,
    rate: u32,
    data: Vec<u8>,
    pos: usize,
}

fn devices(xml: &[u8]) -> Result<(String, String)> {
    let mut reader = Reader::from_reader(xml);
    let (mut phy, mut rx) = (None, None);
    loop {
        match reader.read_event()? {
            Event::Start(tag) | Event::Empty(tag) if tag.name().as_ref() == b"device" => {
                let mut id = String::new();
                let mut name = String::new();
                for attr in tag.attributes() {
                    let a = attr?;
                    match a.key.as_ref() {
                        b"id" => id = std::str::from_utf8(&a.value)?.into(),
                        b"name" => name = std::str::from_utf8(&a.value)?.into(),
                        _ => {}
                    }
                }
                if !id.strip_prefix("iio:device").is_some_and(|n| {
                    !n.is_empty() && n.len() <= 6 && n.bytes().all(|b| b.is_ascii_digit())
                }) {
                    continue;
                }
                match name.as_str() {
                    "ad9361-phy" => phy = Some(id),
                    "cf-ad9361-lpc" => rx = Some(id),
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok((
        phy.context("Missing AD9361 PHY")?,
        rx.context("Missing AD9361 input")?,
    ))
}
fn line(s: &mut BufReader<TcpStream>) -> Result<String> {
    let mut line = String::new();
    s.take(64).read_line(&mut line)?;
    ensure!(line.ends_with('\n'), "Invalid IIOD reply");
    Ok(line.trim().into())
}
fn reply(s: &mut BufReader<TcpStream>) -> Result<usize> {
    let n: i32 = line(s)?.parse()?;
    ensure!(n >= 0, "IIOD returned {n}");
    Ok(n as usize)
}
impl Pluto {
    fn write(&mut self, attr: &str, value: &str) -> Result<()> {
        write!(
            self.link.get_mut(),
            "WRITE {} {} {}\r\n{}",
            self.phy,
            attr,
            value.len(),
            value
        )?;
        reply(&mut self.link).with_context(|| format!("Pluto {attr}"))?;
        Ok(())
    }
    fn refill(&mut self) -> Result<()> {
        let size = self.data.len();
        write!(self.link.get_mut(), "READBUF {} {size}\r\n", self.rx)?;
        let mut off = 0;
        while off < size {
            let chunk = reply(&mut self.link)?;
            ensure!(chunk > 0, "Empty Pluto I/Q block");
            ensure!(chunk <= size - off, "Oversize Pluto I/Q block");
            ensure!(chunk.is_multiple_of(4), "Incomplete Pluto I/Q pair");
            if off == 0 {
                ensure!(
                    line(&mut self.link)? == "00000003",
                    "Unexpected IIOD channel mask"
                );
            }
            self.link.read_exact(&mut self.data[off..off + chunk])?;
            off += chunk;
        }
        self.pos = 0;
        Ok(())
    }
}
impl Source for Pluto {
    fn rate(&self) -> u32 {
        self.rate
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        self.write("OUTPUT altvoltage0 frequency", &hz.to_string())?;
        self.pos = self.data.len();
        Ok(())
    }
    fn configure_hardware(&mut self, c: &SourceConfig) -> Result<()> {
        if let Some(width) = c.hardware.rf_filter {
            self.write("INPUT voltage0 rf_bandwidth", &width.to_string())?;
        }
        let mode = c.hardware.mode(c.gain);
        self.write("INPUT voltage0 gain_control_mode", mode.pluto())?;
        if mode == crate::source::GainMode::Manual {
            let g = c.gain.unwrap_or(20.);
            ensure!(g.is_finite(), "Invalid Pluto gain");
            self.write("INPUT voltage0 hardwaregain", &g.to_string())?;
        }
        Ok(())
    }
    fn read(&mut self, dst: &mut [C]) -> Result<usize> {
        if self.pos == self.data.len() {
            self.refill()?;
        }
        let n = dst.len().min((self.data.len() - self.pos) / 4);
        for (d, b) in dst.iter_mut().zip(self.data[self.pos..].as_chunks::<4>().0) {
            *d = C::new(
                i16::from_le_bytes([b[0], b[1]]) as f32,
                i16::from_le_bytes([b[2], b[3]]) as f32,
            ) / 2048.;
        }
        self.pos += 4 * n;
        Ok(n)
    }
}
pub(super) fn open(c: &SourceConfig) -> Result<Box<dyn Source>> {
    let endpoint = c.hardware.endpoint.trim();
    let mut link = BufReader::new(crate::source::connect(if endpoint.is_empty() {
        "192.168.2.1:30431"
    } else {
        endpoint
    })?);
    link.get_mut().write_all(b"PRINT\r\n")?;
    let len = reply(&mut link)?;
    ensure!((1..=4_194_304).contains(&len), "Invalid Pluto context size");
    let mut xml = vec![0; len + 1];
    link.read_exact(&mut xml)?;
    ensure!(xml[len] == b'\n', "Invalid context terminator");
    let (phy, rx) = devices(&xml[..len])?;
    let mut p = Pluto {
        phy,
        rx,
        link,
        rate: c.rate,
        data: vec![0; PLUTO_BYTES],
        pos: PLUTO_BYTES,
    };
    p.write("INPUT voltage0 sampling_frequency", &c.rate.to_string())?;
    p.write(
        "INPUT voltage0 rf_bandwidth",
        &bandwidth(c.rate, c.hardware.rf_filter).to_string(),
    )?;
    p.tune(c.center)?;
    if c.gain.is_some() || c.hardware.gain_mode.is_some() {
        p.configure_hardware(c)?;
    }
    write!(
        p.link.get_mut(),
        "OPEN {} {PLUTO_SAMPLES} 00000003\r\n",
        p.rx
    )?;
    reply(&mut p.link)?;
    Ok(Box::new(p))
}
#[test]
fn context_has_named_devices() {
    let xml=br#"<context><device name="cf-ad9361-lpc" id="iio:device4"/><device id="iio:device1" name="ad9361-phy"/></context>"#;
    assert_eq!(
        devices(xml).unwrap(),
        ("iio:device1".into(), "iio:device4".into())
    );
    assert!(devices(b"<device name='ad9361-phy' id='invalid'/>").is_err());
}
