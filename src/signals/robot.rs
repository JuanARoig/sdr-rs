//! Robot 36, 48 kHz discriminator audio. One scan line is 7200 samples.
use crate::decoder::Update;
use std::io::Write;
#[derive(Default)]
pub(super) struct Robot {
    n: u64,
    prev: f32,
    last: f64,
    sync: usize,
    active: bool,
    start: u64,
    line: Vec<f32>,
    even: Vec<u8>,
    rows: usize,
    pixels: Vec<u8>,
}
fn sample(line: &[f32], offset: usize, width: usize, x: usize) -> u8 {
    let i = offset + ((2 * x + 1) * width / 640).clamp(36, width - 36);
    ((line[i - 3..i + 4].iter().sum::<f32>() / 7. - 1500.) * (255. / 800.)).round() as u8
}
impl Robot {
    pub fn push(
        &mut self,
        x: f32,
        file: &mut Option<std::fs::File>,
    ) -> std::io::Result<Option<Update>> {
        self.n += 1;
        let crossing = x >= 0. && self.prev < 0.;
        let ratio = if crossing { x / (x - self.prev) } else { 0. };
        self.prev = x;
        if !crossing {
            return Ok(None);
        }
        let at = self.n as f64 - ratio as f64;
        let dt = at - self.last;
        self.last = at;
        let freq = (48000. / dt) as f32;
        let span = dt.round() as usize;
        if (1080.0..1320.).contains(&freq) {
            self.sync += span;
        } else {
            if (330..=550).contains(&self.sync) {
                if self.start == 0 || !(7000..7400).contains(&(self.n - self.start)) {
                    self.rows = 0;
                    self.even.clear();
                    self.pixels.clear()
                }
                self.start = self.n;
                self.active = true;
                self.line.clear();
            }
            self.sync = 0;
        }
        if !self.active {
            return Ok(None);
        }
        let end = ((self.n - self.start).min(6768) as usize)
            .saturating_add(span)
            .min(6768);
        self.line.resize(end, freq);
        if end < 6730 {
            return Ok(None);
        }
        self.line.resize(6768, freq);
        self.active = false;
        let marker = self.line[4450..4520].iter().sum::<f32>() / 70.;
        if !(1360.0..=2450.).contains(&marker) {
            self.even.clear();
            return Ok(None);
        }
        let mut data = Vec::with_capacity(640);
        for (offset, width) in [(144, 4224), (4656, 2112)] {
            for i in 0..320 {
                data.push(sample(&self.line, offset, width, i));
            }
        }
        if marker < 1900. {
            self.even = data;
            return Ok(None);
        }
        if self.even.is_empty() {
            return Ok(None);
        }
        self.pixels.resize(320 * 240 * 3, 0);
        for (r, line) in [&self.even, &data].into_iter().enumerate() {
            for i in 0..320 {
                let y = line[i] as f32;
                let cr = self.even[i + 320] as f32 - 128.;
                let cb = data[i + 320] as f32 - 128.;
                let k = ((self.rows + r) * 320 + i) * 3;
                self.pixels[k..k + 3].copy_from_slice(&[
                    (y + 1.402 * cr) as u8,
                    (y - 0.344 * cb - 0.714 * cr) as u8,
                    (y + 1.772 * cb) as u8,
                ]);
            }
        }
        self.even.clear();
        self.rows += 2;
        if !self.rows.is_multiple_of(8) && self.rows != 2 {
            return Ok(None);
        }
        let rows = self.rows;
        if rows == 240 {
            if let Some(f) = file {
                f.write_all(b"P6\n320 240\n255\n")?;
                f.write_all(&self.pixels)?;
            }
            self.rows = 0;
        }
        let image = Some(([320, 240], self.pixels.clone()));
        if self.rows == 0 {
            self.pixels.clear()
        }
        Ok(Some(Update {
            traffic: None,
            instance: 0,
            message: format!("Robot 36  {rows}/240 lines"),
            image,
        }))
    }
}
#[test]
fn picture() {
    let mut d = Robot::default();
    let mut phase = 0.0f32;
    let mut last = None;
    for i in 0..240 {
        for (len, f) in [
            (432, 1200.),
            (144, 1500.),
            (4224, 1900.),
            (216, if i % 2 == 0 { 1500. } else { 2300. }),
            (72, 1900.),
            (2112, 1900.),
        ] {
            for _ in 0..len {
                phase = (phase + std::f32::consts::TAU * f / 48000.) % std::f32::consts::TAU;
                if let Some(update) = d.push(phase.sin(), &mut None).unwrap() {
                    last = Some(update)
                }
            }
        }
    }
    let u = last.unwrap();
    assert!(u.message.contains("240/240"), "{}", u.message);
    let (size, data) = u.image.unwrap();
    assert_eq!(size, [320, 240]);
    assert!(data[960..990].iter().all(|&x| (118..138).contains(&x)))
}
