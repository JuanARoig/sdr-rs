# Desktop plugins

## Rust DSP plugins

Build the examples with `cargo build --release --locked --examples`. The [I/Q example](../examples/attenuate.rs) halves both components before demodulation. The [audio example](../examples/channel_gain.rs) halves the stereo samples on VFO 1.

On macOS, try

```sh
sdr-rs --plugin "$PWD/target/release/examples/libchannel_gain.dylib" --seconds 1 --audio-out demo.wav
```

Linux and FreeBSD use `libchannel_gain.so`. Windows uses `channel_gain.dll`. Repeat `--plugin` to chain instances.

In **Setup and plugins**, enter the absolute path to a trusted library. **Install Rust plugin** copies it into the application's plugins folder without overwriting files. Press **Add instance** to use it. You can name, enable, reorder, duplicate and remove instances. The app saves up to 32 native plugins and 32 SDR++ modules.

Review the enabled libraries and check **Trust enabled plugins for this session** after each launch. Libraries run with your account's privileges. During reception, **Apply plugin changes** reloads the processing plugins. Changes to the I/Q input take effect on the next **Start**.

The [receiver example](../examples/receiver.rs) generates a carrier 1 kHz above center. In the GUI select **Demo**, add the library and check **Use as I/Q input**. Start reception to see the amplitude slider and carrier switch. Only one input plugin can be active. The same example also implements read-only sinks. This command loads two separate instances on macOS.

```sh
lib="$PWD/target/release/examples/libreceiver.dylib"
sdr-rs --plugin-source "$lib" --plugin "$lib" --seconds 1 --iq-out carrier.wav
```

### Calling convention

Use the exported C symbols and types in the examples. Export both lifecycle functions and at least one source, processing or sink function.

| Symbol | Arguments and behavior |
| --- | --- |
| `sdr_rs_create_v1` | Receives the I/Q sample rate for this instance. Returns a state pointer or null to reject the rate. |
| `sdr_rs_source_v1` | Receives state, writable interleaved I/Q floats, capacity in pairs and hardware center in Hz. Returns a signed pointer-sized count in pairs, zero at EOF or a negative error. The source uses the input rate before decimation. |
| `sdr_rs_sink_v1` | Same arguments as the I/Q processor with a read-only sample pointer. |
| `sdr_rs_audio_sink_v1` | Same arguments as the audio processor with a read-only stereo pointer. |
| `sdr_rs_panel_v1` | Receives state, a zero-based 32-bit unsigned index and a writable pointer to the example's C-layout `Parameter`. Return 1 for a control, 0 to finish or a negative error. |
| `sdr_rs_set_v1` | Receives state, control index and a float value. Required for panels. Return 0 on success. |
| `sdr_rs_process_v1` | Receives state, a writable buffer of interleaved I/Q floats, the number of complex pairs and center frequency in Hz. Runs before spectrum analysis and channel processing. |
| `sdr_rs_audio_v2` | Receives state, a writable buffer of interleaved left/right floats, stereo frame count, one-based VFO number, tuned frequency in Hz and audio rate (48 kHz). Runs after decoding and before channel streaming and mixing. |
| `sdr_rs_destroy_v1` | Releases the state once for every successful creation. |

Processing and sink functions return zero on success. A nonzero result or invalid samples stop reception. Keep the same length and sample clock. Return promptly, release borrowed buffers on return and never unwind across the C boundary. A single plugin instance sees all channels. Keep separate filter history per VFO.

A panel can have up to 64 controls. Use a UTF-8 label of up to 48 bytes, zero-padded if shorter. Supply finite minimum, maximum and initial values. Use `toggle` 0 for a slider, 1 for a switch, 2 for an integer input, 3 for a decimal input or 4 for a button. Switches and buttons use limits 0 and 1. Buttons send 1 on each press. The integer limits must fit between -16777216 and 16777216. Hosts before v0.14.0 accept only 0 and 1. Sinks run before the matching processor in each instance. Source instances only provide input and controls.

## Messages and waterfall overlays

The [receiver example](../examples/receiver.rs) shows the C layouts and callbacks. These optional exports use the same state pointer as the sample callbacks. The source, if present, precedes the DSP instances. The host polls once per display interval.

| Export | Arguments after state | Result |
| --- | --- | --- |
| `sdr_rs_publish_v1` | `uint32_t index, Message *out` | 1 for a message, 0 to finish |
| `sdr_rs_receive_v1` | `uint32_t sender, const Message *message` | 0 on success |
| `sdr_rs_overlay_v1` | `uint32_t index, Overlay *out` | 1 for a marker, 0 to finish |
| `sdr_rs_marker_event_v1` | `uint32_t index, int32_t offset` | 0 accepts the new position in Hz relative to center |
| `sdr_rs_plot_v1` | `float *out, uint32_t capacity` | Number of points written, up to 512 |

```c
typedef struct { uint32_t topic; uint8_t body[32]; } Message;
typedef struct {
    int32_t offset;
    uint32_t width;
    uint8_t rgb[3];
    uint8_t label[32];
} Overlay;
```

Indices start at zero. Each instance may publish eight messages per poll. The host collects all messages before delivering them to every other receiver callback. The sender number is the current chain position and can change when plugins reload. Ignore unknown topics. Plugins agree on their own payload format.

After delivery each plugin may supply up to 16 markers. Offset is relative to the receiver center in hertz. A positive width shades a band around the marker. Use UTF-8 labels with zero padding and no control characters. Retain no pointers and return promptly. Invalid results stop reception.

To try the example, load the receiver as both source and sink. The sink plots the in-phase samples under **Setup and plugins**. Drag the source marker on the spectrum to change its test tone. Plots use finite values with a visible range of -1 to 1. Markers without an event callback are read-only.

## SDR++ C++ modules

Use the source checkout for your installed SDR++ version. To build the panel and bridge together, run

```sh
python3 tools/adapters.py --setup --sdrpp /path/to/SDRPlusPlus
```

On macOS the installer looks for a matching app in `/Applications` and `~/Applications`. To select a portable runtime, add `--runtime /path/to/runtime`. The installer checks the version and architecture, then copies the runtime if the destination has none. Use `--replace` to update the adapters. An existing runtime stays in place.

The compiler needs the SDR++ headers, VOLK, FFTW, GLFW and OpenGL. Use `--include` for each additional header directory and `--link` for each required library. On Windows use a compiler and import libraries compatible with the installed core. On Linux and FreeBSD you can use a system installation with the matching headers.

Under **Setup and plugins**, press **Find SDR++ modules** and **Add SDR++ module**. To install a separate processing or output module, enter its absolute path under **Plugin library**, press **Install SDR++ module**, then refresh the list. Keep the original filename. The installer leaves existing files alone.

Give each instance a unique name. The app checks the selected modules and returns as you edit them. Press **Check runtime and modules** to repeat the checks after installing files. The command line accepts `--sdrpp-plugin meteor_demodulator=Meteor`. Repeat the option for more instances.

To reuse a complete setup on another machine with the same OS, architecture and dependencies, use the folder produced by `--setup` with a matching runtime. Only use trusted binaries. Run `python3 tools/adapters.py --from-bundle /path/to/folder --dest /absolute/new/folder` and set `SDR_RS_ADAPTER_DIR` to that destination. This checks the runtime and adapters without compiling or loading them.

### Compatibility with sdr-rs v0.17.1

| SDR++ installation | What works |
| --- | --- |
| Matching desktop core, resources, network source and modules | Separate window with one-way I/Q input |
| Matching core with the bridge | Live tuning and I/Q or 48 kHz stereo returns |
| Matching core with the panel | Embedded controls and live instance changes |
| SDR++ 1.3.2 with both v0.17.0 adapters | Live module replacement and routing, tested on Apple silicon with Meteor and Radio |

Rebuild the panel for separate-window updates and automatic stream detachment. Upgrade both adapters if coming from v0.16.x. A version and architecture match cannot guarantee compatibility with third-party C++ libraries.

The host requires a compatible SDR++ core, resources, modules and their dependencies. Use a matching desktop installation or set `SDR_RS_CPP_RUNTIME` to an absolute directory with the following contents.

| Directory | Contents |
| --- | --- |
| `Frameworks/` | The SDR++ core shared library exporting `sdrpp_main` and its dependencies |
| `Resources/` | The SDR++ resources directory, including fonts, icons and band plans |
| `Plugins/` | The requested modules and, for processing modules, `network_source` |

With this layout, sdr-rs starts a child process that loads the core library directly. No separate SDR++ executable is needed. Without the runtime setting, sdr-rs launches the installed SDR++ executable. Set `SDR_RS_SDRPP` and `SDR_RS_MODULES` to override the executable and module directory.

Processing modules use a separate window when no view adapter is selected or discovered. The Network source receives post-decimation float I/Q over loopback TCP. Without the optional bridge, the connection is one-way and the center frequency stays at its initial value. Choose recording paths outside the temporary profile, which is deleted when the session ends.

For a source module, choose a named `-module` driver or set `SDR_RS_SOURCE_MODULE` to the module ID and `SDR_RS_SOURCE_NAME` to its registered source name, then select `custom-module`. The source runs in a separate SDR++ server process.

### Tuning and sample return

The [bridge](../drivers/bridge.cpp) sends tuning changes to SDR++ and returns I/Q and audio to sdr-rs. Build the bridge using headers that match your SDR++ runtime. On macOS, set `SDRPP_SRC` to the SDR++ checkout and `VOLK_INCLUDE` and `FFTW_INCLUDE` to the include directories for VOLK and FFTW.

```sh
headers="$SDRPP_SRC/core/src"
c++ -std=c++17 -O2 -dynamiclib -undefined dynamic_lookup \
  -I"$headers" -I"$headers/imgui" -I"$VOLK_INCLUDE" -I"$FFTW_INCLUDE" \
  drivers/bridge.cpp -o target/sdr_rs_bridge.dylib
export SDR_RS_BRIDGE_MODULE="$PWD/target/sdr_rs_bridge.dylib"
sdr-rs --vfo nfm:60000 --sdrpp-plugin radio=Voice --sdrpp-plugin radio=Weather \
  --sdrpp-return 'iq,audio=Voice,audio2=Weather' --realtime --seconds 20
```

In **Setup and plugins**, leave **SDR++ returns** blank for tuning only. Enter `iq` to use SDR++ frontend samples before spectrum analysis. Add `audio=Voice` to replace VFO 1 audio with the 48 kHz stereo stream named Voice. The SDR++ radio follows that VFO's offset. In the example, Weather follows VFO 2.

Separate entries with commas. Unnumbered audio entries start at VFO 1 and advance in order. Use a number such as `audio2` to select a specific VFO. Each stream name and destination must be unique. Names are case sensitive. The bridge supports up to 33 simultaneous returns.

### Changing modules during reception

With the current panel and bridge, press **Apply plugin changes** to add, remove or replace modules and change returns. The panel detaches and rebinds a return when replacing its source under the same name. The replacement must provide the requested stream. The other modules keep running. Removing the last module closes the companion.

Moving an existing return to another VFO reuses its connection. New returns need time to fill their buffers. The preview lists the affected VFOs. During buffering, the monitor uses the local signal. Recordings substitute silence for missing samples and retain the other channels in the mix. Skip silence still removes quiet intervals. Changing the I/Q return affects all channels. Tuning discards stale frames.

Select **Separate SDR++ window** before starting for live changes without embedding. Without a panel, changing modules relaunches only the companion. Stop and start again after replacing an adapter on disk.

### Optional embedded view

The [view adapter](../drivers/panel.cpp) draws the companion's ImGui window inside sdr-rs. Use matching SDR++ and ImGui headers, the same GLFW library as the core and an OpenGL desktop backend. On macOS, set `SDRPP_SRC` to the matching SDR++ checkout and `SDR_RS_CPP_RUNTIME` to the runtime directory above.

```sh
headers="$SDRPP_SRC/core/src"
c++ -std=c++17 -O2 -dynamiclib -undefined dynamic_lookup \
  -I"$headers" -I"$headers/imgui" drivers/panel.cpp -framework OpenGL \
  "$SDR_RS_CPP_RUNTIME/Frameworks/libglfw.3.dylib" -o target/sdr_rs_view.dylib
export SDR_RS_PANEL_MODULE="$PWD/target/sdr_rs_view.dylib"
cargo run --release --locked
```

Add an SDR++ processing module in the GUI and start reception. The adapter sends frames over loopback TCP and receives pointer events, scrolling, navigation keys, modifiers, pasted text and composed characters from the panel. The core must export the ImGui hooks. Set `SDR_RS_PANEL_MODULE` to an empty string to force a separate window. Unset it to resume automatic discovery. The adapter was tested on Apple silicon.

### Check a local SDR++ runtime

Run `python3 tools/adapters.py --check --runtime /path/to/runtime --sdrpp /path/to/checkout`. The check compares the core version with the headers and checks the CPU architecture of the core and modules. A version match alone cannot establish C++ ABI compatibility. Use the same build, dependencies and architecture.

To install a trusted local copy, pass `--install-runtime` instead of `--check`. The runtime needs `Frameworks`, `Resources` and `Plugins`. The installer leaves an existing runtime alone.

### Additional panel controls

Use type 5 for a choice list. Separate the label and choices with a vertical bar, as in `Mode|Auto|Manual`. Use consecutive zero-based indices for the value and bounds. The label and choices together fit in 48 UTF-8 bytes.

Type 6 starts a group with a heading. Type 7 provides single-line text entry. Both use minimum 0, maximum 1 and value 0. Text fields also require the following export.

```c
int32_t sdr_rs_set_text_v1(void *state, uint32_t index, const uint8_t *utf8, size_t bytes);
```

Apply text sends up to 256 UTF-8 bytes without a terminator. Copy any text you need before returning. Return zero on success.
