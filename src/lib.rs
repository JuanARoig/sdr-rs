#[cfg(any(test, all(target_os = "android", feature = "rtl", feature = "gui")))]
mod android_usb;
pub mod archive;
#[cfg(feature = "audio")]
pub mod audio;
pub mod aviation;
#[cfg(any(feature = "gui", target_os = "ios", test))]
mod bandplans;
pub mod dcs;
pub mod decoder;
pub mod dsp;
pub mod engine;
pub mod filters;
pub mod frontend;
#[cfg(any(target_os = "ios", test))]
mod ipad;
mod listen;
mod mobile;
pub mod monitor;
mod native;
pub mod options;
pub mod plugins;
mod presence;
pub mod protocol;
pub mod rds;
#[cfg(any(feature = "gui", target_os = "ios", test))]
mod reception;
pub mod remote;
pub mod replay;
mod rig;
pub mod scan;
pub mod schedule;
mod signals;
pub mod sink;
pub mod source;
mod spectral;
mod spyserver;
pub mod stream;
#[cfg(any(feature = "gui", target_os = "ios", test))]
mod traffic;

#[cfg(feature = "gui")]
pub mod gui;

#[cfg(all(feature = "gui", target_os = "android"))]
#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    let dir = app
        .external_data_path()
        .or_else(|| app.internal_data_path())
        .unwrap_or_default();
    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };
    if let Err(e) = gui::launch(options, dir) {
        eprintln!("{e}");
    }
}
