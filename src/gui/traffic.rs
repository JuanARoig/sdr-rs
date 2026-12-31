use crate::traffic::{Board, RINGS, SECTORS, SORT, Scene, View, matches_area, valid_codes};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Stroke, Ui, vec2};
use std::{io::Write, path::Path};
#[derive(Default)]
pub(super) struct Display {
    pub board: Board,
    pub(super) view: View,
    pub(super) buffer: (u64, u64),
    pub(super) replay: Option<u64>,
    place: String,
    watch_text: String,
    tab: usize,
    info: String,
    log_query: String,
    page: usize,
    zoom: f32,
}
const GREEN: Color32 = Color32::from_rgb(90, 235, 186);
const SELECT: Color32 = Color32::from_rgb(255, 210, 77);
const DIM: Color32 = Color32::from_rgb(114, 146, 152);
// A text field must keep its popup open through focus, typing and edits.
fn input_menu(ui: &mut Ui, label: &'static str, content: impl FnOnce(&mut Ui)) {
    use egui::containers::menu::{MenuButton, MenuConfig};
    MenuButton::new(label)
        .config(MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
        .ui(ui, content);
}

fn history(ui: &mut Ui, points: &[[f64; 2]], unit: &str) {
    if points.len() < 2 {
        return;
    }
    let low = points.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
    let high = points
        .iter()
        .map(|p| p[1])
        .fold(f64::NEG_INFINITY, f64::max);
    ui.small(format!("{low:.0} to {high:.0} {unit} (60 s)"));
    let (area, p) = ui.allocate_painter(vec2(ui.available_width(), 28.), egui::Sense::hover());
    let rect = area.rect.shrink(2.);
    let xy = |v: [f64; 2]| {
        Pos2::new(
            rect.right() - rect.width() * (v[0] / 60.) as f32,
            rect.bottom() - rect.height() * ((v[1] - low) / (high - low).max(0.01)) as f32,
        )
    };
    for pair in points.windows(2) {
        if pair[0][0] - pair[1][0] <= 6. {
            p.line_segment([xy(pair[0]), xy(pair[1])], Stroke::new(1.4_f32, GREEN));
        }
    }
}
impl Display {
    pub fn restart(&mut self) {
        self.board = Board::default();
        self.board.locate(self.view.location());
        self.info.clear();
        self.view.selected.clear();
        self.view.follow = false;
        self.replay = None;
        self.buffer = (0, 0);
        self.view.pan = [0.; 2];
    }
    pub fn compact(&mut self, ui: &mut Ui) -> bool {
        ui.set_max_width(ui.available_width().min(ui.clip_rect().width()).max(1.));
        let mapped = self.board.mapped();
        let scene = self
            .board
            .cached(&self.view, ui.available_width() as f64, 210.);
        ui.small(&scene.summary);
        if mapped {
            self.plot(ui, &scene, 210.);
            ui.small(&scene.center);
        }
        if scene.highlight {
            ui.colored_label(SELECT, "Matches your SAME area");
        }
        ui.button(if mapped {
            "Open map, targets and reports"
        } else if self.board.weather() {
            "Area codes and reports"
        } else {
            "Reports"
        })
        .clicked()
    }
    pub fn full(
        &mut self,
        ui: &mut Ui,
        dir: &Path,
        places: &mut std::collections::BTreeMap<String, (f64, f64)>,
    ) -> bool {
        let mut close = false;
        let mapped = self.board.mapped();
        ui.horizontal_wrapped(|ui| {
            close = ui.button("Back to receiver").clicked();
            if mapped {
                ui.selectable_value(&mut self.tab, 0, "Map");
                ui.selectable_value(&mut self.tab, 1, "Targets");
                ui.selectable_value(&mut self.tab, 3, "Antenna");
            } else {
                self.tab = 2
            }
            ui.selectable_value(&mut self.tab, 2, "Reports");
        });
        if self.tab == 2 {
            if self.board.weather() {
                ui.label("SAME area codes (six digits, separated by commas)");
                ui.text_edit_singleline(&mut self.view.codes);
                if !valid_codes(&self.view.codes) {
                    ui.colored_label(SELECT, "Enter six digits per area");
                }
                ui.small("Experimental. Use official sources for warnings.");
            }
            ui.horizontal_wrapped(|ui| {
                ui.label("Search");
                if ui.text_edit_singleline(&mut self.log_query).changed() {
                    self.page = 0;
                }
                for (ext, csv) in [("CSV", true), ("JSON", false)] {
                    if ui.button(format!("Export {ext}")).clicked() {
                        let path = dir.join(format!(
                            "reports-{}.{}",
                            chrono::Utc::now().timestamp_millis(),
                            ext.to_lowercase()
                        ));
                        self.info = match std::fs::File::create_new(&path)
                            .and_then(|mut f| f.write_all(&self.board.export(&self.log_query, csv)))
                        {
                            Ok(()) => format!("Saved {}", path.display()),
                            Err(e) => e.to_string(),
                        };
                    }
                }
            });
            if !self.info.is_empty() {
                ui.label(&self.info);
            }
            let rows = self.board.reports(&self.log_query);
            ui.small(format!("{} reports (up to 2,000 retained)", rows.len()));
            // Paginate long logs so touch users can read complete wrapped packets
            // without laying out 2,000 reports on every receiver frame.
            let pages = rows.len().max(1).div_ceil(50);
            self.page = self.page.min(pages - 1);
            if pages > 1 {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.page > 0, egui::Button::new("Newer"))
                        .clicked()
                    {
                        self.page -= 1;
                    }
                    ui.label(format!("{} / {pages}", self.page + 1));
                    if ui
                        .add_enabled(self.page + 1 < pages, egui::Button::new("Older"))
                        .clicked()
                    {
                        self.page += 1;
                    }
                });
            }
            egui::ScrollArea::vertical()
                .id_salt(("reports", self.page))
                .show(ui, |ui| {
                    for r in rows.into_iter().skip(self.page * 50).take(50) {
                        ui.horizontal_wrapped(|ui| {
                            ui.small(&r.utc);
                            if crate::monitor::report_delay(
                                self.buffer.0,
                                r.sample_ms,
                                self.buffer.1,
                            )
                            .is_some()
                                && ui.small_button("Replay audio").clicked()
                            {
                                self.replay = Some(r.sample_ms);
                                close = true;
                            }
                        });
                        if self.board.weather() && matches_area(&self.view.codes, &r.message) {
                            ui.colored_label(SELECT, format!("Area match  {}", r.display()));
                        } else {
                            ui.label(r.display().as_ref());
                        }
                        ui.separator();
                    }
                });
            return close;
        }
        let v = &mut self.view;
        if self.tab == 3 {
            if self.board.air() {
                ui.collapsing("Airports and runways",|ui|{
                    ui.small("One per line. Name, latitude and longitude separated by spaces. Add a second pair for the other runway end.");
                    ui.add(egui::TextEdit::multiline(&mut v.runways).desired_rows(3).char_limit(4096).hint_text("FIELD 40.12 -90.34"));
                });
            }
            ui.heading("Manual receiver location");
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.place)
                        .char_limit(40)
                        .desired_width(125.)
                        .hint_text("Location name"),
                );
                if ui
                    .add_enabled(
                        !self.place.trim().is_empty()
                            && v.location().is_some()
                            && places.len() < 32
                            && !places.contains_key(self.place.trim()),
                        egui::Button::new("Save location"),
                    )
                    .clicked()
                {
                    places.insert(self.place.trim().to_string(), v.location().unwrap());
                    self.place.clear();
                }
                if !places.is_empty() {
                    ui.menu_button("Saved locations", |ui| {
                        let mut remove = None;
                        for (name, (a, b)) in places.iter() {
                            ui.horizontal(|ui| {
                                if ui.button(name).clicked() {
                                    v.lat = a.to_string();
                                    v.lon = b.to_string();
                                    ui.close();
                                }
                                if ui.small_button("Remove").clicked() {
                                    remove = Some(name.clone());
                                }
                            });
                        }
                        if let Some(key) = remove {
                            places.remove(&key);
                        }
                    });
                }
            });
            ui.label("Optional decimal degrees. Use negative values for south and west.");
            ui.horizontal_wrapped(|ui| {
                ui.label("Latitude");
                ui.add(egui::TextEdit::singleline(&mut v.lat).desired_width(105.));
                ui.label("Longitude");
                ui.add(egui::TextEdit::singleline(&mut v.lon).desired_width(105.));
                if ui.button("Clear").clicked() {
                    v.lat.clear();
                    v.lon.clear();
                }
            });
            if v.location().is_none() && (!v.lat.is_empty() || !v.lon.is_empty()) {
                ui.label("Latitude must be within 90 degrees and longitude within 180.");
            }
            self.board.locate(v.location());
            v.follow = false;
            v.pan = [0.; 2];
        } else if self.tab == 1 {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut v.query)
                        .desired_width(145.)
                        .hint_text("Search targets"),
                );
                if ui.available_size_before_wrap().x < 145. {
                    ui.end_row();
                }
                egui::ComboBox::from_label("Sort")
                    .selected_text(SORT[v.sort])
                    .show_ui(ui, |ui| {
                        for (i, label) in SORT.iter().enumerate() {
                            ui.selectable_value(&mut v.sort, i, *label);
                        }
                    });
                ui.checkbox(&mut v.reverse, "Reverse");
                input_menu(ui, "Watchlist", |ui| {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.watch_text)
                                .desired_width(134.)
                                .char_limit(32)
                                .hint_text("Callsign or ID"),
                        );
                        if ui.button("Add").clicked() {
                            let s = self.watch_text.trim().to_ascii_uppercase();
                            if !s.is_empty() && v.watch.len() < 64 && !v.watch.contains(&s) {
                                v.watch.push(s);
                                self.watch_text.clear();
                            }
                        }
                    });
                    v.watch
                        .retain(|s| !ui.small_button(format!("Remove {s}")).clicked());
                });
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                if ui.button("−").clicked() {
                    v.zoom(-1)
                }
                if ui.button("+").clicked() {
                    v.zoom(1)
                }
                if ui.button("Recenter").clicked() {
                    v.follow = false;
                    v.pan = [0.; 2]
                }
                ui.label(format!("{} NM per ring", RINGS[v.ring]));
                ui.checkbox(&mut v.labels, "Labels");
                if self.board.air() {
                    input_menu(ui, "Aircraft", |ui| {
                        ui.horizontal(|ui| {
                            for (i, s) in ["All", "Airborne", "Ground"].into_iter().enumerate() {
                                ui.selectable_value(&mut v.phase, i as u8, s);
                            }
                        });
                        ui.checkbox(&mut v.watched_only, "Watched only");
                        ui.checkbox(&mut v.connected, "Connect history dots");
                        ui.add(
                            egui::TextEdit::singleline(&mut v.category)
                                .desired_width(175.)
                                .hint_text("Category, e.g. Heavy")
                                .char_limit(32),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut v.within)
                                .desired_width(175.)
                                .hint_text("Within NM of receiver")
                                .char_limit(8),
                        );
                        ui.label("Altitude in feet");
                        for (title, field) in [("Min", &mut v.lower), ("Max", &mut v.upper)] {
                            ui.horizontal(|ui| {
                                ui.label(title);
                                ui.add(
                                    egui::TextEdit::singleline(field)
                                        .desired_width(86.)
                                        .char_limit(7),
                                );
                            });
                        }
                        if ui.button("Clear limits").clicked() {
                            v.lower.clear();
                            v.upper.clear();
                        }
                        ui.checkbox(&mut v.callsign, "Callsign");
                        ui.checkbox(&mut v.altitude, "Altitude");
                        ui.checkbox(&mut v.speed, "Ground speed");
                        ui.checkbox(&mut v.trend, "Climb / descent");
                    });
                }
                if !v.selected.is_empty() {
                    ui.checkbox(&mut v.follow, "Follow");
                    let list = &mut v.watch;
                    if let Some(i) = list.iter().position(|s| s == &v.selected) {
                        if ui.small_button("Stop watching ID").clicked() {
                            list.remove(i);
                        }
                    } else if list.len() < 64 && ui.small_button("Watch ID").clicked() {
                        list.push(v.selected.clone());
                    }
                }
                // Each labeled combo opens a non-wrapping horizontal child in egui.
                // Start a fresh row before the child can widen the chart on phones.
                if ui.available_size_before_wrap().x < 268. {
                    ui.end_row();
                }
                egui::ComboBox::from_label("Trails")
                    .width(57.)
                    .selected_text(v.trail.to_string())
                    .show_ui(ui, |ui| {
                        for n in [0, 3, 5, 8, 16, 24] {
                            ui.selectable_value(&mut v.trail, n, n.to_string());
                        }
                    });
                if ui.available_size_before_wrap().x < 157. {
                    ui.end_row();
                }
                egui::ComboBox::from_label("Track line")
                    .width(78.)
                    .selected_text(if v.minutes == 0 {
                        "Off".to_owned()
                    } else {
                        format!("{} min", v.minutes)
                    })
                    .show_ui(ui, |ui| {
                        for n in 0..=5 {
                            ui.selectable_value(
                                &mut v.minutes,
                                n,
                                if n == 0 {
                                    "Off".into()
                                } else {
                                    format!("{n} min")
                                },
                            );
                        }
                    });
                ui.checkbox(&mut v.selected_only, "Selected only");
                if !v.query.is_empty() && ui.button("Clear filter").clicked() {
                    v.query.clear()
                }
            });
        }
        let extra = if self.board.air() && !v.selected.is_empty() {
            90.
        } else {
            0.
        };
        let h = (ui.available_height() - 104. - extra).max(92.);
        let scene = self.board.cached(v, ui.available_width() as f64, h as f64);
        ui.small(&scene.summary);
        if !scene.warning.is_empty() {
            ui.colored_label(SELECT, &scene.warning);
        }
        if scene.invalid_limits {
            ui.colored_label(SELECT, "Check the aircraft altitude limits");
        }
        if self.tab == 3 {
            ui.label(&scene.center);
            if !scene.receiver && scene.air {
                ui.small("The traffic center comes from aircraft positions. Enter coordinates for receiver distances and bearings.");
            }
            if scene.receiver {
                ui.checkbox(&mut v.coverage, "Show maximum range arcs on map");
                ui.label("Maximum and median distance in NM by direction");
                let max = scene.range.into_iter().fold(1f64, f64::max);
                for ((name, nm), median) in SECTORS.iter().zip(scene.range).zip(scene.typical) {
                    let suffix = median.map_or_else(String::new, |n| format!("  median {n:.1}"));
                    ui.add(
                        egui::ProgressBar::new((nm / max) as f32)
                            .text(format!("{name}  {nm:.1} NM{suffix}")),
                    );
                }
                if ui.button("Export range CSV").clicked() {
                    let file = dir.join(format!(
                        "range-{}.csv",
                        chrono::Utc::now().timestamp_millis()
                    ));
                    self.info = match std::fs::File::create_new(&file)
                        .and_then(|mut f| f.write_all(&self.board.coverage()))
                    {
                        Ok(()) => format!("Saved {}", file.display()),
                        Err(e) => e.to_string(),
                    };
                }
                if !self.info.is_empty() {
                    ui.small(&self.info);
                }
                if ui.button("Reset range").clicked() {
                    self.board.reset_range()
                }
            }
        } else if self.tab == 1 {
            egui::ScrollArea::vertical().show(ui, |ui| {
                for r in &scene.rows {
                    if r.watched {
                        ui.colored_label(egui::Color32::LIGHT_BLUE, "Watching");
                    }
                    let range = r.distance.map(|n| format!("{n:.1} NM")).unwrap_or_default();
                    if ui
                        .selectable_label(
                            v.selected == r.id,
                            format!(
                                "{}   {}   {}   {}   {} s",
                                r.name, r.alt, r.motion, range, r.age
                            ),
                        )
                        .clicked()
                    {
                        v.selected = r.id.clone();
                        if let Some(p) = r.point {
                            let scale =
                                v.radius() * 2. / f64::from(ui.available_width().min(h).max(1.));
                            v.pan = [
                                (scene.origin[0] - p[0]) * scale,
                                (scene.origin[1] - p[1]) * scale,
                            ];
                            self.tab = 0;
                        }
                    }
                    if v.selected == r.id {
                        ui.label(&r.detail);
                    }
                }
            });
        } else {
            self.plot(ui, &scene, h);
            ui.small(format!(
                "{}   North up   {}",
                scene.center,
                if scene.air {
                    "Altitude × 100 ft, + climb, − descent, speed in kt"
                } else {
                    ""
                }
            ));
            if let Some(row) = scene.rows.iter().find(|r| r.id == self.view.selected) {
                ui.label(&row.detail);
                if scene.air {
                    ui.columns(2, |cols| {
                        history(&mut cols[0], &scene.altitudes, "ft");
                        history(&mut cols[1], &scene.levels, "dBFS");
                    });
                }
            }
        }
        close
    }
    fn plot(&mut self, ui: &mut Ui, scene: &Scene, h: f32) {
        let v = &mut self.view;
        let (response, p) =
            ui.allocate_painter(vec2(ui.available_width(), h), egui::Sense::click_and_drag());
        let rect = response.rect;
        let pt = |a: [f64; 2]| rect.min + vec2(a[0] as f32, a[1] as f32);
        let center = pt(scene.origin);
        p.rect_filled(rect, 4., Color32::from_rgb(5, 23, 30));
        let grid = Stroke::new(1_f32, Color32::from_rgb(27, 69, 79));
        for i in 1..=3 {
            p.circle_stroke(center, scene.spacing as f32 * i as f32, grid);
        }
        if scene.receiver {
            p.circle_filled(center, 3., Color32::WHITE);
        }
        p.line_segment(
            [
                Pos2::new(rect.left(), center.y),
                Pos2::new(rect.right(), center.y),
            ],
            grid,
        );
        p.line_segment(
            [
                Pos2::new(center.x, rect.top()),
                Pos2::new(center.x, rect.bottom()),
            ],
            grid,
        );
        for field in &scene.fields {
            let start = pt(field.start);
            p.circle_filled(start, 2., DIM);
            p.line_segment([start, pt(field.end)], Stroke::new(3_f32, DIM));
            p.text(
                start,
                Align2::LEFT_BOTTOM,
                &field.label,
                FontId::monospace(11.),
                DIM,
            );
        }
        for arc in &scene.coverage {
            p.add(egui::Shape::line(
                arc.iter().copied().map(pt).collect(),
                Stroke::new(1.5_f32, Color32::from_rgb(99, 136, 198)),
            ));
        }
        let edge = rect.shrink(10.);
        for (point, label) in [
            (edge.center_top(), "N"),
            (edge.center_bottom(), "S"),
            (edge.left_center(), "W"),
            (edge.right_center(), "E"),
        ] {
            p.text(
                point,
                Align2::CENTER_CENTER,
                label,
                FontId::monospace(13.),
                Color32::WHITE,
            );
        }
        for m in &scene.marks {
            let pos = pt(m.pos);
            let color = if m.faded {
                DIM
            } else if m.id == v.selected {
                SELECT
            } else if m.watched {
                egui::Color32::from_rgb(255, 151, 234)
            } else {
                GREEN
            };
            for &[a, b, c, d, alpha] in &m.links {
                p.line_segment(
                    [pt([a, b]), pt([c, d])],
                    Stroke::new(1.4_f32, color.gamma_multiply(alpha as f32)),
                );
            }
            for &point in &m.trail {
                p.circle_filled(pt(point), 1.5, DIM);
            }
            if let Some(end) = m.vector {
                p.line_segment([pos, pt(end)], Stroke::new(1.8_f32, color));
            }
            if !m.symbol.is_empty() {
                p.add(egui::Shape::line(
                    m.symbol.iter().copied().map(pt).collect(),
                    Stroke::new(1.7_f32, color),
                ));
            } else if let Some(a) = m.direction {
                let forward =
                    egui::Vec2::angled(a.to_radians() as f32 - std::f32::consts::FRAC_PI_2);
                let side = forward.rot90() * 4.;
                p.add(egui::Shape::convex_polygon(
                    vec![
                        pos + forward * 7.,
                        pos - forward * 4. + side,
                        pos - forward * 4. - side,
                    ],
                    color,
                    Stroke::NONE,
                ));
            } else {
                p.circle_filled(pos, 3.5, color);
            }
            if let Some(c) = m.corner {
                let corner = pt(c);
                let length = m.label.lines().map(str::len).max().unwrap_or_default() as f32 * 8.;
                let y = corner.y + 9.;
                let end = if corner.x < pos.x {
                    corner.x + length + 4.
                } else {
                    corner.x
                };
                p.line(
                    vec![pos, Pos2::new(pos.x, y), Pos2::new(end, y)],
                    Stroke::new(0.85_f32, DIM),
                );
                p.text(
                    corner + vec2(4., 1.),
                    Align2::LEFT_TOP,
                    &m.label,
                    FontId::monospace(12.),
                    color,
                );
            }
        }
        let per = v.radius() * 2. / f64::from(rect.width().min(h).max(1.));
        if response.dragged() {
            if v.follow {
                v.pan = [
                    (scene.origin[0] - f64::from(rect.width()) / 2.) * per,
                    (scene.origin[1] - f64::from(h) / 2.) * per,
                ];
                v.follow = false;
            }
            let delta = response.drag_delta();
            v.pan[0] += delta.x as f64 * per;
            v.pan[1] += delta.y as f64 * per;
        }
        if response.hovered() || response.dragged() {
            let z = ui.input_mut(|i| {
                let wheel = i.smooth_scroll_delta.y;
                i.smooth_scroll_delta.y = 0.;
                wheel / 75. + i.zoom_delta().log2()
            });
            self.zoom += z;
            if self.zoom.abs() >= 0.65 {
                v.zoom(self.zoom.signum() as i32);
                self.zoom = 0.;
            }
        }
        if response.double_clicked() {
            v.follow = false;
            v.pan = [0.; 2];
        } else if response.clicked()
            && let Some(tap) = response.interact_pointer_pos()
        {
            v.selected = scene
                .marks
                .iter()
                .filter_map(|m| {
                    let mut distance = pt(m.pos).distance(tap);
                    if let Some(c) = m.corner
                        && egui::Rect::from_min_size(
                            pt(c),
                            vec2(
                                m.label.lines().map(str::len).max().unwrap_or_default() as f32 * 8.
                                    + 8.,
                                if scene.air { 34. } else { 19. },
                            ),
                        )
                        .contains(tap)
                    {
                        distance = 0.;
                    }
                    (distance <= 16.).then_some((distance, &m.id))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|p| p.1.clone())
                .unwrap_or_default();
        }
    }
}

#[test]
fn chart_pan_zoom_and_select_by_touch() {
    use crate::{
        decoder::Kind,
        signals::{Batch, Track},
    };
    use egui::{Event, Modifiers, PointerButton, RawInput};
    let ctx = egui::Context::default();
    let mut display = Display::default();
    display.board.ingest(Box::new(Batch {
        kind: Kind::Adsb,
        tracks: std::collections::VecDeque::from([Track {
            id: "123ABC".into(),
            pos: Some((3., -2.)),
            ..Default::default()
        }]),
        now: 10,
        valid: 1,
        diagnostics: String::new(),
        rejected: 0,
        unique: 1,
        reports: Default::default(),
    }));
    let frame = |display: &mut Display, events| {
        let mut center = Pos2::ZERO;
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(400., 600.))),
                events,
                focused: true,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let scene =
                        display
                            .board
                            .scene(&display.view, ui.available_width() as f64, 400.);
                    center = ui.cursor().min + vec2(scene.origin[0] as f32, scene.origin[1] as f32);
                    display.plot(ui, &scene, 400.);
                });
            },
        );
        center
    };
    let a = frame(&mut display, vec![]);
    let press = |pos, pressed| Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    frame(&mut display, vec![Event::PointerMoved(a), press(a, true)]);
    frame(&mut display, vec![press(a, false)]);
    assert_eq!(display.view.selected, "123ABC");
    let b = a + vec2(24., -42.);
    frame(&mut display, vec![press(a, true)]);
    frame(&mut display, vec![Event::PointerMoved(b)]);
    let moved = frame(&mut display, vec![press(b, false)]);
    assert!(moved.distance(b) < 0.1, "{moved:?} {b:?}");
    let ring = display.view.ring;
    frame(&mut display, vec![Event::PointerMoved(b), Event::Zoom(2.)]);
    assert_eq!(display.view.ring, ring - 1);
}

#[test]
fn tap_to_edit_altitude_and_watchlist_keeps_keyboard_focus() {
    use crate::{decoder::Kind, signals::Batch};
    use egui::{Event, Modifiers, PointerButton, RawInput, Rect, epaint::Shape};
    let ctx = egui::Context::default();
    let mut panel = Display::default();
    panel.board.ingest(Box::new(Batch {
        kind: Kind::Adsb,
        now: 100,
        valid: 0,
        unique: 0,
        diagnostics: String::new(),
        rejected: 0,
        tracks: Default::default(),
        reports: Default::default(),
    }));
    let mut frame = |events| {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(472., 1024.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    panel.full(ui, Path::new("."), &mut Default::default());
                });
            },
        )
    };
    let mut tap = |label: &str, dx: f32, value: &str| {
        let _ = frame(vec![]);
        let out = frame(vec![]);
        let point = out
            .shapes
            .iter()
            .find_map(|s| {
                let Shape::Text(t) = &s.shape else {
                    return None;
                };
                (t.galley.text() == label)
                    .then_some(t.pos + t.galley.rect.center().to_vec2() + vec2(dx, 0.))
            })
            .unwrap_or_else(|| panic!("missing {label}"));
        for pressed in [true, false] {
            let _ = frame(vec![
                Event::PointerMoved(point),
                Event::PointerButton {
                    pos: point,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        if !value.is_empty() {
            let _ = frame(vec![]);
            assert!(ctx.wants_keyboard_input(), "{label} lost focus after tap");
            let _ = frame(vec![Event::Text(value.into())]);
        }
    };
    tap("Aircraft", 0., "");
    tap("Min", 44., "10000");
    tap("Max", 44., "30000");
    tap("Aircraft", 0., "");
    tap("Targets", 0., "");
    tap("Watchlist", 0., "");
    tap("Callsign or ID", 0., "dal2143");
    tap("Add", 0., "");
    assert_eq!(panel.view.limits(), Some((Some(10000), Some(30000))));
    assert_eq!(panel.view.watch, ["DAL2143"]);
}

#[test]
fn full_chart_and_controls_fit_phone_width() {
    use crate::{
        decoder::Kind,
        signals::{Batch, Track},
    };
    use egui::{RawInput, Rect, epaint::Shape};
    let mut display = Display::default();
    let id = String::from("123ABC");
    display.view.selected = id.clone();
    display.view.trail = 24;
    display.view.ring = 5;
    display.view.lat = "27".into();
    display.view.lon = "-80".into();
    assert_eq!(display.view.radius(), 30.);
    display.view.minutes = 5;
    display.board.ingest(Box::new(Batch {
        kind: Kind::Adsb,
        tracks: std::collections::VecDeque::from([Track {
            id,
            name: "AAL1234".into(),
            pos: Some((27., -80.)),
            alt: "37000 ft".into(),
            motion: "441 kt 277° track".into(),
            vertical: Some(-1280),
            ..Default::default()
        }]),
        now: 1100,
        valid: 2000,
        diagnostics: String::new(),
        rejected: 11940,
        unique: 28,
        reports: Default::default(),
    }));
    for width in [414., 360., 320., 800.] {
        let ctx = egui::Context::default();
        super::style(&ctx, 0, &[]);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 835.));
        let frame = ctx.run(
            RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.spacing_mut().interact_size.y = 32.;
                    display.full(ui, Path::new("."), &mut Default::default());
                });
            },
        );
        let mut seen = std::collections::BTreeSet::new();
        for shape in &frame.shapes {
            let Shape::Text(t) = &shape.shape else {
                continue;
            };
            let label = t.galley.text();
            let rect = t.galley.rect.translate(t.pos.to_vec2());
            assert!(
                screen.expand(1.).contains_rect(rect),
                "{width} pt: {label} outside screen at {rect:?}"
            );
            if label == "N" {
                assert!((rect.center().x - width / 2.).abs() < 2.);
            }
            if label.starts_with("Manual receiver location") {
                seen.insert("manual");
            }
            if label.starts_with("123ABC ") {
                seen.insert("detail");
            }
            seen.insert(label);
        }
        for label in [
            "N",
            "S",
            "E",
            "W",
            "10 NM per ring",
            "manual",
            "Track line",
            "Trails",
            "Selected only",
            "detail",
        ] {
            assert!(seen.contains(label), "missing {label} at {width} pt");
        }
    }
}
