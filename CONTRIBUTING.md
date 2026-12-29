# Contributing to Lean verification

Run these commands from the repository root. Use Python 3.11 or later and [Lean 4.33.1](verification/lean-toolchain) with Lake. Updates and comparisons also need Rust, Cargo and a C++17 compiler.

## Check a clean checkout

```sh
bash verification/check.sh
bash verification/compare.sh
```

The first command checks the saved inputs, builds the proofs, audits axioms and replays each module. The second compares Lean results with Rust and the iPad USB transfer check in C++. GitHub Actions runs both before the platform builds.

## Change a proof

Edit a proof in [verification/Radio](verification/Radio) or add a new `.lean` file there. The update command imports new modules automatically. It generates `Bindings.lean`, `Graphs.lean`, `Guards.lean` and `Tables.lean`. Leave those files to the generator.

For example, [Consistency.lean](verification/Radio/Consistency.lean) uses the minimum bandwidth from Rust to prove that only CW accepts a bandwidth below 100 Hz.

To check just that module while editing, run

```sh
(cd verification && lake build Radio.Consistency)
```

## Update after editing Lean or Rust

```sh
bash verification/check.sh --update
git status --short
git diff -- verification
```

Proof-only changes reuse the saved compiler data. Rust changes trigger a fresh export and need the [Xcode and Android NDK setup](verification/README.md#regenerate-the-compiler-data). Use `--regenerate` in place of `--update` to force a full export.

If a check fails, fix the source, proof or generator and rerun `--update`. The audit rejects `sorry`. The script replaces generated files only after the proofs and Rust comparisons pass.

If Rust behavior changes, review the corresponding Lean model and add a regression test. Commit your changes together with any new modules, generated files and the updated [input manifest](verification/inputs.json).
