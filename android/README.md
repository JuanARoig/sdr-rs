# Android

Build on Linux or macOS with a current stable Rust toolchain, JDK 17+, Git, Bash, zip, and the Android SDK command-line tools. Set `ANDROID_HOME` to the SDK root. The script defaults to NDK r28c and accepts `ANDROID_NDK_HOME` as an override.

From the repository root run

```sh
sdkmanager "ndk;28.2.13676358" "platforms;android-35" "build-tools;35.0.0" "platform-tools"
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android
bash android/build.sh arm64-v8a armeabi-v7a x86_64 x86
adb install -r target/apk/sdr-rs-debug.apk
```

The first build fetches pinned libusb, Airspy, Airspy HF+, HackRF and HydraSDR sources from GitHub. Use `bash android/drivers.sh --fetch` to populate the cache in advance. Set `SDR_RS_USB_SOURCES` to use another cache directory. [Source revisions](drivers.sh) and [license notices](USB-NOTICES.txt) accompany the build. The APK includes the notices under `assets/`.

Omit the ABI arguments to build only for ARM64. The script compiles the Java USB bridge with javac and D8, packages the DEX and requested Rust native libraries, aligns the APK, then creates a local debug key under `target/apk` and signs and verifies the APK. The key is excluded from Git. Different CI runs use different debug keys.

Requires Android 9 or newer with OpenGL ES 3. Tap **Controls** to switch views on narrow screens. Use the demo, an SDR++ server, rtl_tcp, raw TCP/UDP, or an accessible file path. Microphone input is unavailable.

Under **Controls->Source**, enable **Keep receiving with screen locked** before starting USB reception or audio playback. Allow notifications. Use the notification to mute, resume audio or stop reception.

In v0.20.0, you can save new WAV recordings outside the app folder. To choose a folder, stop reception. Under **Controls->Recorder**, tap **Choose WAV folder** and select a writable local folder in Files. Android remembers the folder. Use Files to open those recordings. Tap **Use app folder** to switch back. Existing files stay where they are. SigMF files use the app folder.

Choose the WAV source and tap **Choose I/Q WAV in Files** to copy a file into the app folder. After stopping reception, use **Controls->Recorder** and **Export WAV from app folder** to save a copy elsewhere. See [instant replay and schedules](../docs/commands.md#instant-replay-and-schedules).

## PlutoSDR over IP in v0.7.0

Select **Native SDR drivers → PlutoSDR over IP**. Enter the IIOD address, usually `192.168.2.1:30431`. Android must have a network route to the Pluto. This driver uses [IIOD over TCP](../docs/v0.7.0.md#plutosdr-over-ip) and does not claim a USB interface.

The Android 15 emulator received 6,799,360 synthetic I/Q pairs at 2 MS/s through a local IIOD simulator over ADB. A physical PlutoSDR remains untested.

## Direct USB in v0.6.0

Select **Native SDR drivers** for HackRF, Airspy, Airspy HF+ or HydraSDR. Select a device and a supported sample rate, then press **Start** and allow access. Legacy HydraSDR devices may also appear in the Airspy list. Select the driver that matches the hardware. Use **RTL-SDR · USB** for a Nooelec NESDR SMArt v5.

The four new drivers passed software checks and still need hardware tests. We tested [RTL-SDR on a Pixel 6 Pro](#pixel-6-pro-with-android-16) with v0.27.0.

## Upgrading

Android installs v0.19.0 alongside older versions under the new ID `io.github.juanaroig.sdrrs`. Settings and recordings stay in the old app. Uninstalling it deletes its files.

To keep recordings from v0.18.0, stop reception in the old app. Under **Controls->Recorder**, choose **Export WAV from app folder** and save a copy to Downloads. Repeat for each WAV you want to keep before removing the old app.

## Direct USB reception

The universal debug APK contains arm64-v8a, armeabi-v7a, x86_64 and x86. The build script supplies the NDK compiler and archiver for each ABI when building Zstandard. The source panel uses Android USB host enumeration to list available RTL receivers before requesting access. Select the device, press **Start** and approve access. On a narrow screen, toggle **Controls** to switch between settings and the spectrum.

The Mac tests in the [v0.4.0 README](https://github.com/JuanARoig/sdr-rs/blob/v0.4.0/README.md#mac-reception-and-interoperability) cover direct USB and network reception. See [test coverage](#test-coverage) for the Pixel 6 Pro results.

## v0.3.0 controls

The Android controls share the desktop receiver's [RTL-SDR, channel, scanner and recording options](https://github.com/JuanARoig/sdr-rs/blob/v0.4.0/README.md#controls-introduced-in-v030). Tap **Controls** to open the panel. Android routes playback to the current system output. The two-step bias tee switch is available during local USB reception only. It supplies DC on compatible boards and resets on stop.

## Direct RTL-SDR USB reception in v0.2.0

Use a USB host capable Android device, an appropriate USB data adapter, and an RTL2832U receiver with a supported R82xx tuner. The device list includes Realtek IDs `0bda:2832` and `0bda:2838`. A powered USB hub may help if the receiver disconnects under load. The USB host feature is optional for the other sources.

1. Attach the antenna and plug in the receiver. Stop the demo and open **Controls**.
2. Select **RTL-SDR · USB**. Use device index 0 for the first matching receiver. Try 1,024,000 or 2,048,000 samples/s and automatic gain.
3. Choose **WFM** and enter a local FM frequency in Hz. Enable **Play audio**, press **Start** and allow Android's USB access prompt.
4. If permission is denied, press **Start** to retry. If the device disconnects or the app reports repeating samples, unplug it for five seconds and reconnect it before restarting. The app rejects exact repeats at a period of 1,880 I/Q pairs in a sufficiently long USB read.

The [activity](app/src/main/java/io/github/juanaroig/sdrrs/UsbActivity.java) asks Android for permission on the selected device and hands an owned duplicate of the connection to Rust. The [Android driver adaptation](../vendor/rtlsdr-nusb-android/CHANGES.md) opens that descriptor directly. The app needs no additional driver app, network relay or root privileges.

## Speaker playback

Android playback prefers 48 kHz when available. It buffers about 250 ms before starting, with another 250 ms of capacity for bursts. After an underrun it rebuilds the reserve. Short recordings can drain below this threshold. For live sources the player adjusts the interpolation step by up to 1% to compensate for differences between receiver and speaker timing. File playback uses a fixed step. The correction leaves recordings and UDP output unchanged.

To inspect the player during a test, run `adb logcat | grep 'sdr-rs playback:'`. Every five seconds the app reports the nominal rate, current interpolation step, frames handed to the audio callback, missing frames after startup (including time spent refilling), frames rejected by a full queue and the current queue depth. The totals reset when playback reopens. A clean queue does not guarantee uninterrupted USB delivery or audible output from Android.

## Test coverage

**v0.4.0, Android 15 ARM64 emulator.** The APK received live 99.9 MHz WFM over a private, Zstandard-compressed SDR++ connection to sdr-rs on macOS. The Mac owned the Nooelec USB receiver. Android showed 1.024 MS/s, PI `6FF2`, service `KISS99.9`, call sign `WKIS` and PTY 10 (Country). A second check used recorded I/Q over the same protocol. Both sessions ran with playback off.

### Pixel 6 Pro with Android 16

**v0.27.0** played KISS99.9 clearly on the Pixel 6 Pro with a Nooelec NESDR SMArt v5. We also monitored three airband channels. We heard no clear voice calls.

**v0.26.0** played KISS99.9 clearly through the Pixel speaker with a Nooelec NESDR SMArt v5. RDS identified the station and displayed song information. In one minute at 2.048 MS/s, the app reported no lost I/Q samples or missing or dropped audio frames. At 1090 MHz, we received ADS-B and Mode S reports at 2 and 2.4 MS/s. The map followed a moving aircraft and stopped counting stale positions as recent.

**v0.24.1** played KISS99.9 clearly through the Pixel speaker with a Nooelec NESDR SMArt v5 at 2.048 MS/s. Automatic tuner gain settled at 14.4 dB. The near-full-scale count stayed at 4,946 from 17.5 to 68.2 seconds. The app reported no lost I/Q samples or missing or dropped audio frames.

**v0.24.0** played KISS99.9 clearly through the Pixel speaker with a Nooelec NESDR SMArt v5 over USB. With automatic noise reduction on, the app reported no missing or dropped audio frames in 65 seconds.

**v0.23.0** played KISS99.9 clearly through the Pixel speaker with a Nooelec NESDR SMArt v5 over USB. We measured the spacing between two peaks without retuning and checked UTC timestamps on the waterfall. At 1090 MHz we followed aircraft, added and removed a callsign from the watchlist, filtered by altitude and searched ADS-B reports.

**v0.22.0** played 99.9 FM clearly with a Nooelec NESDR SMArt v5 over USB. At 1090 MHz the ADS-B map showed live aircraft callsigns and projected tracks. We tested zooming, panning and selecting aircraft in portrait mode.

**v0.21.0** played 99.9 FM and NOAA Weather Radio at 162.550 MHz clearly with a Nooelec NESDR SMArt v5. The receiver also decoded ADS-B at 1090 MHz.

**v0.20.0** played 99.9 MHz WFM clearly through the phone speaker with a Nooelec NESDR SMArt v5 over USB at 1.024 MS/s.

**v0.19.0** was tested on the Pixel before the Android ID changed. It played KISS99.9 clearly at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 over USB at 1.024 MS/s. We paused and rewound live audio, then returned to live playback. FM discovery logged KISS99.9 only at 99.9 MHz. Disarming the signal trigger closed the WAV file and cleared the recording indicator. After we reconnected the receiver and granted USB access, playback resumed automatically.

**v0.18.0** played KISS99.9 clearly at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 over USB at 1.024 MS/s. RDS identified the station. In the first 20 seconds, sdr-rs played 958,152 audio frames at 48 kHz with none missing or dropped.

**v0.17.0** received KISS99.9 at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 over USB at 1.024 MS/s. The speaker sounded clear. In 70 seconds, sdr-rs played 3,365,084 audio frames at 48 kHz with none missing or dropped. Android reported no playback underruns.

**v0.16.0** received KISS99.9 at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 over USB at 1.024 MS/s. The speaker sounded clear. In 40 seconds, sdr-rs played 1,923,840 audio frames at 48 kHz with none missing or dropped.

**v0.15.0** received KISS99.9 at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 connected over USB at 1.024 MS/s. The speaker sounded clear. In 150.5 seconds, sdr-rs played 7,222,696 audio frames at 48 kHz with none missing or dropped.

**v0.12.0** received KISS99.9 at 99.9 MHz in WFM mode through a Nooelec NESDR SMArt v5 connected by USB-C adapter. The receiver ran at 1.024 MS/s. Audio from the phone's speaker was clear. Over 135.4 seconds, sdr-rs played 6,499,200 stereo frames at 48 kHz with none missing or dropped. Android reported zero speaker underruns.

**v0.11.0** received KISS99.9 at 99.9 MHz in WFM mode using a Nooelec NESDR SMArt v5 connected by USB-C adapter at 1.024 MS/s. The phone's speaker sounded clear. In 135.4 seconds, the app played 6,499,200 stereo frames at 48 kHz with none missing or dropped. Android reported zero speaker underruns.

**v0.10.0** played 99.9 FM clearly through the phone's speaker with a Nooelec NESDR SMArt v5 connected by USB-C adapter. The receiver ran at 1.024 MS/s. In 125.3 seconds, the app played 6,016,316 stereo frames at 48 kHz with none missing or dropped. Android reported zero speaker underruns.

**v0.9.0** played 99.9 FM clearly through the phone's speaker with a Nooelec NESDR SMArt v5 connected by USB-C adapter. The receiver ran at 1.024 MS/s. In 125.4 seconds, the app delivered 6,021,164 stereo frames at 48 kHz with none missing or dropped. Android reported zero speaker underruns.

**v0.8.0** received 99.9 FM through a Nooelec NESDR SMArt v5 connected by USB-C adapter. The listener confirmed clear audio from the phone's speaker. The RDS station ID did not appear during the test.

The receiver used automatic gain at 1.024 MS/s, a 99.655 MHz center frequency and a +245 kHz offset. The stereo WFM channel used 180 kHz bandwidth and 75 microseconds of de-emphasis.

In 125.3 seconds, the app delivered 6,014,424 stereo frames at 48 kHz with none missing or dropped. Android reported zero speaker underruns. These counters measure audio playback. We did not measure RF sample loss.

**v0.7.0** received KISS99.9 at 99.9 MHz from a Nooelec NESDR SMArt v5 connected through a USB-C adapter. RDS showed PI `6FF2`. The listener confirmed clear audio from the phone’s speaker.

The receiver used automatic gain at 1.024 MS/s, a 99.655 MHz center frequency and a +245 kHz offset. The stereo WFM channel used 180 kHz bandwidth and 75 µs de-emphasis.

Over 125.34 seconds, the app delivered 6,016,348 stereo frames at 48 kHz with none missing or dropped. Android reported zero speaker-track underruns. We didn’t measure RF sample loss.

**v0.6.0** received 99.9 FM from a Nooelec NESDR SMArt v5 connected through a USB-C adapter. The listener confirmed clear, smooth audio from the built-in speaker. We used automatic gain at 1.024 MS/s, a 99.655 MHz center frequency and a +245 kHz offset. The stereo WFM channel used 180 kHz bandwidth and 75 µs de-emphasis.

Over 125.44 seconds, the app delivered 6,021,164 stereo frames at 48 kHz with none missing or dropped. Android reported zero speaker-track underruns. These counters measure audio delivery. We didn’t measure RF sample loss.

**v0.5.0** received 99.9 FM from a Nooelec NESDR SMArt v5 connected through a USB-C adapter. The listener confirmed clear audio from the built-in speaker. RDS showed PI `6FF2` (WKIS). Station text was intermittent.

At 1.024 MS/s, the WFM channel used a 99.655 MHz center, a +245 kHz offset, 180 kHz bandwidth and 75 µs de-emphasis. We enabled the 60 Hz high-pass and 15 kHz low-pass filters during playback. The app delivered 7,944,000 stereo frames at 48 kHz over 165.5 seconds with zero missing or dropped frames. Android reported zero speaker-track underruns at 125 and 150 seconds.

We also tested a 2.048 MS/s input with 2× decimation. At 24.92 seconds, the app reported 1,196,160 frames with none missing or dropped. Android reported zero underruns. We restored the original settings and checked playback again. These counters measure audio delivery. RF sample loss was not measured.

The live test used a build from before the sample rate fix. Typing a rate could shift the station by changing its offset. The release keeps the offset when the rate changes. A regression test enters 2048000 one digit at a time and checks that the dial stays at 99.9 MHz.

**v0.4.0** received 99.900 MHz WFM directly from a Nooelec NESDR SMArt v5 through a USB-C adapter. The public universal debug APK was installed over v0.3.0. Android granted USB access and routed playback to the built-in speaker. The listener confirmed clear station audio. RDS showed PI `6FF2`, matching WKIS (KISS99.9). Station text appeared intermittently.

The receiver used automatic tuner gain, 1.024 MS/s, a 99.655 MHz center frequency, a +245 kHz offset, 180 kHz bandwidth and 75 µs de-emphasis. Digital AGC, offset tuning, direct sampling, the blanker, FM IF filtering and bias tee power were off.

Over 100.3 seconds the app delivered 4,813,440 frames at 48 kHz. The playback queue reported zero missing and zero dropped frames. Android reported zero underruns on the app’s speaker track. These measurements cover audio delivery on this setup. They do not establish continuous RF sample delivery.

**v0.3.0** received KISS99.9 with a Nooelec NESDR SMArt v5 plugged directly into the Pixel through a USB-C adapter. Android granted USB permission to sdr-rs and routed audio to the built-in speaker. At 1.024 MS/s, the receiver used a center frequency of 99.655 MHz, a +245 kHz WFM offset and 180 kHz bandwidth. Tuner gain was automatic. Digital AGC, offset tuning, the blanker, FM IF noise reduction and bias tee were off.

The app displayed RDS PI `6FF2` and station name `KISS99.9`. The listener confirmed clear station audio. In 70.1 seconds the app delivered 3,364,800 frames at 48 kHz, with zero missing frames, zero dropped frames and zero Android speaker-track underruns. This test used the locally built universal debug APK. A separate offline replay with a 15 dB blanker threshold and 40% FM IF filtering also recovered `6FF2` and `KISS99.9` from saved I/Q.

**v0.2.0** also received 99.9 FM directly from a Nooelec NESDR SMArt v5 through a USB-C adapter. Android granted access through the system USB prompt. The receiver used automatic gain at 1.024 MS/s, a center frequency of 99.655 MHz and a WFM channel offset of +245 kHz. It decoded RDS program identification code `6FF2`.

Android routed the 48 kHz stream to the built-in speaker and the listener confirmed clear audio. Over 5 minutes 31 seconds, the app delivered 15,897,600 frames without a playback restart. The queue reported zero missing or dropped frames, and Android reported zero underruns for the app's speaker track. These counters measure playback on this setup. They do not measure RF sample loss or establish compatibility with other phones or tuners.

### Android 15 emulator

An ARM64 Android 15 emulator with USB host support enabled received a physical Nooelec NESDR SMArt v5 over USB passthrough. At 99.9 MHz the receiver decoded RDS PI `6FF2` and station name `KISS99.9` at both sample rates above. Tests included missing USB host support, no connected receiver, USB permission denial and retry, disconnection during the permission prompt, stopping and restarting, I/Q capture and 48 kHz stereo recording. Both live USB reception at 2,048,000 samples/s and I/Q replay produced audible FM audio on macOS.

During the live test, the emulator reported intermittent `pcm_writei` I/O errors in the Ranchu audio driver despite a working in-app recording. Turning off **Controls → Play audio** for six seconds let Android's audio driver enter standby. Turning playback back on restored sound temporarily while USB reception continued.

We compared simultaneous captures from the in-app recorder, the emulator's audio track and macOS system output. The receiver recordings were clear. Some short dropouts appeared in both playback captures and others only in the Mac capture. We measured playback queue underruns in the original build and also observed emulator audio driver errors while the queue counters were clean. A USB disconnect stops reception entirely. Check host USB logs if Android reports a device disconnect.

For emulator testing, check `adb shell pm list features` for `android.hardware.usb.host` and `adb shell dumpsys usb` for the actual receiver. The stock test image needed a USB host feature declaration in its disposable system image. USB passthrough alone did not enable Android's USB service. With an emulator build supporting the option, add `-usb-passthrough vendorid=0x0bda,productid=0x2838` to the emulator launch command for this receiver. Plugging in the radio after boot worked around stale samples observed with the radio attached during emulator startup.
