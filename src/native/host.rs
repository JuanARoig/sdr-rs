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
    let config = serde_json::json!({"modulesDirectory":host.dir,"modules":[file],
        "moduleInstances":{(format!("{name} Source")):{"module":module,"enabled":true}},
        "source":name,"frequency":cfg.center});
    fs::write(host.dir.join("config.json"), serde_json::to_vec(&config)?)?;
    host.child = Some(
        Command::new(&bin)
            .current_dir(bin.parent().context("No SDR++ directory")?)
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

fn paths() -> Result<(PathBuf, PathBuf)> {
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
    let bin = trusted("SDR_RS_SDRPP", bin)?;
    let plugins = trusted("SDR_RS_MODULES", plugins)?;
    Ok((bin, plugins))
}
/// C++ decoder/sink modules use the original host ABI. The child gets a
/// disposable profile and a loopback CF32 stream, never the user's SDR++ root.
pub(crate) struct Companion {
    host: Host,
    sink: crate::stream::Sink,
}
impl Companion {
    pub fn open(list: &[String], rate: u32, hz: u64) -> Result<Option<Self>> {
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
        let main = serde_json::json!({"modulesDirectory":host.dir,"modules":modules,"moduleInstances":instances,"source":"Network","frequency":hz});
        let network = serde_json::json!({"Network Source":{"host":"127.0.0.1","protocol":"TCP (Client)","port":port,"samplerate":rate,"sampleType":"Float32"}});
        fs::write(host.dir.join("config.json"), serde_json::to_vec(&main)?)?;
        fs::write(
            host.dir.join("network_source_config.json"),
            serde_json::to_vec(&network)?,
        )?;
        host.child = Some(
            Command::new(&bin)
                .current_dir(bin.parent().context("Missing binary directory")?)
                .arg("--autostart")
                .arg("-r")
                .arg(&host.dir)
                .stdin(Stdio::null())
                .spawn()?,
        );
        Ok(Some(Self { host, sink }))
    }
    pub fn push(&mut self, iq: &[C]) -> Result<bool> {
        ensure!(
            self.host.child.as_mut().unwrap().try_wait()?.is_none(),
            "SDR++ companion closed"
        );
        Ok(self.sink.iq(iq))
    }
}
