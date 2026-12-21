# Desktop plugins

## Rust DSP plugins

Build both examples with `cargo build --release --locked --examples`. The [I/Q example](../examples/attenuate.rs) halves both components before demodulation. The [audio example](../examples/channel_gain.rs) halves the stereo samples on VFO 1.

On macOS, try

```sh
sdr-rs --plugin "$PWD/target/release/examples/libchannel_gain.dylib" --seconds 1 --audio-out demo.wav
```

Linux and FreeBSD use `libchannel_gain.so`. Windows uses `channel_gain.dll`. Repeat `--plugin` to chain instances.

In **Setup and plugins**, select a trusted library by absolute path and press **Add instance**. **Install copy** copies it to the application's plugins folder without overwriting an existing file. You can name, enable, disable, reorder and remove instances before starting reception. The app saves up to 16 DSP instances and 16 SDR++ instances. Review the saved list and check **Trust enabled plugins for this session** after each launch. Libraries run with your account's privileges.

### Calling convention

Use the exported C symbols and types in the examples. Export both lifecycle functions and at least one processing function.

| Symbol | Arguments and behavior |
| --- | --- |
| `sdr_rs_create_v1` | Receives the post-decimation I/Q sample rate. Returns a state pointer or null to reject the rate. |
| `sdr_rs_process_v1` | Receives state, a writable buffer of interleaved I/Q floats, the number of complex pairs and center frequency in Hz. Runs before spectrum analysis and channel processing. |
| `sdr_rs_audio_v2` | Receives state, a writable buffer of interleaved left/right floats, stereo frame count, one-based VFO number, tuned frequency in Hz and audio rate (48 kHz). Runs after decoding and before channel streaming and mixing. |
| `sdr_rs_destroy_v1` | Releases the state once for every successful creation. |

Both processing functions return zero on success. A nonzero result or invalid samples stop reception. Keep the same length and sample clock. Return promptly, release borrowed buffers on return and never unwind across the C boundary. A single plugin instance sees all channels. Keep separate filter history per VFO.

## SDR++ C++ modules

Under **Setup and plugins**, click **Find SDR++ modules** and then **Add SDR++ module**. Choose an installed module or enter its ID. From the command line use `--sdrpp-plugin meteor_demodulator=Meteor`. Use the module ID without the file extension and a unique instance name. Repeat for additional instances.

The host requires a compatible SDR++ core, resources, modules and their dependencies. Use a matching desktop installation or set `SDR_RS_CPP_RUNTIME` to an absolute directory with the following contents.

| Directory | Contents |
| --- | --- |
| `Frameworks/` | The SDR++ core shared library exporting `sdrpp_main` and its dependencies |
| `Resources/` | The SDR++ resources directory, including fonts, icons and band plans |
| `Plugins/` | The requested modules and, for processing modules, `network_source` |

With this layout, sdr-rs starts a child process that loads the core library directly. No separate SDR++ executable is needed. Without the runtime setting, sdr-rs launches the installed SDR++ executable. Set `SDR_RS_SDRPP` and `SDR_RS_MODULES` to override the executable and module directory.

Processing modules run in a separate window. The Network source receives post-decimation float I/Q over loopback TCP. It starts at the receiver's initial center and rate. The stream carries no subsequent tuning metadata and sends no processed output back to the Rust chain. Choose recording paths outside the temporary profile, which is deleted when the session ends.

For a source module, choose a named `-module` driver or set `SDR_RS_SOURCE_MODULE` to the module ID and `SDR_RS_SOURCE_NAME` to its registered source name, then select `custom-module`. The source runs in a separate SDR++ server process.
