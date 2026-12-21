# sdr-rs

sdr-rs is an independent Rust port of [SDR++](https://github.com/AlexandreRouma/SDRPlusPlus). Tune in to live radio, scan for signals and record audio or raw I/Q.

**[Download sdr-rs](https://github.com/JuanARoig/sdr-rs/releases/latest)**. No GitHub account required.

- On **Windows**, extract the ZIP and run `sdr-rs.exe`.
- On **macOS**, extract the universal ZIP and open `sdr-rs.app`.
- On **Linux** or **FreeBSD**, extract the archive and run `./sdr-rs`.
- On **Android**, install the universal debug APK. If you have v0.2.0, read the [upgrade instructions](android/README.md#upgrading) first.

![The sdr-rs spectrum and waterfall showing four demo signals](docs/receiver.png)

## Listen to FM

On first launch, sdr-rs starts in demo mode with audio off. To hear the demo, enable **Play audio** under **Controls**. You should hear a 1 kHz tone.

To use an RTL-SDR on Windows, macOS, Linux or Android, connect the antenna and plug in the receiver. Windows requires a WinUSB driver. On Android, use a device with USB host support.

1. Press **Stop** to leave the demo.
2. In **Controls**, open **Source**, choose **RTL-SDR · USB** and check **Play audio**.
3. Choose **WFM**. Use the frequency field at the top to enter the station in hertz. For 99.9 FM, enter `99900000`.
4. Press **Start**. On Android, allow USB access when prompted.

Leave **Bias tee** off unless your equipment is designed to receive DC power through the antenna cable.

### Pixel 6 Pro test

On Android 16, v0.4.0 received 99.9 FM through a Nooelec NESDR SMArt v5 connected by USB. The listener heard clear audio from the phone’s speaker. RDS text was intermittent.

Over 100.3 seconds, the app reported zero missing or dropped frames and Android reported zero speaker underruns. [Test details](android/README.md#test-coverage)

## What you can do

- Monitor up to eight channels within the same captured band. Press **+** to add a channel.
- Receive wide or narrow FM, AM, USB, LSB, DSB and CW. View RDS station information on broadcast FM.
- Import SDR++ bookmarks, label stations on the waterfall and scan a list or a frequency range.
- Record audio and raw I/Q together, then replay the I/Q to tune a different station in the recording.
- Connect to an SDR++ server, rtl_tcp or SpyServer. Stream audio or I/Q over TCP or UDP on a trusted network.

On FreeBSD, use demo, file or network inputs. sdr-rs cannot load SDR++ plugins. [Hardware and feature support](https://github.com/JuanARoig/sdr-rs/blob/v0.4.0/README.md#port-coverage)

## Build from source

On desktop, install stable Rust and [the dependencies for your platform](https://github.com/JuanARoig/sdr-rs/blob/v0.4.0/README.md#building), then run `cargo run --locked --release`. For the APK, see the [Android build instructions](android/README.md).

[Command-line examples](https://github.com/JuanARoig/sdr-rs/blob/v0.4.0/README.md#headless-operation) · [Receiver controls](https://github.com/JuanARoig/sdr-rs/blob/v0.4.0/README.md#new-in-v040) · [Lean verification](verification/README.md)

## License and credits

[GPL-3.0-only](LICENSE). Based on SDR++ by Alexandre Rouma and contributors. See the [credits for the band plans, color maps, protocols and RDS tables](https://github.com/JuanARoig/sdr-rs/blob/v0.4.0/README.md#license-and-credits).
