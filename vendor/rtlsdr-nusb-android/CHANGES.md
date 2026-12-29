# Shared USB driver for sdr-rs

This directory contains the Apache-2.0 source of [rtlsdr-nusb 0.3.1](https://github.com/bastibl/rtlsdr-nusb/tree/0ae3d6ef3e0d5178f0d8740d8b3714a39ac80ed6). See LICENSE and the original README. The package is private to this repository. Starting with sdr-rs v0.3.0, Android and desktop targets share this package. The original directory and package name are retained.

The manifest omits examples, WebUSB and development metadata. Android cannot use nusb's desktop enumeration API. The edits to discovery.rs, device.rs and usb/mod.rs disable those entry points on Android and add DeviceBuilder::open_fd. The Android path accepts an owned descriptor, validates the actual USB IDs before configuration, and claims interface 0 without attempting a kernel-driver detach. The original discovery API remains available on desktop.

In v0.3.0, `config.rs` and `device.rs` expose independent digital AGC and offset tuning. In `rtl2832u.rs` the digital AGC control selects register 0x19 on page 0 independently of tuner gain in both direct and tuner modes. In tuner mode `tuners/mod.rs` accepts an intermediate frequency that the driver can shift by 125 kHz while adjusting the oscillator by the same amount. The RF frequency still selects the front-end filters. The fake transport checks register writes, both ADC paths, tuner return and bias shutdown. Run `cargo test --locked --release -p rtlsdr-nusb-android --lib` at the receiver root.

In sdr-rs v0.24.1, `protocol.rs` and `rx/queue.rs` keep 1 MiB of receive buffers. Desktop uses 32 transfers of 32 KiB each, delivering 16,384 complex samples every 16 ms at 1.024 MS/s. Android keeps eight 128 KiB transfers, each holding 65,536 complex samples.

For sdr-rs v0.4.0, `tuners/mod.rs` converts a requested gain to integer tenths of a dB before splitting it into LNA and mixer steps. This avoids floating-point subtraction shifting a setting at a nominal boundary. The regression covers each 2.3 dB offset above a 3.5 dB step.

In sdr-rs v0.24.1, a live gain-only change writes the tuner gain registers through the I2C repeater. Retuning, reapplying an identical configuration for recovery and recovering after an error still use the full configuration sequence.
