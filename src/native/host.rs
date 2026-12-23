//! Use optional SDR++ source modules in a separate loopback server process.
use super::*;
use std::{
    fs,
    net::TcpListener,
    process::{Child, Command, Stdio},
    time::Duration,
};

struct Host {
    child: Option<Child>,
    dir: PathBuf,
}
impl Drop for Host {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}
struct Hosted {
    client: crate::protocol::Client,
    _host: Host,
}
impl Source for Hosted {
    fn rate(&self) -> u32 {
        self.client.rate()
    }
    fn read(&mut self, d: &mut [C]) -> Result<usize> {
        self.client.read(d)
    }
    fn tune(&mut self, hz: u64) -> Result<()> {
        self.client.tune(hz)
    }
    fn menu(&mut self) -> Option<Vec<crate::remote::Widget>> {
        self.client.menu()
    }
    fn action(&mut self, a: crate::remote::Action) -> Result<()> {
        self.client.action(a)
    }
    fn begin(&mut self, hz: u64) -> Result<()> {
        self.client.begin(hz)
    }
}
pub(super) fn open(cfg: &SourceConfig) -> Result<Box<dyn Source>> {
    let custom = std::env::var("SDR_RS_SOURCE_NAME").unwrap_or_default();
    let name = match cfg.address.trim_end_matches("-module") {
        "custom" if !custom.is_empty() => &custom,
        "sdrplay" => "SDRplay",
        "rfnm" => "RFNM",
        "hydrasdr" => "HydraSDR",
        "fobossdr" => "FobosSDR",
        "rfspace" => "RFspace",
        _ => bail!("Unknown source module"),
    };
    let (bin, plugins) = paths()?;
    let module = if cfg.address == "custom-module" {
        std::env::var("SDR_RS_SOURCE_MODULE").context("Set SDR_RS_SOURCE_MODULE")?
    } else {
        format!("{}_source", cfg.address.trim_end_matches("-module"))
    };
    ensure!(
        !module.is_empty()
            && module
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "Invalid module name"
    );
    let file = plugins.join(format!("{module}.{}", std::env::consts::DLL_EXTENSION));
    ensure!(file.is_file(), "Missing {}", file.display());
    let addr = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?;
    let dir = std::env::temp_dir().join(format!("sdr-rs-{}-{}", std::process::id(), addr.port()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(&dir)?;
    let mut host = Host { dir, child: None };
    let mut config = serde_json::json!({"modulesDirectory":host.dir,"modules":[file],
        "moduleInstances":{(format!("{name} Source")):{"module":module,"enabled":true}},
        "source":name,"frequency":cfg.center});
    let mut child = launch(&bin, &mut config)?;
    fs::write(host.dir.join("config.json"), serde_json::to_vec(&config)?)?;
    host.child = Some(
        child
            .args([
                "-s",
                "-a",
                "127.0.0.1",
                "-p",
                &addr.port().to_string(),
                "-r",
            ])
            .arg(&host.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()?,
    );
    for _ in 0..100 {
        ensure!(
            host.child.as_mut().unwrap().try_wait()?.is_none(),
            "SDR++ source host exited. Check the {name} runtime"
        );
        if let Ok(socket) = crate::source::connect(&addr.to_string()) {
            let client = crate::protocol::Client::open(socket, cfg)?;
            return Ok(Box::new(Hosted {
                client,
                _host: host,
            }));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    bail!("SDR++ {name} host did not start")
}

/// Portable compatibility runtime. Run the upstream ABI in a dedicated
/// process so its event loop and C++ global state never enter the DSP thread.
fn module_path(env: &str, id: &str) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(env) {
        return (!path.is_empty()).then(|| PathBuf::from(path));
    }
    let path = super::adapters()?.join(format!("{id}.{}", std::env::consts::DLL_EXTENSION));
    path.is_file().then_some(path)
}
pub(crate) fn panel_path() -> Option<PathBuf> {
    module_path("SDR_RS_PANEL_MODULE", "sdr_rs_view")
}
pub(crate) fn bridge_path() -> Option<PathBuf> {
    module_path("SDR_RS_BRIDGE_MODULE", "sdr_rs_bridge")
}
fn runtime() -> Result<Option<PathBuf>> {
    let Some(path) = std::env::var_os("SDR_RS_CPP_RUNTIME").map(PathBuf::from) else {
        if std::env::var_os("SDR_RS_MODULES").is_none()
            && std::env::var_os("SDR_RS_SDRPP").is_none()
            && let Some(path) = std::env::current_exe()?
                .parent()
                .map(|p| p.join("sdrpp-runtime"))
                .filter(|p| p.is_dir())
                .or_else(|| {
                    super::adapters()
                        .map(|p| p.join("sdrpp-runtime"))
                        .filter(|p| p.join("runtime.json").is_file())
                })
            && path.join("Plugins").is_dir()
            && path.join("Frameworks").is_dir()
            && path.join("Resources").is_dir()
        {
            return Ok(Some(path));
        }
        return Ok(None);
    };
    ensure!(
        path.is_absolute() && path.is_dir(),
        "Select an absolute C++ runtime directory"
    );
    Ok(Some(path))
}
fn launch(bin: &std::path::Path, config: &mut serde_json::Value) -> Result<Command> {
    let mut child = Command::new(bin);
    child.current_dir(bin.parent().context("Missing host directory")?);
    if let Some(dir) = runtime()? {
        let lib = dir.join("Frameworks");
        let res = dir.join("Resources");
        ensure!(
            res.is_dir() && lib.is_dir(),
            "Missing runtime Resources or Frameworks"
        );
        let manifest = dir.join("runtime.json");
        if manifest.is_file() {
            let info: serde_json::Value = serde_json::from_slice(&fs::read(manifest)?)?;
            if let Some(arch) = info["architecture"].as_str() {
                let host = match std::env::consts::ARCH {
                    "aarch64" => "arm64",
                    other => other,
                };
                ensure!(
                    arch == host,
                    "Installed SDR++ runtime was checked for {arch}. Run tools/adapters.py with the matching {host} runtime"
                );
            }
            let version = info["version"]
                .as_str()
                .context("Missing installed runtime version")?;
            let core = lib.join(format!(
                "{}sdrpp_core.{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_EXTENSION
            ));
            let binary = fs::read(&core)
                .with_context(|| format!("Missing SDR++ core {}", core.display()))?;
            let tag = format!("SDR++ v{version}");
            ensure!(
                !version.is_empty() && binary.windows(tag.len()).any(|v| v == tag.as_bytes()),
                "SDR++ core changed. Recheck the runtime and module versions"
            );
        }
        config["resourcesDirectory"] = serde_json::json!(res);
        child.arg("--sdr-rs-core-host");
        let var = if cfg!(target_os = "macos") {
            "DYLD_LIBRARY_PATH"
        } else if cfg!(windows) {
            "PATH"
        } else {
            "LD_LIBRARY_PATH"
        };
        let old = std::env::var_os(var).unwrap_or_default();
        child.env(
            var,
            std::env::join_paths(
                std::iter::once(lib).chain(std::env::split_paths(&old).filter(|v| v.is_absolute())),
            )?,
        );
    }
    Ok(child)
}
#[doc(hidden)]
pub fn run_core() -> Result<()> {
    use std::ffi::{CString, c_char};
    let root = runtime()?.context("Select SDR_RS_CPP_RUNTIME")?;
    let path = root.join("Frameworks").join(
        std::env::consts::DLL_PREFIX.to_owned() + "sdrpp_core." + std::env::consts::DLL_EXTENSION,
    );
    let mut args = std::env::args()
        .skip(1)
        .map(|s| CString::new(s).map(CString::into_bytes_with_nul))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(!args.is_empty(), "Missing host arguments");
    args[0] =
        CString::new(std::env::current_exe()?.to_string_lossy().as_bytes())?.into_bytes_with_nul();
    let argc = i32::try_from(args.len())?;
    let mut pointers: Vec<*mut c_char> = args.iter_mut().map(|s| s.as_mut_ptr().cast()).collect();
    pointers.push(null_mut());
    // SAFETY: explicit trusted ABI runtime. Keep library and writable argv
    // storage alive until the child has finished all C++ destructors.
    unsafe {
        #[cfg(unix)]
        let lib: Library = libloading::os::unix::Library::open(
            Some(&path),
            libloading::os::unix::RTLD_NOW | libloading::os::unix::RTLD_GLOBAL,
        )?
        .into();
        #[cfg(not(unix))]
        let lib = Library::new(&path)?;
        type Main = unsafe extern "C" fn(i32, *mut *mut c_char) -> i32;
        let entry = *lib
            .get::<Main>(b"_Z10sdrpp_mainiPPc")
            .or_else(|_| lib.get::<Main>(b"?sdrpp_main@@YAHHPEAPEAD@Z"))
            .or_else(|_| lib.get::<Main>(b"sdrpp_main"))?;
        let code = entry(argc, pointers.as_mut_ptr());
        std::mem::forget(lib);
        ensure!(code == 0, "C++ host returned {code}");
    }
    Ok(())
}
fn paths() -> Result<(PathBuf, PathBuf)> {
    if let Some(dir) = runtime()? {
        let modules = dir.join("Plugins");
        ensure!(modules.is_dir(), "Missing runtime Plugins");
        return Ok((std::env::current_exe()?, modules));
    }

    let (bin, plugins) = if cfg!(target_os = "macos") {
        (
            "/Applications/SDR++.app/Contents/MacOS/sdrpp",
            "/Applications/SDR++.app/Contents/Plugins",
        )
    } else if cfg!(windows) {
        (
            r"C:\Program Files\SDR++\sdrpp.exe",
            r"C:\Program Files\SDR++\modules",
        )
    } else {
        ("/usr/bin/sdrpp", "/usr/lib/sdrpp/plugins")
    };
    let trusted = |key: &str, default: &str| -> Result<PathBuf> {
        let p = std::env::var_os(key).map_or_else(|| PathBuf::from(default), PathBuf::from);
        ensure!(
            p.is_absolute() && p.exists(),
            "Install SDR++ or set {key} to its absolute path"
        );
        Ok(p)
    };
    if cfg!(unix)
        && !cfg!(target_os = "macos")
        && std::env::var_os("SDR_RS_SDRPP").is_none()
        && std::env::var_os("SDR_RS_MODULES").is_none()
    {
        for prefix in ["/usr", "/usr/local"] {
            let base = PathBuf::from(prefix);
            let exe = base.join("bin/sdrpp");
            for subdir in [
                "lib/sdrpp/plugins",
                "lib64/sdrpp/plugins",
                "lib/sdrpp",
                "lib64/sdrpp",
            ] {
                let modules = base.join(subdir);
                if exe.is_file() && modules.join("network_source.so").is_file() {
                    return Ok((exe, modules));
                }
            }
        }
    }
    let bin = trusted("SDR_RS_SDRPP", bin)?;
    let plugins = trusted("SDR_RS_MODULES", plugins)?;
    Ok((bin, plugins))
}
fn module_file(root: &std::path::Path, id: &str) -> PathBuf {
    let name = format!("{id}.{}", std::env::consts::DLL_EXTENSION);
    let built_in = root.join(&name);
    if built_in.is_file() {
        return built_in;
    }
    adapters()
        .map(|dir| dir.join("modules").join(&name))
        .unwrap_or(built_in)
}

#[cfg(feature = "gui")]
fn library_matches(bytes: &[u8], arch: &str, os: &str) -> bool {
    if bytes.len() < 64 {
        return false;
    }
    let (mach, pe, elf): (u32, u16, u16) = match arch {
        "x86_64" => (0x01000007, 0x8664, 62),
        "aarch64" => (0x0100000c, 0xaa64, 183),
        "x86" => (7, 0x14c, 3),
        "arm" => (12, 0x1c4, 40),
        _ => return false,
    };
    match os {
        "macos" => {
            let magic = u32::from_be_bytes(bytes[..4].try_into().unwrap());
            if matches!(magic, 0xcafebabe | 0xcafebabf) {
                let count = u32::from_be_bytes(bytes[4..8].try_into().unwrap()) as usize;
                let size = if magic == 0xcafebabe { 20 } else { 32 };
                (1..=64).contains(&count)
                    && bytes.len() >= 8 + size * count
                    && bytes[8..]
                        .chunks_exact(size)
                        .take(count)
                        .any(|row| row[..4] == mach.to_be_bytes())
            } else {
                matches!(magic, 0xcffaedfe | 0xcefaedfe) && bytes[4..8] == mach.to_le_bytes()
            }
        }
        "windows" => {
            let off = u32::from_le_bytes(bytes[60..64].try_into().unwrap()) as usize;
            bytes.starts_with(b"MZ")
                && bytes.get(off..).is_some_and(|data| {
                    data.starts_with(b"PE\0\0") && data.get(4..6) == Some(&pe.to_le_bytes())
                })
        }
        _ => bytes.starts_with(b"\x7fELF") && bytes[5] == 1 && bytes[18..20] == elf.to_le_bytes(),
    }
}
#[cfg(feature = "gui")]
fn check_library(file: &std::path::Path) -> Result<()> {
    use std::io::Read;
    let mut head = vec![];
    ensure!(
        file.is_absolute() && file.is_file(),
        "Missing {}",
        file.display()
    );
    fs::File::open(file)?.take(65536).read_to_end(&mut head)?;
    ensure!(
        library_matches(&head, std::env::consts::ARCH, std::env::consts::OS),
        "{} needs a {} library built for {}",
        file.display(),
        std::env::consts::ARCH,
        std::env::consts::OS
    );
    Ok(())
}
#[cfg(feature = "gui")]
pub(crate) fn install_module(file: &std::path::Path) -> Result<String> {
    let (_, root) = paths()?;
    let id = file
        .file_stem()
        .and_then(|s| s.to_str())
        .context("Missing module ID")?;
    ensure!(
        file.extension().and_then(|s| s.to_str()) == Some(std::env::consts::DLL_EXTENSION)
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !id.ends_with("_source"),
        "Choose an SDR++ processing or output module with its original filename"
    );
    check_library(file)?;
    let target = adapters()
        .context("No local adapter directory")?
        .join("modules");
    ensure!(
        !root.join(file.file_name().unwrap()).exists(),
        "This module is already in the runtime"
    );
    fs::create_dir_all(&target)?;
    let path = target.join(file.file_name().unwrap());
    let mut src = fs::File::open(file)?;
    let mut dst = fs::File::create_new(&path)
        .context("Use a new module name or remove the installed copy first")?;
    if let Err(err) = std::io::copy(&mut src, &mut dst).and_then(|_| dst.sync_all()) {
        drop(dst);
        let _ = fs::remove_file(path);
        return Err(err.into());
    }
    Ok(id.to_owned())
}
#[cfg(feature = "gui")]
pub(crate) fn preflight(list: &[String], mode: &str, channels: usize) -> Result<String> {
    let (bin, root) = paths()?;
    ensure!(bin.is_file(), "Missing SDR++ executable");
    let _ = launch(&bin, &mut serde_json::json!({}))?;
    if let Some(dir) = runtime()? {
        check_library(&dir.join("Frameworks").join(format!(
            "{}sdrpp_core.{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_EXTENSION
        )))?;
    }
    check_library(&root.join(format!(
        "network_source.{}",
        std::env::consts::DLL_EXTENSION
    )))?;
    module_plan(&root, &[], list)?;
    for spec in list {
        let (id, _) = spec.split_once('=').context("Missing instance name")?;
        check_library(&module_file(&root, id))?;
    }
    super::bridge::routes(mode, channels)?;
    let panel = panel_path();
    let bridge = bridge_path();
    if let Some(path) = &panel {
        check_library(path)?;
    }
    if let Some(path) = &bridge {
        check_library(path)?;
    }
    ensure!(
        bridge.is_some() || mode.trim().is_empty(),
        "Sample returns require the bridge. Run tools/adapters.py --setup or clear SDR++ returns."
    );
    let mut msg = format!(
        "{} selected modules checked for {}. Folder {}",
        list.len(),
        std::env::consts::ARCH,
        root.display()
    );
    if panel.is_none() {
        msg.push_str(" Separate window only. Install the panel for live instance changes.");
    }
    if bridge.is_none() {
        msg.push_str(" One-way input only. Install the bridge for tuning and returns.");
    }
    if panel.is_some() && bridge.is_some() {
        msg.push_str(" Panel and bridge found.");
    }
    Ok(msg)
}

#[cfg(feature = "gui")]
pub(crate) fn installed() -> Result<Vec<String>> {
    let (_, root) = paths()?;
    let mut ids = Vec::new();
    let extra = adapters()
        .map(|dir| dir.join("modules"))
        .filter(|d| d.is_dir());
    for folder in std::iter::once(root).chain(extra) {
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            if path.extension().and_then(|s| s.to_str()) == Some(std::env::consts::DLL_EXTENSION)
                && path.is_file()
                && let Some(id) = path.file_stem().and_then(|s| s.to_str())
                && !id.ends_with("_source")
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                ids.push(id.to_owned());
            }
        }
    }
    ids.sort();
    ids.dedup();
    Ok(ids)
}
/// C++ decoder/sink modules use the original host ABI. The child gets a
/// disposable profile and a loopback CF32 stream, never the user's SDR++ root.
fn module_plan(
    root: &std::path::Path,
    old: &[String],
    new: &[String],
) -> Result<serde_json::Value> {
    ensure!(
        new.len() <= crate::options::MAX_INSTANCES,
        "Up to 32 companion modules"
    );
    let mut names = std::collections::BTreeSet::new();
    let mut add = vec![];
    for item in new {
        let (id, name) = item.split_once('=').context("Use module=instance")?;
        ensure!(
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && !name.trim().is_empty()
                && name.len() <= 256
                && !name.chars().any(char::is_control)
                && names.insert(name)
                && name != "Network Source"
                && name != "sdr-rs view"
                && !name.starts_with("sdr-rs bridge"),
            "Invalid, duplicate or reserved module name"
        );
        if old.contains(item) {
            continue;
        }
        let path = module_file(root, id);
        ensure!(
            path.is_absolute() && path.is_file(),
            "Missing companion module {}",
            path.display()
        );
        add.push(serde_json::json!({"id":id,"name":name,"path":path}));
    }
    let remove: Vec<_> = old
        .iter()
        .filter(|s| !new.contains(s))
        .filter_map(|s| s.split_once('=').map(|(_, name)| name))
        .collect();
    Ok(serde_json::json!({"add":add,"remove":remove}))
}
#[test]
fn running_companion_keeps_existing_module_names() {
    let old = vec![
        "meteor_demodulator=East".to_string(),
        "meteor_demodulator=West".to_string(),
    ];
    let root = std::env::temp_dir();
    let plan = module_plan(&root, &old, &old[..1]).unwrap();
    assert_eq!(plan["remove"], serde_json::json!(["West"]));
    assert_eq!(plan["add"], serde_json::json!([]));
    for item in [
        "other=East",
        "bad/path=Two",
        "radio=sdr-rs view",
        "radio=Network Source",
    ] {
        assert!(module_plan(&root, &old, &[item.into()]).is_err());
    }
}
// Stage new connections before the companion swaps modules. Reuse each
// unaffected socket, including its queue, tuning generation and sample clock.
#[derive(Default)]
struct Routes {
    requested: Vec<(usize, String)>,
    additions: Vec<(usize, super::bridge::Bridge)>,
}
impl Routes {
    fn commit(self, current: &mut Vec<(usize, super::bridge::Bridge)>) {
        current.retain_mut(|(target, b)| {
            let Some((id, _)) = self.requested.iter().find(|(_, mode)| *mode == b.mode) else {
                return false;
            };
            if self.additions.iter().any(|(_, next)| next.mode == b.mode) {
                return false;
            }
            if *id != *target {
                b.reassign();
                *target = *id;
            }
            true
        });
        current.extend(self.additions);
    }
}
struct Pending {
    started: std::time::Instant,
    previous: Vec<String>,
    mode: String,
    routes: Routes,
}
pub(crate) struct Companion {
    pending: Option<Pending>,
    pub(crate) bridges: Vec<(usize, super::bridge::Bridge)>,
    host: Host,
    sink: crate::stream::Sink,
}
impl Companion {
    pub fn open(
        list: &[String],
        rate: u32,
        hz: u64,
        view_port: Option<u16>,
        mode: &str,
        channels: usize,
    ) -> Result<Option<Self>> {
        if list.is_empty() {
            return Ok(None);
        }
        ensure!(
            list.len() <= crate::options::MAX_INSTANCES && !cfg!(target_os = "android"),
            "Use at most 32 desktop modules"
        );
        let (bin, dir) = paths()?;
        module_plan(&dir, &[], list)?;
        let mut modules = Vec::new();
        let mut instances = serde_json::Map::new();
        for spec in
            std::iter::once("network_source=Network Source").chain(list.iter().map(String::as_str))
        {
            let (id, label) = spec.split_once('=').context("Use module=instance")?;
            ensure!(
                !id.is_empty()
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && !label.trim().is_empty()
                    && !instances.contains_key(label),
                "Invalid or duplicate module instance"
            );
            let file = module_file(&dir, id);
            ensure!(file.is_file(), "Missing {}", file.display());
            if !modules.contains(&file) {
                modules.push(file);
            }
            instances.insert(
                label.to_string(),
                serde_json::json!({"module":id,"enabled":true}),
            );
        }
        let control_panel = panel_path();
        let have_panel = view_port.is_some() || control_panel.is_some();
        if have_panel {
            let file = control_panel.context("Missing panel adapter")?;
            ensure!(
                file.is_absolute() && file.is_file(),
                "Select an absolute path to the panel adapter"
            );
            ensure!(
                !instances.contains_key("sdr-rs view"),
                "Reserved instance name"
            );
            modules.push(file);
            instances.insert(
                "sdr-rs view".into(),
                serde_json::json!({"module":"sdr_rs_view","enabled":true}),
            );
        }
        let bridge = bridge_path();
        let routes = super::bridge::routes(mode, channels)?;
        if let Some(path) = &bridge {
            ensure!(
                path.is_absolute() && path.is_file(),
                "Select an absolute bridge module path"
            );
            modules.push(path.clone());
            for slot in 0..routes.len() {
                let label = if slot == 0 {
                    "sdr-rs bridge".into()
                } else {
                    format!("sdr-rs bridge_{slot}")
                };
                ensure!(!instances.contains_key(&label), "Reserved bridge name");
                instances.insert(
                    label,
                    serde_json::json!({"module":"sdr_rs_bridge","enabled":true}),
                );
            }
        } else {
            ensure!(
                mode.is_empty(),
                "Install the bridge with tools/adapters.py or set SDR_RS_BRIDGE_MODULE"
            );
        }
        let sink = crate::stream::Sink::open(&crate::stream::Config {
            address: "127.0.0.1:0".into(),
            sample: crate::stream::Sample::F32,
            ..Default::default()
        })?
        .context("Missing loopback output")?;
        let port = sink.port.context("Not listening")?;
        let dir =
            std::env::temp_dir().join(format!("sdr-rs-plugins-{}-{port}", std::process::id()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&dir)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(&dir)?;
        let mut host = Host { child: None, dir };
        let mut main = serde_json::json!({"modulesDirectory":host.dir,"modules":modules,"moduleInstances":instances,"source":"Network","frequency":hz});
        let network = serde_json::json!({"Network Source":{"host":"127.0.0.1","protocol":"TCP (Client)","port":port,"samplerate":rate,"sampleType":"Float32"}});
        let mut child = launch(&bin, &mut main)?;
        let mut bridges = Vec::new();
        if bridge.is_some() {
            for (slot, (target, mode)) in routes.into_iter().enumerate() {
                bridges.push((
                    target,
                    super::bridge::Bridge::listen(slot, &mode, &mut child)?,
                ));
            }
        }
        if have_panel {
            child.env("SDR_RS_INSTANCE_DIR", &host.dir);
            child.env_remove("SDR_RS_VIEW_PORT");
        }
        if let Some(port) = view_port {
            main["windowSize"] = serde_json::json!({"w":960,"h":600});
            main["maximized"] = false.into();
            child.env("SDR_RS_VIEW_PORT", port.to_string());
        }
        fs::write(host.dir.join("config.json"), serde_json::to_vec(&main)?)?;
        fs::write(
            host.dir.join("network_source_config.json"),
            serde_json::to_vec(&network)?,
        )?;
        host.child = Some(
            child
                .arg("--autostart")
                .arg("-r")
                .arg(&host.dir)
                .stdin(Stdio::null())
                .spawn()?,
        );
        Ok(Some(Self {
            pending: None,
            host,
            sink,
            bridges,
        }))
    }
    pub fn change(
        &mut self,
        old: &[String],
        new: &[String],
        mode: &str,
        channels: usize,
    ) -> Result<()> {
        ensure!(
            self.pending.is_none(),
            "Waiting for the previous module update"
        );
        let dir = &self.host.dir;
        let mut plan = module_plan(&paths()?.1, old, new)?;
        let mut routes = Routes::default();
        if !self.bridges.is_empty() || !mode.trim().is_empty() {
            routes.requested = super::bridge::routes(mode, channels)?;
        }
        let replacing = |route: &str| {
            route.strip_prefix("audio=").is_some_and(|name| {
                old.iter()
                    .any(|s| s.split_once('=').is_some_and(|(_, n)| n == name) && !new.contains(s))
            })
        };
        // A bridge owns a reference to its source stream. Retire it before
        // deleting the source, then attach a fresh bridge to the new stream.
        let rebind = self.bridges.iter().any(|(_, b)| replacing(&b.mode));
        if rebind {
            ensure!(
                fs::read_to_string(dir.join("ready")).is_ok_and(|v| v.trim() == "3"),
                "Rebuild the panel adapter to replace a routed source without detaching it"
            );
        }
        for (target, route) in &routes.requested {
            if self
                .bridges
                .iter()
                .any(|(_, b)| b.mode == *route && !b.disconnected && !replacing(route))
            {
                continue;
            }
            let path = bridge_path()
                .filter(|p| p.is_absolute() && p.is_file())
                .context("Install the bridge before adding a return")?;
            let b = super::bridge::Bridge::live(dir, route)?;
            plan["add"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({"name":b.label,"path":path,"id":"sdr_rs_bridge"}));
            routes.additions.push((*target, b));
        }
        for (_, b) in &self.bridges {
            if b.disconnected
                || replacing(&b.mode)
                || !routes.requested.iter().any(|(_, m)| m == &b.mode)
            {
                plan["remove"]
                    .as_array_mut()
                    .unwrap()
                    .insert(0, b.label.clone().into());
            }
        }
        if rebind {
            plan["detach"] = serde_json::json!(
                self.bridges
                    .iter()
                    .filter(|(_, b)| replacing(&b.mode))
                    .map(|(_, b)| &b.label)
                    .collect::<Vec<_>>()
            );
        }
        let add = plan["add"].as_array().unwrap();
        let remove = plan["remove"].as_array().unwrap();
        if add.is_empty() && remove.is_empty() {
            routes.commit(&mut self.bridges);
            return Ok(());
        }
        let ready = fs::read_to_string(dir.join("ready")).context(
            "Live module changes require the panel adapter. Stop first if using a separate window",
        )?;
        if !matches!(ready.trim(), "2" | "3") {
            ensure!(
                routes.additions.is_empty() && !add.iter().any(|a| remove.contains(&a["name"])),
                "Update the panel and bridge adapters for replacement and routing"
            );
        }
        ensure!(
            !dir.join("result").exists() && !dir.join("change.json").exists(),
            "Unconfirmed module update. Restart the companion"
        );
        fs::write(dir.join("change.tmp"), serde_json::to_vec(&plan)?)?;
        fs::rename(dir.join("change.tmp"), dir.join("change.json"))?;
        self.pending = Some(Pending {
            started: std::time::Instant::now(),
            previous: old.to_vec(),
            mode: mode.to_owned(),
            routes,
        });
        Ok(())
    }
    pub fn hot_swap(&self) -> bool {
        self.host.dir.join("ready").is_file() || panel_path().is_some()
    }
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub fn confirmed_count(&self, requested: usize) -> usize {
        self.pending
            .as_ref()
            .map_or(requested, |p| p.previous.len())
    }
    pub fn update_result(&mut self) -> Option<std::result::Result<String, (Vec<String>, String)>> {
        let pending = self.pending.as_ref()?;
        if pending.started.elapsed() < Duration::from_millis(10) {
            return None;
        }
        let file = self.host.dir.join("result");
        let msg = match fs::read_to_string(&file) {
            Ok(s) => {
                let _ = fs::remove_file(file);
                s
            }
            Err(_) if pending.started.elapsed() < Duration::from_secs(10) => return None,
            Err(_) => "No response to module change. Restart the companion".into(),
        };
        let pending = self.pending.take().unwrap();
        if msg.is_empty() {
            pending.routes.commit(&mut self.bridges);
            Some(Ok(pending.mode))
        } else {
            Some(Err((pending.previous, msg)))
        }
    }
    pub fn push(&mut self, iq: &[C]) -> Result<bool> {
        ensure!(
            self.host.child.as_mut().unwrap().try_wait()?.is_none(),
            "SDR++ companion closed"
        );
        Ok(self.sink.iq(iq))
    }
}

#[cfg(all(test, feature = "gui"))]
#[test]
fn check_desktop_module_headers_without_loading_code() {
    let mut header = [0u8; 80];
    header[..4].copy_from_slice(b"\x7fELF");
    header[5] = 1;
    header[18] = 62;
    assert!(library_matches(&header, "x86_64", "linux"));
    assert!(!library_matches(&header, "aarch64", "linux"));
    header.fill(0);
    header[..4].copy_from_slice(&0xcafebabeu32.to_be_bytes());
    header[7] = 1;
    header[8..12].copy_from_slice(&0x0100000cu32.to_be_bytes());
    assert!(library_matches(&header, "aarch64", "macos"));
    header[7] = 255;
    assert!(!library_matches(&header, "aarch64", "macos"));
    header.fill(0);
    header[..2].copy_from_slice(b"MZ");
    header[60] = 64;
    header[64..70].copy_from_slice(b"PE\0\0\x64\x86");
    assert!(library_matches(&header, "x86_64", "windows"));
    assert!(!library_matches(&header[..63], "x86_64", "windows"));
}

#[test]
fn planned_same_name_replacement_keeps_unrelated_instances() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("sdr-rs-plan-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join(format!("atv_decoder.{}", std::env::consts::DLL_EXTENSION)),
        b"fixture",
    )?;
    let first = vec!["meteor_demodulator=East".into(), "radio=Voice".into()];
    let edited = vec!["atv_decoder=East".into(), "radio=Voice".into()];
    let plan = module_plan(&dir, &first, &edited)?;
    assert_eq!(plan["remove"], serde_json::json!(["East"]));
    assert_eq!(plan["add"].as_array().unwrap().len(), 1);
    assert_eq!(plan["add"][0]["id"], "atv_decoder");
    fs::remove_dir_all(dir)?;
    Ok(())
}

// Keep discovery independent of the developer's installed modules and avoid
// mutating process-wide environment variables in the parallel test runner.
#[cfg(all(test, feature = "gui"))]
#[test]
fn clean_desktop_module_install() -> Result<()> {
    use std::env::{
        consts::{DLL_EXTENSION, DLL_PREFIX},
        current_exe,
    };
    if std::env::var_os("SDR_RS_INSTALL_FIXTURE").is_none() {
        let dir = std::env::temp_dir().join(format!("sdr-rs-install-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let host = Host { dir, child: None };
        let status = Command::new(current_exe()?)
            .arg("clean_desktop_module_install")
            .env("SDR_RS_INSTALL_FIXTURE", "1")
            .env("SDR_RS_CPP_RUNTIME", &host.dir)
            .env("SDR_RS_ADAPTER_DIR", host.dir.join("adapters"))
            .env_remove("SDR_RS_BRIDGE_MODULE")
            .env_remove("SDR_RS_PANEL_MODULE")
            .status()?;
        ensure!(status.success(), "Clean module installation failed");
        return Ok(());
    }
    // Use just the native file header. No library is loaded in this test.
    use std::io::Read;
    let mut head = Vec::new();
    fs::File::open(current_exe()?)?
        .take(65536)
        .read_to_end(&mut head)?;
    let dir = runtime()?.unwrap();
    for name in ["Resources", "Frameworks", "Plugins"] {
        fs::create_dir(dir.join(name))?;
    }
    let core = dir
        .join("Frameworks")
        .join(format!("{DLL_PREFIX}sdrpp_core.{DLL_EXTENSION}"));
    let mut core_bytes = head.clone();
    core_bytes.extend_from_slice(b"SDR++ v1.3.2");
    fs::write(&core, core_bytes)?;
    fs::write(dir.join("runtime.json"), br#"{"version":"1.3.2"}"#)?;
    let file = |id: &str| format!("{id}.{DLL_EXTENSION}");
    fs::write(dir.join("Plugins").join(file("network_source")), &head)?;
    let modules = ["meteor_demodulator=East".into(), "radio=Voice".into()];
    assert!(preflight(&modules, "", 1).is_err());
    for id in ["meteor_demodulator", "radio"] {
        let from = dir.join(file(id));
        fs::write(&from, &head)?;
        assert_eq!(install_module(&from)?, id);
        assert!(install_module(&from).is_err());
    }
    assert_eq!(installed()?, ["meteor_demodulator", "radio"]);
    assert!(preflight(&modules, "", 1)?.contains("Separate window"));
    assert!(preflight(&modules, "audio=Voice", 1).is_err());
    for id in ["sdr_rs_view", "sdr_rs_bridge"] {
        fs::write(adapters().unwrap().join(file(id)), &head)?;
    }
    assert!(preflight(&modules, "iq,audio=Voice", 1)?.contains("Panel and bridge"));
    fs::write(core, b"SDR++ v1.3.1")?;
    assert!(preflight(&modules, "", 1).is_err());
    Ok(())
}
