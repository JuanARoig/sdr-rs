# DSP plugins

Desktop builds accept a chain of up to 16 native libraries. Choose **Setup and plugins**, enter the absolute path of a trusted library and press **Add instance**. **Install copy** first copies the library into the application's plugins folder without overwriting an existing file. The controls let you reorder or remove instances before starting. The same path can appear more than once. A restart clears this list.

Each library runs with the application's privileges. An absolute path and an extension check do not verify its origin. The SDR++ C++ module API is separate.

## Example

The [Rust example](../examples/attenuate.rs) halves the amplitude of both I and Q. Build it with `cargo build --release --locked --example attenuate`. On macOS run `sdr-rs --plugin "$PWD/target/release/examples/libattenuate.dylib" --seconds 1`. Linux and FreeBSD use `libattenuate.so` and Windows uses `attenuate.dll`. Repeat `--plugin` to chain instances.

## Calling convention

Use the exported C symbols and types in the Rust example. The host calls create once per instance with the post-decimation sample rate. Return a null pointer to reject the rate. Process receives a writable slice of interleaved I and Q floats, a count of complex pairs and the displayed center frequency in Hz. It runs after front-end processing and before the spectrum, VFOs and recording. Return zero for success. A nonzero result or invalid samples stop reception.

A plugin must return promptly, keep the same length and sample clock, and release its state in destroy. Never retain the sample pointer or unwind across the C boundary. The receiver calls destroy once for each successful creation before unloading the library.
## SDR++ C++ modules

For a trusted installed module, open **Setup and plugins → Add SDR++ module** or use `--sdrpp-plugin meteor_demodulator=Meteor`. The first part is the installed module ID without the shared library extension. The second is a unique instance name. Repeat the option for additional instances.

sdr-rs launches the installed SDR++ desktop app with a temporary profile, loads its Network source and streams post-decimation float I/Q over loopback TCP. The module runs in the SDR++ window. The child starts at the receiver's initial center and rate. The raw I/Q connection carries no later tuning metadata. The child does not return its processed output to the Rust chain. Choose recording paths outside the temporary profile, which is deleted when the session ends. Module support depends on the installed SDR++ version and the module's dependencies.

For an installed source, use the named `-module` entries or set `SDR_RS_SOURCE_MODULE` to the module ID and `SDR_RS_SOURCE_NAME` to its registered source name, then select `custom-module`. The source runs in the SDR++ server process. `SDR_RS_SDRPP` and `SDR_RS_MODULES` override the executable and library directory with absolute paths. Both kinds of external plugin selections are session-only. Built-in decoder and recorder settings persist.
