# Android

Build on Linux or macOS with a current stable Rust toolchain, JDK 17+, Bash, zip, and the Android SDK command-line tools. Set `ANDROID_HOME` to the SDK root. The script defaults to NDK r28c and accepts `ANDROID_NDK_HOME` as an override.

From the repository root run

```sh
sdkmanager "ndk;28.2.13676358" "platforms;android-35" "build-tools;35.0.0" "platform-tools"
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android
bash android/build.sh arm64-v8a armeabi-v7a x86_64 x86
adb install -r target/apk/sdr-rs-debug.apk
```

Omit the ABI arguments to build only for ARM64. The script links the Rust NativeActivity, packages the native library, aligns the APK, then creates a local debug key under `target/apk` and signs and verifies the APK. The key is excluded from Git. Different CI runs use different debug keys.

Requires Android 9 or newer with OpenGL ES 3. Tap **Controls** to switch views on narrow screens. Use the demo, an SDR++ server, rtl_tcp, raw TCP/UDP, or an accessible file path. Use the app's external files directory for recordings and input files. Direct USB drivers, microphone input and the system document picker are unavailable. No background service is provided.
