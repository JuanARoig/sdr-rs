//! Audio-only plugin. Attenuate the first channel by 6 dB.
use std::ffi::c_void;

#[unsafe(no_mangle)]
pub extern "C" fn sdr_rs_create_v1(_rate: u32) -> *mut c_void {
    Box::into_raw(Box::new(0.5_f32)).cast()
}

/// # Safety
/// The host owns the state and supplies a writable stereo buffer for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_audio_v2(
    state: *mut c_void,
    stereo: *mut f32,
    frames: usize,
    channel: usize,
    _hz: u64,
    rate: u32,
) -> i32 {
    if rate != 48000 || frames > isize::MAX as usize / 8 {
        return 1;
    }
    if channel == 1 {
        let gain = unsafe { *state.cast::<f32>() };
        for v in unsafe { std::slice::from_raw_parts_mut(stereo, 2 * frames) } {
            *v *= gain;
        }
    }
    0
}

/// # Safety
/// The pointer must be the original instance and must be destroyed only once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_destroy_v1(state: *mut c_void) {
    drop(unsafe { Box::from_raw(state.cast::<f32>()) });
}
