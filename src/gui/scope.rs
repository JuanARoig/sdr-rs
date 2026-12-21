use super::*;
use egui::{
    Align2, ColorImage, FontId, Pos2, Rect, Sense, Shape, Stroke, TextureHandle, TextureOptions,
    pos2, vec2,
};

const W: usize = 1536;
const H: usize = 384;
#[derive(Default)]
pub struct Scope {
    bins: Vec<f32>,
    peak: Vec<f32>,
    pixels: Vec<Color32>,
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
impl Scope {
    pub fn push(
        &mut self,
        ctx: &egui::Context,
        bins: &[f32],
        p: &Preferences,
        palette: &assets::Palette,
    ) {
        if self.bins.len() != bins.len() {
            self.bins = bins.to_vec();
            self.peak = bins.to_vec();
            self.pixels = vec![BG; W];
            self.texture = Some(ctx.load_texture(
                "Waterfall",
                ColorImage::new([W, H], vec![BG; W * H]),
                TextureOptions::LINEAR,
            ));
            self.row = 0;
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
            let estimate = (peak(bins, 0.5 + lo / rate, 0.5 + hi / rate) - floor).max(0.);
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
        self.row = (self.row + H - 1) % H;
        let row = &mut self.pixels[..W];
        for (i, color) in row.iter_mut().enumerate() {
            let db = peak(bins, i as f32 / W as f32, (i + 1) as f32 / W as f32);
            *color = palette.colors[((db - p.floor) * 255. / p.range).clamp(0., 255.) as usize];
        }
        self.texture.as_mut().unwrap().set_partial(
            [0, self.row],
            ColorImage::new([W, 1], row.to_vec()),
            TextureOptions::LINEAR,
        );
    }
}
impl Radio {
    pub fn scope(&mut self, ui: &mut egui::Ui) {
        let s = ui.available_size().max(vec2(100., 120.));
        let (rect, response) = ui.allocate_exact_size(s, Sense::click_and_drag());
        let paint = ui.painter_at(rect);
        let p = &mut self.prefs;
        let rate = self.rate as f32;
        let tuning = &mut p.settings.tuning;
        let selected = tuning.vfos[self.active].offset as f32;
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            p.zoom = (p.zoom * (scroll * 0.004).exp()).clamp(1., 128.);
        }
        if response.double_clicked() {
            p.zoom = 1.;
        }
        let span = rate / p.zoom;
        let mid = if p.zoom == 1. {
            0.
        } else {
            selected.clamp(-(rate - span) * 0.5, (rate - span) * 0.5)
        };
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
        let y = |db: f32| axis - chart.height() * ((db - p.floor) / p.range).clamp(0., 1.);
        paint.rect_filled(rect, 0, BG);
        if let Some(tex) = &self.scope.texture {
            let cut = self.scope.row as f32 / H as f32;
            let seam = wf.bottom() - wf.height() * cut;
            for (y0, y1, v0, v1) in [(wf.top(), seam, cut, 1.), (seam, wf.bottom(), 0., cut)] {
                if y1 > y0 {
                    paint.image(
                        tex.id(),
                        Rect::from_min_max(pos2(wf.left(), y0), pos2(wf.right(), y1)),
                        Rect::from_min_max(pos2(left, v0), pos2(right, v1)),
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
        let grid = Color32::from_rgb(33, 49, 65);
        let muted = Color32::from_rgb(150, 170, 190);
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
                paint.rect_filled(b, 2, Color32::from_rgb(24, 57, 74));
                if r - l > 50. {
                    paint.with_clip_rect(b).text(
                        b.center(),
                        Align2::CENTER_CENTER,
                        &band.name,
                        FontId::proportional(12.),
                        Color32::from_rgb(155, 210, 230),
                    );
                }
            }
        }
        for (i, v) in tuning.vfos.iter().enumerate() {
            let (l, r) = v.limits();
            let c = color(i);
            for area in [chart, wf] {
                let region = Rect::from_min_max(pos2(x(l), area.top()), pos2(x(r), area.bottom()));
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
                format!("{} · {:?}", i + 1, v.mode),
                c,
            );
        }
        if p.waterfall {
            let mut lanes = [rect.left(); 3];
            let mut marks: Vec<_> = p
                .library
                .lists
                .iter()
                .filter(|l| l.visible)
                .flat_map(|l| &l.items)
                .filter_map(|b| {
                    let xx = x((b.hz as i128 - tuning.center as i128) as f32);
                    (rect.left()..=rect.right())
                        .contains(&xx)
                        .then_some((xx, b))
                })
                .collect();
            marks.sort_by_key(|(_, b)| b.hz);
            for (xx, b) in marks {
                let Some((lane, end)) = lanes.iter_mut().enumerate().find(|(_, end)| xx >= **end)
                else {
                    continue;
                };
                let yy = wf.top() + 6. + lane as f32 * 20.;
                line(pos2(xx, wf.top()), pos2(xx, yy + 9.), AMBER);
                // Use egui's contrasting text backdrop over changing waterfall colors.
                let area = paint.debug_text(
                    pos2(xx + 4., yy),
                    Align2::LEFT_TOP,
                    Color32::from_rgb(255, 236, 178),
                    &b.name,
                );
                *end = area.right() + 5.;
            }
        }
        let px = (rect.width().ceil() as usize).min(4096);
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
                Stroke::new(1.3_f32, Color32::from_rgb(112, 207, 248)),
            ));
        }
        if let Some(cursor) = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
        {
            let offset = lo + (cursor.x - rect.left()) * span / rect.width();
            let interval = match tuning.vfos[self.active].snap_hz {
                0 => p.step,
                n => n as i32,
            };
            let snap = (offset / interval as f32).round() as i32 * interval;
            if response.clicked() || response.dragged() {
                tuning.vfos[self.active].offset =
                    snap.clamp(-(self.rate as i32 / 2), self.rate as i32 / 2);
            }
            let hz = tuning.center.saturating_add_signed(snap as i64);
            line(
                pos2(cursor.x, chart.top()),
                pos2(cursor.x, chart.bottom()),
                muted,
            );
            label(
                pos2(rect.right() - 9., chart.bottom() - 12.),
                Align2::RIGHT_CENTER,
                format!("{:.6} MHz", hz as f64 / 1e6),
                Color32::WHITE,
            );
        }
    }
}
