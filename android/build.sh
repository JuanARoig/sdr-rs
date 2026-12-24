#!/usr/bin/env bash
# Build a local debug APK without Gradle. NativeActivity with a small USB permissions bridge.
set -euo pipefail
cd "$(dirname "$0")/.."
. tools/release-paths.sh
sdk="${ANDROID_HOME:?Set ANDROID_HOME to your Android SDK}"
ndk="${ANDROID_NDK_HOME:-$sdk/ndk/28.2.13676358}"
tools="$sdk/build-tools/35.0.0"
case "$(uname)" in
  Darwin) host=darwin-x86_64 ;;
  Linux) host=linux-x86_64 ;;
  *) echo "Use a Linux or macOS build host" >&2; exit 1 ;;
esac
llvm="$ndk/toolchains/llvm/prebuilt/$host/bin"
out="$PWD/target/apk"
mkdir -p "$out"
work=$(mktemp -d "$out/bridge.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/classes"
platform="$sdk/platforms/android-35/android.jar"
javac --release 11 -classpath "$platform" -d "$work/classes" \
    android/app/src/main/java/io/github/juanaroig/sdrrs/UsbActivity.java
"$tools/d8" --min-api 28 --lib "$platform" --output "$work" \
    "$work/classes/io/github/juanaroig/sdrrs/"*.class
cp "$work/classes.dex" "$out/classes.dex"
targets=("${@:-arm64-v8a}")
libs=()
for abi in "${targets[@]}"; do
  case "$abi" in
    arm64-v8a) target=aarch64-linux-android ;;
    armeabi-v7a) target=armv7-linux-androideabi ;;
    x86_64) target=x86_64-linux-android ;;
    x86) target=i686-linux-android ;;
    *) echo "Unknown Android ABI $abi" >&2; exit 1 ;;
  esac
  triple=${target/armv7-/armv7a-}
  key=$(echo "$target" | tr '[:lower:]-' '[:upper:]_')
  export "CARGO_TARGET_${key}_LINKER=$llvm/${triple}28-clang"
  export "CC_${target//-/_}=$llvm/${triple}28-clang" "AR_${target//-/_}=$llvm/llvm-ar"
  cargo build --locked --lib --release --target "$target"
  mkdir -p "$out/lib/$abi"
  cp "target/$target/release/libsdr_rs.so" "$out/lib/$abi/"
  bash android/drivers.sh "$llvm/${triple}28-clang" "$out/lib/$abi"
  for driver in sdr_rs usb1.0 airspy airspyhf hackrf hydrasdr; do
    libs+=("lib/$abi/lib$driver.so")
  done
done
mkdir -p "$work/res/drawable-xxxhdpi"
cp assets/receiver-256.png "$work/res/drawable-xxxhdpi/receiver.png"
"$tools/aapt2" compile --dir "$work/res" -o "$work/res.zip"
"$tools/aapt2" link -I "$sdk/platforms/android-35/android.jar" \
    "$work/res.zip" --manifest android/app/src/main/AndroidManifest.xml -o "$out/raw.apk"
mkdir -p "$out/assets"
cp android/USB-NOTICES.txt "$out/assets/"
cd "$out"
zip -q -0 raw.apk assets/USB-NOTICES.txt classes.dex "${libs[@]}"
"$tools/zipalign" -f -P 16 4 raw.apk aligned.apk
if [[ ! -f debug.keystore ]]; then
    keytool -genkeypair -keystore debug.keystore -storepass android -keypass android \
        -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 3650 -dname 'CN=Android Debug'
fi
"$tools/apksigner" sign --ks debug.keystore --ks-pass pass:android --out sdr-rs-debug.apk aligned.apk
"$tools/apksigner" verify --verbose sdr-rs-debug.apk
