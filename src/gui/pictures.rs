//! Reconstruct images from local recordings with optional desktop decoder processes.
use super::*;
use anyhow::{Context, Result, ensure};
use std::{
    path::Path,
    process::{Command, Stdio},
};
#[derive(Default)]
pub(super) struct Panel {
    path: String,
    kg: bool,
    modern: bool,
    interleaved: bool,
    diff: bool,
    working: Option<std::thread::JoinHandle<Result<(PathBuf, egui::ColorImage)>>>,
    preview: Option<egui::TextureHandle>,
    note: String,
}
fn decode(
    input: &Path,
    folder: &Path,
    kg: bool,
    interleaved: bool,
    diff: bool,
    modern: bool,
) -> Result<(PathBuf, egui::ColorImage)> {
    let src = input.canonicalize()?;
    ensure!(
        src.is_file() && folder.is_dir(),
        "Choose a recording and output directory"
    );
    let dir = folder.canonicalize()?.join(format!(
        "images-{}",
        chrono::Utc::now().format("%Y%m%d-%H%M%S-%9f")
    ));
    fs::create_dir(&dir)?;
    let adjusted = dir.join("normalized.s");
    let normalize = modern && !kg && !interleaved;
    if normalize {
        normalize_meteor(&src, &adjusted)?;
    }
    let output = dir.join(if kg { "image-001.png" } else { "meteor.bmp" });
    let mut cmd = if kg {
        let mut c = Command::new("kgstv");
        c.arg("decode").arg(src).arg("--output").arg(&dir);
        c
    } else {
        let mut c = Command::new("meteor_decode");
        c.arg("-q").arg("-o").arg(&output);
        if interleaved {
            c.arg("-i");
        }
        if diff && !normalize {
            c.arg("-d");
        }
        c.arg(if normalize { adjusted.clone() } else { src });
        c
    };
    let status = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .context(if kg {
            "Install the Open KG-STV kgstv command"
        } else {
            "Install meteor_decode"
        })?;
    if normalize {
        let _ = fs::remove_file(adjusted);
    }
    ensure!(
        status.success() && output.is_file(),
        "No image recovered. Check the recording and mode."
    );
    let img = image::ImageReader::open(&output)?
        .decode()?
        .thumbnail(1600, 1600)
        .to_rgba8();
    Ok((
        output,
        egui::ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            img.as_raw(),
        ),
    ))
}
impl Panel {
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, folder: &str) {
        ui.collapsing("Satellite and KG-STV images", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.kg, false, "Meteor LRPT");
                ui.selectable_value(&mut self.kg, true, "KG-STV");
            });
            if self.kg {
                ui.label("SSB audio WAV. Requires Open KG-STV.");
            } else {
                ui.label("Recorded .s soft symbols. Requires meteor_decode.");
                ui.checkbox(&mut self.interleaved, "80 kBd interleaved");
                if !self.interleaved {
                    ui.checkbox(&mut self.modern, "M2-x NRZ-M (72 kBd)");
                }
                if self.interleaved || !self.modern {
                    ui.checkbox(&mut self.diff, "Differential decoding");
                }
            }
            ui.text_edit_singleline(&mut self.path);
            picker::browse(ui, &mut self.path, false);
            if self.working.as_ref().is_some_and(|j| j.is_finished()) {
                match self
                    .working
                    .take()
                    .unwrap()
                    .join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("Image decoder failed")))
                {
                    Ok((p, img)) => {
                        self.preview = Some(ui.ctx().load_texture(
                            "Decoded radio image",
                            img,
                            egui::TextureOptions::LINEAR,
                        ));
                        self.note = p.display().to_string();
                    }
                    Err(e) => self.note = format!("{e:#}"),
                }
            }
            if self.working.is_some() {
                ui.spinner();
            } else if ui.button("Reconstruct image").clicked() {
                let modern = self.modern;
                let (src, dest, kg, i, d) = (
                    PathBuf::from(&self.path),
                    PathBuf::from(folder),
                    self.kg,
                    self.interleaved,
                    self.diff,
                );
                self.note.clear();
                self.preview = None;
                self.working = Some(std::thread::spawn(move || {
                    decode(&src, &dest, kg, i, d, modern)
                }));
            }
            ui.label(&self.note);
            if let Some(t) = &self.preview {
                ui.image((
                    t.id(),
                    t.size_vec2() * (ui.available_width() / t.size_vec2().x).min(1.),
                ));
            }
        });
    }
}
#[test]
#[ignore = "requires the two desktop decoder commands and offline radio recordings"]
fn reconstruct_both_formats() -> Result<()> {
    for (name, kg) in [("SDR_RS_KGSTV_TEST", true), ("SDR_RS_METEOR_TEST", false)] {
        let (path, image) = decode(
            Path::new(&std::env::var(name)?),
            &std::env::temp_dir(),
            kg,
            false,
            false,
            true,
        )?;
        ensure!(
            path.is_file()
                && image.size[0] >= 320
                && image.size[1] > 0
                && image.pixels.windows(2).any(|p| p[0] != p[1]),
            "Invalid reconstructed image"
        );
    }
    Ok(())
}

// NRZ-M is applied before the linear rate-1/2 encoder. Difference consecutive
// pairs in both branches, weighting by both confidences, and put Q first.
fn normalize_meteor(src: &Path, dest: &Path) -> Result<()> {
    use std::io::{BufWriter, Read, Write};
    let mut input = fs::File::open(src)?;
    let mut remaining = input.metadata()?.len();
    ensure!(remaining >= 4, "Select at least two soft symbol pairs");
    ensure!(remaining % 2 == 0, "Select complete soft symbol pairs");
    let mut out = BufWriter::new(fs::File::create_new(dest)?);
    let mut buf = [0u8; 32768];
    let mut prev = [0i16; 2];
    while remaining != 0 {
        let count = remaining.min(buf.len() as u64) as usize;
        input.read_exact(&mut buf[..count])?;
        remaining -= count as u64;
        for pair in buf[..count].as_chunks::<2>().0 {
            let cur = [pair[0] as i8 as i16, pair[1] as i8 as i16];
            let branch = |i: usize| ((cur[i] * prev[i] / 60).clamp(-127, 127) as i8) as u8;
            out.write_all(&[branch(1), branch(0)])?;
            prev = cur;
        }
    }
    out.flush()?;
    Ok(())
}
#[test]
fn differential_meteor_preserves_signs_and_rejects_half_symbols() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("sdrrs-nrzm-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let src = dir.join("input.s");
    let out = dir.join("output.s");
    fs::write(&src, [60, 60, 196, 60, 196])?;
    assert!(normalize_meteor(&src, &out).is_err() && !out.exists());
    fs::write(&src, [60, 60, 196, 60, 196, 196])?;
    normalize_meteor(&src, &out)?;
    assert_eq!(fs::read(&out)?, [0, 0, 60, 196, 196, 60]);
    assert!(normalize_meteor(&src, &out).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}
