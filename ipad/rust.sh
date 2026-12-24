#!/bin/bash
set -euo pipefail
cd "$SRCROOT/.."
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
# A local rustup installation may be used for an isolated checkout.
if [[ -x "$PWD/.build/cargo/bin/rustup" && -d "$PWD/.build/rustup" ]]; then
    export CARGO_HOME="$PWD/.build/cargo" RUSTUP_HOME="$PWD/.build/rustup"
    export PATH="$CARGO_HOME/bin:$PATH"
fi
case "$PLATFORM_NAME" in
  iphoneos) triple=aarch64-apple-ios ;;
  iphonesimulator) triple=aarch64-apple-ios-sim ;;
  *) echo "Unsupported SDK $PLATFORM_NAME" >&2; exit 1 ;;
esac
# Host proc macros and build scripts must use the host SDK.
unset SDKROOT CFLAGS CXXFLAGS CPPFLAGS LDFLAGS CC CXX LD AR
export PATH="$(dirname "$(xcrun --find clang)"):$PATH"
export LIBCLANG_PATH="$DEVELOPER_DIR/Toolchains/XcodeDefault.xctoolchain/usr/lib"
export CARGO_TARGET_DIR="$PWD/target"
. tools/release-paths.sh
cargo rustc --locked --release --lib --crate-type staticlib --target "$triple" --no-default-features --features audio
mkdir -p "$BUILT_PRODUCTS_DIR"
cp "$CARGO_TARGET_DIR/$triple/release/libsdr_rs.a" "$BUILT_PRODUCTS_DIR/libsdr_rs.a"
