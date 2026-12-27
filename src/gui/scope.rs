use super::*;
use egui::{
    Align2, ColorImage, FontId, Pos2, Rect, Sense, Shape, Stroke, TextureHandle, TextureOptions,
    pos2, vec2,
};

// Keep every frequency bin in the waterfall for zoom and pan. Limit history on memory-constrained devices.
const W: usize = 4096;
const H: usize = 768;
const MOBILE_MIB: usize = 16;
const DESKTOP_MIB: usize = 64;
const HISTORY_BYTES: usize = if cfg!(target_os = "android") {
    MOBILE_MIB << 20
} else {
    DESKTOP_MIB << 20
};
fn history_height(bins: usize) -> usize {
    (HISTORY_BYTES / bins).clamp(1, H)
}
// Zero is reserved for an unwritten row. Quantize only the saved pixels.
fn pack_db(db: f32) -> u8 {
    ((db + 160.) * (4. / 3.)).round().clamp(0., 254.) as u8 + 1
}
fn unpack_db(b: u8) -> f32 {
    f32::from(b.saturating_sub(1)) * 0.75 - 160.
}

#[derive(Default)]
pub struct Scope {
    pub(super) bins: Vec<f32>,
    peak: Vec<f32>,
    view: Option<(usize, f32, f32)>,
    dirty: usize,
    history: Vec<u8>,
    pub(super) measure: bool,
    pins: [Option<i64>; 2],
    second: bool,
    stamps: Vec<Option<i64>>,
    columns: usize,
    moving_marker: Option<(usize, u32)>,
    pub(super) scale: Option<(usize, f32, f32)>,
    wheel: f32,
    gesture: Option<(usize, bool, f32)>,
    pub(super) pan: Option<f32>,
    pan_drag: bool,
    follow: Option<(usize, u64, i32)>,
    drag_center: Option<u64>,
    texture: Option<TextureHandle>,
    row: usize,
    skip: usize,
    noise: Vec<f32>,
    pub(super) snr: Vec<f32>,
}
fn peak(bins: &[f32], lo: f32, hi: f32) -> f32 {
    if bins.is_empty() {
        return -160.;
    }
    let start = (lo * bins.len() as f32).max(0.) as usize;
    let end = (hi * bins.len() as f32).ceil() as usize;
    bins[start.min(bins.len())..end.min(bins.len())]
        .iter()
        .copied()
        .fold(-160., f32::max)
}
// Sum in linear power across the selected bandwidth. The median of
// exponential FFT noise power is ln(2) times its mean. Using the same
// window for the in-band and reference bins cancels its noise bandwidth.
fn band_snr(bins: &[f32], lo: f32, hi: f32, median: f32) -> f32 {
    let n = bins.len();
    let first = (lo * n as f32).floor().clamp(0., n as f32) as usize;
    let end = (hi * n as f32).ceil().clamp(0., n as f32) as usize;
    if first >= end {
        return 0.;
    }
    let total = bins[first..end]
        .iter()
        .map(|&db| 10f64.powf(((db - median) * 0.1) as f64))
        .sum::<f64>();
    let ratio = total * std::f64::consts::LN_2 / (end - first) as f64 - 1.;
    (10. * ratio.max(1.).log10()) as f32
}
impl Scope {
    pub fn push(&mut self, bins: &[f32], p: &Preferences) {
        if bins.is_empty() {
            return;
        }
        let group = if p.long_history {
            bins.len().div_ceil(HISTORY_BYTES / H).next_power_of_two()
        } else {
            1
        };
        let columns = bins.len().div_ceil(group);
        if self.bins.len() != bins.len() || self.columns != columns {
            self.columns = columns;
            self.bins = bins.to_vec();
            self.peak = bins.to_vec();
            self.history = vec![0; history_height(columns) * columns];
            self.stamps.clear();
            self.row = 0;
            self.skip = 0;
            self.view = None;
            self.dirty = 0;
        }
        for ((avg, peak), &v) in self.bins.iter_mut().zip(&mut self.peak).zip(bins) {
            *avg += (v - *avg) * p.smoothing;
            *peak = (*peak - p.decay / p.settings.fft_fps as f32).max(v);
        }
        // Estimate the floor using a decimated median so strong carriers have little influence.
        self.noise.clear();
        self.noise.extend(
            bins.iter()
                .step_by(bins.len().div_ceil(1024).max(1))
                .copied(),
        );
        let middle = self.noise.len() / 2;
        if self.noise.is_empty() {
            return;
        }
        let floor = *self.noise.select_nth_unstable_by(middle, f32::total_cmp).1;
        let rate = (p.settings.source.rate / p.settings.extra.decimate).max(1) as f32;
        self.snr.truncate(p.settings.tuning.vfos.len());
        for (i, v) in p.settings.tuning.vfos.iter().enumerate() {
            let (lo, hi) = v.limits();
            let estimate = band_snr(bins, 0.5 + lo / rate, 0.5 + hi / rate, floor);
            if let Some(prev) = self.snr.get_mut(i) {
                *prev += (estimate - *prev) * p.snr_response;
            } else {
                self.snr.push(estimate);
            }
        }
        if !p.waterfall {
            return;
        }
        if self.skip != 0 {
            self.skip -= 1;
            return;
        }
        self.skip = p.waterfall_stride.clamp(1, 10) - 1;
        let height = history_height(columns);
        self.row = (self.row + height - 1) % height;
        if p.stamps {
            self.stamps.resize(height, None);
            self.stamps[self.row] = Some(chrono::Utc::now().timestamp());
        } else if !self.stamps.is_empty() {
            self.stamps.clear();
        }
        let start = self.row * columns;
        for (dst, chunk) in self.history[start..start + columns]
            .iter_mut()
            .zip(bins.chunks(group))
        {
            *dst = pack_db(chunk.iter().copied().fold(f32::NEG_INFINITY, f32::max));
        }
        self.dirty = (self.dirty + 1).min(height);
    }
    fn render(
        &mut self,
        ctx: &egui::Context,
        view: (usize, f32, f32),
        scale: (usize, f32, f32),
        palette: &assets::Palette,
        full: bool,
    ) {
        if self.bins.is_empty() {
            return;
        }
        let (w, left, right) = view;
        let (_, floor, range) = scale;
        let n = self.columns;
        let height = history_height(n);
        let rebuild = self.texture.is_none()
            || self.scale.is_none()
            || self.view.is_none_or(|old| old.0 != w)
            || (full && (self.view != Some(view) || self.scale != Some(scale)));
        if !rebuild && self.dirty == 0 {
            return;
        }
        let step = (right - left) / w as f32;
        let render_line = |i: usize, out: &mut Vec<Color32>| {
            let line = &self.history[i * n..(i + 1) * n];
            if line[0] == 0 {
                out.resize(out.len() + w, BG);
                return;
            }
            out.extend((0..w).map(|px| {
                let a = left + step * px as f32;
                let lo = ((a * n as f32) as usize).min(n);
                let hi = (((a + step) * n as f32).ceil() as usize).min(n);
                let db = unpack_db(line[lo..hi].iter().copied().max().unwrap_or(0));
                palette.colors[((db - floor) * 255. / range).clamp(0., 255.) as usize]
            }));
        };
        if rebuild {
            let mut pixels = Vec::with_capacity(w * height);
            for row in 0..height {
                render_line(row, &mut pixels);
            }
            let img = ColorImage::new([w, height], pixels);
            if let Some(tex) = &mut self.texture {
                tex.set(img, TextureOptions::LINEAR);
            } else {
                self.texture = Some(ctx.load_texture("Waterfall", img, TextureOptions::LINEAR));
            }
            self.view = Some(view);
            self.scale = Some(scale);
        } else if let Some(tex) = &mut self.texture {
            for i in 0..self.dirty {
                let row = (self.row + i) % height;
                let mut pixels = Vec::with_capacity(w);
                render_line(row, &mut pixels);
                tex.set_partial(
                    [0, row],
                    ColorImage::new([w, 1], pixels),
                    TextureOptions::LINEAR,
                );
            }
        }
        self.dirty = 0;
    }
}
fn adjacent(vfos: &[Vfo], active: usize, up: bool) -> usize {
    let mut order = (0..vfos.len()).collect::<Vec<_>>();
    order.sort_unstable_by_key(|&i| (vfos[i].offset, i));
    let pos = order.iter().position(|&i| i == active).unwrap_or(0);
    order[if up {
        (pos + 1) % order.len()
    } else {
        (pos + order.len() - 1) % order.len()
    }]
}
fn band_color(kind: &str, colors: &std::collections::BTreeMap<String, [u8; 4]>) -> Color32 {
    if let Some(&[r, g, b, a]) = colors.get(kind) {
        return Color32::from_rgba_unmultiplied(r, g, b, a);
    }
    match kind {
        "amateur" => Color32::from_rgb(240, 105, 97),
        "aviation" => Color32::from_rgb(97, 212, 140),
        "broadcast" => Color32::from_rgb(83, 153, 246),
        "marine" => Color32::from_rgb(74, 211, 224),
        "military" => Color32::from_rgb(250, 205, 75),
        _ => Color32::from_rgb(102, 137, 165),
    }
}
// Give every dial a usable center handle, even when the entire filter is subpixel.
fn channel_at(
    vfos: &[Vfo],
    x: impl Fn(f32) -> f32,
    pointer: f32,
    active: usize,
) -> Option<(usize, bool)> {
    vfos.iter()
        .enumerate()
        .filter_map(|(i, v)| {
            if v.disabled {
                return None;
            }
            let (l, r) = v.limits();
            let (l, r) = (x(l), x(r));
            let dial = (pointer - x(v.offset as f32)).abs();
            let edge_dist = match v.mode {
                Mode::LSB => (pointer - l).abs(),
                Mode::USB => (pointer - r).abs(),
                _ => (pointer - l).abs().min((pointer - r).abs()),
            };
            let edge = !(v.mode == Mode::RAW && v.raw_rate_lock)
                && r - l > 10.
                && dial > 5.
                && edge_dist <= 5.;
            (edge || dial <= 5. || (l..=r).contains(&pointer)).then_some((
                i,
                edge,
                if edge { edge_dist } else { dial },
            ))
        })
        .min_by(|a, b| {
            b.1.cmp(&a.1)
                .then(a.2.total_cmp(&b.2))
                .then((a.0 != active).cmp(&(b.0 != active)))
        })
        .map(|(i, e, _)| (i, e))
}
fn pan_scale(center: u64, requested: f32, range: f32, can_tune: bool) -> (u64, f32) {
    let view = requested.clamp(-range, range);
    let spill = (requested - view).round() as i64;
    let center = if can_tune && spill != 0 {
        center.saturating_add_signed(spill).min(100_000_000_000)
    } else {
        center
    };
    (center, view)
}
fn step_frequency(hz: u64, step: i32, ticks: i64, shift: bool, alt: bool) -> u64 {
    let base = i128::from(step.max(1));
    let step = if shift {
        base * 10
    } else if alt {
        (base / 10).max(1)
    } else {
        base
    };
    (((i128::from(hz) + step / 2) / step + i128::from(ticks)) * step).clamp(0, i128::from(u64::MAX))
        as u64
}
#[test]
fn wheel_tuning() {
    assert_eq!(step_frequency(99900000, 100000, 1, false, true), 99910000);
    assert_eq!(step_frequency(99900000, 100000, -1, true, false), 99000000);
    assert_eq!(step_frequency(0, 1, -1, false, true), 0);
    assert_eq!(step_frequency(u64::MAX, 1, 1, false, false), u64::MAX);
}
const SPLIT_MIN_PERCENT: u32 = 10;
const SPLIT_MAX_PERCENT: u32 = 90;
fn move_split(current: f32, dy: f32, available: f32) -> f32 {
    (current + dy / available.max(1.)).clamp(
        SPLIT_MIN_PERCENT as f32 / 100.,
        SPLIT_MAX_PERCENT as f32 / 100.,
    )
}
#[test]
fn divider_respects_both_panes() {
    assert_eq!(move_split(0.5, 100., 400.), 0.75);
    assert_eq!(move_split(0.5, 2000., 400.), 0.9);
    assert_eq!(move_split(0.5, -100., 0.), 0.1);
}
pub(super) fn max_zoom(rate: u32) -> f32 {
    (rate as f32 / 1000.).max(1.)
}
impl Radio {
    pub fn scope(&mut self, ui: &mut egui::Ui) {
        // Reserve space outside the plot so changing RDS text never obscures
        // the measurement or shifts the frequency under either cursor.
        let readout = self.scope.measure.then(|| {
            ui.allocate_exact_size(vec2(ui.available_width(), 21.), Sense::hover())
                .0
        });
        let s = ui.available_size().max(vec2(100., 120.));
        let (rect, response) = ui.allocate_exact_size(s, Sense::click_and_drag());
        let paint = ui.painter_at(rect);
        let p = &mut self.prefs;
        let scale = (p.palette, p.floor, p.range);
        let rate = self.rate.max(1) as f32;
        let tuning = &mut p.settings.tuning;
        if !ui.ctx().wants_keyboard_input() && ui.ctx().memory(|m| m.top_modal_layer().is_none()) {
            for (key, up) in [(egui::Key::PageUp, true), (egui::Key::PageDown, false)] {
                if ui.input(|i| i.key_pressed(key)) {
                    self.active = adjacent(&tuning.vfos, self.active, up);
                }
            }
        }
        let target = (self.active, tuning.center, tuning.vfos[self.active].offset);
        if self.scope.follow != Some(target) || p.zoom <= 1. {
            self.scope.pan = None;
            self.scope.follow = Some(target);
        }
        let selected = tuning.vfos[self.active].offset as f32;
        if response.hovered() {
            let scroll = ui.input(|i| {
                if i.modifiers.command {
                    i.raw_scroll_delta.y
                } else {
                    0.
                }
            });
            let next = (p.zoom * (scroll * 0.004).exp()).clamp(1., max_zoom(self.rate));
            if scroll != 0.
                && let Some(pt) = response.hover_pos()
            {
                let old_span = rate / p.zoom.max(1.);
                let range = (rate - old_span).max(0.) * 0.5;
                let old_mid = self.scope.pan.unwrap_or(selected).clamp(-range, range);
                self.scope.pan = Some(
                    old_mid
                        + ((pt.x - rect.left()) / rect.width() - 0.5) * (old_span - rate / next),
                );
            }
            p.zoom = next;
        }
        if response.double_clicked() && !self.scope.measure {
            self.scope.pan = None;
            p.zoom = 1.;
        }
        p.zoom = p.zoom.clamp(1., max_zoom(self.rate));
        let span = rate / p.zoom;
        let range = ((rate - span) * 0.5).max(0.);
        let mid = self
            .scope
            .gesture
            .filter(|_| response.dragged())
            .map(|(_, _, lo)| lo + span * 0.5)
            .or(self.scope.pan)
            .unwrap_or(selected)
            .clamp(-range, range);
        let lo = mid - span * 0.5;
        let left = lo / rate + 0.5;
        let right = left + span / rate;
        let x = |off: f32| rect.left() + (off - lo) / span * rect.width();
        let above = if p.band_pos == 1 { 23. } else { 0. };
        let below = if p.band_pos == 0 { 47. } else { 24. };
        let axis = rect.top()
            + above
            + (rect.height() - below - above) * if p.waterfall { p.split } else { 1. };
        let chart = Rect::from_min_max(rect.min + vec2(0., above), pos2(rect.right(), axis));
        let wf = Rect::from_min_max(pos2(rect.left(), axis + below), rect.max);
        let divider = if p.waterfall {
            let grip = Rect::from_center_size(
                pos2(rect.center().x, wf.top()),
                vec2(
                    rect.width(),
                    if cfg!(target_os = "android") {
                        24.
                    } else {
                        10.
                    },
                ),
            );
            Some(
                ui.interact(grip, response.id.with("divider"), Sense::click_and_drag())
                    .on_hover_cursor(egui::CursorIcon::ResizeVertical),
            )
        } else {
            None
        };
        let over_waterfall = p.waterfall && response.hover_pos().is_some_and(|pt| wf.contains(pt));
        let y = |db: f32| axis - chart.height() * ((db - p.floor) / p.range).clamp(0., 1.);
        let light = !ui.visuals().dark_mode;
        paint.rect_filled(rect, 0, ui.visuals().extreme_bg_color);
        if p.waterfall {
            let w = (rect.width() * ui.ctx().pixels_per_point())
                .round()
                .clamp(1., W as f32) as usize;
            self.scope.render(
                ui.ctx(),
                (w, left, right),
                scale,
                &self.palettes[p.palette],
                p.full_waterfall_update,
            );
        }
        if p.waterfall
            && let Some(tex) = &self.scope.texture
        {
            let cut = self.scope.row as f32 / history_height(self.scope.columns.max(1)) as f32;
            let seam = wf.bottom() - wf.height() * cut;
            for (y0, y1, v0, v1) in [(wf.top(), seam, cut, 1.), (seam, wf.bottom(), 0., cut)] {
                if y1 > y0 {
                    paint.image(
                        tex.id(),
                        Rect::from_min_max(pos2(wf.left(), y0), pos2(wf.right(), y1)),
                        Rect::from_min_max(pos2(0., v0), pos2(1., v1)),
                        Color32::WHITE,
                    );
                }
            }
        }
        let line = |a: Pos2, b: Pos2, color: Color32| {
            paint.line_segment([a, b], Stroke::new(1_f32, color));
        };
        let label = |pt: Pos2, align: Align2, text: String, color: Color32| {
            paint.text(pt, align, text, FontId::monospace(11.), color);
        };
        let grid = if light {
            Color32::from_rgb(215, 224, 233)
        } else {
            Color32::from_rgb(33, 49, 65)
        };
        let muted = ink(ui, Color32::from_rgb(150, 170, 190));
        let ny = ((chart.height() / 42.) as i32).max(2);
        for j in 0..=ny {
            let db = p.floor + p.range * (j as f32 / ny as f32);
            let yy = y(db);
            line(pos2(rect.left(), yy), pos2(rect.right(), yy), grid);
            label(
                pos2(rect.left() + 5., (yy - 7.).max(rect.top() + 7.)),
                Align2::LEFT_CENTER,
                format!("{db:.0}"),
                muted,
            );
        }
        let n = ((rect.width() / 108.) as usize).max(2);
        let raw = span / n as f32;
        let unit = 10_f32.powf(raw.log10().floor());
        let step = [1., 2., 5., 10.]
            .into_iter()
            .find(|m| unit * m >= raw)
            .unwrap_or(10.)
            * unit;
        let start = (lo / step).ceil() * step;
        for i in 0..=n + 1 {
            let offset = start + i as f32 * step;
            let xx = x(offset);
            line(pos2(xx, rect.top()), pos2(xx, axis + 4.), grid);
            let mhz = (tuning.center as f64 + offset as f64) / 1e6;
            if xx > rect.left() + 33. && xx < rect.right() - 33. {
                label(
                    pos2(xx, axis + 12.),
                    Align2::CENTER_CENTER,
                    format!("{mhz:.5}"),
                    muted,
                );
            }
        }
        let band_top = if p.band_pos == 1 {
            rect.top()
        } else {
            axis + 24.
        };
        for band in self.plans[p.plan].bands.iter().filter(|_| p.band_pos != 2) {
            let l = x((band.start - tuning.center as f64) as f32).max(rect.left());
            let r = x((band.end - tuning.center as f64) as f32).min(rect.right());
            if r > l {
                let b = Rect::from_min_max(pos2(l + 0.5, band_top), pos2(r, band_top + 21.));
                let tint = band_color(&band.kind, &p.band_colors);
                paint.rect_filled(b, 2, tint.linear_multiply(0.28));
                paint.rect_filled(
                    Rect::from_min_max(b.min, pos2(b.right(), b.top() + 2.)),
                    0,
                    tint,
                );
                if r - l > 50. {
                    paint.with_clip_rect(b).text(
                        b.center(),
                        Align2::CENTER_CENTER,
                        &band.name,
                        FontId::proportional(12.),
                        ui.visuals().text_color(),
                    );
                }
            }
        }
        let mut tip = None;
        for mark in &self.overlays {
            let [r, g, b] = mark.rgb;
            let tint = Color32::from_rgb(r, g, b);
            let mid = x(mark.offset as f32);
            let half = mark.width as f32 * 0.5;
            let left = x(mark.offset as f32 - half);
            let right = x(mark.offset as f32 + half);
            if right < rect.left() || left > rect.right() {
                continue;
            }
            for area in [chart, wf] {
                if half > 0. {
                    paint.rect_filled(
                        Rect::from_min_max(pos2(left, area.top()), pos2(right, area.bottom()))
                            .intersect(area),
                        0,
                        tint.gamma_multiply(0.16),
                    );
                }
                line(pos2(mid, area.top()), pos2(mid, area.bottom()), tint);
            }
            label(
                pos2(mid, chart.bottom() - 6.),
                Align2::CENTER_BOTTOM,
                mark.text().unwrap_or_default().to_owned(),
                tint,
            );
        }
        for (i, v) in tuning.vfos.iter().enumerate() {
            if v.disabled {
                continue;
            }
            let (l, r) = v.limits();
            let [r0, g0, b0] = p.colors[i];
            let c = Color32::from_rgb(r0, g0, b0);
            for area in [chart, wf] {
                if area == wf && !over_waterfall {
                    continue;
                }
                let c = if area == chart { ink(ui, c) } else { c };
                let region = Rect::from_min_max(pos2(x(l), area.top()), pos2(x(r), area.bottom()));
                if response.hover_pos().is_some_and(|p| region.contains(p))
                    && (tip.is_none() || i == self.active)
                {
                    let mut info = format!(
                        "{}  {} Hz  {:?}  {} Hz wide",
                        v.label(i),
                        tuning.center.saturating_add_signed(i64::from(v.offset)),
                        v.mode,
                        v.bandwidth
                    );
                    if self.session.is_some()
                        && let (Some(level), Some(snr)) =
                            (self.levels.get(i), self.scope.snr.get(i))
                    {
                        info.push_str(&format!("\n{level:.1} dBFS  SNR {snr:.1} dB"));
                    }
                    if v.mode == Mode::RAW && v.raw_rate_lock {
                        info.push_str("\nBandwidth locked to audio rate");
                    }
                    tip = Some(info);
                }
                if i == self.active {
                    for xx in [x(l), x(r)] {
                        line(
                            pos2(xx, area.top()),
                            pos2(xx, area.bottom()),
                            c.gamma_multiply(0.6),
                        );
                    }
                }
                paint.rect_filled(
                    region,
                    0,
                    c.gamma_multiply(if i == self.active { 0.16 } else { 0.08 }),
                );
                let xx = x(v.offset as f32);
                line(
                    pos2(xx, area.top()),
                    pos2(xx, area.bottom()),
                    c.gamma_multiply(0.85),
                );
            }
            label(
                pos2(x(v.offset as f32) + 5., chart.top() + 9.),
                Align2::LEFT_TOP,
                format!("{} {:?}", v.label(i), v.mode),
                ink(ui, c),
            );
        }
        if p.waterfall && p.library.labels != bookmarks::Labels::Off {
            let mut lanes = [rect.left(); 3];
            let mut marks: Vec<_> = p
                .library
                .lists
                .iter()
                .filter(|l| l.visible)
                .flat_map(|l| l.items.iter().map(move |b| (&l.name, b)))
                .filter_map(|(list, b)| {
                    let xx = x((b.hz as i128 - tuning.center as i128) as f32);
                    (rect.left()..=rect.right())
                        .contains(&xx)
                        .then_some((xx, b, list))
                })
                .collect();
            marks.sort_by_key(|(_, b, _)| b.hz);
            for (xx, b, list) in marks {
                let Some((lane, end)) = lanes.iter_mut().enumerate().find(|(_, end)| xx >= **end)
                else {
                    continue;
                };
                let bottom = p.library.labels == bookmarks::Labels::Bottom;
                let pad = 6. + lane as f32 * 20.;
                let yy = if bottom {
                    wf.bottom() - pad - 18.
                } else {
                    wf.top() + pad
                };
                if yy < wf.top() || yy + 18. > wf.bottom() {
                    continue;
                }
                line(
                    pos2(xx, if bottom { wf.bottom() } else { wf.top() }),
                    pos2(xx, yy + 9.),
                    ink(ui, AMBER),
                );
                // Use egui's contrasting text backdrop over changing waterfall colors.
                let area = paint.debug_text(
                    pos2(xx + 4., yy),
                    Align2::LEFT_TOP,
                    Color32::from_rgb(255, 236, 178),
                    &b.name,
                );
                *end = area.right() + 5.;
                if response.hover_pos().is_some_and(|pos| area.contains(pos)) {
                    tip = Some(format!(
                        "{list}: {}\n{} Hz  {:?}  {} Hz wide",
                        b.name, b.hz, b.mode, b.bw
                    ));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    if response.clicked() && self.tools.field.unlocked() {
                        if b.preset.is_some() {
                            if self.session.is_some() {
                                self.note = "Stop reception to load decoder settings".into();
                                return;
                            }
                            match b.restore(&mut p.settings, self.active) {
                                Ok(rate) => {
                                    self.rate = rate;
                                    self.note = "Loaded decoder settings".into()
                                }
                                Err(e) => self.note = e.to_string(),
                            }
                            return;
                        }
                        let can = tunable(p.settings.source.kind)
                            || p.settings.extra.rig_if != 0
                            || self.session.is_none();
                        if !super::tune_bookmark(
                            tuning,
                            self.active,
                            b,
                            self.rate,
                            can,
                            p.center_mode,
                        ) {
                            self.note = b.tune_error();
                        }
                        return;
                    }
                }
            }
        }
        let px = (rect.width().ceil() as usize).min(W);
        let trace = |bins: &[f32]| -> Vec<_> {
            (0..px)
                .map(|i| {
                    let u = i as f32 / px as f32;
                    let a = left + (right - left) * u;
                    pos2(
                        rect.left() + rect.width() * u,
                        y(peak(bins, a, a + (right - left) / px as f32)),
                    )
                })
                .collect()
        };
        if let Some(tip) = tip
            && !response.dragged()
        {
            response.clone().on_hover_text_at_pointer(tip);
        }
        if !self.scope.bins.is_empty() {
            if p.hold {
                paint.add(Shape::line(
                    trace(&self.scope.peak),
                    Stroke::new(1_f32, Color32::from_rgb(202, 139, 76)),
                ));
            }
            let pts = trace(&self.scope.bins);
            let mut mesh = egui::Mesh::default();
            for (i, &pt) in pts.iter().enumerate() {
                mesh.colored_vertex(pt, Color32::from_rgba_unmultiplied(54, 183, 229, 86));
                mesh.colored_vertex(
                    pos2(pt.x, axis),
                    Color32::from_rgba_unmultiplied(26, 97, 152, 9),
                );
                let j = 2 * i as u32;
                if j > 0 {
                    mesh.add_triangle(j - 2, j - 1, j);
                    mesh.add_triangle(j, j - 1, j + 1);
                }
            }
            paint.add(Shape::mesh(mesh));
            paint.add(Shape::line(
                pts,
                Stroke::new(1.3_f32, ink(ui, Color32::from_rgb(112, 207, 248))),
            ));
        }
        if p.station_overlay
            && tuning.vfos[self.active].mode == Mode::WFM
            && tuning.vfos[self.active].decode_rds
            && let Some(Some(station)) = self.stations.get(self.active)
        {
            // The first row of the spectrum is used for VFO labels.
            let at = chart.left_top() + vec2(36., 28.);
            let text = paint.layout(
                station.clone(),
                FontId::proportional(14.),
                ink(ui, MINT),
                (chart.width() - 58.).max(60.),
            );
            let overlay = paint.with_clip_rect(chart);
            overlay.rect_filled(
                Rect::from_min_size(at, text.size()).expand(3.),
                2.,
                ui.visuals().panel_fill.gamma_multiply(0.9),
            );
            overlay.galley(at, text, ink(ui, MINT));
        }
        if p.waterfall && p.stamps && !self.scope.stamps.is_empty() {
            let total = self.scope.stamps.len();
            let mut last = None;
            for i in 0..(wf.height() / 50.).max(1.) as usize {
                let n = (i as f32 * 50. / wf.height().max(1.) * total as f32) as usize;
                if let Some(t) = self.scope.stamps[(self.scope.row + n) % total]
                    && last != Some(t)
                    && let Some(time) = chrono::DateTime::from_timestamp(t, 0)
                {
                    let at = wf.left_top() + vec2(2., i as f32 * 50. + 3.);
                    let painter = paint.with_clip_rect(wf);
                    painter.rect_filled(
                        Rect::from_min_size(at, vec2(67., 16.)),
                        1.,
                        Color32::from_black_alpha(180),
                    );
                    painter.text(
                        at + vec2(3., 1.),
                        Align2::LEFT_TOP,
                        time.format("%H:%M:%SZ").to_string(),
                        FontId::monospace(11.),
                        Color32::WHITE,
                    );
                    last = Some(t);
                }
            }
        }
        if !ui.is_enabled() {
            self.scope.gesture = None;
            self.scope.drag_center = None;
            self.scope.pan_drag = false;
            return;
        }
        if let Some(handle) = divider {
            let active = handle.hovered() || handle.is_pointer_button_down_on() || handle.dragged();
            let color = if active {
                ui.visuals().selection.stroke.color
            } else {
                Color32::from_gray(150)
            };
            let center = pos2(rect.center().x, wf.top());
            paint.rect_filled(Rect::from_center_size(center, vec2(52., 4.)), 2, color);
            if handle.double_clicked() {
                p.split = 0.45;
            } else if handle.dragged() {
                p.split = move_split(
                    p.split,
                    handle.drag_delta().y,
                    rect.height() - above - below,
                );
                ui.ctx().request_repaint();
            }
            if handle.drag_stopped() || handle.double_clicked() {
                self.scope.pan_drag = false;
                self.store();
                return;
            }
            if active || handle.clicked() {
                self.scope.pan_drag = false;
                return;
            }
        }

        if let Some(readout) = readout {
            if response.clicked()
                && let Some(pt) = response.interact_pointer_pos()
                && chart.contains(pt)
            {
                let hz = tuning.center as i64
                    + (lo + (pt.x - chart.left()) / chart.width() * span).round() as i64;
                self.scope.pins[usize::from(self.scope.second)] = Some(hz);
                self.scope.second = !self.scope.second;
            }
            let mut points = [None, None];
            for (i, pin) in self.scope.pins.iter().enumerate() {
                if let Some(f) = *pin {
                    let off = (f - tuning.center as i64) as f32;
                    let px = x(off);
                    let bin = ((off / rate + 0.5) * self.scope.bins.len() as f32)
                        .round()
                        .min(self.scope.bins.len().saturating_sub(1) as f32);
                    if px >= chart.left()
                        && px < chart.right()
                        && bin >= 0.
                        && let Some(&db) = self.scope.bins.get(bin as usize)
                    {
                        points[i] = Some((f, db));
                        let color = if i == 0 { MINT } else { AMBER };
                        line(pos2(px, chart.top()), pos2(px, axis), color);
                        label(
                            pos2(px, axis - 6.),
                            Align2::CENTER_BOTTOM,
                            ["A", "B"][i].into(),
                            color,
                        );
                    }
                }
            }
            let message = if let [Some((a, da)), Some((b, db))] = points {
                format!("B − A   {:+} Hz   {:+.1} dB", b - a, db - da)
            } else {
                "Tap two points on the spectrum".into()
            };
            ui.painter_at(readout).text(
                readout.center(),
                Align2::CENTER_CENTER,
                message,
                FontId::monospace(12.),
                ui.visuals().text_color(),
            );
            if ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| response.interact_pointer_pos())
                .or_else(|| response.hover_pos())
                .is_some_and(|pt| chart.contains(pt))
            {
                return;
            }
        } else {
            self.scope.pins = [None, None];
            self.scope.second = false;
        }
        let can = tunable(p.settings.source.kind)
            || p.settings.extra.rig_if != 0
            || self.session.is_none();
        if !self.tools.field.unlocked() {
            self.scope.gesture = None;
            self.scope.drag_center = None;
            self.scope.pan_drag = false;
            return;
        }
        let center = (p.center_mode || (tuning.vfos.len() == 1 && tuning.vfos[0].disabled)) && can;
        let on_axis = |pt: Pos2| pt.y >= axis && pt.y <= axis + 24.;
        let over_axis = response.hover_pos().is_some_and(on_axis);
        if !response.dragged() {
            self.scope.gesture = None;
            self.scope.drag_center = None;
            self.scope.pan_drag = false;
        }
        // A border press belongs to the sidebar for the entire gesture.
        if self.show_controls
            && rect.left() > ui.ctx().screen_rect().left() + 100.
            && ui.input(|i| {
                i.pointer
                    .press_origin()
                    .is_some_and(|pt| pt.x <= rect.left() + 5.)
            })
        {
            self.scope.gesture = None;
            self.scope.drag_center = None;
            self.scope.pan_drag = false;
            return;
        }
        // A plugin marker owns the drag from the original press, even if
        // the marker moves under the pointer or the next frame arrives late.
        let marker_at = |pt: Pos2| {
            self.overlays
                .iter()
                .rev()
                .find(|m| {
                    m.movable && chart.contains(pt) && (x(m.offset as f32) - pt.x).abs() <= 5.
                })
                .map(|m| (m.owner, m.index))
        };
        if response.drag_started_by(egui::PointerButton::Primary) {
            self.scope.moving_marker = ui.input(|i| i.pointer.press_origin()).and_then(marker_at);
        }
        if let Some((owner, index)) = self.scope.moving_marker {
            if !response.dragged() {
                self.scope.moving_marker = None;
            }
            if (response.drag_started() || response.drag_delta().x != 0.)
                && let Some(pt) = response.interact_pointer_pos()
                && let Some(session) = &self.session
            {
                let offset = (lo + span * ((pt.x - rect.left()) / rect.width()).clamp(0., 1.))
                    .round() as i32;
                let _ = session.commands.send(Control::Marker(owner, index, offset));
            }
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            return;
        }
        if !response.dragged() && response.hover_pos().and_then(marker_at).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            if response.clicked() {
                return;
            }
        }
        let hit = |pt: Pos2, active| {
            if chart.contains(pt) || wf.contains(pt) {
                channel_at(&tuning.vfos, x, pt.x, active)
            } else {
                None
            }
        };
        if response.drag_started() {
            self.scope.pan_drag = ui.input(|i| i.pointer.press_origin()).is_some_and(on_axis)
                || response.dragged_by(egui::PointerButton::Secondary);
        }
        if response.drag_stopped() {
            self.scope.pan_drag = false;
        }
        if self.scope.pan_drag || (over_axis && !response.dragged()) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            let shift = if self.scope.pan_drag {
                -response.drag_delta().x * span / rect.width()
            } else {
                let typing = ui.ctx().wants_keyboard_input();
                ui.input(|i| {
                    let scroll = if i.modifiers.command {
                        0.
                    } else {
                        -i.raw_scroll_delta.y / 40.
                    };
                    let key = if typing {
                        0.
                    } else {
                        (i.key_pressed(egui::Key::ArrowRight) as i32
                            - i.key_pressed(egui::Key::ArrowLeft) as i32)
                            as f32
                    };
                    (scroll + key) * span / 20.
                })
            };
            if shift != 0. {
                let (next, view) = pan_scale(tuning.center, mid + shift, range, can);
                tuning.center = next;
                self.scope.pan = Some(view);
                self.scope.follow = Some((self.active, next, tuning.vfos[self.active].offset));
                ui.ctx().request_repaint();
            }
            return;
        }
        if response.clicked()
            && let Some((index, _)) = response
                .interact_pointer_pos()
                .and_then(|pt| hit(pt, self.active))
        {
            self.active = index;
            return;
        }
        if response.drag_started() {
            let (index, edge) = ui
                .input(|i| i.pointer.press_origin())
                .and_then(|pt| hit(pt, self.active))
                .unwrap_or((self.active, false));
            self.scope.gesture = Some((index, edge, lo));
            self.scope.drag_center = Some(tuning.center);
        }
        if let Some((index, _, _)) = self.scope.gesture {
            if index >= tuning.vfos.len() {
                return;
            }
            self.active = index;
        }
        let hover_edge = response
            .hover_pos()
            .and_then(|pt| hit(pt, self.active))
            .is_some_and(|(_, e)| e);
        let interval = match tuning.vfos[self.active].snap_hz {
            0 => p.step,
            n => n.min(1000000) as i32,
        };
        if response.hovered() && !ui.ctx().wants_keyboard_input() {
            let (ticks, shift, alt) = ui.input(|i| {
                let mut ticks = i64::from(i.key_pressed(egui::Key::ArrowRight))
                    - i64::from(i.key_pressed(egui::Key::ArrowLeft));
                if response.hovered() {
                    for event in &i.events {
                        if let egui::Event::MouseWheel {
                            unit,
                            delta,
                            modifiers,
                        } = event
                            && !modifiers.command
                            && !modifiers.ctrl
                        {
                            let dy = if modifiers.shift && delta.y == 0. {
                                delta.x
                            } else {
                                delta.y
                            };
                            self.scope.wheel += match unit {
                                egui::MouseWheelUnit::Point => dy / 40.,
                                _ => dy,
                            };
                        }
                    }
                    ticks += self.scope.wheel.trunc().clamp(-128., 128.) as i64;
                    self.scope.wheel = self.scope.wheel.fract();
                } else {
                    self.scope.wheel = 0.;
                }
                (ticks, i.modifiers.shift, i.modifiers.alt)
            });
            if ticks != 0 {
                let dial = tuning
                    .center
                    .saturating_add_signed(i64::from(tuning.vfos[self.active].offset));
                let hz = step_frequency(dial, interval, ticks, shift, alt);
                if center {
                    tuning.center = hz;
                }
                select_frequency(tuning, self.active, hz, self.rate, can);
            }
        }
        if let Some(cursor) = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
        {
            let (_, edge, origin) = self.scope.gesture.unwrap_or((self.active, false, lo));
            let offset = origin
                + (cursor.x.clamp(rect.left(), rect.right()) - rect.left()) * span / rect.width();
            if edge || (self.scope.gesture.is_none() && hover_edge) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            // Hold the original center through automatic recentering. Round the
            // absolute dial in integer Hz so a panned center cannot shift the grid.
            let base = self.scope.drag_center.unwrap_or(tuning.center);
            let hz = step_frequency(
                base.saturating_add_signed(offset.round() as i64),
                interval,
                0,
                false,
                false,
            );
            let hz = if p.peak_snap && response.clicked() && chart.contains(cursor) {
                let found =
                    crate::scan::peak_snap(&self.scope.bins, self.rate, offset.round() as i32);
                if found == offset.round() as i32 {
                    hz
                } else {
                    base.saturating_add_signed(found as i64)
                }
            } else {
                hz
            };
            if edge && response.dragged() {
                let v = &mut tuning.vfos[self.active];
                let dist = offset - v.offset as f32;
                let bw = match v.mode {
                    Mode::USB => dist - 150.,
                    Mode::LSB => -dist - 150.,
                    _ => 2. * dist.abs(),
                };
                v.bandwidth =
                    (bw.round() as u32).clamp(v.mode.min_bandwidth(), v.mode.max_bandwidth());
                v.sync_raw_width();
            } else if response.clicked() || response.dragged() {
                if center {
                    if response.dragged() && !response.drag_started() {
                        return;
                    }
                    tuning.center = hz;
                    tuning.vfos[self.active].offset = 0;
                } else {
                    select_frequency(tuning, self.active, hz, self.rate, can);
                }
            }

            line(
                pos2(cursor.x, chart.top()),
                pos2(cursor.x, chart.bottom()),
                muted,
            );
            label(
                pos2(rect.right() - 9., chart.bottom() - 12.),
                Align2::RIGHT_CENTER,
                format!("{:.6} MHz", hz as f64 / 1e6),
                ui.visuals().text_color(),
            );
        }
    }
}

#[test]
fn preserves_narrow_peak_on_zoom() {
    let mut s = Scope::default();
    let mut bins = vec![-121.; 65536];
    bins[32201] = -17.;
    s.push(&bins, &Preferences::default());
    assert_eq!(
        &s.history[s.row * 65536..(s.row + 1) * 65536],
        bins.iter()
            .copied()
            .map(pack_db)
            .collect::<Vec<_>>()
            .as_slice()
    );
    assert_eq!(
        history_height(524288),
        if cfg!(target_os = "android") { 32 } else { 128 }
    );
    for i in -1600..=300 {
        let db = i as f32 / 10.;
        assert!((unpack_db(pack_db(db)) - db).abs() <= 0.376);
    }
    for bits in 8..=19 {
        let n = 1 << bits;
        assert!(history_height(n) * n <= HISTORY_BYTES);
    }
}

#[test]
fn frequency_order_wraps_and_handles_equal_channels() {
    let v = [500, -30, 500, 90].map(|offset| Vfo {
        offset,
        ..Default::default()
    });
    assert_eq!(adjacent(&v, 1, true), 3);
    assert_eq!(adjacent(&v, 0, true), 2);
    assert_eq!(adjacent(&v, 1, false), 2);
    assert_eq!(adjacent(&v, 2, true), 1);
    let mut colors = std::collections::BTreeMap::new();
    assert_ne!(
        band_color("amateur", &colors),
        band_color("broadcast", &colors)
    );
    colors.insert("marine".into(), [1, 2, 3, 255]);
    assert_eq!(band_color("marine", &colors), Color32::from_rgb(1, 2, 3));
}

#[cfg(all(test, not(target_os = "android")))]
#[test]
fn portrait_measurements_leave_station_and_vfo_labels_readable() {
    use egui::{RawInput, epaint::Shape};
    for width in [320., 472.] {
        let ctx = egui::Context::default();
        let mut radio = Radio::new(
            &ctx,
            std::env::temp_dir().join(format!("sdr-portrait-cursors-{}", std::process::id())),
        );
        radio.rate = 1_024_000;
        radio.scope.measure = true;
        radio.prefs.station_overlay = true;
        radio.prefs.waterfall = true;
        radio.prefs.settings.tuning.center = 99_655_000;
        let v = &mut radio.prefs.settings.tuning.vfos[0];
        v.mode = Mode::WFM;
        v.decode_rds = true;
        v.offset = 0;
        let name = format!("{} WFM", v.label(0));
        let station = "6FF2 KISS99.9  A long station message across the spectrum";
        radio.stations = vec![Some(station.into())];
        radio.scope.push(&[-58.; 1024], &radio.prefs);
        for (pins, prefix) in [
            ([None, None], "Tap two"),
            ([Some(99_655_000), Some(99_900_000)], "B − A"),
        ] {
            radio.scope.pins = pins;
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 840.));
            let out = ctx.run(
                RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| radio.scope(ui));
                },
            );
            let bounds = |start: &str| {
                out.shapes
                    .iter()
                    .find_map(|s| {
                        let Shape::Text(t) = &s.shape else {
                            return None;
                        };
                        if !t.galley.text().starts_with(start) {
                            return None;
                        }
                        let r = t.galley.rect.translate(t.pos.to_vec2());
                        assert!(
                            s.clip_rect.expand(1.).contains_rect(r),
                            "{start}: {r:?} outside {:?}",
                            s.clip_rect
                        );
                        Some(r)
                    })
                    .unwrap_or_else(|| panic!("missing {start} at {width}"))
            };
            let (reading, id, channel) = (bounds(prefix), bounds(station), bounds(&name));
            assert!(reading.bottom() < channel.top() && channel.bottom() + 3. < id.top());
        }
    }
}
#[cfg(all(test, not(target_os = "android")))]
#[test]
fn measuring_peaks_does_not_retune_or_duplicate_waterfall_times() {
    use egui::{Event, Modifiers, PointerButton, RawInput};
    let ctx = egui::Context::default();
    let mut radio = Radio::new(
        &ctx,
        std::env::temp_dir().join(format!("sdr-cursors-{}", std::process::id())),
    );
    radio.rate = 1_024_000;
    radio.scope.measure = true;
    radio.prefs.waterfall = true;
    radio.prefs.waterfall_stride = 1;
    let bins = vec![-80.; 1024];
    radio.scope.push(&bins, &radio.prefs);
    assert!(radio.scope.stamps.is_empty());
    radio.prefs.stamps = true;
    radio.scope.push(&bins, &radio.prefs);
    assert_eq!(radio.scope.stamps.iter().flatten().count(), 1);
    let before = radio.prefs.settings.tuning.clone();
    let mut draw = |events| {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(816., 600.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| radio.scope(ui));
            },
        )
    };
    let _ = draw(vec![]);
    for x in [208., 608.] {
        let p = pos2(x, 100.);
        for pressed in [true, false] {
            let _ = draw(vec![
                Event::PointerMoved(p),
                Event::PointerButton {
                    pos: p,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
    }
    let [Some(a), Some(b)] = radio.scope.pins else {
        panic!("cursor taps lost")
    };
    assert_eq!(b - a, 512000);
    assert_eq!(radio.prefs.settings.tuning, before);
    radio.prefs.stamps = false;
    radio.scope.push(&bins, &radio.prefs);
    assert!(radio.scope.stamps.is_empty());
}
#[test]
fn dragging_waterfall_without_bookmarks_preserves_tuning() {
    use egui::{Event, Modifiers, PointerButton, RawInput};
    let ctx = egui::Context::default();
    let dir = std::env::temp_dir()
        .join(format!("sdr-rs-split-{}", std::process::id()))
        .join("gui");
    let mut radio = Radio::new(&ctx, dir.clone());
    radio.prefs.waterfall = true;
    radio.prefs.split = 0.5;
    radio.prefs.band_pos = 0;
    let tuning = radio.prefs.settings.tuning.clone();
    let input = |p, down| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed: down,
        modifiers: Modifiers::NONE,
    };
    let mut frame = |events| {
        let mut grip = Pos2::ZERO;
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 600.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let area = ui.available_rect_before_wrap();
                    grip = pos2(
                        area.center().x,
                        area.top() + 47. + (area.height() - 47.) * radio.prefs.split,
                    );
                    radio.scope(ui);
                });
            },
        );
        grip
    };
    frame(vec![]);
    let start = frame(vec![]);
    let end = start + vec2(5., 85.);
    frame(vec![Event::PointerMoved(start), input(start, true)]);
    frame(vec![Event::PointerMoved(end)]);
    frame(vec![input(end, false)]);
    assert!(radio.prefs.split > 0.6, "split {}", radio.prefs.split);
    assert_eq!(radio.prefs.settings.tuning, tuning);
    let restored = Radio::new(&ctx, dir.clone());
    assert_eq!(restored.prefs.split, radio.prefs.split);
    std::fs::remove_file(dir.join("receiver.json")).unwrap();
    let _ = std::fs::remove_dir(&dir);
    let _ = std::fs::remove_dir(dir.parent().unwrap());
}

#[test]
fn scale_carries_only_excess_into_tuner() {
    assert_eq!(pan_scale(99900000, -50000., 0., true), (99850000, 0.));
    assert_eq!(
        pan_scale(99900000, 60000., 50000., true),
        (99910000, 50000.)
    );
    assert_eq!(
        pan_scale(99900000, 60000., 50000., false),
        (99900000, 50000.)
    );
    assert_eq!(pan_scale(100, -200., 0., true), (0, 0.));
}
#[test]
fn narrow_dials_and_locked_raw_have_no_edge_grab() {
    for (mode, width) in [
        (Mode::CW, 500),
        (Mode::LSB, 2800),
        (Mode::USB, 2800),
        (Mode::RAW, 48000),
    ] {
        let v = Vfo {
            mode,
            bandwidth: width,
            raw_rate_lock: true,
            ..Default::default()
        };
        for px in [-2., 0., 2.] {
            assert_eq!(
                channel_at(std::slice::from_ref(&v), |hz| hz / 1000., px, 0),
                Some((0, false))
            );
        }
        if mode == Mode::RAW {
            assert_eq!(channel_at(&[v], |hz| hz / 1000., 24., 0), Some((0, false)));
        }
    }
}

#[cfg(all(test, not(target_os = "android")))]
#[test]
fn real_pointer_selects_the_pressed_channel_and_preserves_narrow_widths() {
    for (id, (mode, width, from, to)) in [
        (Mode::CW, 500, 0., 42.),
        (Mode::LSB, 2800, 0., 42.),
        (Mode::WFM, 150000, 0., 42.),
        (Mode::WFM, 150000, 75., 100.),
        (Mode::WFM, 150000, 45., 45.),
    ]
    .into_iter()
    .enumerate()
    {
        use egui::{Event, Modifiers, PointerButton, RawInput};
        let ctx = egui::Context::default();
        let dir = std::env::temp_dir()
            .join(format!("sdr-rs-vfo-{id}-{}", std::process::id()))
            .join("gui");
        let mut radio = Radio::new(&ctx, dir.clone());
        radio.prefs.waterfall = true;
        radio.prefs.split = 0.5;
        radio.prefs.band_pos = 0;
        radio.rate = 784000;
        radio.prefs.center_mode = false;
        radio.prefs.step = 1000;
        radio.prefs.zoom = 1.;
        let first = Vfo {
            offset: -200000,
            ..Default::default()
        };
        radio.prefs.settings.tuning.vfos = vec![
            first.clone(),
            Vfo {
                mode,
                bandwidth: width,
                ..Default::default()
            },
        ];
        sync_colors(&mut radio.prefs.colors, 2);
        radio.active = 0;
        let input = |p, down| Event::PointerButton {
            pos: p,
            button: PointerButton::Primary,
            pressed: down,
            modifiers: Modifiers::NONE,
        };
        let mut frame = |events| {
            let mut grip = Pos2::ZERO;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 600.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let area = ui.available_rect_before_wrap();
                        grip = pos2(
                            area.center().x,
                            area.top() + 47. + (area.height() - 47.) * radio.prefs.split,
                        );
                        radio.scope(ui);
                    });
                },
            );
            grip
        };
        frame(vec![]);
        let pt = frame(vec![]);
        let y = if from == 75. { pt.y + 80. } else { pt.y - 90. };
        let start = pos2(pt.x + from, y);
        let end = pos2(pt.x + to, y);
        frame(vec![Event::PointerMoved(start), input(start, true)]);
        frame(vec![Event::PointerMoved(end)]);
        frame(vec![input(end, false)]);
        assert_eq!(radio.active, 1, "case {id}");
        let v = &radio.prefs.settings.tuning.vfos;
        assert_eq!(v[0], first);
        assert_eq!(v[1].offset, if from == 0. { 42000 } else { 0 }, "case {id}");
        assert_eq!(v[1].bandwidth, if from == 75. { 200000 } else { width });
    }
}

#[test]
fn redraw_respects_view_policy_and_resolution() {
    let mut s = Scope::default();
    let ctx = egui::Context::default();
    let prefs = Preferences::default();
    let (_, palettes) = assets::load();
    let scale = (0, -100., 80.);
    s.push(&[-30.; 256], &prefs);
    s.render(&ctx, (32, 0., 1.), scale, &palettes[0], true);
    let original = s.view;
    s.push(&[-40.; 256], &prefs);
    s.render(&ctx, (32, 0., 0.5), scale, &palettes[0], false);
    assert_eq!(s.view, original);
    assert_eq!(s.dirty, 0);
    s.render(&ctx, (32, 0., 0.5), scale, &palettes[0], true);
    assert_eq!(s.view, Some((32, 0., 0.5)));
    s.render(&ctx, (64, 0., 0.5), scale, &palettes[0], false);
    assert_eq!(s.texture.as_ref().unwrap().size()[0], 64);
}

#[test]
fn monitor_matches_output_without_inventing_wideband_samples() {
    let mut v = Vfo {
        mode: Mode::RAW,
        raw_rate_lock: true,
        ..Default::default()
    };
    for (hz, width) in [
        (44100, 44100),
        (96000, 96000),
        (192000, 192000),
        (384000, 192000),
        (32000, 32000),
    ] {
        v.match_monitor(hz);
        assert_eq!(v.bandwidth, width);
    }
    v.raw_rate_lock = false;
    v.match_monitor(8000);
    assert_eq!(v.bandwidth, 32000);
}

#[test]
fn long_waterfall_preserves_narrow_peaks_and_memory_budget() {
    let mut s = Scope::default();
    let mut data = vec![-140.; 524288];
    data[432101] = -12.;
    s.push(
        &data,
        &Preferences {
            long_history: true,
            ..Default::default()
        },
    );
    assert_eq!(s.bins.len(), data.len());
    assert_eq!(s.history.len(), s.columns * H);
    assert!(s.history.len() <= HISTORY_BYTES);
    assert_eq!(
        s.history[s.row * s.columns + 432101 * s.columns / data.len()],
        pack_db(-12.)
    );
    s.push(&data, &Preferences::default());
    assert_eq!(s.columns, data.len());
}

#[test]
fn snr_counts_bandwidth_and_subtracts_noise() {
    let mut bins = vec![-60.; 1024];
    let median = -60. + 10. * std::f32::consts::LN_2.log10();
    bins[512] = -60. + 10. * (1f32 + 256. * 100.).log10();
    for (half, expected) in [(0.125, 20.), (0.25, 16.99)] {
        assert!((band_snr(&bins, 0.5 - half, 0.5 + half, median) - expected).abs() < 0.02);
    }
    assert!(band_snr(&bins, 0., 0.4, median) < 0.01);
}
