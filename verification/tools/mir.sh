#!/bin/bash
set -euo pipefail
D=$(cd "$(dirname "$0")"/.. && pwd)
cd "${1:?pass receiver root}"
export CARGO_NET_OFFLINE=true
if [[ -n ${ANDROID_NDK_HOME:-} ]]; then
    host=linux-x86_64
    if [[ $(uname) == Darwin ]]; then host=darwin-x86_64; fi
    llvm="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$host/bin"
    export CC_aarch64_linux_android="$llvm/aarch64-linux-android28-clang" AR_aarch64_linux_android="$llvm/llvm-ar"
fi
mkdir -p "$D/logs"
function extract_mir {
    local name=$1
    shift
    cargo rustc --offline --locked --release "$@" -- -Copt-level=0 -Coverflow-checks=yes --emit="mir=$D/logs/$name.mir"
}
DOCS_RS=1 extract_mir desktop --lib --crate-type rlib --all-features
extract_mir default --lib --crate-type rlib
extract_mir cli --bin sdr-rs
extract_mir headless --bin sdr-rs --no-default-features
extract_mir dsp --test dsp
extract_mir fidelity --example fidelity
extract_mir io --test io
extract_mir plugin --example attenuate
extract_mir audio_plugin --example channel_gain
extract_mir receiver_plugin --example receiver
extract_mir core --lib --crate-type rlib --no-default-features
extract_mir android --lib --crate-type rlib --target aarch64-linux-android
(
    export DEVELOPER_DIR="${DEVELOPER_DIR:-$(xcode-select -p)}"
    export IPHONEOS_DEPLOYMENT_TARGET=26.0
    export PATH="$(dirname "$(xcrun --find clang)"):$PATH"
    export LIBCLANG_PATH="$DEVELOPER_DIR/Toolchains/XcodeDefault.xctoolchain/usr/lib"
    unset CFLAGS CXXFLAGS CPPFLAGS
    extract_mir ipad --lib --crate-type rlib --target aarch64-apple-ios --no-default-features --features audio
)
cargo rustc --locked --offline --release --manifest-path tools/dab/Cargo.toml --bin sdr-rs-dab -- -Copt-level=0 -Coverflow-checks=yes --emit="mir=$D/logs/dab_helper.mir"
extract_mir desktop_driver -p rtlsdr-nusb-android --lib
extract_mir usb_driver -p rtlsdr-nusb-android --lib --target aarch64-linux-android
cargo rustc --offline --locked --profile bench --lib -- -Copt-level=0 -Coverflow-checks=yes --emit="mir=$D/logs/unit.mir"
