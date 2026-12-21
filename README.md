# sdr-rs

[![Receiver builds](https://github.com/JuanARoig/sdr-rs/actions/workflows/build.yml/badge.svg)](https://github.com/JuanARoig/sdr-rs/actions/workflows/build.yml)

An independent Rust port of [SDR++](https://github.com/AlexandreRouma/SDRPlusPlus) for receiving, exploring and recording radio signals. This is an early release. The radio, native UI, streaming inputs, CLI and recorder share one Rust engine. See [port coverage](#port-coverage) for remaining work.

![sdr-rs receiving the built-in test signals on macOS](docs/receiver.png)

## Try the receiver

[Download the latest release](https://github.com/JuanARoig/sdr-rs/releases/latest) for Windows, Linux, macOS, FreeBSD or Android. No GitHub account is required. On desktop, extract the archive for your processor and run `sdr-rs` (`sdr-rs.exe` on Windows). On Android, install the universal debug APK. If upgrading from the public v0.2.0 APK, read the [Android upgrade instructions](android/README.md#upgrading) first.

[Connect an RTL-SDR directly to an Android phone or tablet](android/README.md#direct-rtl-sdr-usb-reception-in-v020) with USB host support. The app requests USB access and drives the receiver itself. Direct USB reception is also available on Windows, Linux and macOS.

To build locally, install a current stable Rust toolchain. On Linux, install the native dependencies below. Then run

```sh
cargo run --locked --release
```

On first launch the receiver opens on a silent signal generator. Enable **Play audio** to listen. Press **Stop** to switch inputs, then **Start** to resume. Select the modulation in the toolbar. Click or drag in the spectrum or waterfall to tune, scroll to zoom, and double-click to fit the entire passband. Click the frequency to type a value in Hz. Use **+** to monitor another channel simultaneously. Each VFO has its own filter, detector, mute, volume and squelch.

| Demo offset | Mode | Expected sound |
| ---: | --- | --- |
| −60,000 Hz | AM | 600 Hz |
| 0 Hz | NFM | 1 kHz |
| +85,000 Hz | CW | Keyed tone at the selected pitch |
| +245,000 Hz | WFM | 800 Hz |

The default demo rate is 1.024 MS/s. With the receiver stopped, drop a stereo I/Q WAV onto the window, enter a file path, or select a USB or network source. Stop reception before changing sample rate, device, FFT size or output addresses. For raw files set the encoding and rate. For WAV set the RF center manually. I is the left channel and Q the right.

**Frequency manager** saves named frequencies and modes and scans the list. The scanner holds above the chosen signal level. **Recorder** can save the mixed audio and the full I/Q band simultaneously to an existing directory. Each file stops at the RIFF size limit of approximately 4 GiB. The app refuses to overwrite a recording. Settings and bookmarks live in `receiver.json` under `$XDG_CONFIG_HOME/sdr-rs`, `~/.config/sdr-rs`, `%APPDATA%\sdr-rs`, or the Android app's data directory.

## New in v0.4.0

[Download v0.4.0](https://github.com/JuanARoig/sdr-rs/releases/tag/v0.4.0) or see the [Pixel 6 Pro field test](#pixel-6-pro-field-test).

| Panel | What to try |
| --- | --- |
| Source | With reception stopped, select **RTL-SDR · USB**. The device list refreshes every four seconds while visible. Leave tuner gain on automatic or choose a nominal R82xx gain step. The desktop CLI can enumerate receivers with `--list-devices`. |
| Channel | In WFM, select North American RBDS or European RDS. The panel shows PI, regional program type, PTY name when available, traffic and music flags, the latest group and the count of valid groups. North American decoding includes four-letter calls, legacy calls and linked network IDs. European decoding shows the country code and coverage area. |
| Channel | Adjust AGC attack and decay in milliseconds, or track the AM carrier. FM IF presets include Voice, Narrow, NOAA APT and Broadcast. The strength control blends the filtered signal with the original. **NOAA APT** is a filter preset. It does not decode images. |
| Frequency manager | Create and rename lists, edit stations, scan the selected list and toggle each list's waterfall labels. Import an SDR++ list or a complete `frequency_manager.json`. Export one list or all lists. Use a new filename in the recorder directory or an absolute path. Import validates the file before adding lists and renames collisions. Previous flat bookmarks migrate into Favorites. |
| Range scanner | Select a direction or reverse it during a scan. **Skip quiet channels using FFT** searches a separate 4,096-bin spectrum within the captured band. Adjust the percentage of each channel to inspect. The time-domain level and tone gate still determine how long to hold. |
| Spectrum and waterfall | Choose a power of two from 256 to 524,288 bins, a rectangular, Hann, Blackman or Nuttall window and a target of 1–60 updates per second. Adjust waterfall speed and visibility independently. Estimated SNR uses the channel peak above the sampled spectrum median, with adjustable smoothing. Large transforms need more CPU and memory. |
| Network outputs | Stream signed 8-, 16-, or 32-bit integers or 32-bit floats over TCP. Audio and I/Q can independently listen or connect. Audio can be mono or stereo. Each stream has one peer and a bounded queue. Slow consumers can lose whole blocks. |
| SDR++ server | Request Zstandard compression and choose I8, I16 or F32. Select **Configure server before streaming**, press **Start**, adjust the available remote controls, then press **Begin streaming**. Available controls depend on the server. |
| Recorder | Apply −60 to +24 dB of gain to the audio recording before the silence gate. This has no effect on I/Q or playback. Use local or UTC time in the filename. Available fields are `{kind}`, `{date}`, `{time}`, `{ms}`, `{hz}`, `{vfo}` and `{mode}`. A single VFO uses the dial frequency. Mix and baseband use the RF center. |
| Verification | [Lean checks](verification/README.md) cover the new control flow and selected properties of each addition. |

## Pixel 6 Pro field test

**sdr-rs v0.4.0 received 99.9 FM live on a Google Pixel 6 Pro running Android 16.** A Nooelec NESDR SMArt v5 connected directly through a USB-C adapter. The listener confirmed clear audio from the phone’s built-in speaker.

| Measurement | v0.4.0 result |
| --- | --- |
| Tuning and input | 99.900 MHz WFM at 1.024 MS/s |
| RDS identification | PI `6FF2` (WKIS / KISS99.9). Station text was intermittent. |
| Playback observed | 100.3 seconds at 48 kHz |
| Frames delivered to the audio callback | 4,813,440 |
| App playback queue | 0 missing frames and 0 dropped frames |
| Android speaker track | 0 underruns |

The test used the universal debug APK distributed with this release. These counters measure playback on one phone and receiver. They do not measure USB sample loss. See the [Android test notes](android/README.md#test-coverage) for settings, earlier versions and emulator results.

## Mac reception and interoperability

A Nooelec NESDR SMArt v5 connected directly to an Apple silicon Mac received **99.9 MHz WFM** using a 99.655 MHz center and +245 kHz offset. A 20-second run at 1.024 MS/s with 21 dB nominal gain, the Broadcast preset, and a 524,288-point Nuttall FFT decoded `6FF2`, `KISS99.9`, `WKIS`, Country and 213 valid groups. The recording contained 960,000 stereo frames at 48 kHz. This test ran with speaker playback and bias power off.

On the same Mac, sdr-rs received the station from SDR++ 1.3.0 over loopback with Zstandard compression in I8, I16 and F32. The SDR++ server acknowledged gain and sample-rate changes. A separate 12-second test using sdr-rs at both ends changed the rate from 2.4 to 1.024 MS/s before starting and decoded the same station. An Android 15 ARM64 emulator also decoded the station over a private compressed stream from the Mac.

After several test sessions the Nooelec began repeating a 1,880-sample sequence. The direct driver detected it and stopped reception. A separate two-second capture through SDR++ showed that exact repetition as well. Disconnecting USB for five seconds and reconnecting restored live decoding. A sample rate change alone did not clear it.

## Controls introduced in v0.3.0

* **Source** lets you adjust tuner gain, RTL digital AGC, PPM correction and offset tuning during reception on USB RTL-SDR and rtl_tcp. USB offset tuning shifts the tuner oscillator and intermediate frequency together by 125 kHz. A live change can cause a brief transient. Remote behavior depends on the server and tuner.
* **Direct sampling** selects the I or Q input. On local, suitably wired devices this bypasses the tuner below 28.8 MHz and returns to tuner operation above that range. Leave it **Off** on the Blog V4, which uses its own upconverter. A remote rtl_tcp server handles direct sampling according to its own driver.
* **Bias tee** supplies DC at the local antenna port on supported boards. Use only with compatible equipment. Start USB reception and confirm **Enable DC power** to turn it on. The default is off. The setting is excluded from saved sessions. The driver requests power off on shutdown. The CLI requires an explicit `--bias-tee` each time.
* **Channel** has an impulse blanker threshold in dB above average input power and a variable FM IF filter. Set either to zero to bypass it. For NFM, choose **CTCSS → Monitor** to display the detected tone, or a specific tone to require a match in addition to the usual signal squelch. The decoder evaluates 50 tones every half second.
* **Range scanner** steps the selected VFO between two frequencies in Hz, wraps at the upper limit and holds above the chosen dBFS threshold. Dwell sets the minimum time per step and linger sets the delay after a signal fades. Use at least 550 ms dwell with tone squelch. **Skip** advances immediately. Keep the range inside the capture for fixed inputs. Retuning a hardware center moves all VFOs.
* **Speaker routing** sends each VFO to stereo, left, right or silent. On desktop, use **Refresh audio outputs** to select a named device. Android uses the system output. **Silent** leaves the recording and network mix intact. **Mute** silences that VFO everywhere.
* **Recorder** captures a single VFO or the mix, with optional mono and silence skipping. The gate keeps a configurable tail after audio falls below threshold. I/Q always stays continuous and two-channel. Select PCM8, PCM16, PCM24, PCM32 or Float32 separately for each WAV file before recording.

## Headless operation

Arguments select the CLI. Run `sdr-rs --help` for all options. The following commands use the executable from `target/release`.

```sh
# Record two VFOs as a stereo mix and keep the original I/Q.
sdr-rs --seconds 5 --vfo am:-60000 --audio-out mix.wav --iq-out capture.wav

# Demodulate the same recording offline.
sdr-rs --source wav --address capture.wav --mode wfm --offset 245000 --audio-out fm.wav

# Listen via a local RTL-SDR or rtl_tcp.
sdr-rs --source rtl --rate 2048000 --center 100100000 --mode wfm --listen
sdr-rs --source rtl-tcp --address 127.0.0.1:1234 --rate 2048000 --center 100100000 --mode wfm --listen

# Scan the demo, visiting three frequencies without holding on a signal.
sdr-rs --scan 99940000 100000000 30000 --hold-db 0 --dwell-ms 200 --seconds 2

# Record the second VFO independently while keeping the first one in the left speaker.
sdr-rs --listen --route left --vfo am:-60000 --record-vfo 2 --audio-format pcm24 --mono --skip-silence --seconds 5 --audio-out am.wav

# NFM tone squelch on a local RTL-SDR. Use --ctcss 0 to monitor.
sdr-rs --source rtl --center 146520000 --mode nfm --ctcss 100.0 --blanker-db 15 --fm-nr 40 --listen

# Record a tuned channel using a UTC filename, with the speaker off.
sdr-rs --source rtl --center 99655000 --offset 245000 --mode wfm --gain 21 --nr-preset broadcast --seconds 20 --record-vfo 1 --record-gain-db -3 --utc --audio-out '{kind}_{hz}_{date}_{time}_{ms}.wav'

# Scan downward and use the FFT to skip quiet channels.
sdr-rs --scan 99940000 100090000 30000 --reverse --fft-search --passband-pct 80 --seconds 5

# Listen for one audio client and one I/Q client on separate local ports.
sdr-rs --realtime --tcp-audio 127.0.0.1:7355 --tcp-iq 127.0.0.1:7356 --tcp-iq-format i16

# Relay a radio or the demo source to a single SDR++ client.
# Run the second command in a separate terminal.
sdr-rs --server 127.0.0.1:5259
sdr-rs --source sdrpp --address 127.0.0.1:5259 --compression --remote-format i16 --seconds 10 --audio-out remote.wav
```

File and demo input run offline at full speed unless you specify `--listen` or `--realtime`. Use `--seconds` to limit sample time or Ctrl-C to finish a recording. `--config receiver.json` loads the input, tuning, routing, recording and network settings in place of their command-line equivalents. Playback still requires `--listen`.

* `raw`, `tcp` and `udp` accept interleaved CU8, CS8, CS16 or CF32 pairs. Multibyte samples are little-endian. TCP connects to the given address. UDP binds to it.
* `--udp-iq HOST:PORT` sends CF32. `--udp-audio HOST:PORT` sends 48 kHz stereo PCM16. Both are headerless little-endian streams.
* `--rigctl 127.0.0.1:4532` enables a subset of the Hamlib line protocol for the first VFO (`f`, `F`, `m`, `M`, `v`, `q`).
* `--source spyserver --address 127.0.0.1:5555` requests the closest available sample rate. Use `--gain` for a device gain index. The client supports U8, I16, I24 and float I/Q.
* TCP outputs are headerless and little-endian. Audio defaults to 48 kHz stereo I16. I/Q defaults to F32 at the input rate. Use `--tcp-connect` to connect to existing listeners, `--tcp-mono` for one audio channel and `--tcp-audio-format` or `--tcp-iq-format` to select the sample encoding.
* The sdr-rs server operator selects the source and device. The remote menu exposes I/Q swap and DC removal, pre-stream sample rates for the demo and RTL inputs, and RTL gain, PPM, AGC, offset tuning and direct sampling. Remote bias power is unavailable. The client renders SDR++ controls in a vertical layout. A sample rate change while streaming requires restarting reception.
* Network endpoints have no built-in access controls. Bind to loopback or use a trusted private network.

## Building

| Target | Requirements |
| --- | --- |
| Windows | Stable Rust MSVC toolchain and Visual Studio C++ Build Tools. A compatible WinUSB driver is needed for direct RTL-SDR. |
| macOS, Apple silicon and Intel | Xcode command line tools and stable Rust. Run the binary directly. |
| Linux, x86-64 and ARM64 | On Ubuntu install `build-essential pkg-config libasound2-dev libxkbcommon-dev libwayland-dev libgl1-mesa-dev`. Use X11 or Wayland. USB access depends on device permissions. |
| BSD | FreeBSD is the reference build. Install `rust pkgconf alsa-lib libxkbcommon wayland libX11 mesa-libs`. Other BSD variants are unverified. |
| Android | See [Android build instructions](android/README.md). The native app uses the shared receiver, UI and AAudio output. |

The default features are `gui` (egui/OpenGL), `audio` (CPAL) and `rtl` (native USB on Android, Linux, macOS and Windows). `cargo build --locked --release --no-default-features` builds a headless file and network receiver without GUI, audio or USB dependencies.

For other radios, install SoapySDR 0.8 development files and the manufacturer's Soapy module, then build with `cargo build --release --locked --features soapy`. Use `--source soapy --address driver=hackrf` or the appropriate device arguments. Hardware support depends on the installed driver and its supported rates and gains. The direct RTL-SDR backend uses a [shared adaptation of rtlsdr-nusb](vendor/rtlsdr-nusb-android/CHANGES.md) for RTL2832U devices with supported R82xx tuners.

Run `cargo test --locked --release` for generated-signal, DSP, protocol and resource tests. Loopback sockets are needed. The [build workflow](.github/workflows/build.yml) builds native desktop binaries and a debug APK. Cross-compilation alone does not verify hardware or audio behavior.

## Verification

The [Lean verification project](verification/README.md) checks control flow across the Rust application and tests. It also proves selected properties of sample timing, mixing, tuning, range scanning, tone gating, filter coefficients, recording, packet handling, RDS, Android USB access and display indexing. The verification guide explains the model assumptions and limits. With Lean 4.33.1 and Python 3.11 or later, run `bash verification/check.sh`.

## Port coverage

Implemented radio modes include NFM, WFM with stereo and RDS program service name, RadioText and regional diagnostics, AM, USB, LSB, DSB, CW and raw stereo I/Q. Up to eight VFOs share the input. The DSP uses frequency translation, half-band decimation, polyphase filtering and resampling, squelch, automatic audio gain, de-emphasis and a windowed FFT. Display options include peak hold, zoom, band plans and waterfall palettes.

This port can import SDR++ bookmark lists. It does not load upstream C++ plugins or restore an entire upstream session. Dedicated drivers beyond RTL-SDR, exact reproduction of remote menu layouts, the full rigctl interface, and the specialized digital and video decoders (including M17, Meteor and ATV) remain unported. SoapySDR and network sources cover some of those radios. No hardware compatibility or performance equivalence is implied.

## License and credits

Distributed under the [GNU GPL version 3](LICENSE) (`GPL-3.0-only`). This independent project is based on the work of Alexandre Rouma and the SDR++ contributors. The original [band plans and color maps](https://github.com/AlexandreRouma/SDRPlusPlus/tree/cd06c7d19214b6c5250d9d46c21d5294f8d89fa0/root/res) are included under `assets/` with their original metadata. The SpyServer client follows [Youssef Touil’s protocol with SDR++ corrections](https://github.com/AlexandreRouma/SDRPlusPlus/blob/cd06c7d19214b6c5250d9d46c21d5294f8d89fa0/source_modules/spyserver_source/src/spyserver_protocol.h). The SDR++ server implementation follows the [upstream wire definitions](https://github.com/AlexandreRouma/SDRPlusPlus/blob/cd06c7d19214b6c5250d9d46c21d5294f8d89fa0/core/src/server_protocol.h) at that revision. The legacy and linked RBDS identifiers follow the [upstream PI tables](https://github.com/AlexandreRouma/SDRPlusPlus/blob/cd06c7d19214b6c5250d9d46c21d5294f8d89fa0/decoder_modules/radio/src/rds.cpp). Rust dependencies retain their respective licenses.
