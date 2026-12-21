# Lean verification of sdr-rs

The checked snapshot covers all 17 first-party Rust files in `src/` and `tests/` at the control-flow level. It also contains functional proofs of selected integer algorithms and four lookup tables. The rest of this page distinguishes the evidence for each claim.

## Reproduce the checks

Install Lean 4.33.1 with Lake and Python 3.11 or later. The proofs use the bundled standard library. From the repository root, run

```sh
bash verification/check.sh
```

This checks the input manifest, builds the proof library, runs the [axiom audit](Audit.lean) and replays the compiled modules with LeanChecker. The audit rejects additional axioms, including proof holes and axioms introduced by native evaluation. Its allowlist consists of `propext`, `Classical.choice` and `Quot.sound`. The 355 explicitly named theorems include 254 graph certificates and 14 checks of operation order. The audit also traverses compiler-generated lemmas, so it reports a larger number.

The normal check reads the committed snapshot and needs no Rust compiler or device. The Ubuntu CI job checks the source and certificate fingerprints. Run the full command above when reviewing any proof changes.

### Regenerate the compiler data

The original export used rustc 1.100.1 on Apple silicon with the `aarch64-linux-android` target installed. Install the receiver's build dependencies. With the matching Rust toolchain active, run

```sh
rustup target add aarch64-linux-android
cargo fetch --locked
bash verification/check.sh --regenerate
git diff -- verification
```

Regeneration writes [Graphs](Radio/Graphs.lean), [Guards](Radio/Guards.lean), [Tables](Radio/Tables.lean) and their indexes, then updates [inputs.json](inputs.json) after successful proof checking. Review the diffs **and** the hand-written models before accepting a new snapshot. A fingerprint detects source drift. Updating it does not prove semantic equivalence. The offline [export script](tools/mir.sh) uses `DOCS_RS=1` for the all-features library export, so that step needs no working SoapySDR device or linked driver. Its text MIR files stay under the ignored `logs/` directory.

## What the compiler data establishes

The [extractor](tools/extract.py) reads Rust MIR for the desktop all-features, default, core and Android libraries, both CLI configurations, the unit tests and both integration test binaries. These nine exports contain 2,614 bodies with 42,600 basic blocks. Those counts include repeated configurations, closures, promoted constants and compiler-generated bodies. [inventory.tsv](inventory.tsv) maps each body to one of 254 distinct graphs after names and statements are erased.

* [Flow](Radio/Flow.lean) checks the entry block, every local edge destination, and the separation of normal and cleanup code. Its induction proof shows that no finite continuation after an in-function unwind edge can reach a normal return in that function. A panic can still happen.
* The [14 operation-order certificates](guard-sites.json) show that every path from entry to a marked operation passes a specified site. Examples include settings validation before receiver setup, a VFO lookup before writing tuning fields, a packet length comparison before buffer resizing, exclusive file creation before WAV writer construction, and requesting a stop before joining the worker. This proves ordering, without asserting that a check succeeds or an external call behaves correctly.
* The extractor recognizes a restricted discriminant-switch grammar for mode bandwidth, I/Q width, software pacing and tuner capability. It compares all five library and unit-test exports. [Interface](Radio/Interface.lean) exhausts the resulting enums and checks the bounds of the embedded palette and band plan tables.

The textual MIR parser, site identification and table translation are trusted. The exporter rejects missing blocks, unfamiliar terminators and missing marked sites. Rust's human-readable MIR may change between compiler versions. The checks do not establish compiler correctness, lexical coverage of uncompiled configurations, or equivalence with optimized machine code.

## What the mathematical models establish

| Code | Model and properties |
| --- | --- |
| DSP, audio callbacks and engine | [Clock](Radio/Clock.lean) proves termination of the repeated-subtraction schedule for positive rates, exact sample counts, phase bounds and independence from input splits. [Mixer](Radio/Mixer.lean) proves the two-stage count and the one-frame pending bound, including nonzero starting phase. |
| DSP, FFT and scope | [Dsp](Radio/Dsp.lean) checks the half-band taps, mirrored history, cursor arithmetic, frequency-bin rotation, stereo recombination over integers and output channel indexing. |
| Engine, rig control, CLI, GUI and Android entry | [Tuning](Radio/Tuning.lean) and [Interface](Radio/Interface.lean) check frequency selection, integer casts, VFO selection, read lengths, command buffering, automatic startup conditions, waterfall row wrapping and mesh indices. The Android entry is also covered by a launch-order certificate. |
| File, network, receiver and recording paths | [Wire](Radio/Wire.lean) covers aligned I/Q cursors, packet and RIFF sizes, UDP chunks, SpyServer fields and signed 24-bit conversion, and byte-order round trips. |
| RDS | [Rds](Radio/Rds.lean) proves that a 16-bit payload with any 10-bit offset round-trips through the modeled block check and verifies text offsets, group shifts and clock bounds. |

The arithmetic proofs use explicit hypotheses such as a positive sample rate, a valid starting phase, a supported decimation factor or an aligned input buffer. The Rust code's correspondence to these models is manually reviewed. The proofs do not cover floating-point error, actual filter response, audio queue delivery, synchronization between threads, rendering, OS calls, third-party libraries or hardware behavior. Run the Rust test suites and device checks separately.

## Regression found during verification

At 1,024,000 input samples per second, the old mixer could emit zero or one frame for 22 input samples depending on VFO order. The old floor-based decimation formulas remain in [Clock](Radio/Clock.lean) as a counterexample. The current mixer computes the due count independently of channel order and defers a frame computed early. The corrected model and both of these commands give one frame.

```sh
cargo run --locked --release -- --seconds 0.000021484375 --mode nfm --vfo wfm:0
cargo run --locked --release -- --seconds 0.000021484375 --mode wfm --vfo nfm:0
```

The Rust regressions exercise both orders, every mode across seven rates, zero-length and uneven input blocks, and channels joining or retuning mid-stream.
