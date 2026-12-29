"""Package one native macOS build after cargo build --locked --release.

For each release, publish both ZIPs produced by the Mac jobs as separate assets.
Run python3 tools/macos.py arm64 on Apple silicon or replace arm64 with x86_64
on Intel. Each ZIP contains a single sdr-rs.app.
"""
import argparse
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile
import wave

ROOT = Path(__file__).resolve().parents[1]
MACS = {"arm64": "apple-silicon", "x86_64": "intel"}


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def check_arch(binary, expected):
    arch = output("lipo", "-archs", binary)
    if arch != expected:
        raise SystemExit(f"Expected only {expected} in {binary.name}, found {arch}")


def notices(packages, files):
    yield "sdr-rs dependencies and build tools across platforms"
    yield (
        "Ferris by Karen Rustad Tölva (CC0, https://rustacean.net/). "
        "Band plans, palettes, RBDS identifiers, decoder tables and the waves in the app icon "
        "are from SDR++ by Alexandre Rouma and contributors.\n"
        f"{files}/docs/v0.10.0.md#credits"
    )
    for package in sorted(packages, key=lambda p: (p["name"], p["version"])):
        name = package["name"]
        if name == "sdr-rs":
            continue
        root = Path(package["manifest_path"]).parent
        yield f"{name} {package['version']}\n{package['license']}"
        if package["source"]:
            yield f"https://crates.io/crates/{name}/{package['version']}"
        if package["authors"]:
            yield ", ".join(package["authors"])
        if package["repository"]:
            yield package["repository"]
        if name == "rtlsdr-nusb-android":
            yield (root / "CHANGES.md").read_text()
        for path in sorted(root.rglob("*")):
            if not path.is_file() or path.suffix == ".rs":
                continue
            if (
                path.name.lower().startswith(("license", "copying", "notice", "copyright", "ofl.", "ufl."))
                or (name == "epaint_default_fonts" and path.suffix == ".txt")
            ):
                text = path.read_text(encoding="utf-8", errors="replace").strip()
                if "\0" in text:
                    raise SystemExit(f"Unexpected binary notice in {name}: {path.name}")
                yield f"{path.relative_to(root)}\n{text}"
    yield Path("android/USB-NOTICES.txt").read_text()
    for name in ("NOTICE.txt", "Apache-2.0.txt", "Dependencies.txt"):
        yield (Path("ipad/Vendor") / name).read_text()


def build_app(app, binary, packages, package, *, store_id=None, build_number=None):
    contents = app / "Contents"
    resources = contents / "Resources"
    resources.mkdir(parents=True)
    executable = contents / "MacOS/sdr-rs"
    executable.parent.mkdir()
    shutil.copyfile(binary, executable)
    executable.chmod(0o755)
    # Default to the shared release number unless resubmitting a Mac build.
    settings = Path("ipad/Settings.xcconfig").read_text()
    build = re.search(r"^CURRENT_PROJECT_VERSION = (\d+)$", settings, re.M).group(1)
    (contents / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleDevelopmentRegion": "en",
        "CFBundleDisplayName": "sdr-rs",
        "CFBundleExecutable": "sdr-rs",
        "CFBundleIconFile": "Receiver.icns",
        "CFBundleIdentifier": store_id or "io.github.juanaroig.sdrpprust",
        **({"LSApplicationCategoryType": "public.app-category.utilities",
            "LSMinimumSystemVersion": "12.0"} if store_id else {}),
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleName": "sdr-rs",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": package["version"],
        "CFBundleVersion": str(build_number) if build_number is not None else build,
        "NSHighResolutionCapable": True,
        "NSLocalNetworkUsageDescription": "Connect to local radio receivers and send audio or I/Q data to configured destinations.",
        "NSMicrophoneUsageDescription": "Use the selected stereo audio input for I/Q reception when the soundcard source is chosen.",
        "NSSupportsAutomaticGraphicsSwitching": True,
    }))
    subprocess.run(["bash", "assets/macos-icon.sh", resources / "Receiver.icns"], check=True)
    commit = output("git", "rev-parse", "HEAD")
    source = f"{package['repository']}/tree/{commit}"
    files = f"{package['repository']}/blob/{commit}"
    shutil.copyfile("LICENSE", resources / "LICENSE")
    (resources / "SOURCE.txt").write_text(f"sdr-rs {package['version']} ({package['license']})\n{source}\n")
    readme = Path("README.md").read_text()
    readme = re.sub(r"\]\((?!https?://|#)", f"]({files}/", readme)
    (resources / "README.md").write_text(readme.replace("docs/receiver.png)", "docs/receiver.png?raw=true)"))
    (resources / "THIRD-PARTY-NOTICES.txt").write_text("\n\n".join(notices(packages, files)) + "\n")
    if store_id:
        shutil.copyfile("ipad/PrivacyInfo.xcprivacy", resources / "PrivacyInfo.xcprivacy")
        return
    subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", app], check=True)


def verify(archive, scratch, arch, version):
    unpacked = scratch / "unpacked"
    subprocess.run(["ditto", "-xk", archive, unpacked], check=True)
    app = unpacked / "sdr-rs.app"
    subprocess.run(["codesign", "--verify", "--strict", app], check=True)
    binary = app / "Contents/MacOS/sdr-rs"
    check_arch(binary, arch)
    if output(binary, "--version") != f"sdr-rs {version}":
        raise SystemExit("Packaged binary does not match the release version")
    audio = scratch / "demo.wav"
    subprocess.run([binary, "--seconds", "0.25", "--audio-out", audio], check=True)
    with wave.open(str(audio)) as stream:
        if stream.getframerate() != 48000 or stream.getnframes() != 12000:
            raise SystemExit("Unexpected demo recording length or sample rate")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("arch", choices=MACS)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/sdr-rs")
    args = parser.parse_args()
    binary = args.binary.resolve()
    os.chdir(ROOT)
    check_arch(binary, args.arch)
    metadata = json.loads(output("cargo", "metadata", "--locked", "--format-version", "1"))
    packages = metadata["packages"]
    package = next(p for p in packages if p["id"] == metadata["resolve"]["root"])
    version = package["version"]
    dest = ROOT / "target" / f"sdr-rs-v{version}-macos-{MACS[args.arch]}.zip"
    dest.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        scratch = Path(tmp)
        app = scratch / "sdr-rs.app"
        build_app(app, binary, packages, package)
        archive = scratch / dest.name
        subprocess.run(["ditto", "-ck", "--norsrc", "--keepParent", app, archive], check=True)
        verify(archive, scratch, args.arch, version)
        archive.replace(dest)
    print(f"Verified {dest.name} ({args.arch})")


if __name__ == "__main__":
    main()
