//! A controllable I/Q source and read-only I/Q and stereo sinks.
//! Build with cargo build --release --examples.
use std::ffi::c_void;

struct Receiver {
    rate: u32,
    marker: i32,
    samples: Vec<f32>,
    received: Option<f32>,
    phase: f64,
    step: f64,
    level: f32,
    enabled: bool,
}

#[repr(C)]
pub struct Parameter {
    label: [u8; 48],
    min: f32,
    max: f32,
    value: f32,
    toggle: u32,
}

#[unsafe(no_mangle)]
pub extern "C" fn sdr_rs_create_v1(rate: u32) -> *mut c_void {
    if rate == 0 {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(Receiver {
        rate,
        marker: 1000,
        samples: vec![0.],
        received: None,
        phase: 0.,
        step: std::f64::consts::TAU * 1000. / f64::from(rate),
        level: 0.5,
        enabled: true,
    }))
    .cast()
}

/// # Safety
/// State must be live and out must point to writable parameter storage.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_panel_v1(
    state: *mut c_void,
    index: u32,
    out: *mut Parameter,
) -> i32 {
    let r = unsafe { &*state.cast::<Receiver>() };
    let (name, value, toggle) = match index {
        0 => ("Amplitude", r.level, 0),
        1 => ("Carrier", u8::from(r.enabled) as f32, 1),
        _ => return 0,
    };
    let mut p = Parameter {
        label: [0; 48],
        min: 0.,
        max: 1.,
        value,
        toggle,
    };
    p.label[..name.len()].copy_from_slice(name.as_bytes());
    unsafe {
        *out = p;
    }
    1
}

/// # Safety
/// State must belong exclusively to this instance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_set_v1(state: *mut c_void, index: u32, value: f32) -> i32 {
    let r = unsafe { &mut *state.cast::<Receiver>() };
    match index {
        0 if (0.0..=1.0).contains(&value) => r.level = value,
        1 if value == 0. || value == 1. => r.enabled = value == 1.,
        _ => return 1,
    }
    0
}

/// # Safety
/// The host supplies exclusive state and writable space for capacity I/Q pairs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_source_v1(
    state: *mut c_void,
    out: *mut f32,
    capacity: usize,
    _hz: u64,
) -> isize {
    if capacity > isize::MAX as usize / 8 {
        return -1;
    }
    let r = unsafe { &mut *state.cast::<Receiver>() };
    let level = if r.enabled { r.level } else { 0. };
    for pair in unsafe { std::slice::from_raw_parts_mut(out, capacity * 2) }
        .as_chunks_mut::<2>()
        .0
    {
        let (s, c) = r.phase.sin_cos();
        pair.copy_from_slice(&[c as f32 * level, s as f32 * level]);
        r.phase = (r.phase + r.step) % std::f64::consts::TAU;
    }
    capacity as isize
}

/// # Safety
/// The buffer must contain count readable pairs for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_sink_v1(
    state: *mut c_void,
    data: *const f32,
    count: usize,
    _hz: u64,
) -> i32 {
    if count > isize::MAX as usize / 8 {
        return 1;
    }
    let rx = unsafe { &mut *state.cast::<Receiver>() };
    let iq = unsafe { std::slice::from_raw_parts(data, count * 2) };
    if !iq.is_empty() {
        rx.samples.clear();
        rx.samples
            .extend(iq.as_chunks::<2>().0.iter().take(512).map(|pair| pair[0]));
    }
    i32::from(iq.iter().any(|x| !x.is_finite()))
}

/// # Safety
/// The buffer must contain count readable stereo frames for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_audio_sink_v1(
    state: *mut c_void,
    data: *const f32,
    count: usize,
    _vfo: usize,
    hz: u64,
    rate: u32,
) -> i32 {
    if rate != 48000 {
        return 1;
    }
    unsafe { sdr_rs_sink_v1(state, data, count, hz) }
}

/// # Safety
/// State must be the original pointer and may be destroyed only once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_destroy_v1(state: *mut c_void) {
    drop(unsafe { Box::from_raw(state.cast::<Receiver>()) });
}

#[repr(C)]
pub struct Message {
    topic: u32,
    body: [u8; 32],
}
#[repr(C)]
pub struct Overlay {
    offset: i32,
    width: u32,
    rgb: [u8; 3],
    label: [u8; 32],
}

/// # Safety
/// Both pointers must be valid for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_publish_v1(
    state: *mut c_void,
    index: u32,
    out: *mut Message,
) -> i32 {
    if index != 0 {
        return 0;
    }
    let mut item = Message {
        topic: 1,
        body: [0; 32],
    };
    let level = unsafe { (*state.cast::<Receiver>()).level };
    item.body[..4].copy_from_slice(&level.to_le_bytes());
    unsafe {
        out.write(item);
    }
    1
}

/// # Safety
/// State and the borrowed message must be valid for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_receive_v1(
    state: *mut c_void,
    _sender: u32,
    item: *const Message,
) -> i32 {
    let msg = unsafe { &*item };
    if msg.topic == 1 {
        let mut bytes = [0; 4];
        bytes.copy_from_slice(&msg.body[..4]);
        unsafe {
            (*state.cast::<Receiver>()).received = Some(f32::from_le_bytes(bytes));
        }
    }
    0
}

/// # Safety
/// State and output must be valid for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_overlay_v1(
    state: *mut c_void,
    index: u32,
    out: *mut Overlay,
) -> i32 {
    if index != 0 {
        return 0;
    }
    let rx = unsafe { &*state.cast::<Receiver>() };
    let mut mark = Overlay {
        offset: rx.marker,
        width: 200,
        rgb: [0, 210, 240],
        label: [0; 32],
    };
    let text = match rx.received {
        Some(x) => format!("Peer {x:.2}"),
        None => "Carrier".into(),
    };
    let n = text.len().min(32);
    mark.label[..n].copy_from_slice(&text.as_bytes()[..n]);
    unsafe {
        out.write(mark);
    }
    1
}

/// # Safety
/// State belongs to this instance and out holds capacity floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_plot_v1(state: *mut c_void, out: *mut f32, capacity: u32) -> i32 {
    let rx = unsafe { &*state.cast::<Receiver>() };
    let n = rx.samples.len().min(capacity as usize);
    unsafe {
        std::ptr::copy_nonoverlapping(rx.samples.as_ptr(), out, n);
    }
    n as i32
}
/// # Safety
/// State belongs to this instance for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sdr_rs_marker_event_v1(
    state: *mut c_void,
    index: u32,
    offset: i32,
) -> i32 {
    let rx = unsafe { &mut *state.cast::<Receiver>() };
    if index != 0 || offset.unsigned_abs() > rx.rate / 2 {
        return 1;
    }
    rx.marker = offset;
    rx.step = std::f64::consts::TAU * f64::from(offset) / f64::from(rx.rate);
    0
}
