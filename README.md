# sdr-rs

A software-defined radio receiver written in Rust, based on [SDR++](https://github.com/AlexandreRouma/SDRPlusPlus).

[Download sdr-rs for Windows, macOS, Linux, FreeBSD, Android or iPadOS](https://github.com/JuanARoig/sdr-rs/releases/latest)

[Website](https://juanaroig.github.io/sdr-rs/)

![Spectrum and waterfall in sdr-rs](docs/receiver.png)

## Listen to FM with an RTL-SDR

On iPad, follow the [RTLBridge setup](ipad/README.md). For desktop and Android follow these steps.

1. Connect the antenna and plug in the receiver. On Windows, use a WinUSB driver. On Android, use a USB host adapter.
2. Stop the demo. Under **Controls->Source**, select the **RTL-SDR** USB input and enable **Play audio**.
3. Choose **WFM** and enter the station frequency in hertz. For 99.9 FM, enter `99900000`.
4. Press **Start**. On Android, allow USB access.

Leave **Bias tee** off unless your equipment accepts DC power through the antenna cable.

On an [11-inch M4 iPad Pro](ipad/README.md#tests), v0.13.0 played 99.9 FM clearly through a Nooelec NESDR SMArt v5 connected over USB. In 145 seconds, no audio frames were missing or dropped.

On a [Pixel 6 Pro](android/README.md#pixel-6-pro-with-android-16) with a Nooelec NESDR SMArt v5, v0.12.0 played 99.9 FM clearly for 135 seconds with no missing or dropped audio frames.

## Build from source

Install stable Rust and the [desktop dependencies](docs/v0.10.0.md#desktop-builds), then run `cargo run --locked --release`. [Build for Android](android/README.md) or [iPadOS](ipad/README.md).

[Receiver setup](docs/hardware.md)

[Receiver guide](docs/v0.12.0.md)

[Plugins](docs/plugins.md)

[Lean verification](verification/README.md)

[GPL-3.0-only](LICENSE)

[Credits](docs/v0.10.0.md#credits)
