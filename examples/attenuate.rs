use std::ffi::c_void;

#[unsafe(no_mangle)]
pub extern "C" fn sdr_rs_create_v1(_rate: u32) -> *mut c_void {
    Box::into_raw(Box::new(0.5f32)).cast()
}

/// # Safety
/// Pass a live instance and exclusive access to 2 * pairs consecutive floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_process_v1(
    state: *mut c_void,
    iq: *mut f32,
    pairs: usize,
    _center: u64,
) -> i32 {
    let gain = unsafe { *state.cast::<f32>() };
    for component in unsafe { std::slice::from_raw_parts_mut(iq, pairs * 2) } {
        *component *= gain;
    }
    0
}

/// # Safety
/// The instance must come from create and must be destroyed exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_destroy_v1(state: *mut c_void) {
    drop(unsafe { Box::from_raw(state.cast::<f32>()) });
}
