#!/bin/bash
# Local and CI checks. Device builds require signing before installation.
set -euo pipefail
cd "$(dirname "$0")/.."
work="$PWD/target/ipad-check"
mkdir -p "$work"
xcrun --sdk macosx swiftc ipad/App/Library.swift ipad/Tests/LibraryTests.swift -o "$work/library-test"
"$work/library-test"
xcrun --sdk macosx clang -std=c11 -O2 -Wall -Werror -fsanitize=address,undefined \
    ipad/Tests/Driver.c -o "$work/driver-test"
"$work/driver-test"

for sdk in iphoneos iphonesimulator; do
    destination=iOS
    if [[ $sdk == iphonesimulator ]]; then destination="iOS Simulator"; fi
    xcodebuild -project ipad/sdr-rs.xcodeproj -scheme sdr-rs -configuration Release \
        -destination "generic/platform=$destination" -derivedDataPath "$work/build" \
        CODE_SIGNING_ALLOWED=NO -quiet build
    app="$work/build/Build/Products/Release-$sdk/sdr-rs.app"
    test -x "$app/sdr-rs"
    test -s "$app/Dependencies.txt"
    plutil -lint "$app/PrivacyInfo.xcprivacy"
    for key in UIFileSharingEnabled LSSupportsOpeningDocumentsInPlace; do
        test "$(plutil -extract "$key" raw -o - "$app/Info.plist")" = true
    done
    test "$(plutil -extract UIDeviceFamily.0 raw -o - "$app/Info.plist")" = 2
    test "$(plutil -extract CFBundleShortVersionString raw -o - "$app/Info.plist")" = \
        "$(sed -n 's/^MARKETING_VERSION = //p' ipad/Settings.xcconfig)"
    if [[ $sdk == iphoneos ]]; then
        xcrun otool -L "$app/sdr-rs" > "$work/frameworks.txt"
        grep -F 'IOKit.framework' "$work/frameworks.txt"
    fi
    echo "$sdk arm64 build passed"
done
