//! Native desktop DSP ABI. Libraries have the same privileges as the user.
//! Only load explicitly selected, trusted absolute paths. No saved profile can supply one.
use anyhow::{Context, Result, ensure};
use libloading::Library;
use rustfft::num_complex::Complex32 as C;
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    ptr::NonNull,
};

pub use crate::native::host::run_core;
type Audio = unsafe extern "C" fn(*mut c_void, *mut f32, usize, usize, u64, u32) -> i32;
type Create = unsafe extern "C" fn(u32) -> *mut c_void;
type Process = unsafe extern "C" fn(*mut c_void, *mut f32, usize, u64) -> i32;
type Destroy = unsafe extern "C" fn(*mut c_void);
struct Instance {
    state: NonNull<c_void>,
    process: Option<Process>,
    audio: Option<Audio>,
    destroy: Destroy,
    _library: Library,
}
impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: a successful create is paired with exactly one destroy before unload.
        unsafe { (self.destroy)(self.state.as_ptr()) }
    }
}
fn validate_path(p: &Path) -> Result<()> {
    ensure!(
        !cfg!(target_os = "android"),
        "Native plugins are desktop only"
    );
    ensure!(
        p.is_absolute()
            && p.is_file()
            && p.extension().and_then(|s| s.to_str()) == Some(std::env::consts::DLL_EXTENSION),
        "Select an absolute path to a native plugin for this OS"
    );
    Ok(())
}
pub fn install(path: &Path, dir: &Path) -> Result<PathBuf> {
    use std::io::Write;
    validate_path(path)?;
    let name = path.file_name().context("Missing plugin name")?;
    let bytes = std::fs::read(path)?;
    ensure!(!bytes.is_empty(), "Empty plugin");
    let folder = dir.join("plugins");
    std::fs::create_dir_all(&folder)?;
    let dest = folder.join(name);
    std::fs::File::create_new(&dest)?.write_all(&bytes)?;
    Ok(dest)
}
pub struct Chain(Vec<Instance>);
impl Chain {
    pub fn open(paths: &[String], rate: u32) -> Result<Self> {
        ensure!(paths.len() <= 16, "At most 16 DSP instances");
        let mut list = vec![];
        for path in paths {
            validate_path(Path::new(path))?;
            // SAFETY: explicit local trust boundary documented in docs/plugins.md.
            // The versioned ABI owns its state and may not retain sample pointers.
            unsafe {
                let lib = Library::new(path)?;
                let create = *lib.get::<Create>(b"sdr_rs_create_v1\0")?;
                let process = lib.get::<Process>(b"sdr_rs_process_v1\0").ok().map(|f| *f);
                let audio = lib.get::<Audio>(b"sdr_rs_audio_v2\0").ok().map(|f| *f);
                ensure!(
                    process.is_some() || audio.is_some(),
                    "Missing DSP or audio entry point"
                );
                let destroy = *lib.get::<Destroy>(b"sdr_rs_destroy_v1\0")?;
                let state = NonNull::new(create(rate)).context("Plugin rejected input rate")?;
                list.push(Instance {
                    state,
                    process,
                    audio,
                    destroy,
                    _library: lib,
                });
            }
        }
        Ok(Self(list))
    }
    pub(crate) fn audio(
        &mut self,
        frames: &mut [crate::dsp::Frame],
        channel: usize,
        hz: u64,
    ) -> Result<()> {
        for (idx, inst) in self.0.iter_mut().enumerate() {
            let Some(process) = inst.audio else { continue };
            // SAFETY: a Frame is two consecutive f32 values. Calls are synchronous and exclusive.
            let rc = unsafe {
                process(
                    inst.state.as_ptr(),
                    frames.as_mut_ptr().cast(),
                    frames.len(),
                    channel,
                    hz,
                    crate::dsp::AUDIO_RATE,
                )
            };
            ensure!(rc == 0, "Audio plugin {} returned {rc}", idx + 1);
            ensure!(
                frames
                    .iter()
                    .flatten()
                    .all(|v| v.is_finite() && v.abs() <= 1e6),
                "Invalid audio plugin output"
            );
        }
        Ok(())
    }
    pub fn process(&mut self, samples: &mut [C], hz: u64) -> Result<()> {
        for (idx, inst) in self.0.iter_mut().enumerate() {
            let Some(process) = inst.process else {
                continue;
            };
            // SAFETY: Complex32 is repr(C) with two adjacent f32 values.
            let rc = unsafe {
                process(
                    inst.state.as_ptr(),
                    samples.as_mut_ptr().cast(),
                    samples.len(),
                    hz,
                )
            };
            ensure!(rc == 0, "Plugin {} returned {rc}", idx + 1);
            ensure!(
                samples.iter().all(|x| x.norm_sqr() <= 1e12),
                "Invalid plugin output"
            );
        }
        Ok(())
    }
}
#[test]
fn reject_relative_plugin() {
    assert!(Chain::open(&["untrusted".into()], 48000).is_err());
    let cfg: crate::options::Options =
        serde_json::from_str(r#"{"plugins":["/tmp/x.so"]}"#).unwrap();
    assert!(cfg.plugins.is_empty());
}
