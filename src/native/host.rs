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
    let name = match cfg.address.as_str() {
        "sdrplay-module" => "SDRplay",
        "rfnm" => "RFNM",
        "hydrasdr" => "HydraSDR",
        "fobossdr" => "FobosSDR",
        "rfspace" => "RFspace",
        _ => bail!("Unknown source module"),
    };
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
    let module = format!("{}_source", cfg.address.trim_end_matches("-module"));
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
