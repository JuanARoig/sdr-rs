# sdr-rs

A software-defined radio receiver written in Rust, based on [SDR++](https://github.com/AlexandreRouma/SDRPlusPlus).

[Download for Windows, macOS, Linux, FreeBSD, Android or iPadOS on GitHub](https://github.com/JuanARoig/sdr-rs/releases/latest)

[Get sdr-rs for iPad on the App Store](https://apps.apple.com/app/id6850461013)

[Website](https://juanaroig.github.io/sdr-rs/)

![Spectrum and waterfall in sdr-rs](docs/receiver.png)

## Features

Listen to AM, FM, sideband and CW. Scan a frequency range or your bookmarks, hold a channel or skip it. Record audio or raw I/Q and save clips from instant replay.

Scan all seven NOAA Weather Radio channels and tune to the strongest signal. The experimental SAME decoder reads weather alert headers. Use official sources for warnings.

Track aircraft with ADS-B at 1090 MHz and ships with AIS at 161.975 or 162.025 MHz. Decode APRS messages, positions and weather reports or receive Robot 36 SSTV images.

## Listen to FM with an RTL-SDR

On iPad, follow the [RTLBridge setup](ipad/README.md). For desktop and Android follow these steps.

1. Connect the antenna and plug in the receiver. On Windows, use a WinUSB driver. On Android, use a USB host adapter.
2. Stop the demo. Under **Controls->Source**, select the **RTL-SDR** USB input and enable **Play audio**.
3. Choose **WFM** and enter the station frequency in hertz. For 99.9 FM, enter `99900000`.
4. Press **Start**. On Android, allow USB access.

Leave **Bias tee** off unless your equipment accepts DC power through the antenna cable.

We tested v0.21.0 on an [11-inch M4 iPad Pro](ipad/README.md#tests) and a [Pixel 6 Pro](android/README.md#pixel-6-pro-with-android-16) with a Nooelec NESDR SMArt v5 over USB. Both played 99.9 FM and NOAA Weather Radio at 162.550 MHz clearly.

## Build from source

Install stable Rust and the [desktop dependencies](docs/v0.10.0.md#desktop-builds), then run `cargo run --locked --release`. [Build for Android](android/README.md) or [iPadOS](ipad/README.md).

[Receiver setup](docs/hardware.md)

[Receiver guide](docs/v0.12.0.md)

[Replay, scanning and recording](docs/v0.20.0.md)

[Tuning and decoders](docs/v0.21.0.md)

[Plugins](docs/plugins.md)

[Lean verification](verification/README.md)

[GPL-3.0-only](LICENSE)

[Credits](docs/v0.10.0.md#credits)
