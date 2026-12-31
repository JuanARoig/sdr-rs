# sdr-rs

A software-defined radio receiver written in Rust, based on [SDR++](https://github.com/AlexandreRouma/SDRPlusPlus).

[Download for Windows, macOS, Linux, FreeBSD, Android or iPadOS on GitHub](https://github.com/JuanARoig/sdr-rs/releases/latest)

[Get sdr-rs for iPad on the App Store](https://apps.apple.com/app/id6850461013)

[Website](https://juanaroig.github.io/sdr-rs/)

![Spectrum and waterfall in sdr-rs](docs/receiver.png)

## Features

Listen to AM, FM, sideband and CW. [Automatic noise reduction](docs/v0.24.0.md) adjusts to changing reception. Scan a frequency range or your bookmarks, hold a channel or skip it. Record audio or raw I/Q and save clips from instant replay.

Scan all seven NOAA Weather Radio channels and tune to the strongest signal. The experimental SAME decoder reads weather alert headers. Use official sources for warnings.

Monitor up to six channels within the same receiver bandwidth. Give airband calls priority over other audio and replay recent transmissions.

Track aircraft, ships and APRS stations on an offline map. Receive ADS-B at 1090 or 978 MHz, read VHF ACARS messages or monitor both AIS channels at once. Decode APRS weather reports and Robot 36, Martin M1 and M2 SSTV images.

## Listen to FM with an RTL-SDR

On iPad, follow the [iPad USB setup](ipad/README.md). For desktop and Android follow these steps.

1. Connect the antenna and plug in the receiver. On Windows, use a WinUSB driver. On Android, use a USB host adapter.
2. Stop the demo. Under **Controls->Source**, select the **RTL-SDR** USB input and enable **Play audio**.
3. Choose **WFM** and enter the station frequency in hertz. For 99.9 FM, enter `99900000`.
4. Press **Start**. On Android, allow USB access.

Leave **Bias tee** off unless your equipment accepts DC power through the antenna cable.

We tested v0.27.0 with a Nooelec NESDR SMArt v5 on a [Pixel 6 Pro](android/README.md#pixel-6-pro-with-android-16) and an [11-inch M4 iPad Pro](ipad/README.md#tests). Both played KISS99.9 clearly. The iPad used the bundled USB driver.

## Build from source

Install stable Rust and the [desktop dependencies](docs/v0.10.0.md#desktop-builds), then run `cargo run --locked --release`. [Build for Android](android/README.md) or [iPadOS](ipad/README.md).

[Receiver setup](docs/hardware.md)

[Receiver guide](docs/v0.12.0.md)

[Replay, scanning and recording](docs/v0.20.0.md)

[Tuning and decoders](docs/v0.21.0.md)

[Tracking, reports and DCS](docs/v0.22.0.md)

[Spectrum measurements, antenna comparison and recording markers](docs/v0.23.0.md)

[Signal processing and receiver tests](docs/v0.24.0.md)

[USB settings, transmission replay and signal history](docs/v0.25.0.md)

[Aircraft, marine and image decoders](docs/v0.26.0.md)

[Airband groups and aircraft tracking](docs/v0.27.0.md)

[Plugins](docs/plugins.md)

[Lean verification](verification/README.md)

[GPL-3.0-only](LICENSE)

[Credits](docs/v0.10.0.md#credits)
