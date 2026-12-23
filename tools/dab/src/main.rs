//! One process per multiplex. Input cf32_le at 2.048 MS/s, output stereo f32_le at 48 kHz.
use num_complex::Complex32;
use std::io::{self, Read, Write};
fn main() -> io::Result<()> {
    let label = std::env::args().nth(1).unwrap_or_default();
    let mut receiver = dabradio::DabReceiver::new(2_048_000, 0., 0.).map_err(io::Error::other)?;
    if !label.is_empty() {
        receiver.select_service_label(&label);
    }
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut buf = vec![0; 8192 * 8];
    let mut samples = vec![Complex32::default(); 8192];
    loop {
        match input.read_exact(&mut buf) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        for (x, c) in samples.iter_mut().zip(buf.as_chunks::<8>().0) {
            *x = Complex32::new(
                f32::from_le_bytes(c[..4].try_into().unwrap()),
                f32::from_le_bytes(c[4..].try_into().unwrap()),
            );
        }
        let frame = receiver.process(&samples);
        if label.is_empty() && receiver.selected_service().is_none() {
            let sid = receiver
                .ensemble()
                .services
                .iter()
                .find(|s| s.coding.is_some())
                .map(|s| s.sid);
            if sid.is_some() {
                receiver.select_service(sid);
            }
        }
        if !frame.audio.is_empty() {
            output.write_all(
                &frame
                    .audio
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect::<Vec<_>>(),
            )?;
            output.flush()?;
        }
    }
}
