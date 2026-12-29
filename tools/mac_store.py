"""Build the universal sandboxed Mac app locally. No upload or account changes."""
from argparse import ArgumentParser
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import tempfile

from macos import ROOT, build_app, check_arch, output


def capabilities(profile, identifier):
    ent = {"com.apple.security." + key: True for key in (
        "app-sandbox", "device.usb", "device.audio-input",
        "network.client", "network.server", "files.user-selected.read-write",
    )}
    if profile:
        data = plistlib.loads(subprocess.check_output(["security", "cms", "-D", "-i", profile]))
        allowed = data["Entitlements"]
        team = data["TeamIdentifier"][0]
        app_id = allowed.get("com.apple.application-identifier")
        if not app_id or app_id.split(".", 1)[-1] != identifier:
            raise SystemExit("Use a macOS distribution profile for " + identifier)
        if allowed.get("com.apple.security.get-task-allow") or data.get("ProvisionedDevices"):
            raise SystemExit("A development profile cannot sign a store package")
        ent["com.apple.application-identifier"] = app_id
        ent["com.apple.developer.team-identifier"] = team
    return ent


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--sign", required=True, help="Local development or Mac App Store app signing identity")
    parser.add_argument("--profile", type=Path, help="Mac App Store provisioning profile")
    parser.add_argument("--installer", help="Mac Installer Distribution identity")
    parser.add_argument("--build-number", type=int, help="Mac-only replacement build number")
    args = parser.parse_args()
    if args.build_number is not None and args.build_number < 1:
        parser.error("--build-number must be positive")
    if bool(args.profile) != bool(args.installer):
        parser.error("For distribution supply both --profile and --installer")
    if args.profile:
        args.profile = args.profile.resolve(strict=True)
    if args.sign == "-" or (args.profile and "Development" in args.sign):
        parser.error("Choose a certificate identity appropriate to this build")
    os.chdir(ROOT)
    cfg = Path("ipad/Settings.xcconfig").read_text()
    identifier = re.search(r"^PRODUCT_BUNDLE_IDENTIFIER = (.+)$", cfg, re.M)[1]
    ent = capabilities(args.profile, identifier)
    dest = ROOT / "target" / ("mac-store" if args.profile else "mac-development")
    dest.mkdir(parents=True, exist_ok=True)
    metadata = json.loads(output("cargo", "metadata", "--locked", "--format-version", "1"))
    package = next(p for p in metadata["packages"] if p["id"] == metadata["resolve"]["root"])
    binaries = []
    for arch, triple in [("arm64", "aarch64-apple-darwin"), ("x86_64", "x86_64-apple-darwin")]:
        subprocess.run(["bash", "-ec",
            '. tools/release-paths.sh; cargo build --locked --release --target "$1" --bin sdr-rs',
            "build", triple], env={**os.environ, "MACOSX_DEPLOYMENT_TARGET": "12.0",
                                    "CARGO_TARGET_DIR": str(ROOT / "target")}, check=True)
        thin = ROOT / "target" / triple / "release/sdr-rs"
        check_arch(thin, arch)
        binaries.append(thin)
    with tempfile.TemporaryDirectory(dir=dest) as work:
        scratch = Path(work)
        universal = scratch / "sdr-rs"
        subprocess.run(["lipo", "-create", *binaries, "-output", universal], check=True)
        subprocess.run(["strip", "-S", "-x", universal], check=True)
        if set(output("lipo", "-archs", universal).split()) != {"arm64", "x86_64"}:
            raise SystemExit("Both Intel and Apple silicon are required")
        binary = universal.read_bytes()
        if any(os.fsencode(path) + b"/" in binary for path in [ROOT, Path.home(), os.environ.get("CARGO_HOME", Path.home()/".cargo")]):
            raise SystemExit("Unexpected build path in universal binary")
        app = scratch / "sdr-rs.app"
        build_app(app, universal, metadata["packages"], package,
                  store_id=identifier, build_number=args.build_number)
        if args.profile:
            shutil.copyfile(args.profile, app/"Contents/embedded.provisionprofile")
        rights = scratch/"app.entitlements"
        rights.write_bytes(plistlib.dumps(ent))
        subprocess.run(["codesign", "-f", "-s", args.sign, "--entitlements", rights,
                        "--generate-entitlement-der", "--options", "runtime", app], check=True)
        subprocess.run(["codesign", "--verify", "--strict", "--all-architectures", app], check=True)
        for arch in ("arm64", "x86_64"):
            signed = plistlib.loads(subprocess.check_output(
                ["codesign", "-d", "--arch", arch, "--entitlements", "-", "--xml", app]))
            if signed != ent:
                raise SystemExit("Signed capabilities did not match " + arch)
        if args.profile:
            pkg = scratch / f"sdr-rs-{package['version']}.pkg"
            subprocess.run(["productbuild", "--component", app, "/Applications",
                            "--sign", args.installer, pkg], check=True)
            subprocess.run(["pkgutil", "--check-signature", pkg], check=True)
            pkg.replace(dest / pkg.name)
        previous = dest / app.name
        if previous.exists():
            previous.rename(scratch / "previous.app")
        app.rename(previous)
        print("Verified", previous)


if __name__ == "__main__":
    main()
