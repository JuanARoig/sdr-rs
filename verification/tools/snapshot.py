"""Detect added, removed or changed project inputs and generated witnesses."""

import difflib
import hashlib
import json
import plistlib
import re
import sys
import tomllib
import xml.etree.ElementTree as ET
from pathlib import Path

import generate

here = Path(__file__).resolve().parents[1]
root = here.parent
manifest = here / "inputs.json"


def package_checks():
    package = tomllib.loads((root / "Cargo.toml").read_text())["package"]
    xml = ET.parse(root / "android/app/src/main/AndroidManifest.xml")
    android_id = "io.github.juanaroig.sdrrs"
    java_path = android_id.replace(".", "/")
    bridge = root / "android/app/src/main/java" / java_path / "UsbActivity.java"
    ns = "{http://schemas.android.com/apk/res/android}"
    app = xml.find("application")
    meta = app.find("activity/meta-data")
    lean = tomllib.loads((here / "lakefile.toml").read_text())
    lib = package["name"].replace("-", "_")
    script = (root / "android/build.sh").read_text()
    ci = (root / ".github/workflows/build.yml").read_text()
    ipad = root / "ipad"
    driver = "com.apple.developer.driverkit.communicates-with-drivers"
    entitlements = plistlib.loads((ipad / "sdr-rs.entitlements").read_bytes())
    usb = plistlib.loads((ipad / "USB/USB.entitlements").read_bytes())
    dext = (ipad / "USB/Driver.xcconfig").read_text().splitlines()
    build = (ipad / "Settings.xcconfig").read_text().splitlines()
    if not all(
        [
            package["name"] == app.get(ns + "label") == "sdr-rs",
            f'MARKETING_VERSION = {package["version"]}' in build,
            f'CURRENT_PROJECT_VERSION = {xml.getroot().get(ns + "versionCode")}' in build,
            "TARGETED_DEVICE_FAMILY = 2" in build,
            "CODE_SIGN_ENTITLEMENTS[sdk=iphoneos*] = sdr-rs.entitlements" in build,
            entitlements.get(driver) is True,
            usb.get("com.apple.developer.driverkit") is True,
            "com.apple.developer.driverkit.allow-third-party-userclients" not in usb,
            usb.get("com.apple.developer.driverkit.transport.usb") == [
                dict(idVendor=3034, idProduct=i) for i in (10290, 10296)
            ],
            all(value in dext for value in build if value.startswith(("MARKETING_VERSION =", "CURRENT_PROJECT_VERSION ="))),
            (ipad / "Assets.xcassets/AppIcon.appiconset/receiver.png").read_bytes()[25] == 2,
            plistlib.loads((ipad / "PrivacyInfo.xcprivacy").read_bytes())["NSPrivacyTracking"] is False,
            "bash tools/deb.sh" in ci and "target/*.deb" in ci,
            "python3 tools/macos.py" in ci and "target/sdr-rs-*-macos-*.zip" in ci,
            all(f"mac_arch: {arch}" in ci for arch in ("arm64", "x86_64")),
            "bash ipad/check.sh" in ci,
            "bash verification/check.sh" in ci,
            "bash verification/compare.sh" in ci,
            package["license"] == "GPL-3.0-only",
            package["version"] == xml.getroot().get(ns + "versionName") == lean["version"],
            app.get(ns + "icon") == "@drawable/receiver",
            "assets/receiver-256.png" in script,
            "assets/receiver-256.png" in (root / "src/gui/mod.rs").read_text(),
            app.find("activity").get(ns + "name") == ".UsbActivity",
            any(service.get(ns+"name")==".UsbActivity$PlaybackService"
                and service.get(ns+"exported")=="false"
                and set(service.get(ns+"foregroundServiceType","").split("|"))=={"mediaPlayback","connectedDevice"}
                for service in app.findall("service")),
            {"FOREGROUND_SERVICE","FOREGROUND_SERVICE_CONNECTED_DEVICE",
             "FOREGROUND_SERVICE_MEDIA_PLAYBACK","WAKE_LOCK","POST_NOTIFICATIONS"}.issubset(
                p.get(ns+"name","").removeprefix("android.permission.") for p in xml.findall("uses-permission")
            ),
            app.get(ns + "hasCode", "true") == "true",
            any(
                f.get(ns + "name") == "android.hardware.usb.host"
                and f.get(ns + "required") == "false"
                for f in xml.findall("uses-feature")
            ),
            xml.getroot().get("package") == android_id,
            f"package {android_id};" in bridge.read_text().splitlines(),
            f"/{java_path}/UsbActivity.java" in script and "classes.dex" in script,
            meta.get(ns + "name") == "android.app.lib_name",
            meta.get(ns + "value") == lib,
            f"lib{lib}.so" in script,
            "sdr-rs-debug.apk" in script and "sdr-rs-debug.apk" in ci,
            "target/release/sdr-rs.exe" in ci,
            "target/release/sdr-rs\n" in ci,
            all(
                abi in script and abi in ci
                for abi in ("arm64-v8a", "armeabi-v7a", "x86_64", "x86")
            ),
        ]
    ):
        raise SystemExit("Android, iPadOS, desktop or license metadata changed")


def files():
    yield from here.glob("*.lean")
    yield from (here / "Radio").rglob("*.lean")
    yield from here.glob("*.sh")
    for pattern in ["*.py", "*.sh"]:
        yield from (here / "tools").rglob(pattern)
    for pattern in ["*.swift", "*.c", "*.h", "*.cpp", "*.hpp", "*.iig", "Root.plist", "print", "*.sh", "*.xcconfig", "*.entitlements",
                    "Info.plist", "*.xcprivacy", "project.pbxproj", "Contents.json", "*.txt", "receiver.png"]:
        for path in (root / "ipad").rglob(pattern):
            if "xcuserdata" not in path.parts and "project.xcworkspace" not in path.parts:
                yield path
    yield from (root / "android/app/src/main/java").rglob("*.java")
    yield from (root / "vendor/rtlsdr-nusb-android/src").rglob("*.rs")
    for folder in ["src", "tests", "assets", "examples"]:
        yield from (root / folder).rglob("*.json" if folder == "assets" else "*.rs")
    for name in [
        "Cargo.toml",
        "Cargo.lock",
        "tools/dab/Cargo.toml",
        "tools/dab/Cargo.lock",
        "tools/dab/src/main.rs",
        "vendor/rtlsdr-nusb-android/Cargo.toml",
        "android/build.sh",
        "android/drivers.sh",
        "android/hackrf_fd.c",
        "android/USB-NOTICES.txt",
        "assets/receiver.png",
        "assets/receiver-256.png",
        "assets/ferris-orig-noshadow.png",
        "assets/icon.swift",
        "assets/macos-icon.sh",
        "tools/deb.sh",
        "tools/release-paths.sh",
        "tools/macos.py",
        "tools/mac_store.py",
        "tools/adapters.py",
        "tools/receiver_check.py",
        "tools/fidelity.py",
        "tools/audio_compare.py",
        "tools/decoder_bench.py",
        "drivers/panel.cpp",
        "drivers/bridge.cpp",
        "drivers/rtsa.cpp",
        "drivers/rfnm.cpp",
        "drivers/harogic.cpp",
        "android/app/src/main/AndroidManifest.xml",
        ".github/workflows/build.yml",
        "verification/lean-toolchain",
        "verification/lake-manifest.json",
        "verification/lakefile.toml",
        "verification/inventory.tsv",
        "verification/guard-sites.json",
    ]:
        yield root / name


def proof_imports():
    # Require every proof module to be part of the audited Radio closure.
    pending = [here / "Radio.lean"]
    seen = set()
    while pending:
        path = pending.pop()
        if path in seen:
            continue
        seen.add(path)
        for name in re.findall(r"^import (Radio[.][\w.]+)\s*$", path.read_text(), re.M):
            pending.append(here / (name.replace(".", "/") + ".lean"))
    missing = set((here / "Radio").rglob("*.lean")) - seen
    if missing:
        raise SystemExit("Unimported proof modules: " + ", ".join(map(str, sorted(missing))))



def fingerprints(*, allow_missing=False):
    data = {}
    for path in files():
        name = path.relative_to(root).as_posix()
        if not path.is_file():
            if allow_missing:
                continue
            raise SystemExit(f"Missing verification input: {name}")
        data[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    return data


def encode(data):
    return json.dumps(data, indent=2, sort_keys=True) + "\n"


def check(data):
    old = manifest.read_text() if manifest.exists() else ""
    new = encode(data)
    if old != new:
        print("".join(difflib.unified_diff(
            old.splitlines(True), new.splitlines(True), "snapshot", "working tree"
        )))
        raise SystemExit("Stale verification inputs. Run bash verification/check.sh --update")


if __name__ == "__main__":
    if sys.argv[1:]:
        raise SystemExit("Usage: python3 tools/snapshot.py")
    package_checks()
    try:
        generate.check()
    except (OSError, ValueError) as exc:
        raise SystemExit(f"Cannot generate Lean: {exc}") from exc
    proof_imports()
    data = fingerprints()
    check(data)
    rust = sum(name.endswith(".rs") for name in data)
    print(f"Checked {len(data)} files including all {rust} Rust files")
