use eframe::egui::{self, ColorImage, Context, TextureHandle, Ui};

#[derive(Default)]
pub(super) struct Preview {
    texture: Option<TextureHandle>,
    bands: Option<([usize; 2], Vec<u8>)>,
    channel: usize,
}

const AVHRR_BANDS: usize = 5;
fn render(size: [usize; 2], data: &[u8], channel: usize) -> ColorImage {
    let pixels = data
        .as_chunks::<AVHRR_BANDS>()
        .0
        .iter()
        .map(|v| {
            if channel == 5 {
                egui::Color32::from_rgb(v[1], v[1], v[0])
            } else {
                egui::Color32::from_gray(v[channel])
            }
        })
        .collect();
    ColorImage::new(size, pixels)
}
impl Preview {
    fn paint(&mut self, ctx: &Context, id: usize, image: ColorImage) {
        if let Some(tex) = self.texture.as_mut() {
            tex.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.texture = Some(ctx.load_texture(
                format!("decoder {id}"),
                image,
                egui::TextureOptions::LINEAR,
            ));
        }
    }
    pub(super) fn update(&mut self, ctx: &Context, id: usize, size: [usize; 2], data: Vec<u8>) {
        if size[0] == 2048 && size[1] <= 256 && data.len() == 2048 * 5 * size[1] {
            self.paint(ctx, id, render(size, &data, self.channel));
            self.bands = Some((size, data));
        } else {
            self.bands = None;
            self.paint(
                ctx,
                id,
                if data.len() == size[0] * size[1] * 3 {
                    ColorImage::from_rgb(size, &data)
                } else {
                    ColorImage::from_gray(size, &data)
                },
            );
        }
    }
    pub(super) fn show(&mut self, ui: &mut Ui, id: usize) {
        if let Some((size, data)) = &self.bands {
            let previous = self.channel;
            ui.horizontal_wrapped(|ui| {
                ui.label("AVHRR");
                for (index, name) in ["1", "2", "3", "4", "5", "RGB 221"].into_iter().enumerate() {
                    ui.selectable_value(&mut self.channel, index, name);
                }
            });
            if self.channel != previous {
                self.paint(ui.ctx(), id, render(*size, data, self.channel));
            }
        }
        if let Some(tex) = &self.texture {
            ui.add(egui::Image::new(tex).max_width(ui.available_width()));
        }
    }
}
#[test]
fn all_bands_and_rgb_221() {
    let bytes = [4, 8, 12, 16, 20, 24, 28, 32, 36, 40];
    for ch in 0..5 {
        let row = render([2, 1], &bytes, ch);
        for i in 0..2 {
            assert_eq!(row.pixels[i], egui::Color32::from_gray(bytes[i * 5 + ch]));
        }
    }
    let row = render([2, 1], &bytes, 5);
    assert_eq!(row.pixels[0], egui::Color32::from_rgb(8, 8, 4));
    assert_eq!(row.pixels[1], egui::Color32::from_rgb(28, 28, 24));
}
