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
#[cfg(feature = "gui")]
pub(crate) fn installed() -> Result<Vec<String>> {
    let (_, root) = paths()?;
    let mut ids = Vec::new();
    for entry in std::fs::read_dir(root)? {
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
    ids.sort();
    Ok(ids)
}
/// C++ decoder/sink modules use the original host ABI. The child gets a
/// disposable profile and a loopback CF32 stream, never the user's SDR++ root.
pub(crate) struct Companion {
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
            list.len() <= 16 && !cfg!(target_os = "android"),
            "Use at most 16 desktop modules"
        );
        let (bin, dir) = paths()?;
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
            let file = dir.join(format!("{id}.{}", std::env::consts::DLL_EXTENSION));
            ensure!(file.is_file(), "Missing {}", file.display());
            if !modules.contains(&file) {
                modules.push(file);
            }
            instances.insert(
                label.to_string(),
                serde_json::json!({"module":id,"enabled":true}),
            );
        }
        if view_port.is_some() {
            let file = panel_path().context("Missing panel adapter")?;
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
            host,
            sink,
            bridges,
        }))
    }
    pub fn push(&mut self, iq: &[C]) -> Result<bool> {
        ensure!(
            self.host.child.as_mut().unwrap().try_wait()?.is_none(),
            "SDR++ companion closed"
        );
        Ok(self.sink.iq(iq))
    }
}
