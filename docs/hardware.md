# Receiver setup

Choose the input under **Controls->Source**. Stop any other app using the receiver before pressing **Start**.

| Receiver | Windows, macOS, Linux and FreeBSD | Android | iPadOS |
| --- | --- | --- | --- |
| RTL-SDR | Built in. Use WinUSB on Windows and grant USB access on Linux or FreeBSD. The optional native input uses librtlsdr. | Built in | [RTLBridge driver](../ipad/README.md) |
| Airspy, Airspy HF+, HackRF, HydraSDR | libairspy, libairspyhf, libhackrf or libhydrasdr | [USB drivers in the APK](../android/README.md) | |
| SoapySDR devices | Install SoapySDR 0.8 and the device module, then scan under SoapySDR. | | |
| SDRplay | API 3.15 and its service, or the SDR++ source module. Select one RSPduo tuner at a time. | | |
| Dragon Labs, Fobos, Perseus | libdlcr, libfobos or libperseus-sdr | | |
| bladeRF, LimeSDR, USRP | libbladeRF, LimeSuite or UHD with matching firmware | | |
| PlutoSDR | libiio for USB, or the IP input | IP | |
| RFspace, Hermes Lite, Spectran HTTP | Enter the network address | Network | |
| RFNM, Harogic HTRA, Aaronia RTSA | Vendor SDK and the [adapter](#adapters) | | |
| SDDC | libsddc and the correct FX3 firmware | | |

An empty cell means there is no direct input for that platform. Check whether the vendor supplies the library for your OS and processor. Put shared libraries in the system library directory or set `SDR_RS_LIB_DIR` to their absolute directory. The desktop program checks for a library when you select its driver.

## Adapters

Use a C++17 compiler and SDK that match the app architecture. Run the commands from the checkout. Replace the paths with your installed SDK headers and library.

```sh
python3 tools/adapters.py rfnm --include /path/to/include --link /path/to/librfnm.so
python3 tools/adapters.py harogic --include /path/to/include --link /path/to/libhtra.so
python3 tools/adapters.py rtsa --include /path/to/include --link /path/to/libAaroniaRTSAAPI.so
python3 tools/adapters.py --firmware /path/to/sddc.img
```

Run `python3 tools/adapters.py` to list the installed adapters. The default folder is `~/.local/share/sdr-rs/adapters`. Set `SDR_RS_ADAPTER_DIR` to use another absolute directory. Use `--replace` to upgrade. SDDC loads firmware when you press Start. Confirm the board model before selecting an image. The `SDR_RS_SDDC_FIRMWARE` path takes precedence.

For SDR++ modules see [Plugins](plugins.md). For launch options see [Running sdr-rs from scripts](commands.md).

Select the original receiver in SDR++ before importing a profile. Use **Preview profile** to check the channels, lists and receiver settings. **Apply profile** replaces the current channels and lists. **Undo profile import** restores the previous profile during the same session.

## Controls

Under **Controls->Spectrum and waterfall**, choose **Default**, **Dark**, **Light** or **High contrast**. On iPad, the **Theme** menu offers Default, Dark and Light.

Drag the right edge of Controls to change its width. Drag a heading to reorder sections. **Lock menu order** prevents accidental moves. **Separate instance panels** gives each receiver and recorder its own heading. F1 or Shift+F10 toggles Controls. Home toggles the waterfall.

Remove the last receiver with the minus button to view the spectrum and record baseband I/Q without demodulating audio. Press **+** to restore the receiver.

Drag the divider below the frequency scale to resize the spectrum and waterfall. The lower pane shows channel markers while the pointer is over it. Use **Spectrum height** for a precise split on desktop and Android. Turn off **Full Waterfall Update** to leave old rows unchanged when panning or zooming.

**Long waterfall history** combines neighboring bins at large FFT sizes to keep 768 rows. The spectrum retains every bin. The maximum FFT request is 240 updates per second. The display settings show the actual rate and skipped updates.

On desktop and Android, select **FM deviation follows bandwidth** to use half the filter width. **Match audio rate (up to 192 kHz)** locks the RAW passband to the monitor rate. Above 48 kHz the monitor takes I and Q directly from the selected part of the captured spectrum. Use a stereo output with the selected rate. Demodulated audio recordings and audio plugins stay at 48 kHz. Imported SDR++ radios use both settings. Use a full-band I/Q recording for the original sample rate.

For a bladeRF or a USRP with a numeric RX channel, select **Read device controls** before starting. The available sample rates and filters depend on the receiver. For a USRP the list also includes antennas and clock sources. Set the sample rate before starting reception. A remote SDR++ client can select the advertised receiver controls. Local paths and antenna power stay under local control.

To change the primary TCP or UDP outputs during reception, edit the destination and press **Apply destinations**. Clear a destination to stop it. If a connection fails, the old outputs keep running.

Under **Network and rig control**, set a local rigctl address such as `127.0.0.1:4532` and choose **Listen while stopped** to let a client start reception. A remote stop releases the receiver. Reconnecting leaves it stopped until the client sends `\start`. Keep the same connection open from `AOS` to `LOS` when recording a pass. Disconnecting closes the recording.

## Checks

On macOS a Nooelec NESDR SMArt v5 received 99.9 FM over USB. Ten software restarts switched between 1.024 and 2.048 MS/s and automatic and manual gain. A second test used the SDR++ server at 2.4 MS/s. The Rust client decoded KISS99.9 with 8-bit, 16-bit and floating-point samples.

For the previous mobile listening tests see [Pixel 6 Pro](../android/README.md#pixel-6-pro-with-android-16) and [M4 iPad Pro](../ipad/README.md#tests). The other receiver families still need physical tests.

To repeat the RTL-SDR check with the first connected device, run `python3 tools/receiver_check.py /path/to/sdr-rs --station 99900000`. For a native driver, add `--native DRIVER --rates RATE`. For SoapySDR, use `--soapy DEVICE --rates RATE`. Choose sample rates and gain values supported by the receiver.

For software-only FM and recording tests, run `python3 tools/replay_check.py /path/to/sdr-rs --soak 300`. These checks leave the speakers off.
