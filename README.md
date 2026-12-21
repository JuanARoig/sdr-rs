# sdr-rs

A software-defined radio receiver written in Rust, based on [SDR++](https://github.com/AlexandreRouma/SDRPlusPlus).

[Download sdr-rs for Windows, macOS, Linux, FreeBSD or Android](https://github.com/JuanARoig/sdr-rs/releases/latest)

![Spectrum and waterfall in sdr-rs](docs/receiver.png)

## Listen to FM with an RTL-SDR

1. Connect the antenna and plug in the receiver. On Windows, use a WinUSB driver. On Android, use a USB host adapter.
2. Stop the demo. Open **Controls**, select the **RTL-SDR** USB input under **Source** and enable **Play audio**.
3. Choose **WFM** and enter the station frequency in hertz. For 99.9 FM, enter `99900000`.
4. Press **Start**. On Android, allow USB access.

Leave **Bias tee** off unless your equipment accepts DC power through the antenna cable.

On a Pixel 6 Pro with a Nooelec NESDR SMArt v5, v0.7.0 played KISS99.9 clearly through the phone’s speaker. The app reported no missing or dropped audio frames in [125 seconds of playback](android/README.md#pixel-6-pro-with-android-16).

## Build from source

Install stable Rust and the [desktop dependencies](docs/v0.7.0.md#desktop-builds), then run `cargo run --locked --release`. [Build for Android](android/README.md).

[Receiver guide](docs/v0.7.0.md)

[Plugins](docs/plugins.md)

[Lean verification](verification/README.md)

[GPL-3.0-only](LICENSE)

[Credits](docs/v0.7.0.md#credits)
