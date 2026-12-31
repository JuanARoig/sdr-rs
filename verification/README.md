# Lean verification of sdr-rs

[Flight27](Radio/Flight27.lean) checks aviation channel mapping, selected altitude, UAT climb and descent rates, gain decisions, overlap recovery, sampling indices, trail gaps, AM priority over FM and automatic squelch. The squelch proofs cover the threshold margin after a broadband rise, bounded release and recovery at steady levels. Rust checks 26,188 cases against Lean, including 560 squelch cases. Signal tests cover the FFT estimate, noise bursts and AM onset. Compiler checks cover the spectrum transform before median selection, noise scaling before threshold adjustment, group bandwidth, channel selection, AM filtering and map cache updates. Signal recovery, audio quality and processing speed are tested separately with [recordings and synthetic signals](../docs/v0.27.0.md#compare-two-builds).

[Decoders26](Radio/Decoders26.lean) checks bounds for aircraft positions, gain trials, ADS-B correction, UAT blocks, ACARS messages and SSTV images. It also covers SAME header voting, RDS timing, VOR identifiers, Meteor passbands and transmission selection. It bounds the recent position count by the number of targets and excludes missing, expired and future fixes. Rust checks 1,253 cases against Lean. Another 18 checks on compiler output cover frame handling, sample rates, image writes, RDS recovery and replay selection across desktop, Android and iPad. Use I/Q replay to test signal recovery and the audio tests to check delay.

[Receiver25](Radio/Receiver25.lean) covers the playback buffer limit, replay timing, iPad sample rates, repeated I/Q and history bounds. Rust checks 240 cases against Lean. The iPad compiler checks include testing for repeated samples before decoding.

The driver model covers exclusive ownership, wakeups and complete I/Q pairs. The [C++ check](../ipad/Tests/Transfers.cpp) compares the publication rule with [32,784 Lean cases](UsbTransfers.lean), including every length up to 8,194 bytes. The manifest tracks the iPad C++ sources. Lean does not verify the compiled DriverKit extension or measure hardware latency. Run `bash ipad/check.sh` on a Mac to test the USB interface with simulated transfers and build the app.

[Mobile](Radio/Mobile.lean) covers the v0.24.1 USB gain controller. Lean checks the overload thresholds, minimum window counts, gain bounds, fade recovery and exclusions for manual gain, digital AGC and direct sampling. Rust runs 868 new boundary cases against these models. Six compiler checks cover the order of USB reads, gain observation and decimation on desktop, Android and iPad. The threshold proofs start with quantized power and rail counts. They do not establish RF quality or verify register writes.

[Fidelity](Radio/Fidelity.lean) covers the v0.24.1 audio filters and desktop RTL-SDR playback. Lean checks history indices, the timing of noise estimates, monotone crossfades, voice suppression bounds and playback buffer limits. It bounds DC gain error and residual 19 kHz pilot response using fixed-point sums of the actual filter coefficients. Rust checks 762 cases against Lean and tests the floating-point filter separately.

For NFM and DSB, Lean checks the 16-fold change in power that starts a gain hold, the 150-window release time, the gain floor and the limits on each crossfade step. It also checks the NFM correction filter’s gain at DC and its half-sample first moment. Rust checks 405 cases against this gain model.

For NFM, USB and LSB, Lean checks the five consecutive 10 ms windows that trigger a hold on repeated peaks. For USB and LSB it also bounds the gain adjustment to 0.5% of the reference level and checks that the oscillator phase cancels the modeled filter delay. Rust checks 1,352 cases against these models. The receiver tests measure waveform accuracy and delay separately.

[Fidelity](Radio/Fidelity.lean) covers v0.24.0. Lean checks filter lengths, resampling indices and timing, frequency correction limits, squelch release, notch and overlap bounds, and ideal stereo reconstruction. It also checks gain limits, steady gain inside the tolerance band, DSB voice bandwidth and the CW averaging time relative to a Morse dot. For automatic noise reduction, Lean checks the 65% cap, the adjustment rate and the response to cleaner signals. It also checks the noise measurement indices, the broadcast FM background selection rule and the 40 to 60 Hz range of the stereo pilot filter. Rust checks 6,220 examples against these models, including all 4,026 pairs of valid strengths and rounded signal-to-noise ratios. The 30 compiler checks cover processing order on desktop, Android and iPad. Use the [receiver tests](../docs/v0.24.0.md#measuring-reception) to measure distortion, noise and stereo separation.

[Field](Radio/Field.lean) covers v0.23.0. Lean checks the bounds on squawk digits, compressed APRS values, altitude filters, replay delays, recording markers and scanner time bins. It also checks the warning thresholds and when a band touches the edge of the spectrum. The comparison exercises all 8,192 squawk fields and 1,257 other cases in Rust, plus 42 band edges in Swift. Compiler checks cover eight paths on desktop, Android and iPad. The models assume valid sample clocks. Surface position accuracy, audio quality and screen layout need separate tests.

[Tracking](Radio/Tracking.lean) covers v0.22.0. The models check position and velocity age, prediction limits, compass sectors, AIS channel pairing, DCS code bits and polarity, SAME areas, scan settling time and storage limits. Lean also checks that all 11 iPad menu choices have distinct titles and that a prediction segment cannot cross an accepted label in the integer coordinate model. Lean checks the minimum sample count and elapsed time for a traffic center, the distance cutoff for outliers, manual override and stability. The 2,182 Rust comparisons include 73 center decisions, 625 segment and label cases and both polarities for all 511 nonzero nine-bit values. Swift checks each menu title and value. The 17 new compiler checks cover dual AIS tuning, motion expiry, report buffering, sector assignment, filtered export and bookmark rate validation. The proofs do not establish RF sensitivity, floating-point precision, geographic accuracy or correct rendering.

[Signals](Radio/Signals.lean) covers v0.21.0. The proofs check replay bounds, gate transitions, scan exclusions, tuning limits, alert timing and decoder buffer indices. The comparison runs 271 cases against Rust. The 20 new compiler checks cover checksum handling, track limits, replay selection, scan line buffers, filtering and tuning locks. These checks cover the models and selected implementation paths. They cannot establish how reliably the decoders receive real broadcasts.

[Mobile](Radio/Mobile.lean) checks RadioText display bounds, gain limits, the USB retry interval and iPad I/Q alignment. The comparison runs 1,056 cases against Rust, including the v0.24.1 gain cases. Hardware recovery and reception still need device tests.

[ReceiverState](Radio/ReceiverState.lean) covers the v0.20.1 fixes and related state changes.

| Area | What the checks cover |
| --- | --- |
| Tuning lock | Local tuning edits leave the locked dial unchanged. Desktop and Android check the lock before bookmark recall. Swift checks availability by source, scan and reconnect state. |
| Adaptive scanning | An FFT peak cannot override a one-sweep exclusion. The comparison tests both scan directions and every combination of peaks on a three-channel grid. |
| I/Q recordings | A saved center and signed offset recover the original station. Swift reads the filename and Rust checks the passband, including stations below the center. |
| Replay | Pausing advances the delay up to the history limit. Resume retains a valid preview. Live clears it. |
| Split WAV | Part limits apply to whole frames. A failed rotation accepts no frames. The comparison opens small WAV files and forces filename collisions. |
| USB recovery | Retry limits, cancellation, first successful read, foreground checks and deadlines. Swift tests the retry state with a simulated clock. |
| Squelch and calibration | Smoothing and threshold bounds in millidecibels, signed ppm rounding and the correction limit. The Rust comparison checks the floating-point noise estimate within 0.001 dB on synthetic spectra. |

The models assume complete frames and valid inputs where stated. They do not establish filesystem durability, USB timing, RF quality or the accuracy of a measured carrier.

[ReceiverTools](Radio/ReceiverTools.lean) covers I/Q preview bounds, whole-frame WAV limits, manual and automatic squelch selection, carrier hold times, slow reads and bounded retries. The Rust comparison checks 356 examples. It does not measure signal quality or prove device behavior.

[Listening](Radio/Listening.lean) covers rewind limits, clip endpoints, pre-roll, scanner frequency matching, trigger recording status, quiet intervals, RDS alternative frequencies, Morse symbol indices, reconnect delays, Doppler bounds, channel offsets and recording clocks. The comparison checks 656 cases against Rust. Compiler checks cover the order of validation and use in scan logging, bookmark creation, trigger filenames, SigMF loading, WAV export, audio replay, portable settings and Meteor conversion. The proofs do not cover RF performance, codec output, satellite position accuracy or external programs.

The optional recording tests use local files. With the [desktop decoders](../docs/v0.19.0.md#desktop-decoders) on your PATH, set the following environment variables before running each test.

- Set `SDR_RS_DAB_TEST` to a Mode I multiplex I/Q WAV with at least 12 seconds of active audio. Optionally set `SDR_RS_DAB_LABEL` to a service name. Run `cargo test --locked --release --test io -- --ignored --exact dab_service_audio`.
- Set `SDR_RS_KGSTV_TEST` to a KG-STV audio WAV and `SDR_RS_METEOR_TEST` to a 72 kBd NRZ-M soft symbol file. Run `cargo test --locked --release --lib reconstruct_both_formats -- --ignored`.

[History](Radio/History.lean) models replay retention, job timing and conflicts, WAV splitting, notification commands, tuning bounds and protection of active recordings. The Rust comparison checks replay lengths, timing decisions and command decoding. Android lifecycle and Swift file operations need separate tests.

[Delivery](Radio/Delivery.lean) covers receiver rate choices, recording dependencies, draft edits, menu permutations, capacity and sample clocks. The comparison runs 20 rate selections and 2,312 recording decisions against the Rust functions. GUI event tests and an opt-in SDR++ integration test cover the interface and live routing separately.

[Import state](Radio/ImportState.lean) models disabled receivers, spectrum-only imports and panel state after a removal.

[Workspace](Radio/Workspace.lean) checks sidebar limits, panel reordering, tuning offsets, display bounds, FM and RAW rates, scanner thresholds, stale returns, gain steps and plugin limits. The generator reads the maximum bandwidth for each mode from Rust. These proofs cover the integer models. Rust tests exercise signal processing and the interface.

[Gestures](Radio/Gestures.lean) models input ownership, absolute tuning steps, a fixed drag origin, unchanged settings and the scanner threshold range. Rust tests drive the application with pointer and keyboard events. The models do not verify the window system.

[Contributor guide](../CONTRIBUTING.md)

The checked snapshot covers all 93 first-party Rust files in `src/`, `tests/`, `examples/` and `tools/dab/src/` at the control-flow level. The manifest also tracks the Android USB activity, the native adapter sources, the pinned driver build script and 18 Rust files in the vendored driver. Driver exports include the macOS and Android libraries, excluding driver test-only code and branches specific to other platforms. The project also includes functional proofs of selected integer algorithms and six compiler-derived lookup tables. The rest of this page distinguishes the evidence for each claim.

[Panels](Radio/Panels.lean) models channel edge selection, panning at the edge of the display and the receiver's stopped state after a rig client disconnects. It also covers waterfall indexing, HRPT image offsets, device selection, output changes, RAW bandwidth, mono mixing, bridge buffering, decoder plots and plugin controls. The compiler checks cover operation order separately. The Rust tests exercise pointer gestures and socket connections.

## Reproduce the checks

Install Lean 4.33.1 with Lake and Python 3.11 or later. The proofs use the bundled standard library. From the repository root, run

```sh
bash verification/check.sh
```

This checks the input manifest, builds the proof library, runs the [axiom audit](Audit.lean) and replays the compiled modules with LeanChecker. The audit rejects additional axioms, including proof holes and axioms introduced by native evaluation. Its allowlist consists of `propext`, `Classical.choice` and `Quot.sound`. The audit counts generated lemmas as well as named theorems.

GitHub Actions runs the full proof check before building any platform. The check uses the committed compiler snapshot and requires no Rust compiler or device. The workflow also runs the following comparison with Rust and a C++17 compiler installed.

```sh
bash verification/compare.sh
```

[Gestures.lean](Radio/Gestures.lean) checks the iPad filter limits, default widths and edge adjustments. Swift and Rust check 112 shared cases across all eight modes.

[Vectors.lean](Vectors.lean) generates 61,210 cases. [Rust](../src/ipad.rs) checks 61,045 and [Swift](../ipad/Tests/LibraryTests.swift) checks 331, including the 112 filter cases and 54 shared I/Q cases. The script runs Swift locally when available. GitHub Actions passes the same cases to the required iPad build. The comparisons check specific examples. They do not prove that the implementations match Lean on every input.

### Regenerate the compiler data

The original export used rustc 1.100.1 on Apple silicon with Xcode and the `aarch64-linux-android` and `aarch64-apple-ios` targets installed. Select Xcode with `DEVELOPER_DIR` if the command line tools are active. Install the receiver's build dependencies. Set `ANDROID_NDK_HOME` to the NDK r28c installation so the bundled Zstandard C sources use the Android compiler. With the matching Rust toolchain active, run

```sh
rustup target add aarch64-linux-android aarch64-apple-ios
cargo fetch --locked
cargo fetch --locked --manifest-path tools/dab/Cargo.toml
bash verification/check.sh --regenerate
git diff -- verification
```

Regeneration checks [Bindings](Radio/Bindings.lean), the [module list](Radio.lean), [Graphs](Radio/Graphs.lean), [Guards](Radio/Guards.lean), [Tables](Radio/Tables.lean) and their indexes. It replaces generated files and [inputs.json](inputs.json) after the proofs and Rust comparisons pass. Review the diffs **and** the hand-written models before accepting a new snapshot. A fingerprint detects source drift. Updating it does not prove semantic equivalence. The offline [export script](tools/mir.sh) uses `DOCS_RS=1` for the all-features library export, so that step needs no working SoapySDR device or linked driver. Temporary MIR files are removed after the run.

## What the compiler data establishes

The [extractor](tools/extract.py) reads Rust MIR for the desktop all-features, default, core, iPadOS and Android libraries, the macOS and Android USB driver libraries, both CLI configurations, all three Rust example plugins, the receiver benchmark, the DAB helper, the unit tests and both integration test binaries. [inventory.tsv](inventory.tsv) lists each body, its block and edge counts, and its graph identifier. Bodies that differ only in names or statements share a graph. The same function may appear in several configurations.

* [Flow](Radio/Flow.lean) checks the entry block, every local edge destination, and the separation of normal and cleanup code. Its induction proof shows that no finite continuation after an in-function unwind edge can reach a normal return in that function. A panic can still happen.
* The [operation-order certificates](guard-sites.json) show that every path from entry to a marked operation passes a specified site. Examples include settings validation before receiver setup, a VFO lookup before writing tuning fields, a packet length comparison before buffer resizing, exclusive file creation before WAV writer construction, and requesting a stop before joining the worker. Android gates also check reply decoding before taking ownership of a descriptor, USB identity validation before building a descriptor, stream acquisition before startup and the repetition check before returning a successful read. Two further gates check that the callback fills its output with silence before attempting a queue pop and the receiver writes the chosen audio stream to the recorder before sending speaker frames. The v0.3.0 additions cover configuration construction before live driver updates on both platforms, scan validation before scanner construction, a channel level read before scan observation, and a capacity check before WAV encoding. The nine v0.4.0 checks cover FFT readiness and passband calculation before search and skipping, list validation before file creation, bounded reading before list import, an empty-block check before TCP enqueueing, encoding before sending a remote action, packet reception before decompression, a widget count check before insertion and a recording gain comparison before WAV creation. This proves ordering, without asserting that a check succeeds or an external call behaves correctly.
* The extractor recognizes a restricted discriminant-switch grammar for mode bandwidth, noise reduction strength, I/Q width, WAV bit depth, software pacing and tuner capability. It compares all six library and unit-test exports. [Interface](Radio/Interface.lean) exhausts the resulting enums and checks the bounds of the embedded palette and band plan tables.

[Bindings](Radio/Bindings.lean) checks the iPad mode order, bandwidths, spectrum size and span against Rust, along with the tuning offset and noise reduction bounds. The source parsers, MIR parser, site identification and table translation are trusted. The exporter rejects missing blocks, unfamiliar terminators and missing marked sites. Rust's human-readable MIR may change between compiler versions. The checks do not establish compiler correctness, lexical coverage of uncompiled configurations, or equivalence with optimized machine code.

## Recording, tuning and profile imports in v0.13.1

[Consistency](Radio/Consistency.lean) models a two-output recorder. If either requested open fails, both active writers stay unchanged. The proofs cover retrying, keeping an existing writer and stopping. The model assumes the result of an open and does not model filesystem write or finalization errors.

Other proofs cover the interval between valid scan endpoints, sideband display offsets, narrow CW widths, I/Q capture centers, saved SpyServer settings and padded server keys. The [regression tests](../tests/io/regression.rs) exercise the Rust code with temporary files, generated profiles and a running demo receiver. The compiler checks include recorder validation before commit, scanner limits before range checks, and sample-rate validation before accepting an imported profile.

## iPadOS in v0.13.0

[Ipad](Radio/Ipad.lean) adds 18 theorems for the RTLBridge byte counters and WFM tuning. The model bounds both parts of a split read, keeps I/Q pairs aligned, rejects overwritten reads and keeps the tuned channel inside the capture band. It assumes an even consumer cursor and a two-MiB ring.

The arm64 iPadOS export includes the Rust interface used by SwiftUI and the receiver worker. Its 15 operation-order checks cover setup, tuning, gain, allocating space for a copy, checking producer progress before publishing consumption and decoding pairs. The snapshot tracks the Swift, C, project and entitlement files. Lean does not verify them, the external driver, USB hardware, concurrent memory access or audible output. See [iPad testing](../ipad/README.md).

## Additions for v0.12.0

[Parity](Radio/Parity.lean) adds 27 theorems about the SDR++ volume curve, recording mute, rigctl pass ownership, decoder indices, packet sizes, plugin message limits, diagnostic buffers, speaker rates and driver choices.

The [operation-order checks](guard-sites.json) include 16 new certificates. They cover stream validation before opening sockets, plugin results before queueing messages or markers, UTF-8 decoding before checking characters, filename length before expansion, symbol phase selection before sampling and bounds before RFNM indexing.

The volume proof uses integer ratios. Rust tests cover conversion to decibels and muted WAV samples. The proofs do not establish floating-point precision, plugin behavior, hardware support or signal quality.

## Additions for v0.11.0

[Tuning](Radio/Tuning.lean) models the full channel bandwidth, including the single-sideband carrier gap. A successful selection displays the requested frequency and keeps both edges inside the capture. Rejection preserves the previous tuning.

[Operation](Radio/Operation.lean) adds 28 theorems. They cover the 99.9 MHz tuning example, digit editing, panning, VFO selection, imported FM and recorder settings, stereo input rates, recorder numbering, stream routing and bounds on video and GPS data.

The 24 new [operation-order checks](guard-sites.json) cover tuning, bookmarks, keyboard input, audio capture, SDR++ return streams, Falcon 9 decoding and SDRplay discovery. These checks and models leave hardware behavior, external players and signal quality to integration tests.

## Additions for v0.10.0

[Reception](Radio/Reception.lean) adds 32 theorems. The importer models cover channel selection, LimeSDR gain and bandwidth presets. They check the bounds for manual bandwidths and show that automatic selection covers the requested rate up to the hardware limit. The extractor reads the SDRplay bandwidths, the bridge frame limit and the DAB transform and prefix lengths from Rust.

Other proofs cover tuning increments, SpyServer gain and decimation, ADC rates, independent rig controls, plugin replacement, bookmark selection and stale return frames. The decoder proofs check frame sizes and index bounds for DAB, HRPT, Falcon 9, RyFi and KG-STV, and the sampling period for VOR.

The 34 new [operation-order checks](guard-sites.json) cover the desktop and Android exports. They include file checks before opening an SDDC receiver, validation before bookmark export, return stream bounds and a CRC calculation before accepting a DAB block.

These checks cover specific models and compiled control flow. They do not prove floating-point demodulation, signal quality, hardware behavior or the C++ adapters. The receiver tests use generated signals, recorded I/Q and simulated devices.

## Additions for v0.9.0

[Live](Radio/Live.lean) proves bounds on the waterfall history, ring indices, module frames, plugin buffers and controls. It checks all 50 CTCSS tones against both import formats, models the tone gate, and checks that a rigctl reservation blocks local access to that recorder. It also covers tuner and channel selection, gain modes, packet lengths, symbol counts and elapsed audio time.

The new [operation-order checks](guard-sites.json) cover live recorder and decoder controls, SDR++ format changes, RTL-TCP gain indices, native driver setup and the plugin interfaces. For example, the source plugin must pass through separate checks for a negative count and a count above buffer capacity before the host slices the returned samples.

The manifest tracks the optional C++ adapter and artwork. The proofs cover the Rust models and extracted control flow. They do not establish the behavior of external libraries, graphics drivers, radio hardware or speaker playback.

## Additions for v0.8.0

[Controls](Radio/Controls.lean) adds 24 theorems. The extractor reads the Airspy and HydraSDR gain mode constants and the six SDRplay low IF presets from Rust. The proofs check the mode numbers, independent AGC choices, preset indexing, ADC rates and output rates.

The models also cover profile restoration with bias power off, plugin consent, independent VFO indices, stream changes and failures, recorder selection, speaker sample counts and the number of bookmarks preserved by a move.

The 25 new [operation-order checks](guard-sites.json) cover the importer, receiver profiles, IF and AGC settings, SoapySDR, plugin selection, VFOs, stream replacement, rig control, output rates and bookmark copies. For example, the receiver checks the replacement stream against the current tuning before inserting it into the active stream map. The loopback tests exercise the Rust implementation. The models do not establish vendor driver behavior, GUI behavior or live playback quality.

## Additions for v0.7.0

[Channels](Radio/Channels.lean) adds 29 theorems. The extractor reads the driver names and rates, the bounds, steps and defaults of byte-valued receiver controls, the Pluto sample count and the interlaced picture width.

* The channel model checks one-based indexing for arbitrary channel counts. Removing a channel preserves the order and distinctness of surviving routes. Each network stream has an independent resampling clock.
* The control model checks range and step alignment, including the conversion from a remote selection index. High impedance requires bias power off.
* Buffer proofs cover stereo frame indexing, the Pluto read loop, KCSDR and HTRA sample counts, and interleaved video rows. The Meteor model checks phase wrapping in integer degrees.
* The bookmark model gives the canonical file priority, including when it is malformed. The Rust tests exercise both filenames and an invalid file.

The 25 additional operation-order checks cover channel routing, plugin calls, bookmark lookup, remote controls, resource limits and receiver reads. Desktop and Android exports both cover the Pluto read checks and bookmark fallback.

The functional proofs apply to the stated models. They do not establish equivalence to the entire Rust application, validate foreign libraries and C++ adapters, or establish RF reception, phase lock or audio quality on a device.

## Additions for v0.6.0

[Upgrade](Radio/Upgrade.lean) adds 29 theorems. The extractor reads the Rust USB family mapping, Java device IDs and waterfall dimensions. The proofs cover the advertised device sets, packet and callback indices, remote source selection, whole-frame UDP packing, audio resampling counts, tuning permissions, mode recall, filter width, display indices, Meteor rotation, M17 frame numbers, instance IDs and plugin buffer bounds.

Fourteen more operation-order checks cover the Android driver route, device and audio setup, the network parsers, UDP packet bounds, remote source lookup, plugin startup, mode recall and Meteor symbol correction. The extractor checks MIR for the example plugin. The bridge in `drivers/rfnm.cpp`, the Android C wrapper and external SDKs are outside the Rust control-flow proofs. Device IDs alone cannot distinguish an Airspy from a legacy HydraSDR with the same ID.

## Additions for v0.5.0

[Release](Radio/Release.lean) adds 35 named theorems. The driver rates, pager speeds, Meteor symbol rates and pager sync and idle words come from Rust. The startup model includes the opt-in features that can suppress automatic demo playback.

| Area | Property checked |
| --- | --- |
| Drivers and plugins | Default rates are in the receiver's range. HackRF pairs stay within the reported byte count. Chained transformations preserve execution order, with bounded interleaved buffers. |
| Decoders | Pager clocks, slot addressing, field offsets, soft-symbol pairs, M17 link segments and voice queue bounds. An accepted voice header requires all four modeled conditions. |
| Rig control and input | A fixed IF is independent of the displayed dial. Checked offsets are reversible in range. Remote VFO numbering stays in bounds. Each half-band stage starting on the second tick divides the count by two, rounding down. |
| Channel export | The selected band fits within the capture. For the rational resampling stage, the integer clock produces the floor of the rate ratio times the input count. |
| Controls and import | Audio cutoffs, complete text selection, tuning arithmetic, menu moves, chart height, profile size and mode lookup. |
| Integrations | PortAudio frame sizes and IPC packet lengths fit their integer fields under the stated bounds. |

[Tuning](Radio/Tuning.lean) proves that redrawing the offset control at any sequence of rates preserves the station when the user leaves the offset unchanged. An explicit change stays within half the effective rate. The model also checks the 99.9 MHz Pixel example and the boundary for silencing out-of-band channels. Six desktop and Android checks verify that the controls request deferred text updates before rendering and the channel checks its offset before mixing. Rust tests exercise the actual widgets and audio behavior.

Sixteen other new operation-order checks include the SDRplay version check before enumerating devices, path checks before loading native libraries, the selected decoder channel lookup before setup, filtering before demodulation, rate and offset checks before conversion and bounded profile reading before JSON parsing. The [index proofs](Radio/Index.lean) check the size and every bit of the exporter's proposed lookup tables. They establish the original graph and site predicates using a faster lookup for large functions.

The models do not prove RF performance, interoperability with every SDR++ profile, foreign library behavior, device ABI compatibility, audio quality or the contents of third-party plugins. The vendor and decoder integrations still need real-world tests.

## Additions for v0.4.0

[Expansion](Radio/Expansion.lean) adds 33 named theorems. The extractor reads the mode order for SDR++ bookmarks, the nominal R82xx gain steps, the offered remote rates and the limits for FFT size, RDS timing, network queues, action lengths, controls and compressed packets directly from Rust source. The updated startup model also includes both TCP endpoints.

| Area | Property checked |
| --- | --- |
| RDS | The group guard suppresses adjacent phases of one group and permits the next group under the 104-bit timing model. Other proofs cover age, PTY and PTYN indexing and base-26 call letters. |
| Frequencies and scanning | Every mode round-trips through the exported mode table. Selection remains in bounds during list restoration and import. Reverse scanning wraps to the last aligned channel. A continued FFT search consumes a positive part of its finite bin budget. |
| Display and filtering | Ring offsets, display sampling and waterfall skipping stay in bounds. The modeled AGC fraction is bounded. The filter history covers the delayed center sample and the blend weights sum to 100. |
| USB and gain | Android selection fits a signed index under the device count bound. Every nominal step maps to the intended LNA and mixer settings in the integer model. |
| Network | Complete TCP blocks preserve frame alignment across drops. The proofs cover queue capacity, sample rate choices, menu lengths and the number of pairs in an accepted decompressed payload. |
| Recording | Clock fields are bounded. The dial calculation agrees with unsaturated arithmetic for representable inputs. The character predicate excludes path separators and unexpanded fields. |

These results assume the stated input and timing bounds. They do not prove a Zstandard implementation, station identification in noise, gain calibration, the JSON parser, filesystem behavior or end-to-end network delivery.

## What the mathematical models establish

| Code | Model and properties |
| --- | --- |
| DSP, audio callbacks and engine | [Clock](Radio/Clock.lean) proves termination of the repeated-subtraction schedule for positive rates, exact sample counts, phase bounds and independence from input splits at a fixed rate. [Mixer](Radio/Mixer.lean) proves the two-stage count and the one-frame pending bound, including nonzero starting phase. |
| v0.3.0 controls | [Receiver](Radio/Receiver.lean) proves bounded scan steps and wraparound, dwell arithmetic, tuner return, oscillator offset cancellation before quantization, digital AGC bit selection, and isolation of the bias GPIO bit for all byte values. |
| Noise filtering and tone squelch | [Receiver](Radio/Receiver.lean) checks blanker recovery, normalized integer weights for the symmetric IF filter, half-second window size, tone spacing and Nyquist bounds on the extracted 50-tone table, and the selected-tone gate given a detector decision. |
| Recording and routing | [Receiver](Radio/Receiver.lean) checks channel isolation in an integer routing model, one-based VFO bounds, WAV widths and size headroom, and the exact silence tail across block splits. The tail proof assumes a fixed sequence of below-threshold frames. |
| Speaker playback | [Playback](Radio/Playback.lean) checks the Android reserve and capacity, callback frame accounting for a fixed supply, the startup gate and draining short clips. It proves the 1% step limit and phase arithmetic bounds for any rounded correction and counts enqueue attempts across blocks with varying rates. |
| DSP, FFT and scope | [Dsp](Radio/Dsp.lean) checks the half-band taps, mirrored history, cursor arithmetic, frequency-bin rotation, stereo recombination over integers and output channel indexing. |
| Engine, rig control, CLI, GUI and Android entry | [Tuning](Radio/Tuning.lean) and [Interface](Radio/Interface.lean) check frequency selection, integer casts, VFO selection, read lengths, command buffering, automatic startup conditions, waterfall row wrapping and mesh indices. The Android entry is also covered by a launch-order certificate. |
| File, network, receiver and recording paths | [Wire](Radio/Wire.lean) covers aligned I/Q cursors, packet and RIFF sizes, UDP chunks, SpyServer fields and signed 24-bit conversion, and byte-order round trips. |
| Android USB | [Usb](Radio/Usb.lean) models descriptor decoding, supported device IDs, permission polling, cancellation, timeout, one-time handoff and exact repeated-buffer detection. The extractor reads the Java status codes and device IDs and the Rust sample period into [Tables](Radio/Tables.lean). |
| RDS | [Rds](Radio/Rds.lean) proves that a 16-bit payload with any 10-bit offset round-trips through the modeled block check and verifies text offsets, group shifts and clock bounds. |

The arithmetic proofs use explicit hypotheses such as a positive sample rate, a valid starting phase, a supported decimation factor or an aligned input buffer. The Rust code's correspondence to these models is manually reviewed. The proofs do not cover floating-point error, actual filter response, audio queue delivery, synchronization between threads, rendering, Java execution, JNI reference validity, OS calls, driver semantics or hardware behavior. The permission model assumes the OS reports the current device and grant correctly. The sample check handles a single read containing two or more exact 1,880-sample periods. It cannot establish general signal freshness. Run the Rust test suites and device checks separately.

## Regression found during verification

At 1,024,000 input samples per second, the old mixer could emit zero or one frame for 22 input samples depending on VFO order. The old floor-based decimation formulas remain in [Clock](Radio/Clock.lean) as a counterexample. The current mixer computes the due count independently of channel order and defers a frame computed early. The corrected model and both of these commands give one frame.

```sh
cargo run --locked --release -- --seconds 0.000021484375 --mode nfm --vfo wfm:0
cargo run --locked --release -- --seconds 0.000021484375 --mode wfm --vfo nfm:0
```

The Rust regressions exercise both orders, every mode across seven rates, zero-length and uneven input blocks, and channels joining or retuning mid-stream.
