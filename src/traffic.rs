//! Offline traffic display. The native UIs share projection, time limits,
//! label placement and sorting. Positions and vectors never drive tuning.
use crate::{
    decoder::Kind,
    scan::Observation,
    signals::{Batch, Position, Report, Track, fresh},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
pub const RINGS: [f64; 11] = [0.25, 0.5, 1., 2., 5., 10., 20., 40., 80., 160., 320.];
pub const SECTORS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
#[cfg(any(feature = "gui", test))]
pub const SORT: [&str; 5] = ["Callsign", "Altitude", "Speed", "Distance", "Last heard"];
type Point = [f64; 2];
#[derive(Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct View {
    pub ring: usize,
    pub pan: Point,
    pub minutes: u8,
    pub selected_only: bool,
    pub trail: u8,
    pub selected: String,
    pub query: String,
    pub sort: usize,
    pub reverse: bool,
    pub codes: String,
    pub labels: bool,
    pub callsign: bool,
    pub altitude: bool,
    pub speed: bool,
    pub trend: bool,
    pub follow: bool,
    pub coverage: bool,
    pub connected: bool,
    pub phase: u8,
    pub watched_only: bool,
    pub category: String,
    pub within: String,
    pub runways: String,
    pub lower: String,
    pub upper: String,
    pub watch: Vec<String>,
    pub lat: String,
    pub lon: String,
}
impl Default for View {
    fn default() -> Self {
        Self {
            ring: 7,
            pan: [0.; 2],
            minutes: 1,
            selected_only: false,
            trail: 8,
            selected: String::new(),
            query: String::new(),
            sort: 4,
            reverse: false,
            codes: String::new(),
            labels: true,
            callsign: true,
            altitude: true,
            speed: true,
            trend: true,
            follow: false,
            coverage: false,
            connected: false,
            phase: 0,
            watched_only: false,
            category: String::new(),
            within: String::new(),
            runways: String::new(),
            lower: String::new(),
            upper: String::new(),
            watch: vec![],
            lat: String::new(),
            lon: String::new(),
        }
    }
}
pub(crate) fn in_band(alt: Option<i32>, low: Option<i32>, high: Option<i32>) -> bool {
    (low.is_none() && high.is_none())
        || alt.is_some_and(|a| low.is_none_or(|l| l <= a) && high.is_none_or(|h| a <= h))
}
impl View {
    pub fn limits(&self) -> Option<(Option<i32>, Option<i32>)> {
        let read = |s: &str| {
            if s.trim().is_empty() {
                Some(None)
            } else {
                s.trim().parse::<i32>().ok().map(Some)
            }
        };
        let (l, h) = (read(&self.lower)?, read(&self.upper)?);
        (!matches!((l,h),(Some(a),Some(b)) if a>b)).then_some((l, h))
    }
    fn watched(&self, t: &Track) -> bool {
        self.watch.iter().take(64).any(|s| {
            !s.is_empty() && (t.id.eq_ignore_ascii_case(s) || t.name.eq_ignore_ascii_case(s))
        })
    }
    pub fn location(&self) -> Option<Position> {
        let lat: f64 = self.lat.trim().parse().ok()?;
        let lon: f64 = self.lon.trim().parse().ok()?;
        (lat.abs() <= 90. && lon.abs() <= 180.).then_some((lat, lon))
    }
    pub fn radius(&self) -> f64 {
        RINGS[self.ring.min(RINGS.len() - 1)] * 3.
    }
    #[cfg(any(feature = "gui", test))]
    pub fn zoom(&mut self, steps: i32) {
        self.ring =
            (self.ring as i32 - steps.clamp(-10, 10)).clamp(0, RINGS.len() as i32 - 1) as usize;
    }
}
#[derive(Serialize)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub alt: String,
    pub motion: String,
    pub age: u64,
    pub distance: Option<f64>,
    pub bearing: Option<f64>,
    pub detail: String,
    pub watched: bool,
    pub point: Option<Point>,
}
#[derive(Serialize)]
pub struct Mark {
    pub id: String,
    pub pos: Point,
    pub label: String,
    pub corner: Option<Point>,
    pub trail: Vec<Point>,
    pub links: Vec<[f64; 5]>,
    pub direction: Option<f64>,
    pub symbol: Vec<Point>,
    pub vector: Option<Point>,
    pub faded: bool,
    pub watched: bool,
}
#[derive(Serialize)]
pub struct Runway {
    pub label: String,
    pub start: Point,
    pub end: Point,
}
#[derive(Default, Serialize)]
pub struct Scene {
    pub altitudes: Vec<Point>,
    pub levels: Vec<Point>,
    pub typical: [Option<f64>; 8],
    pub fields: Vec<Runway>,
    pub warning: String,
    pub rows: Vec<Row>,
    pub marks: Vec<Mark>,
    pub origin: Point,
    pub spacing: f64,
    pub center: String,
    pub summary: String,
    pub range: [f64; 8],
    pub coverage: Vec<Vec<Point>>,
    pub highlight: bool,
    pub mapped: bool,
    pub receiver: bool,
    pub air: bool,
    pub invalid_limits: bool,
}
#[derive(Default)]
struct Geometry {
    anchor: Option<Position>,
    cached: std::collections::HashMap<(u64, u64), Position>,
}
impl Geometry {
    fn offset(&mut self, anchor: Position, p: Position) -> Position {
        if self.anchor != Some(anchor) || self.cached.len() >= 4096 {
            self.anchor = Some(anchor);
            self.cached.clear();
        }
        *self
            .cached
            .entry((p.0.to_bits(), p.1.to_bits()))
            .or_insert_with(|| course(anchor, p))
    }
}
struct Cached {
    view: View,
    w: f64,
    h: f64,
    scene: std::sync::Arc<Scene>,
}
#[derive(Default)]
struct History {
    seen: bool,
    label: std::cell::RefCell<Option<Label>>,

    altitude: VecDeque<(u64, f64)>,
    level: VecDeque<(u64, f64)>,
}
// A position or received-power update need not rebuild the data block.
// Label placement still checks all aircraft and prediction lines.
struct Label {
    name: String,
    state: (Option<i32>, Option<i32>, Option<f64>, bool),
    fields: (bool, bool, bool, bool),
    text: String,
}
impl History {
    fn label_for(&self, t: &Track, v: &View) -> String {
        let state = (t.feet, t.vertical, t.speed, t.ground);
        let fields = (v.callsign, v.altitude, v.speed, v.trend);
        let mut cached = self.label.borrow_mut();
        if let Some(c) = cached.as_ref()
            && c.name == t.name
            && c.state == state
            && c.fields == fields
        {
            return c.text.clone();
        }
        let mut label = if t.name.is_empty() {
            t.id.clone()
        } else {
            t.name.clone()
        };
        let alt = t
            .feet
            .map(|ft| format!("{:03}", (ft as f64 / 100.).round() as i32))
            .unwrap_or_else(|| "---".into());
        let trend = match t.vertical {
            Some(n) if n > 0 => "+",
            Some(n) if n < 0 => "-",
            _ => " ",
        };
        let speed = t
            .speed
            .map(|k| format!("{k:03.0}"))
            .unwrap_or_else(|| "---".into());
        if !v.callsign {
            label.clear();
        }
        let mut row = String::new();
        if v.altitude {
            row += if t.ground { "GND" } else { &alt };
        }
        if v.trend {
            row += trend;
        }
        if v.speed {
            row.push(' ');
            row += &speed;
        }
        if !row.trim().is_empty() {
            if !label.is_empty() {
                label.push('\n');
            }
            label.push_str(row.trim());
        }
        *cached = Some(Label {
            name: t.name.clone(),
            state,
            fields,
            text: label.clone(),
        });
        label
    }
}
fn sample(history: &mut VecDeque<(u64, f64)>, stamp: u64, value: f64) {
    if !value.is_finite() {
        return;
    }
    if let Some(old) = history.back_mut() {
        if stamp <= old.0 {
            return;
        }
        if stamp / 1000 == old.0 / 1000 {
            *old = (stamp, value);
            return;
        }
    }
    if history.len() >= 60 {
        history.pop_front();
    }
    history.push_back((stamp, value));
}
pub(crate) fn connect(newer: u64, older: u64) -> bool {
    newer > older && newer - older <= 6000
}
fn runway(line: &str) -> Option<(&str, Position, Position)> {
    let mut words = line.split_whitespace();
    let name = words.next()?;
    if name.len() > 14
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-/.".contains(&b))
    {
        return None;
    }
    let mut point = || {
        let a = words.next()?.parse::<f64>().ok()?;
        let b = words.next()?.parse::<f64>().ok()?;
        (a.abs() <= 90. && b.abs() <= 180.).then_some((a, b))
    };
    let a = point()?;
    let b = if line.split_whitespace().count() == 3 {
        a
    } else {
        point()?
    };
    (words.next().is_none() && course(a, b).0 <= 5.).then_some((name, a, b))
}
#[derive(Default)]
pub struct Board {
    cache: std::cell::RefCell<VecDeque<Cached>>,
    geometry: std::cell::RefCell<Geometry>,
    history_air: BTreeMap<String, History>,
    distances: [VecDeque<f64>; 8],
    data: Option<Box<Batch>>,
    anchor: Option<Position>,
    estimate: Option<Position>,
    station: Option<Position>,
    sectors: [f64; 8],
    history: VecDeque<Report>,
    recent: VecDeque<(u64, u64)>,
}
fn course(from: Position, to: Position) -> (f64, f64) {
    let (a, b) = (from.0.to_radians(), to.0.to_radians());
    let d = (to.1 - from.1).to_radians();
    let x = b.cos() * d.sin();
    let y = a.cos() * b.sin() - a.sin() * b.cos() * d.cos();
    let z = a.sin() * b.sin() + a.cos() * b.cos() * d.cos();
    (
        x.hypot(y).atan2(z).to_degrees() * 60.,
        x.atan2(y).to_degrees().rem_euclid(360.),
    )
}
// Use the first eight seconds to gather reports. Fix time, not callsign
// reception time, determines whether an aircraft can influence the center.
pub(crate) fn center_ready(now: u64, count: usize) -> bool {
    now >= 8_000 && count >= 3
}

// Thousandths of a nautical mile. Keep a floor for clusters near an airport.
pub(crate) fn near_center(distance: u64, median: u64) -> bool {
    distance <= 10_000.max(3 * median)
}

pub(crate) fn ring_center(
    manual: Option<Position>,
    estimate: Option<Position>,
    first: Option<Position>,
) -> Option<Position> {
    manual.or(estimate).or(first)
}

// Weiszfeld iteration on unit vectors avoids a discontinuity at ±180°.
// Normalize the result back onto the globe. The iteration cap bounds the
// work even with coincident points or a nearly collinear group.
fn geographic_median(points: &[Position]) -> Option<Position> {
    let unit: Vec<_> = points
        .iter()
        .map(|&(lat, lon)| {
            let (s, c) = lat.to_radians().sin_cos();
            let (u, v) = lon.to_radians().sin_cos();
            [c * v, c * u, s]
        })
        .collect();
    let distance = |a: [f64; 3], b: [f64; 3]| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    let mut center = [0.; 3];
    for _ in 0..48 {
        let mut weight = 0.;
        let mut sum = [0.; 3];
        for &p in &unit {
            let w = 1. / distance(p, center).max(1e-9);
            weight += w;
            for i in 0..3 {
                sum[i] += w * p[i];
            }
        }
        let next = sum.map(|s| s / weight);
        let shift = distance(next, center);
        center = next;
        if shift < 1e-9 {
            break;
        }
    }
    let [x, y, z] = center;
    (distance(center, [0.; 3]) > 1e-8)
        .then(|| (z.atan2(x.hypot(y)).to_degrees(), y.atan2(x).to_degrees()))
}

// Count each tracked target once, using the same fix age as the map symbol.
fn recent_position(t: &Track, now: u64, air: bool) -> bool {
    t.pos.is_some() && fresh(now, t.fix, if air { 12_000 } else { 300_000 })
}

pub(crate) fn recent_positions(tracks: &VecDeque<Track>, now: u64, air: bool) -> usize {
    tracks
        .iter()
        .filter(|t| recent_position(t, now, air))
        .count()
}

fn estimate_traffic(b: &Batch) -> Option<Position> {
    if !center_ready(b.now, b.tracks.len()) {
        return None;
    }
    // The decoder maintains one current track per ICAO address. Neither
    // report frequency nor display filters should weight the estimate.
    let mut points: Vec<_> = b
        .tracks
        .iter()
        .filter(|t| recent_position(t, b.now, true))
        .filter_map(|t| t.pos)
        .filter(|&(a, b)| a.abs() <= 90. && b.abs() <= 180.)
        .collect();
    if !center_ready(b.now, points.len()) {
        return None;
    }
    let pilot = geographic_median(&points)?;
    let miles = |p| (course(pilot, p).0 * 1000.).round() as u64;
    let mut radii: Vec<_> = points.iter().copied().map(miles).collect();
    let middle = radii.len() / 2;
    let median = *radii.select_nth_unstable(middle).1;
    points.retain(|&p| near_center(miles(p), median));
    if points.len() == radii.len() {
        return Some(pilot);
    }
    if !center_ready(b.now, points.len()) {
        return None;
    }
    geographic_median(&points)
}

fn polar(distance: f64, angle: f64) -> Point {
    let (s, c) = angle.to_radians().sin_cos();
    [s * distance, -c * distance]
}
fn add(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1]]
}
pub(crate) fn sector(degrees: u32) -> usize {
    (((degrees % 360 + 22) / 45) % 8) as usize
}
pub(crate) fn vector_nm(knots: f64, minutes: u8) -> f64 {
    knots * f64::from(minutes.min(5)) / 60.
}
fn area_codes(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|v| !v.is_empty())
}
pub fn valid_codes(s: &str) -> bool {
    area_codes(s).all(|s| s.len() == 6 && s.bytes().all(|c| c.is_ascii_digit()))
}
pub(crate) fn area_match(area: u32, code: u32) -> bool {
    area == 0
        || area == code
        || (area / 1000 % 100 == code / 1000 % 100
            && (area.is_multiple_of(1000)
                || (area % 1000 == code % 1000 && (area < 100000 || code < 100000))))
}
pub fn matches_area(codes: &str, message: &str) -> bool {
    let Some((_, tail)) = message.split_once("  County codes ") else {
        return false;
    };
    let areas = tail.split("  Expires ").next().unwrap_or_default();
    !codes.trim().is_empty()
        && valid_codes(codes)
        && area_codes(areas).any(|area| {
            area.len() == 6
                && area.bytes().all(|x| x.is_ascii_digit())
                && area_codes(codes)
                    .any(|code| area_match(area.parse().unwrap(), code.parse().unwrap()))
        })
}
impl Board {
    pub fn air(&self) -> bool {
        self.data
            .as_ref()
            .is_some_and(|b| matches!(b.kind, Kind::Adsb | Kind::Uat))
    }
    pub fn mapped(&self) -> bool {
        self.data.as_ref().is_some_and(|b| {
            matches!(
                b.kind,
                Kind::Ais | Kind::AisDual | Kind::Adsb | Kind::Uat | Kind::Aprs
            )
        })
    }
    pub fn weather(&self) -> bool {
        self.data.as_ref().is_some_and(|b| b.kind == Kind::Same)
    }
    pub fn ingest(&mut self, mut b: Box<Batch>) {
        if self
            .data
            .as_ref()
            .is_some_and(|old| old.kind != b.kind || b.now < old.now || b.valid < old.valid)
        {
            *self = Self {
                station: self.station,
                ..Default::default()
            }
        }
        self.cache.get_mut().clear();
        if matches!(b.kind, Kind::Adsb | Kind::Uat) {
            // Mark each touched entry in the same pass as the history update.
            for t in &b.tracks {
                let series = if let Some(old) = self.history_air.get_mut(&t.id) {
                    old
                } else {
                    self.history_air.entry(t.id.clone()).or_default()
                };
                series.seen = true;
                if let Some(ft) = t.feet
                    && !t.ground
                {
                    sample(&mut series.altitude, t.alt_time, ft as f64);
                }
                if let Some(db) = t.db {
                    sample(&mut series.level, t.at, db as f64);
                }
            }
            self.history_air
                .retain(|_, series| std::mem::take(&mut series.seen));
        }
        self.recent.push_back((b.now, b.valid));
        while self.recent.len() > 2 && self.recent[1].0 + 5000 <= b.now {
            self.recent.pop_front();
        }
        while self.recent.len() > 32 {
            self.recent.pop_front();
        }
        for r in b.reports.drain(..) {
            self.history.push_front(r);
            if self.history.len() > 2000 {
                self.history.pop_back();
            }
        }
        if b.tracks.is_empty() {
            self.anchor = None
        }
        self.anchor = self.anchor.or_else(|| b.tracks.iter().find_map(|t| t.pos));
        if matches!(b.kind, Kind::Adsb | Kind::Uat) && self.estimate.is_none() {
            self.estimate = estimate_traffic(&b);
        }
        Self::resolve_ground(&mut b, self.station);
        if let Some(home) = self.station {
            for t in &b.tracks {
                if let Some(p) = t.pos
                    && self.data.as_ref().is_none_or(|old| t.fix > old.now)
                {
                    let (dist, bearing) = course(home, p);
                    let i = sector(bearing.round() as u32);
                    self.sectors[i] = self.sectors[i].max(dist);
                    let window = &mut self.distances[i];
                    if window.len() >= 128 {
                        window.pop_front();
                    }
                    window.push_back(dist);
                }
            }
        }
        self.data = Some(b);
    }
    pub fn coverage(&self) -> Vec<u8> {
        let mut csv = String::from("direction,farthest_nm\r\n");
        if self.station.is_some() {
            for (name, nm) in SECTORS.iter().zip(self.sectors) {
                csv += &format!("{name},{nm:.3}\r\n");
            }
        }
        csv.into_bytes()
    }
    pub fn reports_seen(&self) -> u64 {
        self.data.as_ref().map_or(0, |b| b.valid)
    }
    pub(crate) fn active_aircraft(&self) -> usize {
        self.data
            .as_ref()
            .filter(|b| matches!(b.kind, Kind::Adsb | Kind::Uat))
            .map_or(0, |b| {
                b.tracks
                    .iter()
                    .filter(|t| fresh(b.now, t.at, 30_000))
                    .count()
            })
    }
    pub fn extent(&self) -> Option<f64> {
        let station = self.station?;
        let b = self.data.as_ref()?;
        b.tracks
            .iter()
            .filter(|t| fresh(b.now, t.fix, 1000))
            .filter_map(|t| t.pos)
            .map(|p| course(station, p).0)
            .reduce(f64::max)
    }
    fn resolve_ground(b: &mut Batch, station: Option<Position>) {
        for t in &mut b.tracks {
            if let Some(raw) = t.surface {
                t.pos = station.and_then(|home| {
                    crate::signals::ads::ground_fix(raw, home).filter(|p| course(home, *p).0 <= 40.)
                });
            }
        }
    }
    pub fn locate(&mut self, station: Option<Position>) {
        if self.station != station {
            self.station = station;
            if let Some(b) = &mut self.data {
                Self::resolve_ground(b, station);
            }
            self.reset_range();
        }
    }
    pub fn reset_range(&mut self) {
        self.cache.get_mut().clear();
        self.distances = Default::default();
        self.sectors = [0.; 8];
    }
    pub fn reports(&self, query: &str) -> Vec<&Report> {
        let q = query.trim().to_ascii_lowercase();
        self.history
            .iter()
            .filter(|e| {
                q.is_empty() || e.message.to_ascii_lowercase().contains(&q) || e.utc.contains(&q)
            })
            .collect()
    }
    pub fn export(&self, q: &str, csv: bool) -> Vec<u8> {
        let rows = self.reports(q);
        if !csv {
            return serde_json::to_vec(&rows).unwrap_or_default();
        }
        let mut s = String::from("utc,message\r\n");
        for r in rows {
            let value = r.message.replace('"', "\"\"");
            let guard = if value.trim_start().starts_with(['=', '+', '-', '@']) {
                "'"
            } else {
                ""
            };
            s += &format!("{},\"{guard}{value}\"\r\n", r.utc);
        }
        s.into_bytes()
    }
    // Compact and expanded windows can be visible at the same time.
    pub fn cached(&self, v: &View, w: f64, h: f64) -> std::sync::Arc<Scene> {
        let mut cache = self.cache.borrow_mut();
        if let Some(c) = cache.iter().find(|c| c.w == w && c.h == h && c.view == *v) {
            return c.scene.clone();
        }
        let scene = std::sync::Arc::new(self.scene(v, w, h));
        if cache.len() >= 2 {
            cache.pop_front();
        }
        cache.push_back(Cached {
            view: v.clone(),
            w,
            h,
            scene: scene.clone(),
        });
        scene
    }
    pub fn scene(&self, v: &View, w: f64, h: f64) -> Scene {
        let mut out = Scene::default();
        let home = v.location();
        out.receiver = home.is_some();
        let anchor = ring_center(home, self.estimate, self.anchor);
        out.center = match anchor {
            Some((a, b)) => {
                let label = if out.receiver {
                    "Manual receiver location"
                } else if self.estimate.is_some() {
                    "Estimated traffic center"
                } else if self
                    .data
                    .as_ref()
                    .is_some_and(|b| matches!(b.kind, Kind::Adsb | Kind::Uat))
                {
                    "First aircraft position"
                } else {
                    "First reported position"
                };
                format!("{label}  {a:.3}, {b:.3}")
            }
            None => "Waiting for a position".into(),
        };
        let Some(b) = &self.data else { return out };
        let (then, n) = self.recent.front().copied().unwrap_or_default();
        let rate = (b.valid - n) as f64 * 1000. / (b.now - then).max(1000) as f64;
        out.mapped = self.mapped();
        out.air = self.air();
        out.highlight = self.weather()
            && self
                .history
                .front()
                .is_some_and(|e| matches_area(&v.codes, &e.message));
        out.summary = if out.mapped {
            let recent = recent_positions(&b.tracks, b.now, out.air);
            let label = if recent == 1 {
                "a recent position"
            } else {
                "recent positions"
            };
            format!(
                "{} tracked   {recent} with {label}   {rate:.1}/s   {} reports   {}{} IDs   {} rejected candidates",
                b.tracks.len(),
                b.valid,
                b.unique,
                if b.unique >= 4096 { "+" } else { "" },
                b.rejected,
            )
        } else if self.weather() {
            format!("{} confirmed alerts", b.valid)
        } else {
            format!("{} reports", b.valid)
        };
        if !b.diagnostics.is_empty() {
            out.summary.push('\n');
            out.summary.push_str(&b.diagnostics);
        }
        if self.station == home {
            out.range = self.sectors;
            for (val, history) in out.typical.iter_mut().zip(&self.distances) {
                if history.len() >= 5 {
                    let mut values = history.iter().copied().collect::<Vec<_>>();
                    values.sort_unstable_by(f64::total_cmp);
                    let i = values.len() / 2;
                    *val = Some((values[i] + values[(values.len() - 1) / 2]) * 0.5);
                }
            }
        }
        let scale = w.min(h).max(1.) / (2. * v.radius());
        out.spacing = v.radius() / 3. * scale;
        let limits = v.limits();
        out.invalid_limits = out.air && limits.is_none();
        let q = v.query.trim().to_ascii_lowercase();
        let within = v
            .within
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n > 0.);
        let limit = out.air && !v.within.trim().is_empty();
        if limit && (within.is_none() || home.is_none()) {
            out.warning = "Enter a receiver position and positive distance in NM".into();
        }
        let category = v.category.trim().to_ascii_lowercase();
        let mut geom = self.geometry.borrow_mut();
        let mut bearing = |p: Position| geom.offset(anchor.unwrap_or(p), p);
        let mut tracks: Vec<_> = b
            .tracks
            .iter()
            .filter(|t| !out.air || limits.is_some_and(|(l, h)| in_band(t.feet, l, h)))
            .filter(|t| {
                !out.air
                    || ((!v.watched_only || v.watched(t))
                        && (v.phase == 0
                            || (v.phase == 1 && t.airborne)
                            || (v.phase == 2 && t.ground))
                        && (category.is_empty()
                            || t.category.to_ascii_lowercase().contains(&category))
                        && (!limit
                            || home.is_some()
                                && within.zip(t.pos).is_some_and(|(d, p)| bearing(p).0 <= d)))
            })
            .filter(|t| q.is_empty() || t.text().to_ascii_lowercase().contains(&q))
            .collect();
        let mut origin = [w / 2. + v.pan[0] * scale, h / 2. + v.pan[1] * scale];
        if v.follow
            && let Some((a, p)) = anchor.zip(
                tracks
                    .iter()
                    .find(|t| t.id == v.selected)
                    .and_then(|t| t.pos),
            )
        {
            let (d, bearing) = course(a, p);
            let delta = polar(d * scale, bearing);
            origin = [w / 2. - delta[0], h / 2. - delta[1]];
        }
        out.origin = origin;
        if v.coverage && out.receiver {
            for (i, nm) in out.range.iter().enumerate() {
                if *nm > 0. {
                    out.coverage.push(
                        (-4..=4)
                            .map(|j| {
                                add(
                                    origin,
                                    polar(nm * scale, 45. * i as f64 + 5.625 * f64::from(j)),
                                )
                            })
                            .collect(),
                    );
                }
            }
        }
        let mut project = |p: Position| {
            let (r, a) = bearing(p);
            add(origin, polar(r * scale, a))
        };
        if out.air && anchor.is_some() {
            for (i, line) in v
                .runways
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .enumerate()
            {
                if i >= 32 {
                    out.warning = "Up to 32 airport references".into();
                    break;
                }
                if let Some((name, a, b)) = runway(line) {
                    out.fields.push(Runway {
                        label: name.into(),
                        start: project(a),
                        end: project(b),
                    });
                } else {
                    out.warning = format!("Check airport reference {}", i + 1);
                }
            }
        }
        let name = |t: &&Track| {
            if t.name.is_empty() || b.kind == Kind::Aprs {
                t.id.clone()
            } else {
                t.name.clone()
            }
        };
        let distance = |t: &&Track| home.zip(t.pos).map(|(a, p)| course(a, p).0);
        if v.sort == 3 {
            tracks.sort_by_cached_key(|t| distance(t).unwrap_or(f64::INFINITY).to_bits());
            if v.reverse {
                tracks.reverse();
            }
        } else {
            tracks.sort_by(|a, c| {
                let ord = match v.sort {
                    0 => {
                        fn key(t: &Track, aprs: bool) -> &str {
                            if t.name.is_empty() || aprs {
                                &t.id
                            } else {
                                &t.name
                            }
                        }
                        key(a, b.kind == Kind::Aprs).cmp(key(c, b.kind == Kind::Aprs))
                    }
                    1 => c.feet.cmp(&a.feet),
                    2 => c
                        .speed
                        .partial_cmp(&a.speed)
                        .unwrap_or(std::cmp::Ordering::Equal),
                    _ => c.at.cmp(&a.at),
                };
                if v.reverse { ord.reverse() } else { ord }
            });
        }
        let mut occupied = vec![];
        for field in &out.fields {
            let [x, y] = field.start;
            occupied.push([x - 3., y - 13., x + field.label.len() as f64 * 7., y + 3.]);
        }
        for t in &tracks {
            if t.id == v.selected
                && let Some(series) = self.history_air.get(&t.id)
            {
                let points = |values: &VecDeque<(u64, f64)>| {
                    values
                        .iter()
                        .filter(|(stamp, _)| fresh(b.now, *stamp, 60000))
                        .map(|(stamp, n)| [(b.now - stamp) as f64 / 1000., *n])
                        .collect()
                };
                out.altitudes = points(&series.altitude);
                out.levels = points(&series.level);
            }
            let range = home.zip(t.pos).map(|(a, p)| course(a, p));
            let age = (b.now - t.at) / 1000;
            let fix = if t.pos.is_some() {
                format!("   fix {} s ago", (b.now - t.fix) / 1000)
            } else {
                "   No current position".into()
            };
            let range_label = range
                .map(|(d, a)| format!("   {d:.1} NM  {:03}°T", a.round() as u32 % 360))
                .unwrap_or_default();
            out.rows.push(Row {
                id: t.id.clone(),
                name: name(t),
                watched: v.watched(t),
                alt: t.alt.clone(),
                motion: t.motion.clone(),
                age,
                distance: range.map(|r| r.0),
                bearing: range.map(|r| r.1),
                detail: format!("{}{}   Heard {age} s ago{fix}", t.text(), range_label),
                point: t.pos.map(&mut project),
            });
            if let Some(p) = t.pos {
                let [x, y] = project(p);
                occupied.push([x - 5., y - 5., x + 5., y + 5.]);
            }
        }
        // Reserve space for visible symbols first, then the selected label.
        tracks.sort_by_key(|t| (t.id != v.selected, !v.watched(t)));
        for t in tracks {
            let Some(p) = t.pos else { continue };
            let pos = project(p);
            let [x, y] = pos;
            if x < 0. || y < 0. || x > w || y > h {
                continue;
            }
            let selected = t.id == v.selected;
            let direction = t.course.filter(|_| t.speed.is_some_and(|k| k > 0.));
            let vector = direction
                .zip(t.speed)
                .filter(|_| v.minutes > 0 && (!v.selected_only || selected))
                .map(|(a, k)| add(pos, polar(vector_nm(k, v.minutes) * scale, a)));
            let label = if out.air
                && let Some(series) = self.history_air.get(&t.id)
            {
                series.label_for(t, v)
            } else {
                name(&t)
            };
            let mut links = Vec::new();
            let mut previous = (t.fix, pos);
            let trail = t
                .trail
                .iter()
                .rev()
                .filter(|(time, _)| fresh(b.now, *time, if out.air { 90000 } else { 900000 }))
                .take(v.trail.min(24) as usize)
                .map(|(stamp, p)| {
                    let point = project(*p);
                    if v.connected && out.air && connect(previous.0, *stamp) {
                        links.push([
                            previous.1[0],
                            previous.1[1],
                            point[0],
                            point[1],
                            1. - (b.now - stamp) as f64 / 90000.,
                        ]);
                    }
                    previous = (*stamp, point);
                    point
                })
                .collect();
            out.marks.push(Mark {
                id: t.id.clone(),
                pos,
                label,
                watched: v.watched(t),
                corner: None,
                trail,
                links,
                direction,
                symbol: symbol(pos, direction, t.category),
                vector,
                faded: !recent_position(t, b.now, out.air),
            });
        }
        // Place the selected label first, after every visible prediction is known.
        for i in 0..out.marks.len() {
            let mark = &out.marks[i];
            if mark.label.is_empty() || !v.labels && mark.id != v.selected {
                continue;
            }
            let width = (mark.label.lines().map(str::len).max().unwrap_or(0) * 8 + 8) as f64;
            let height = if out.air { 34. } else { 19. };
            out.marks[i].corner =
                place(mark.pos, [width, height], [w, h], &mut occupied, &out.marks);
        }
        out.marks.reverse();
        out
    }
}
// A single short path per known airborne type. Keep the ordinary dot
// when course is unknown instead of inventing a heading.
fn symbol(p: Point, course: Option<f64>, category: &str) -> Vec<Point> {
    let Some(a) = course else { return vec![] };
    let shape: &[(f64, f64)] = match category {
        "Helicopter" => &[
            (0., 6.),
            (-4., 2.),
            (4., 2.),
            (0., 6.),
            (0., -6.),
            (-3., -6.),
            (3., -6.),
        ],
        "Glider" => &[(0., 5.), (0., 1.), (-8., 1.), (8., 1.), (0., 1.), (0., -6.)],
        "Heavy" | "Large" | "High vortex" => &[
            (0., 7.),
            (0., 3.),
            (-8., -2.),
            (0., 1.),
            (8., -2.),
            (0., 3.),
            (0., -5.),
            (-3., -7.),
            (3., -7.),
        ],
        "Small" | "Light" | "Ultralight" | "High performance" => &[
            (0., 7.),
            (0., 2.),
            (-6., 0.),
            (0., 2.),
            (6., 0.),
            (0., 2.),
            (0., -6.),
            (-2., -6.),
            (2., -6.),
        ],
        _ => return vec![],
    };
    let forward = polar(1., a);
    let side = polar(1., a + 90.);
    shape
        .iter()
        .map(|&(x, y)| {
            [
                p[0] + forward[0] * y + side[0] * x,
                p[1] + forward[1] * y + side[1] * x,
            ]
        })
        .collect()
}
// Separating axes of a rectangle and a finite line segment. A gap on x,
// y or the segment normal is sufficient. Touching the padded edge counts
// as a collision. No slopes or special cases for vertical tracks.
pub(crate) fn clear_of_track(
    [left, top, right, bottom]: [f64; 4],
    [x, y]: Point,
    [u, v]: Point,
) -> bool {
    if x.max(u) < left || x.min(u) > right || y.max(v) < top || y.min(v) > bottom {
        return true;
    }
    let (nx, ny) = (y - v, u - x);
    let line = nx * x + ny * y;
    let (a, b) = (nx * left, nx * right);
    let (c, d) = (ny * top, ny * bottom);
    line < a.min(b) + c.min(d) || line > a.max(b) + c.max(d)
}

fn place(
    [x, y]: Point,
    [width, height]: Point,
    [w, h]: Point,
    used: &mut Vec<[f64; 4]>,
    marks: &[Mark],
) -> Option<Point> {
    for offset in [14., 48., 84.] {
        for a in [x + 16., x - width - 16.] {
            for b in [y - height - offset, y + offset] {
                if a >= 14.
                    && b >= 14.
                    && a + width < w - 14.
                    && b + height < h - 14.
                    && used
                        .iter()
                        .all(|r| a >= r[2] || a + width <= r[0] || b >= r[3] || b + height <= r[1])
                    && marks.iter().all(|m| {
                        m.vector.is_none_or(|end| {
                            clear_of_track(
                                [a - 3., b - 3., a + width + 3., b + height + 3.],
                                m.pos,
                                end,
                            )
                        })
                    })
                {
                    used.push([a, b, a + width, b + height]);
                    return Some([a, b]);
                }
            }
        }
    }
    None
}
#[derive(Default)]
pub struct Band(pub VecDeque<Observation>);
impl Band {
    pub fn add(&mut self, s: Observation) {
        if self.0.back().is_some_and(|o| o.end_ms > s.end_ms) {
            self.0.clear()
        }
        self.0.push_back(s);
        while self.0.len() > 16384 || self.0.front().is_some_and(|o| o.end_ms + 900000 < s.end_ms) {
            self.0.pop_front();
        }
    }
    /// Oldest bucket first. No observations is distinct from observed silence.
    pub(crate) fn cell(age: u64, minutes: u32) -> Option<usize> {
        let width = u64::from(minutes.clamp(1, 15)) * 2000;
        (age < 30 * width).then(|| 29 - (age / width) as usize)
    }
    pub fn timeline(&self, minutes: u32) -> BTreeMap<u64, [u8; 30]> {
        let end = self.0.back().map_or(0, |s| s.end_ms);
        let mut map = BTreeMap::new();
        for o in self.0.iter().rev() {
            let Some(bin) = Self::cell(end - o.end_ms, minutes) else {
                break;
            };
            if o.samples == 0 {
                continue;
            }
            let slot = &mut map.entry(o.hz).or_insert([0u8; 30])[bin];
            *slot = (*slot).max(if o.busy > 0 { 2 } else { 1 });
        }
        map
    }
    pub fn rows(&self, minutes: u32) -> Vec<(u64, f64)> {
        let end = self.0.back().map_or(0, |o| o.end_ms);
        let mut bins = BTreeMap::new();
        for o in self
            .0
            .iter()
            .rev()
            .take_while(|o| end - o.end_ms < 60000 * u64::from(minutes.clamp(1, 15)))
        {
            let (active, total) = bins.entry(o.hz).or_insert((0u64, 0u64));
            *active += o.busy;
            *total += o.samples;
        }
        bins.into_iter()
            .filter(|(_, (_, n))| *n > 0)
            .map(|(hz, (a, n))| (hz, 100. * a as f64 / n as f64))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(now: u64, tracks: Vec<Track>) -> Box<Batch> {
        Box::new(Batch {
            now,
            kind: Kind::Adsb,
            valid: 1,
            diagnostics: String::new(),
            rejected: 1,
            unique: tracks.len(),
            tracks: tracks.into(),
            reports: Default::default(),
        })
    }
    fn flight(id: &str, loc: Position) -> Track {
        Track {
            id: id.into(),
            pos: Some(loc),
            speed: Some(300.),
            course: Some(90.),
            vertical: Some(-640),
            feet: Some(34800),
            alt: "34800 ft".into(),
            at: 1000,
            fix: 1000,
            ..Default::default()
        }
    }
    #[test]
    fn incremental_label_refreshes_on_altitude_name_and_preferences() {
        let mut v = View::default();
        let series = History::default();
        let mut t = flight("ID", (0., 0.));
        let a = series.label_for(&t, &v);
        assert!(a.contains("ID") && a.contains("348"));
        t.pos = Some((10., 20.));
        t.db = Some(-17.);
        assert_eq!(a, series.label_for(&t, &v));
        t.feet = Some(12000);
        t.name = "AAL123".into();
        let b = series.label_for(&t, &v);
        assert!(b.contains("120") && b.contains("AAL123"));
        v.altitude = false;
        assert!(!series.label_for(&t, &v).contains("120"));
    }
    #[test]
    fn cached_history_filters_reference_points_and_medians() {
        let mut b = Board::default();
        let mut v = View {
            lat: "0".into(),
            lon: "0".into(),
            runways: "TEST 0 0 0.01 0\nBAD 90 0 0 0".into(),
            phase: 1,
            within: "20".into(),
            category: "HEAVY".into(),
            watch: vec!["F1".into()],
            watched_only: true,
            selected: "F1".into(),
            ..Default::default()
        };
        b.locate(v.location());
        for i in 1..=70 {
            let mut t = flight("F1", (0., if i == 1 { 1. } else { 0.1 }));
            t.fix = i * 1000;
            t.at = t.fix;
            t.alt_time = t.at;
            t.airborne = true;
            t.category = "Heavy";
            t.db = Some(-21.);
            b.ingest(batch(t.at, vec![t]));
        }
        let frame = b.cached(&v, 600., 600.);
        assert_eq!(frame.rows.len(), 1);
        assert_eq!(frame.fields.len(), 1);
        assert_eq!(frame.altitudes.len(), 60);
        assert_eq!(frame.levels.len(), 60);
        assert!((frame.typical[2].unwrap() - 6.).abs() < 0.05);
        assert!(std::sync::Arc::ptr_eq(&frame, &b.cached(&v, 600., 600.)));
        v.phase = 2;
        assert!(b.cached(&v, 600., 600.).rows.is_empty());
        v.phase = 1;
        v.within = "5".into();
        assert!(b.cached(&v, 600., 600.).rows.is_empty());
        v.within = "20".into();
        v.watch.clear();
        assert!(b.cached(&v, 600., 600.).rows.is_empty());
        b.ingest(batch(72000, vec![]));
        assert!(b.history_air.is_empty());
        assert!(connect(6000, 0) && !connect(6001, 0) && !connect(0, 1));
        assert!(runway("BAD NaN 0").is_none());
    }
    #[test]
    #[ignore = "local map throughput benchmark"]
    fn repeated_dense_map_frames() {
        let mut b = Board::default();
        let v = View {
            lat: "0".into(),
            lon: "0".into(),
            ..Default::default()
        };
        b.ingest(batch(
            1000,
            (0..100)
                .map(|i| {
                    flight(
                        &format!("ID{i}"),
                        ((i % 10) as f64 / 12., (i / 10) as f64 / 12.),
                    )
                })
                .collect(),
        ));
        let now = std::time::Instant::now();
        for _ in 0..200 {
            std::hint::black_box(b.scene(&v, 1000., 800.));
        }
        let old = now.elapsed();
        let now = std::time::Instant::now();
        for i in 0..200 {
            if i % 4 == 0 {
                b.cache.get_mut().clear();
            }
            std::hint::black_box(b.cached(&v, 1000., 800.));
        }
        eprintln!(
            "200 static views, 100 targets: full {old:?}, reuse on 3/4 views {:?}",
            now.elapsed()
        );
    }
    #[test]
    fn category_icons_and_measured_sectors() {
        let mut b = Board::default();
        let mut v = View {
            coverage: true,
            ..Default::default()
        };
        let mut t = flight("X", (0., 0.1));
        t.category = "Heavy";
        b.ingest(batch(1000, vec![t]));
        assert!(b.scene(&v, 600., 600.).coverage.is_empty());
        v.lat = "0".into();
        v.lon = "0".into();
        b.locate(v.location());
        b.sectors = [0.; 8];
        b.sectors[2] = 40.;
        let s = b.scene(&v, 600., 600.);
        assert_eq!(s.coverage.len(), 1);
        assert_eq!(s.coverage[0][4], [400., 300.]);
        assert_eq!(s.marks[0].symbol[0][0], s.marks[0].pos[0] + 7.);
        assert!(symbol([0.; 2], None, "Heavy").is_empty());
        v.coverage = false;
        assert!(b.scene(&v, 600., 600.).coverage.is_empty());
    }
    #[test]
    fn filter_watch_follow_and_surface() {
        let mut v = View {
            selected: "A".into(),
            watch: vec!["a".into()],
            lower: "30000".into(),
            upper: "34800".into(),
            follow: true,
            altitude: false,
            callsign: false,
            trend: false,
            ..Default::default()
        };
        let mut board = Board::default();
        let mut ground = flight("G", (0., 0.));
        ground.pos = None;
        ground.feet = None;
        ground.ground = true;
        ground.surface = Some((0, 0, false));
        board.ingest(batch(
            1200,
            vec![flight("B", (1., 1.)), flight("A", (1., 1.5)), ground],
        ));
        let scene = board.scene(&v, 500., 300.);
        let a = scene.marks.iter().find(|m| m.id == "A").unwrap();
        assert_eq!(a.pos, [250., 150.]);
        assert!(a.watched);
        assert_eq!(a.label, "300");
        assert_eq!(scene.rows.len(), 2);
        v.upper = "10000".into();
        assert!(board.scene(&v, 300., 300.).invalid_limits);
        v.lower.clear();
        v.upper.clear();
        v.follow = false;
        assert!(
            board
                .scene(&v, 300., 300.)
                .rows
                .iter()
                .find(|r| r.id == "G")
                .unwrap()
                .point
                .is_none()
        );
        board.locate(Some((0., 0.)));
        v.lat = "0".into();
        v.lon = "0".into();
        assert_eq!(
            board
                .scene(&v, 300., 300.)
                .rows
                .iter()
                .find(|r| r.id == "G")
                .unwrap()
                .distance,
            Some(0.)
        );
        assert_eq!(
            String::from_utf8(board.coverage()).unwrap().lines().count(),
            9
        );
        board.locate(None);
        assert!(board.extent().is_none());
    }
    #[test]
    fn timeline_gaps_are_not_idle() {
        let mut band = Band::default();
        for (end_ms, busy) in [(0, 1), (2000, 0), (59999, 1), (60000, 0)] {
            band.add(Observation {
                hz: 1,
                samples: 10,
                busy,
                end_ms,
            });
        }
        let row = band.timeline(1)[&1];
        assert_eq!((row[0], row[1], row[29]), (1, 0, 2));
    }
    #[test]
    fn reception_statistics_need_fresh_aircraft_and_real_receiver_coordinates() {
        let mut board = Board::default();
        let track = flight("ABCDEF", (0., 1.));
        board.ingest(batch(1000, vec![track.clone()]));
        assert_eq!(board.active_aircraft(), 1);
        assert!(board.extent().is_none());
        board.locate(Some((0., 0.)));
        assert!((board.extent().unwrap() - 60.).abs() < 0.001);
        board.ingest(batch(32000, vec![track]));
        assert_eq!(board.active_aircraft(), 0);
        assert!(board.extent().is_none());
    }
    #[test]
    fn recent_positions_ignore_noise_filters_and_identity_updates() {
        for kind in [Kind::Adsb, Kind::Uat, Kind::Ais, Kind::AisDual, Kind::Aprs] {
            let mut board = Board::default();
            let cutoff = if matches!(kind, Kind::Adsb | Kind::Uat) {
                12_000
            } else {
                300_000
            };
            let now = 1_000 + cutoff;
            let mut stale = flight("A", (0., 0.));
            stale.at = now; // A fresh identity report does not update the fix.
            let mut current = flight("B", (0., 0.1));
            current.fix = 1_001;
            current.at = 1_001;
            let mut missing = flight("C", (0., 0.2));
            missing.pos = None;
            missing.fix = now;
            missing.at = now;
            let mut b = batch(now, vec![stale, current, missing]);
            b.kind = kind;
            b.valid = 166;
            b.rejected = 929_360;
            b.diagnostics = "162 clean  4 corrected".into();
            board.ingest(b);
            let mut v = View::default();
            let scene = board.scene(&v, 400., 400.);
            assert_eq!(scene.marks.len(), 2);
            assert_eq!(scene.marks.iter().filter(|m| !m.faded).count(), 1);
            assert!(
                scene
                    .summary
                    .starts_with("3 tracked   1 with a recent position")
            );
            assert!(scene.summary.contains("166 reports"));
            assert!(scene.summary.contains("929360 rejected candidates"));
            assert!(scene.summary.contains("162 clean  4 corrected"));
            assert!(!scene.summary.contains('%'));
            v.query = "unmatched".into();
            let filtered = board.scene(&v, 400., 400.);
            assert!(filtered.marks.is_empty());
            assert_eq!(filtered.summary, scene.summary);
        }
    }

    #[test]
    fn recent_positions_expire_and_reset_without_counting_unresolved_ground_tracks() {
        let mut board = Board::default();
        let mut v = View::default();
        let read = |board: &Board, v: &View| board.scene(v, 400., 400.).summary;
        let mut ground = flight("G", (0., 0.));
        ground.pos = None;
        ground.surface = Some((0, 0, false));
        board.ingest(batch(1_000, vec![ground.clone()]));
        assert!(read(&board, &v).contains("0 with recent positions"));
        v.lat = "0".into();
        v.lon = "0".into();
        board.locate(v.location());
        assert!(read(&board, &v).contains("1 with a recent position"));
        board.ingest(batch(13_000, vec![ground]));
        assert!(read(&board, &v).contains("0 with recent positions"));
        board.ingest(batch(0, vec![]));
        assert!(read(&board, &v).starts_with("0 tracked   0 with recent positions"));
        let mut weather = batch(0, vec![]);
        weather.kind = Kind::Same;
        board.ingest(weather);
        assert_eq!(read(&board, &v), "1 confirmed alerts");
    }

    #[test]
    fn north_up_true_bearing_date_line_and_range_reset() {
        let mut v = View {
            lat: "0".into(),
            lon: "179.9".into(),
            ..View::default()
        };
        let mut board = Board::default();
        board.locate(v.location());
        let t = flight("ABCDEF", (0., -179.9));
        board.ingest(batch(1000, vec![t.clone()]));
        let out = board.scene(&v, 600., 600.);
        assert!((out.rows[0].distance.unwrap() - 12.).abs() < 1e-6);
        assert_eq!(out.rows[0].bearing.unwrap().round(), 90.);
        assert!((out.range[2] - 12.).abs() < 1e-6);
        assert!(out.marks[0].pos[0] > 300.);
        assert!(out.summary.contains("1 with a recent position"));
        board.reset_range();
        board.ingest(batch(2000, vec![t]));
        assert_eq!(board.scene(&v, 600., 600.).range, [0.; 8]);
        v.lat = "NaN".into();
        assert!(v.location().is_none());
        v.lat = "91".into();
        assert!(v.location().is_none());
        v.lat = "0".into();
        v.lon = "181".into();
        assert!(v.location().is_none());
        assert_eq!(SECTORS[sector(359)], "N");
        assert_eq!(SORT[0], "Callsign");
    }
    #[test]
    fn labels_tracks_selection_zoom_and_search() {
        let mut v = View {
            selected: "000001".into(),
            selected_only: true,
            minutes: 2,
            trail: 1,
            ..View::default()
        };
        let mut board = Board::default();
        let mut a = flight("000001", (0., 0.));
        a.name = "AAL123".into();
        a.trail = VecDeque::from([(100, (0., -0.1)), (200, (0., -0.05))]);
        let mut b = flight("000002", (0., 0.));
        b.feet = Some(35100);
        b.speed = Some(220.);
        board.ingest(batch(13000, vec![a, b]));
        let scene = board.scene(&v, 600., 600.);
        let m = &scene.marks[1];
        assert_eq!(m.label, "AAL123\n348- 300");
        assert_eq!(m.trail.len(), 1);
        assert!(m.faded && m.corner.is_some());
        assert!(scene.marks[0].label.starts_with("000002"));
        assert!(scene.marks[0].vector.is_none());
        assert_ne!(m.corner, scene.marks[0].corner);
        let end = m.vector.unwrap();
        assert!((end[0] - m.pos[0] - 25.).abs() < 1e-6);
        assert_eq!(end[1], m.pos[1]);
        v.sort = 1;
        assert_eq!(board.scene(&v, 600., 600.).rows[0].id, "000002");
        v.sort = 2;
        assert_eq!(board.scene(&v, 600., 600.).rows[0].id, "000001");
        v.pan = [2., -3.];
        v.zoom(1);
        v.query = "aaL".into();
        v.minutes = 0;
        let filtered = board.scene(&v, 600., 600.);
        assert_eq!(filtered.marks.len(), 1);
        assert!(filtered.marks[0].vector.is_none());
        assert_eq!(filtered.origin, [310., 285.]);
        v.zoom(100);
        assert_eq!(v.ring, 0);
        v.zoom(-100);
        assert_eq!(v.ring, RINGS.len() - 1);
    }
    #[test]
    fn prediction_clearance_handles_edges_and_finite_segments() {
        let label = [10., 10., 30., 20.];
        for (start, end, clear) in [
            ([0., 10.], [35., 10.], false),
            ([20., 0.], [20., 30.], false),
            ([0., 0.], [10., 10.], false),
            ([25., 15.], [25., 15.], false),
            ([0., 0.], [9., 9.], true),
            ([0., 20.], [15., 0.], true),
            ([24., 19.], [40., 27.], false),
            ([0., 25.], [40., 21.], true),
        ] {
            assert_eq!(clear_of_track(label, start, end), clear);
            assert_eq!(clear_of_track(label, end, start), clear);
        }
    }

    #[test]
    fn predicted_tracks_miss_own_and_neighboring_labels() {
        let mut board = Board::default();
        let mut view = View {
            lat: "0".into(),
            lon: "0".into(),
            selected: "AC5B43".into(),
            minutes: 3,
            ring: 5,
            ..View::default()
        };
        let mut plane = flight("AC5B43", (0., 0.));
        plane.name = "SWA4774".into();
        plane.speed = Some(508.);
        plane.course = Some(142.);
        // At 10 NM per ring this projected line went through the second line
        // of the label when the position above the aircraft was occupied.
        let other = flight("000002", (0.05, 0.05));
        board.ingest(batch(1000, vec![plane.clone(), other]));
        let scene = board.scene(&view, 600., 600.);
        let selected = scene.marks.last().unwrap();
        let [x, y] = selected.vector.unwrap();
        assert!(((x - 300.).hypot(y - 300.) - 254.).abs() < 1e-6);
        assert!(x > 300. && y > 300.);
        assert_readable(&scene);

        // A later, unselected eastbound track cuts across the first candidate.
        let crossing = flight("000003", (0.05, -0.25));
        board.ingest(batch(1000, vec![plane, crossing]));
        assert_readable(&board.scene(&view, 600., 600.));
        view.selected_only = true;
        let scene = board.scene(&view, 600., 600.);
        assert_eq!(scene.marks.last().unwrap().corner, Some([316., 252.]));
        assert_eq!(scene.marks.iter().filter(|m| m.vector.is_some()).count(), 1);
        assert_readable(&scene);
    }

    fn assert_readable(scene: &Scene) {
        for label in &scene.marks {
            let [left, top] = label.corner.expect("room for both labels");
            let width = label.label.lines().map(str::len).max().unwrap() as f64 * 8. + 8.;
            for track in &scene.marks {
                let Some(end) = track.vector else { continue };
                // Independent pixel sampling of the drawn segment, including endpoints.
                for step in 0..=512 {
                    let t = f64::from(step) / 512.;
                    let [x, y] = add(
                        track.pos,
                        [(end[0] - track.pos[0]) * t, (end[1] - track.pos[1]) * t],
                    );
                    assert!(
                        x < left - 2. || x > left + width + 2. || y < top - 2. || y > top + 36.,
                        "{} projection crossed {} at {x},{y}",
                        track.id,
                        label.id
                    );
                }
            }
        }
    }

    #[test]
    fn traffic_center_excludes_outliers_and_stays_put_until_restart() {
        let mut board = Board::default();
        let mut view = View::default();
        let first = flight("AA0001", (15., 40.));
        board.ingest(batch(1000, vec![first.clone()]));
        assert!(
            board
                .scene(&view, 600., 600.)
                .center
                .starts_with("First aircraft position")
        );
        let mut tracks = vec![
            first,
            flight("AA0002", (15., 40.1)),
            flight("AA0003", (15., 40.2)),
        ];
        board.ingest(batch(2000, tracks.clone()));
        assert!(
            board
                .scene(&view, 600., 600.)
                .center
                .starts_with("First aircraft position")
        );
        tracks.push(flight("REMOTE", (68., -120.)));
        board.ingest(batch(9000, tracks));
        let auto = board.scene(&view, 600., 600.);
        assert_eq!(auto.center, "Estimated traffic center  15.000, 40.100");
        assert!(
            !auto.receiver
                && auto
                    .rows
                    .iter()
                    .all(|r| r.distance.is_none() && r.bearing.is_none())
        );
        assert_eq!(auto.rows.len(), 4); // Removing an outlier from the estimate keeps its report.
        board.ingest(batch(15000, vec![]));
        let mut next = vec![
            flight("B1", (20., 40.)),
            flight("B2", (20., 41.)),
            flight("B3", (20., 42.)),
        ];
        for t in &mut next {
            t.fix = 16000;
        }
        board.ingest(batch(16000, next));
        view.pan = [2., 3.];
        view.query = "B2".into();
        assert_eq!(board.scene(&view, 600., 600.).center, auto.center);
        view.lat = "20".into();
        assert!(!board.scene(&view, 600., 600.).receiver);
        view.lon = "41".into();
        let manual = board.scene(&view, 600., 600.);
        assert!(manual.receiver);
        assert_eq!(manual.center, "Manual receiver location  20.000, 41.000");
        assert_eq!(manual.rows[0].distance, Some(0.));
        view.lon.clear();
        assert_eq!(board.scene(&view, 600., 600.).center, auto.center);
        board.ingest(batch(1000, vec![]));
        assert_eq!(
            board.scene(&view, 600., 600.).center,
            "Waiting for a position"
        );
    }

    #[test]
    fn traffic_center_requires_fresh_fixes_and_handles_the_date_line() {
        let mut board = Board::default();
        let view = View::default();
        let mut tracks = vec![
            flight("1", (0., 179.8)),
            flight("2", (0., -179.9)),
            flight("3", (0., 179.9)),
        ];
        tracks[0].fix = 13000;
        tracks[1].fix = 13000;
        tracks[2].at = 13000; // Callsign heard now, but the position is exactly 12 seconds old.
        board.ingest(batch(13000, tracks.clone()));
        assert!(
            board
                .scene(&view, 600., 600.)
                .center
                .starts_with("First aircraft position")
        );
        tracks[2].fix = 13000;
        board.ingest(batch(13001, tracks));
        assert_eq!(
            board.scene(&view, 600., 600.).center,
            "Estimated traffic center  0.000, 179.900"
        );
        let mut other = batch(14000, vec![flight("4", (10., 20.))]);
        other.kind = Kind::Ais;
        board.ingest(other);
        assert_eq!(
            board.scene(&view, 600., 600.).center,
            "First reported position  10.000, 20.000"
        );
    }

    #[test]
    fn estimate_waits_for_three_inliers_and_accepts_coincident_fixes() {
        let mut board = Board::default();
        let mut positions = vec![
            flight("1", (30., 10.)),
            flight("2", (30., 10.)),
            flight("3", (39., 30.)),
        ];
        board.ingest(batch(8000, positions.clone()));
        assert_eq!(board.estimate, None);
        positions.push(flight("4", (30., 10.)));
        board.ingest(batch(8100, positions));
        assert!(course(board.estimate.unwrap(), (30., 10.)).0 < 0.001);
    }

    #[test]
    fn area_matches_and_report_export() {
        let mut b = Board::default();
        let mut data = batch(1000, vec![]);
        data.kind = Kind::Same;
        let message =
            "WXR Weekly test (RWT)  County codes 112086, 012011  Expires May 10 10:00 UTC";
        data.reports
            .extend((0..2001).map(|i| Report::new(i.to_string())));
        data.reports.push_back(Report::new("=cmd,\"alarm\"".into()));
        data.reports.push_back(Report::new(message.into()));
        b.ingest(data);
        assert_eq!(b.history.len(), 2000);
        assert!(matches_area("012086", message));
        assert!(matches_area("112011,012001", message));
        for code in ["212086", "", "1120", "abcdef", "012011,012x"] {
            assert!(!matches_area(code, message))
        }
        assert!(matches_area("012086", &message.replace("112086", "012000")));
        assert!(matches_area("012086", &message.replace("112086", "000000")));
        let csv = String::from_utf8(b.export("Alarm", true)).unwrap();
        assert!(csv.ends_with("\"'=cmd,\"\"alarm\"\"\"\r\n"));
        let json: serde_json::Value = serde_json::from_slice(&b.export("wxr", false)).unwrap();
        assert_eq!(json[0]["message"], message);
    }
    #[test]
    fn occupancy_uses_observed_samples_and_sliding_windows() {
        let mut band = Band::default();
        for (end_ms, samples, busy) in [(0, 100, 50), (60000, 300, 0), (120000, 100, 100)] {
            band.add(Observation {
                hz: 42,
                end_ms,
                samples,
                busy,
            });
        }
        assert_eq!(band.rows(1), vec![(42, 100.)]);
        assert_eq!(band.rows(5), vec![(42, 30.)]);
        band.add(Observation {
            hz: 123,
            end_ms: 1,
            samples: 10,
            busy: 0,
        });
        assert_eq!(band.rows(15), vec![(123, 0.)]);
    }
}
