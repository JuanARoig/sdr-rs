# sdr-rs for iPad

[Install sdr-rs from the App Store](https://apps.apple.com/app/id6850461013) or [download the developer builds from GitHub](https://github.com/JuanARoig/sdr-rs/releases/latest).

USB reception requires an M-series iPad running iPadOS 26 or later and a compatible RTL2832U receiver. The GitHub build includes a DriverKit extension for Realtek USB IDs 0bda:2832 and 0bda:2838. We tested the bundled driver on an M4 iPad Pro. Apple distribution approval is pending.

## Listen to 99.9 FM

1. Under Settings > Apps > sdr-rs > Drivers, enable the sdr-rs driver. For earlier releases or builds without the extension, enable [RTLBridge](https://apps.apple.com/app/id6823332375) instead and stop its radio and server. Enable only one driver at a time.
2. Attach the antenna and plug the SDR into the iPad with a USB-C adapter.
3. Open sdr-rs, select **RTL-SDR USB** and **WFM**, then tap **Start**. The default frequency is 99.9 MHz.

Tap **Bandwidth** to set the filter width in Hz or reset it for the current mode. Drag either edge of the shaded filter on the upper graph. For USB or LSB, drag the outer edge. Bookmarks save the width with the station.

Tap the frequency to enter MHz. Tap the spectrum to tune, drag horizontally to change frequency in steps or pinch to zoom. Drag the divider to change the waterfall height. Use **Bookmarks** to name and recall a frequency and mode.

Tap **Audio** or **I/Q** to start a WAV recording. Under **Instant replay**, select 15 to 60 seconds. Turn on **Keep I/Q** to save raw samples too. Tap **Save recent audio** or **Save recent I/Q**. A confirmation appears above the controls. Stop reception and open **Recordings** to play, share or delete a file. The same recordings appear in Files under On My iPad > sdr-rs.

[Scanning, decoders and replay in v0.21.0](../docs/v0.21.0.md)

## Replay and scanning

With **Instant replay** enabled, use **Pause**, **-5 s** and **Live** below the waterfall. To listen to another frequency in the buffer, enable **Keep I/Q**, **Tap waterfall to rewind** and **Tune I/Q at tap**. Tap a signal on an earlier row. The receiver stays on the live frequency.

Tap the lock to prevent accidental tuning. Unlock it before replaying an I/Q recording. In v0.20.1, **Replay I/Q** opens clips saved during a scan at the recorded station frequency. To scan, unlock tuning and use one channel. Start USB or network reception, tap **Scan** and choose a range or your saved bookmarks. **Next** skips a signal. **Stop scan** keeps the current station.

Open **Receiver options** for automatic squelch, USB reconnection, WAV splitting, free space and sample counters. Under **Split WAV**, **Off** keeps one file per recording. Choose a size to start a new numbered file at each limit. Automatic squelch and USB reconnection are off by default. If the USB connection drops while listening, reconnection makes up to eight attempts. Tap **Cancel** to stop trying. The app stops when it enters the background.

[Receiver controls and transmission replay](../docs/v0.25.0.md)

The driver handles USB transfers. sdr-rs reads I/Q from the driver’s shared memory at 1.024 MS/s by default. For 1090 MHz ADS-B, stop reception and choose 2 or 2.4 MS/s under **USB receiver->Sample rate**. The 978 MHz UAT decoder selects 2.4 MS/s. RTLBridge can stay closed. The [driver interface](https://github.com/arvedviehweger/RTL-SDR-USB-iPadOS/tree/5cd0b842968fe1ef49284f14351c23d06f0fbb48/RTL-SDR/include) requires exclusive use of the sample stream.

## Network receivers

Stop reception. Select **rtl_tcp** or **SDR++ server**, enter the host and port and tap **Start**. For example, use `192.168.1.10:1234` for rtl_tcp or `192.168.1.10:5259` for SDR++. Allow local network access when prompted. Use a trusted network. Network reception works without RTLBridge.

## Listen to two channels

Open **Second channel** and turn on **Mix second channel**. Set the offset from the main frequency, mode and volume. Enable **Priority monitor** to hear the second channel only when its automatic squelch opens. Both signals must fit in the receiver bandwidth. The second channel moves with the main frequency.

## GitHub downloads

The unsigned IPA is a developer build. A physical iPad requires a signed app with **Communicates with Drivers** and a separately signed DriverKit extension. To install from source, follow the Xcode instructions below.

For the Apple silicon simulator, unzip the simulator download and drag sdr-rs.app onto a running iPad simulator. Select **Demo** and tap **Start**.

[Privacy policy](PRIVACY.md)

## Build and install

On an Apple silicon Mac with Xcode 26 or later and stable Rust, run these commands from the repository root.

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
open ipad/sdr-rs.xcodeproj
```

Choose the same team for both targets under **Signing & Capabilities**. Use a unique app identifier and append `.driver` for SDRReceiver. Keep **Communicates with Drivers** enabled on the app. The extension needs DriverKit and USB transport profiles covering the devices in [USB.entitlements](USB/USB.entitlements). [Request DriverKit entitlements](https://developer.apple.com/documentation/driverkit/requesting-entitlements-for-driverkit-development) before distribution. Pair the iPad in Xcode, enable Developer Mode and run the app. Wireless debugging leaves USB-C free for the receiver.

Run `bash ipad/check.sh` to check the C transport with a mock driver and build unsigned apps for the device and simulator. The simulator supports **Demo**. Direct USB needs a physical iPad.

For our development build, the provisioning profile required a vendor-only USB entitlement for Realtek (0x0bda). The driver still matched only products 0x2832 and 0x2838. The distribution configuration lists both product IDs explicitly.

## Tests

On an 11-inch M4 iPad Pro, v0.27.0 played KISS99.9 clearly through the bundled driver with a Nooelec NESDR SMArt v5. Automatic squelch stayed closed on three quiet airband channels for 92 seconds through three gain changes. An AM test signal opened it.

On an 11-inch M4 iPad Pro, v0.26.0 played KISS99.9 clearly through the bundled driver with a Nooelec NESDR SMArt v5 at 1.024 MS/s. RDS identified the station. At 1090 MHz, the iPad received ADS-B and Mode S reports at 2 and 2.4 MS/s. The map showed two tracked aircraft, one with a recent position. We switched rates without reconnecting the receiver.

On an 11-inch M4 iPad Pro, v0.25.0 played KISS99.9 clearly through the bundled driver with RTLBridge disabled. We used a Nooelec NESDR SMArt v5 at 1.024 MS/s with automatic gain. Over 67 seconds the app reported no slow reads, lost I/Q samples or missing or dropped audio frames.

On an 11-inch M4 iPad Pro, v0.24.1 played KISS99.9 clearly with a Nooelec NESDR SMArt v5 through RTLBridge at 1.024 MS/s. With Gain on Auto, the near-full-scale count stayed at 63,839 for 71 seconds. The app reported no slow reads, lost I/Q samples or missing or dropped audio frames.

On an 11-inch M4 iPad Pro, v0.24.0 played KISS99.9 clearly with a Nooelec NESDR SMArt v5 over USB through RTLBridge. With tuner gain on Auto, we heard less hiss with automatic noise reduction on than with it off. The app reported no missing or dropped audio frames in over a minute of playback.

On an 11-inch M4 iPad Pro, v0.23.0 played KISS99.9 clearly through a Nooelec NESDR SMArt v5 over USB with RTLBridge. In the final 95-second FM test, the receiver reported zero lost I/Q samples and zero missing or dropped audio frames. We checked the FM Broadcast label, measured two peaks without retuning and verified UTC timestamps on the waterfall. At 1090 MHz we followed a live aircraft, added it to the watchlist, filtered by altitude and hid ground speed on the map.

On an 11-inch M4 iPad Pro, v0.22.0 played 99.9 FM clearly with a Nooelec NESDR SMArt v5 over USB through RTLBridge. At 1090 MHz we tracked live ADS-B aircraft, zoomed the map and checked the projected track of a selected aircraft. Entering receiver coordinates enabled distance and bearing. Clearing them restored the estimated traffic center.

On an 11-inch M4 iPad Pro, v0.21.0 played 99.9 FM and NOAA Weather Radio at 162.550 MHz clearly with a Nooelec NESDR SMArt v5. The receiver also decoded ADS-B at 1090 MHz.

On an 11-inch M4 iPad Pro, v0.20.0 played 99.9 FM clearly through a Nooelec NESDR SMArt v5 and identified KISS99.9 through RDS. Locking the dial prevented accidental tuning. Pause, rewind and Live worked. The station stayed clear with automatic squelch enabled. With USB reconnection enabled, playback resumed after unplugging and reconnecting the receiver.

On an 11-inch M4 iPad Pro, v0.19.0 played KISS99.9 clearly at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 over USB through the RTLBridge driver. Both 15-second audio and I/Q replays played clearly. Each save took one tap. In the final three-minute live test, the audio queue dropped 3,457 frames at startup (78 ms at 44.1 kHz). It reported no further drops or missing frames.

On an 11-inch M4 iPad Pro, v0.18.0 played KISS99.9 clearly at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 over USB through the RTLBridge driver. RDS identified the station. In the first 25 seconds, sdr-rs played 1,098,752 audio frames at 44.1 kHz with none missing or dropped.

On an 11-inch M4 iPad Pro, v0.17.0 received KISS99.9 at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 over USB through the RTLBridge driver. The speaker sounded clear. In the first minute, sdr-rs played 2,646,016 audio frames at 44.1 kHz with none missing or dropped.

On an 11-inch M4 iPad Pro, v0.16.0 received KISS99.9 at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 over USB through the RTLBridge driver. The speaker sounded clear. In 60 seconds, sdr-rs played 2,648,064 audio frames at 44.1 kHz with none missing or dropped.

On an 11-inch M4 iPad Pro, v0.15.0 received KISS99.9 at 99.9 MHz in WFM mode with a Nooelec NESDR SMArt v5 connected over USB through the RTLBridge driver. The speaker sounded clear. In 150.2 seconds, sdr-rs played 6,625,280 audio frames at 44.1 kHz with none missing or dropped.

On an 11-inch M4 iPad Pro running iPadOS 27.2.1, v0.13.0 received KISS99.9 through a Nooelec NESDR SMArt v5 over USB. The speaker sounded clear. The playback counters showed 6,965,248 frames at 48 kHz over 145 seconds with none missing or dropped.

The M2 iPad Pro simulator decoded KISS99.9 from a recorded I/Q file. It cannot test USB hardware.

[Lean verification](../verification/README.md#ipados-in-v0130)

[RTLBridge header attribution](Vendor/NOTICE.txt)
