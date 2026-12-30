//! Martin M1/M2. Estimate tone period between interpolated positive
//! crossings, reacquire sync on every line, and bound partial frames.
use crate::decoder::Update;
use std::fs::File;
#[derive(Default)]
pub(super) struct Martin {
    clock: u64,
    previous: f32,
    crossing: f64,
    sync: f64,
    stop: f64,
    start: f64,
    missed: u8,
    done: bool,
    line: Vec<f32>,
    pixels: Vec<u8>,
    rows: usize,
}
impl Martin {
    pub fn push(
        &mut self,
        x: f32,
        short: bool,
        file: &mut Option<File>,
    ) -> std::io::Result<Option<Update>> {
        self.clock += 1;
        let last = std::mem::replace(&mut self.previous, x);
        if last >= 0. || x < 0. || !x.is_finite() {
            return Ok(None);
        }
        let now = self.clock as f64 - f64::from(x / (x - last));
        let dt = now - self.crossing;
        self.crossing = now;
        let freq = 48000. / dt;
        let (w, scan) = if short { (160, 73.216) } else { (320, 146.432) };
        let line = (scan * 3. + 0.572 * 4.) * 48.;
        if (1080.0..1320.).contains(&freq) {
            self.sync += dt;
            // The 30 ms VIS stop and the first sync are one 1200 Hz tone.
            // Exclude the preceding 1100/1300 Hz data bits from its length.
            if (1140.0..1260.).contains(&freq) {
                self.stop += dt;
            } else if self.stop < 32. * 48. {
                self.stop = 0.;
            }
        } else {
            let first = (32. * 48. ..38. * 48.).contains(&self.stop);
            if first
                || ((140.0..310.).contains(&self.sync)
                    && (self.start == 0. || now - self.start > line))
            {
                let next = now - dt;
                if first || (next - self.start - line - 4.862 * 48.).abs() > 300. {
                    self.rows = 0;
                    self.pixels.clear();
                }
                self.start = next;
                self.done = false;
                self.missed = 0;
                self.line.clear();
            }
            self.sync = 0.;
            self.stop = 0.;
        }
        // Predict up to two missing sync intervals from the last measured line.
        if self.done
            && self.rows > 2
            && self.missed < 2
            && now - self.start >= line + 4.862 * 48. + 100.
        {
            self.start += line + 4.862 * 48.;
            self.missed += 1;
            self.line.clear();
            self.done = false;
        }
        if self.done || self.start == 0. {
            return Ok(None);
        }
        let elapsed = now - self.start;
        if elapsed > line + 300. {
            return Ok(None);
        }
        self.line
            .resize((elapsed as usize).min(line.ceil() as usize), freq as f32);
        if elapsed < line - 26. || self.rows >= 256 {
            return Ok(None);
        }
        self.line.resize(line.ceil() as usize, 1500.);
        self.pixels.resize(w * 256 * 3, 0);
        for (i, color) in [1, 2, 0].into_iter().enumerate() {
            for col in 0..w {
                let t = 48.
                    * (0.572 + i as f64 * (scan + 0.572) + scan * (col as f64 + 0.5) / w as f64);
                let k = t.round() as usize;
                let mean = self.line[k - 6..k + 6].iter().sum::<f32>() / 12.;
                self.pixels[(self.rows * w + col) * 3 + color] =
                    ((mean - 1500.) * (255. / 800.)).round() as u8;
            }
        }
        self.rows += 1;
        // Ignore further crossings until the next sync.
        self.done = true;
        if !self.rows.is_multiple_of(8) {
            return Ok(None);
        }
        if self.rows == 256
            && let Some(f) = file
        {
            use std::io::Write;
            write!(f, "P6\n{w} 256\n255\n")?;
            f.write_all(&self.pixels)?;
        }
        let rows = self.rows;
        let pixels = if rows == 256 {
            self.rows = 0;
            std::mem::take(&mut self.pixels)
        } else {
            self.pixels.clone()
        };
        Ok(Some(Update {
            instance: 0,
            traffic: None,
            message: format!("Martin M{}  {rows}/256 lines", if short { 2 } else { 1 }),
            image: Some(([w, 256], pixels)),
        }))
    }
}

#[test]
fn martin_line_boundaries_colors_and_missing_sync() {
    for (short, header) in [(false, false), (false, true), (true, true)] {
        let mut d = Martin::default();
        let width = if short { 160 } else { 320 };
        let scan = if short { 73.216 } else { 146.432 };
        let line = 4.862 + scan * 3. + 0.572 * 4.;
        let mut phase = 0f64;
        let mut image = None;
        if header {
            for hz in [1100., 1300., 1200.] {
                for _ in 0..1440 {
                    phase += std::f64::consts::TAU * hz / 48000.;
                    assert!(
                        d.push(phase.sin() as f32, short, &mut None)
                            .unwrap()
                            .is_none()
                    );
                }
            }
        }
        for i in 0..(line * 256. * 48. + 50.) as usize {
            let t = i as f64 / 48.;
            let ms = t % line;
            let hz = if ms < 4.862 && (t / line) as usize != 21 {
                1200.
            } else if ms < 5.434 || t < line {
                1500.
            } else if t >= 255. * line {
                2300.
            } else {
                [1900., 1500., 2300.][(((ms - 5.434) / (scan + 0.572)) as usize).min(2)]
            };
            phase += std::f64::consts::TAU * hz / 48000.;
            if let Some(x) = d.push(phase.sin() as f32, short, &mut None).unwrap() {
                image = x.image
            }
        }
        let (size, pixels) = image.unwrap();
        assert_eq!(size, [width, 256]);
        assert!(
            pixels[width * 3 / 2..width * 3 / 2 + 3]
                .iter()
                .all(|v| *v < 9)
        );
        let end = width * 3 * 255 + width * 3 / 2;
        assert!(pixels[end..end + 3].iter().all(|v| *v > 246));
        for row in [1, 21, 254] {
            let i = (row * width + width / 2) * 3;
            let rgb = &pixels[i..i + 3];
            assert!(
                rgb[0] > 246 && rgb[1].abs_diff(128) < 6 && rgb[2] < 9,
                "{row} {rgb:?}"
            );
        }
        assert_eq!(d.rows, 0);
        assert!(d.pixels.is_empty());
    }
}
