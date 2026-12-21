# Android adaptation for sdr-rs

This directory contains the Apache-2.0 source of [rtlsdr-nusb 0.3.1](https://github.com/bastibl/rtlsdr-nusb/tree/0ae3d6ef3e0d5178f0d8740d8b3714a39ac80ed6). See LICENSE and the original README. The package is private to this repository. Desktop builds still use the crates.io release.

The manifest omits examples, WebUSB and development metadata. Android cannot use nusb's desktop enumeration API. The edits to discovery.rs, device.rs and usb/mod.rs disable those entry points on Android and add DeviceBuilder::open_fd. The Android path accepts an owned descriptor, validates the actual USB IDs before configuration, and claims interface 0 without attempting a kernel-driver detach. The original tuner, initialization, sample conversion, streaming and cleanup logic is shared. Remove this fork when the published crate provides an Android descriptor entry point.

In `rx/queue.rs`, the default bulk transfer size is 128 KiB. Each full transfer holds 65,536 complex samples. This halves the time between full transfers to 64 ms at 1.024 MS/s or 32 ms at 2.048 MS/s, which feeds the Android playback queue more regularly.
