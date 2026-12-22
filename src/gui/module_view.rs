//! Request one frame at a time from the optional SDR++ companion adapter.
//! The UI never waits for a socket read or a slow renderer.
use super::egui;
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc::{self, Receiver, SyncSender, TryRecvError},
    time::{Duration, Instant},
};

const VIEW_WIDTH: usize = 2048;
const VIEW_HEIGHT: usize = 1536;
type Input = [i32; 8];
struct Link {
    send: SyncSender<Input>,
    frames: Receiver<egui::ColorImage>,
}
pub(super) struct View {
    listener: TcpListener,
    started: Instant,
    link: Option<Link>,
    texture: Option<egui::TextureHandle>,
    pending: Input,
    text: std::collections::VecDeque<char>,
    waiting: bool,
}

fn read_frame(reader: &mut impl Read) -> io::Result<egui::ColorImage> {
    let mut header = [0; 8];
    reader.read_exact(&mut header)?;
    let w = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
    let h = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
    if !(1..=VIEW_WIDTH).contains(&w) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !(1..=VIEW_HEIGHT).contains(&h) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut pixels = vec![0; 4 * w * h];
    reader.read_exact(&mut pixels)?;
    // OpenGL starts at the lower left. The companion draws an opaque window.
    let mut image = egui::ColorImage::filled([w, h], egui::Color32::BLACK);
    for (src, dst) in pixels
        .chunks_exact(4 * w)
        .rev()
        .zip(image.pixels.chunks_exact_mut(w))
    {
        for (p, out) in src.as_chunks::<4>().0.iter().zip(dst) {
            *out = egui::Color32::from_rgb(p[0], p[1], p[2]);
        }
    }
    Ok(image)
}

fn connect(mut stream: TcpStream) -> io::Result<Link> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    stream.set_nodelay(true)?;
    let (send, requests) = mpsc::sync_channel::<Input>(1);
    let (images, frames) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("module-view".into())
        .spawn(move || {
            for input in requests {
                let mut packet = [0; 32];
                for (chunk, value) in packet.as_chunks_mut::<4>().0.iter_mut().zip(input) {
                    chunk.copy_from_slice(&value.to_le_bytes());
                }
                if stream.write_all(&packet).is_err() {
                    break;
                }
                let Ok(frame) = read_frame(&mut stream) else {
                    break;
                };
                if images.send(frame).is_err() {
                    break;
                }
            }
        })?;
    Ok(Link { send, frames })
}

impl View {
    pub(super) fn listen() -> io::Result<(Self, u16)> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        Ok((
            Self {
                listener,
                started: Instant::now(),
                link: None,
                texture: None,
                pending: [-1, -1, 0, 0, 0, 0, 0, 0],
                waiting: false,
                text: Default::default(),
            },
            port,
        ))
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> io::Result<()> {
        if self.link.is_none() {
            match self.listener.accept() {
                Ok((s, _)) => self.link = Some(connect(s)?),
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        && self.started.elapsed() < Duration::from_secs(15) =>
                {
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "No panel connected in 15 seconds",
                    ));
                }
                Err(e) => return Err(e),
            }
        }
        let link = self.link.as_ref().unwrap();
        match link.frames.try_recv() {
            Ok(frame) => {
                self.waiting = false;
                if let Some(t) = &mut self.texture {
                    t.set(frame, egui::TextureOptions::LINEAR)
                } else {
                    self.texture =
                        Some(ctx.load_texture("module-view", frame, egui::TextureOptions::LINEAR));
                }
            }
            Err(TryRecvError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
            Err(TryRecvError::Empty) => {}
        }
        let p = &mut self.pending;
        p[0] = -1;
        p[1] = -1;
        let mut visible = self.texture.is_none();
        if let Some(t) = &self.texture {
            egui::Window::new("SDR++ modules")
                .default_size(egui::vec2(768., 480.))
                .show(ctx, |ui| {
                    visible = true;
                    let size = t.size_vec2();
                    let avail = ui.available_size();
                    let scale = (avail.x / size.x).min(avail.y / size.y).max(0.01);
                    let response = ui.add(
                        egui::Image::new(t)
                            .fit_to_exact_size(size * scale)
                            .sense(egui::Sense::click_and_drag()),
                    );
                    if response.clicked() || response.drag_started() {
                        response.request_focus();
                    }
                    ui.input(|i| {
                        if (response.hovered() || response.dragged())
                            && let Some(pos) = i.pointer.hover_pos()
                        {
                            let xy = (pos - response.rect.min) / scale;
                            p[0] = xy.x as i32;
                            p[1] = xy.y as i32;
                            for (bit, b) in [
                                egui::PointerButton::Primary,
                                egui::PointerButton::Secondary,
                                egui::PointerButton::Middle,
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                if i.pointer.button_down(b) || i.pointer.button_pressed(b) {
                                    p[2] |= 1 << bit
                                }
                            }
                            p[3] = p[3].saturating_add((i.raw_scroll_delta.y * 2.).round() as i32);
                        }
                        if response.has_focus() {
                            use egui::Key::*;
                            for (bit, k) in [
                                Backspace, Enter, Escape, ArrowLeft, ArrowRight, Delete, Tab,
                                ArrowUp, ArrowDown, Home, End, PageUp, PageDown, Insert, Space, A,
                                C, X, Z, Y,
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                if i.key_down(k) || i.key_pressed(k) {
                                    p[5] |= 1 << bit
                                }
                            }
                            p[6] = i32::from(i.modifiers.ctrl)
                                | i32::from(i.modifiers.shift) << 1
                                | i32::from(i.modifiers.alt) << 2
                                | i32::from(i.modifiers.mac_cmd) << 3;
                            queue_text(&mut self.text, &i.events);
                        } else {
                            p[5] = 0;
                            p[6] = 16;
                            self.text.clear();
                        }
                    });
                });
        }
        if visible && !self.waiting {
            p[4] = self.text.pop_front().map_or(0, |ch| ch as i32);
            p[7] = self.text.pop_front().map_or(0, |ch| ch as i32);
            link.send
                .try_send(*p)
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
            self.waiting = true;
            p[2..].fill(0);
        }
        Ok(())
    }
}

#[test]
fn frame_orientation_and_bounds() {
    let data = [1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 255, 255, 255, 0, 0, 255];
    let frame = read_frame(&mut data.as_slice()).unwrap();
    assert_eq!(frame.pixels, [egui::Color32::RED, egui::Color32::BLUE]);
    assert!(read_frame(&mut data[..15].as_ref()).is_err());
    for invalid in [
        [0; 8],
        [255; 8],
        [1, 8, 0, 0, 1, 0, 0, 0],
        [1, 0, 0, 0, 1, 6, 0, 0],
    ] {
        assert_eq!(
            read_frame(&mut invalid.as_slice()).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

fn queue_text(queue: &mut std::collections::VecDeque<char>, events: &[egui::Event]) {
    for event in events {
        if let egui::Event::Text(s)
        | egui::Event::Paste(s)
        | egui::Event::Ime(egui::ImeEvent::Commit(s)) = event
        {
            queue.extend(s.chars().take(16384usize.saturating_sub(queue.len())));
        }
    }
}
#[test]
fn pasted_and_composed_text_keeps_order_with_bounded_backlog() {
    let mut q = std::collections::VecDeque::new();
    queue_text(
        &mut q,
        &[
            egui::Event::Text("FM".into()),
            egui::Event::Paste(" café ".into()),
            egui::Event::Ime(egui::ImeEvent::Commit("東京".into())),
        ],
    );
    assert_eq!(q.iter().collect::<String>(), "FM café 東京");
    queue_text(&mut q, &[egui::Event::Paste("x".repeat(20000))]);
    assert_eq!(q.len(), 16384);
}
