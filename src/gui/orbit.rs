//! Offline pass forecasts. SGP4 positions are TEME kilometres. Rotate the
//! ground site through Greenwich sidereal time before projecting onto local up.
use super::*;
use crate::schedule::{Action, Job};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use sgp4::{Constants, Elements};
#[derive(Default)]
pub(super) struct Panel {
    tle: String,
    lat: f64,
    lon: f64,
    alt: f64,
    orbit: Option<Orbit>,
    passes: Vec<Pass>,
    track: Option<(usize, u64)>,
    last: i64,
    note: String,
    position: String,
}
struct Pass {
    rise: i64,
    set: i64,
    peak: f64,
}
struct Orbit {
    elements: Elements,
    model: Constants,
    lat: f64,
    lon: f64,
    height: f64,
}
impl Orbit {
    fn new(tle: &str, lat: f64, lon: f64, alt: f64) -> Result<Self> {
        ensure!(
            lat.abs() <= 90. && lon.abs() <= 180. && (-500.0..=10000.).contains(&alt),
            "Check observer coordinates"
        );
        let mut lines = tle
            .lines()
            .map(str::trim)
            .filter(|s| s.starts_with("1 ") || s.starts_with("2 "));
        let a = lines.next().context("Paste both TLE lines")?;
        let b = lines.next().context("Missing second line")?;
        ensure!(
            a.is_ascii() && b.is_ascii() && lines.next().is_none(),
            "Use one satellite"
        );
        let elements = Elements::from_tle(None, a.as_bytes(), b.as_bytes())?;
        let model = Constants::from_elements(&elements)?;
        Ok(Self {
            elements,
            model,
            lat: lat.to_radians(),
            lon: lon.to_radians(),
            height: alt / 1000.,
        })
    }
    fn observe(&self, time: i64) -> Result<(f64, f64)> {
        let instant = DateTime::<Utc>::from_timestamp(time, 0).context("Invalid UTC time")?;
        let dt = self
            .elements
            .datetime_to_minutes_since_epoch(&instant.naive_utc())?;
        let p = self.model.propagate(dt)?;
        let days = time as f64 / 86400. - 10957.5;
        let theta = (280.46061837 + 360.98564736629 * days).to_radians() + self.lon;
        let (s, c) = self.lat.sin_cos();
        let (st, ct) = theta.sin_cos();
        let e = 0.00669437999014;
        let n = 6378.137 / (1. - e * s * s).sqrt();
        let x = (n + self.height) * c * ct;
        let y = (n + self.height) * c * st;
        let dx = p.position[0] - x;
        let dy = p.position[1] - y;
        let dz = p.position[2] - (n * (1. - e) + self.height) * s;
        let range = dx.hypot(dy).hypot(dz);
        let elevation = ((dx * c * ct + dy * c * st + dz * s) / range)
            .clamp(-1., 1.)
            .asin()
            .to_degrees();
        let spin = 7.292115e-5;
        let radial = ((p.velocity[0] + spin * y) * dx
            + (p.velocity[1] - spin * x) * dy
            + p.velocity[2] * dz)
            / range;
        ensure!(elevation.is_finite() && radial.is_finite(), "Invalid orbit");
        Ok((elevation, radial))
    }
    fn predict(&self, t: i64) -> Result<Vec<Pass>> {
        let mut out = vec![];
        let mut current = None;
        for stamp in (t..=t + 86400).step_by(15) {
            let (el, _) = self.observe(stamp)?;
            if el >= 0. {
                let p = current.get_or_insert(Pass {
                    rise: stamp,
                    set: stamp,
                    peak: el,
                });
                p.peak = p.peak.max(el);
            } else if let Some(mut p) = current.take() {
                p.set = stamp;
                out.push(p);
            }
        }
        Ok(out)
    }
}
fn correction(hz: u64, speed: f64) -> i32 {
    (-(hz as f64) * speed / 299792.458)
        .round()
        .clamp(-100000., 100000.) as i32
}
fn stamp(t: i64) -> String {
    DateTime::<Utc>::from_timestamp(t, 0)
        .unwrap()
        .format("%Y-%m-%d %H:%M")
        .to_string()
}
impl Radio {
    pub(super) fn orbit_ui(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("Satellite pass prediction", |ui| {
            let p = &mut self.tools.satellite;
            ui.label("Paste current two-line elements (TLE)");
            let mut changed = ui.text_edit_multiline(&mut p.tle).changed();
            for (v, label) in [
                (&mut p.lat, "Latitude °N "),
                (&mut p.lon, "Longitude °E "),
                (&mut p.alt, "Elevation m "),
            ] {
                changed |= ui
                    .add(egui::DragValue::new(v).prefix(label).speed(0.01))
                    .changed();
            }
            if changed {
                p.passes.clear();
                p.orbit = None;
                p.track = None;
            }
            if ui.button("Predict next 24 hours").clicked() {
                let result = Orbit::new(&p.tle, p.lat, p.lon, p.alt).and_then(|orbit| {
                    let now = Utc::now();
                    let stale = (now.naive_utc() - orbit.elements.datetime).num_days().abs() > 14;
                    p.passes = orbit.predict(now.timestamp())?;
                    p.orbit = Some(orbit);
                    Ok(if stale {
                        "TLE older than two weeks or dated in the future. Update before tracking."
                    } else {
                        "UTC, 15 s resolution. Add uses the selected channel."
                    })
                });
                p.note = match result {
                    Ok(s) => s.into(),
                    Err(e) => e.to_string(),
                };
            }
            ui.label(&p.note);
            if p.orbit.is_some() {
                let t = &self.prefs.settings.tuning;
                let v = &t.vfos[self.active];
                let hz = t.center.saturating_add_signed(v.offset as i64);
                if ui
                    .add_enabled(
                        self.session.is_some(),
                        egui::Button::new(if p.track.is_some() {
                            "Stop Doppler correction"
                        } else {
                            "Correct Doppler on selected channel"
                        }),
                    )
                    .clicked()
                {
                    p.track = if p.track.is_some() {
                        None
                    } else {
                        Some((self.active, hz))
                    };
                    p.last = 0;
                }
                ui.label(&p.position);
                for pass in &p.passes {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "{} to {}   {:.0}°",
                            stamp(pass.rise),
                            &stamp(pass.set)[11..],
                            pass.peak
                        ));
                        if ui
                            .add_enabled(!self.armed, egui::Button::new("Add I/Q job"))
                            .clicked()
                        {
                            let start = pass.rise.div_euclid(60) * 60;
                            self.prefs.jobs.push(Job {
                                start: stamp(start),
                                seconds: (pass.set - start).min(86400) as u32,
                                utc: true,
                                mode: v.mode,
                                vfo: self.active + 1,
                                hz,
                                action: Action::IQ,
                                ..Default::default()
                            });
                            self.armed = false;
                            self.note = "Review and arm the schedule".into();
                        }
                    });
                }
            }
        });
    }
    pub(super) fn orbit_tick(&mut self) {
        let p = &mut self.tools.satellite;
        if self.session.is_none() {
            p.track = None;
            return;
        }
        let now = Utc::now().timestamp();
        if p.last == now {
            return;
        }
        p.last = now;
        let t = &self.prefs.settings.tuning;
        if let Some((i, hz)) = p.track
            && let Some(orbit) = &p.orbit
            && t.vfos.get(i).is_some_and(|v| {
                !v.disabled && t.center.checked_add_signed(v.offset as i64) == Some(hz)
            })
            && let Ok((el, radial)) = orbit.observe(now)
        {
            let delta = if el >= 0. { correction(hz, radial) } else { 0 };
            p.position = format!("{el:.1}°   {delta:+} Hz");
            self.send(Control::Doppler(Some((i, delta))));
        } else {
            p.track = None;
            p.position.clear();
            self.send(Control::Doppler(None));
        }
    }
}
#[test]
fn orbit_geometry_and_sign() -> Result<()> {
    let t = "1 25544U 98067A   20194.88612269 -.00002218  00000-0 -31515-4 0  9992\n2 25544  51.6461 221.2784 0001413  89.1723 280.4612 15.49507896236008";
    let o = Orbit::new(t, 40., -75., 100.)?;
    let now = o.elements.datetime.and_utc().timestamp();
    let passes = o.predict(now)?;
    assert!(!passes.is_empty());
    let p = &passes[0];
    assert!(p.set > p.rise && p.peak > 0.);
    assert!(correction(137100000, o.observe(p.rise)?.1) > 0);
    assert!(correction(137100000, o.observe(p.set)?.1) < 0);
    assert!(Orbit::new("bad", 91., 0., 0.).is_err());
    Ok(())
}
