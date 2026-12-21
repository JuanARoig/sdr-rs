# DSP plugins

Desktop builds accept a chain of up to 16 native libraries. Choose **Setup and plugins**, enter the absolute path of a trusted library and press **Add instance**. **Install copy** first copies the library into the application's plugins folder without overwriting an existing file. The controls let you reorder or remove instances before starting. The same path can appear more than once. A restart clears this list.

Each library runs with the application's privileges. An absolute path and an extension check do not verify its origin. The SDR++ C++ module API is separate.

## Example

Save this example as `attenuate.rs`. It reduces both components by half.

```rust
use std::ffi::c_void;

#[unsafe(no_mangle)]
pub extern "C" fn sdr_rs_create_v1(_rate: u32) -> *mut c_void {
    Box::into_raw(Box::new(0.5f32)).cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_process_v1(
    state: *mut c_void, iq: *mut f32, pairs: usize, _center: u64,
) -> i32 {
    let gain = unsafe { *state.cast::<f32>() };
    for component in unsafe { std::slice::from_raw_parts_mut(iq, pairs * 2) } {
        *component *= gain;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_destroy_v1(state: *mut c_void) {
    drop(unsafe { Box::from_raw(state.cast::<f32>()) });
}
```

Build with `rustc --edition 2024 --crate-type cdylib attenuate.rs`. On macOS, run `sdr-rs --plugin "$PWD/libattenuate.dylib" --seconds 1`. Linux and FreeBSD use `.so` and Windows uses `.dll`. Repeat `--plugin` for each additional instance.

## Calling convention

Use the exported C symbols and types shown above. The host calls create once per instance with the post-decimation sample rate. Return a null pointer to reject the rate. Process receives a writable slice of interleaved I and Q floats, a count of complex pairs and the displayed center frequency in Hz. It runs after front-end processing and before the spectrum, VFOs and recording. Return zero for success. A nonzero result or invalid samples stop reception.

A plugin must return promptly, keep the same length and sample clock, and release its state in destroy. Never retain the sample pointer or unwind across the C boundary. The receiver calls destroy once for each successful creation before unloading the library.
