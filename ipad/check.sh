#!/bin/bash
# Local and CI checks. Device builds require signing before installation.
set -euo pipefail
cd "$(dirname "$0")/.."
work="$PWD/target/ipad-check"
mkdir -p "$work"
# A standalone iPad menu picker can show just its value, including "Off".
for title in "Decoder" "Split WAV"; do
    grep -Fq "LabeledContent(\"$title\")" ipad/App/Radio.swift
done
# SwiftUI flattens bare pickers in a menu, hiding both group titles.
grep -Fq ' NM per ring"' ipad/App/Traffic.swift
for title in historyTitle predictionTitle; do
    grep -Fq "Menu(TrackMenu.$title(" ipad/App/Traffic.swift || {
        echo "Missing named map menu: $title" >&2
        exit 1
    }
done
xcrun --sdk macosx swiftc ipad/App/Library.swift ipad/Tests/LibraryTests.swift -o "$work/library-test"
"$work/library-test"
xcrun --sdk macosx clang -std=c11 -O2 -Wall -Werror -fsanitize=address,undefined \
    ipad/Tests/Driver.c -framework IOKit -o "$work/driver-test"
"$work/driver-test"

for sdk in iphoneos iphonesimulator; do
    destination=iOS
    if [[ $sdk == iphonesimulator ]]; then destination="iOS Simulator"; fi
    xcodebuild -project ipad/sdr-rs.xcodeproj -scheme sdr-rs -configuration Release \
        -destination "generic/platform=$destination" -derivedDataPath "$work/build" \
        CODE_SIGNING_ALLOWED=NO -quiet build
    app="$work/build/Build/Products/Release-$sdk/sdr-rs.app"
    test -x "$app/sdr-rs"
    # Unsigned builds retain the linker's debug map, including absolute
    # paths to Swift and C object files. Strip it before packaging.
    xcrun strip -S -x "$app/sdr-rs"
    if LC_ALL=C grep -aFq -e "$PWD/" -e "$HOME/" "$app/sdr-rs"; then
        echo "Found a build path in the $sdk executable" >&2
        exit 1
    fi
    test -s "$app/Dependencies.txt"
    plutil -lint "$app/PrivacyInfo.xcprivacy"
    for key in UIFileSharingEnabled LSSupportsOpeningDocumentsInPlace; do
        test "$(plutil -extract "$key" raw -o - "$app/Info.plist")" = true
    done
    test "$(plutil -extract UIDeviceFamily.0 raw -o - "$app/Info.plist")" = 2
    test "$(plutil -extract CFBundleShortVersionString raw -o - "$app/Info.plist")" = \
        "$(sed -n 's/^MARKETING_VERSION = //p' ipad/Settings.xcconfig)"
    if [[ $sdk == iphoneos ]]; then
        dext="$app/SystemExtensions/io.github.juanaroig.sdrrs.ipad.driver.dext"
        binary="$dext/io.github.juanaroig.sdrrs.ipad.driver"
        test -x "$binary" && test -s "$app/Settings.bundle/Root.plist"
        test "$(plutil -extract CFBundleVersion raw -o - "$dext/Info.plist")" = \
            "$(plutil -extract CFBundleVersion raw -o - "$app/Info.plist")"
        xcrun strip -S -x "$binary"
        if LC_ALL=C grep -aFq -e "$PWD/" -e "$HOME/" "$binary"; then
            echo "Found a build path in the driver" >&2
            exit 1
        fi
        xcrun otool -L "$app/sdr-rs" > "$work/frameworks.txt"
        grep -F 'IOKit.framework' "$work/frameworks.txt"
    fi
    echo "$sdk arm64 build passed"
done
