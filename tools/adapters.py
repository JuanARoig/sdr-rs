"""Build adapters against the user's matching SDKs. Never start a receiver."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MAC = sys.platform == "darwin"
WINDOWS = os.name == "nt"
EXT = ".dll" if WINDOWS else ".dylib" if MAC else ".so"
DEFAULT = Path(os.environ.get("SDR_RS_ADAPTER_DIR", Path.home()/".local/share/sdr-rs/adapters"))
NAMES = {"bridge": "bridge", "panel": "view", "harogic": "htra", "rfnm": "rfnm", "rtsa": "rtsa"}


def filename(name):
    prefix = "" if name in ("bridge", "panel") or WINDOWS else "lib"
    return prefix + "sdr_rs_" + NAMES[name] + EXT


def build(name, args, output):
    flags = ["-std=c++17", "-O2", "-dynamiclib" if MAC else "-shared"]
    if not WINDOWS:
        flags += ["-fPIC"]
    libraries = []
    if name in ("bridge", "panel"):
        if args.sdrpp is None:
            raise SystemExit("Pass --sdrpp with the matching SDR++ checkout")
        headers = args.sdrpp / "core/src"
        if not (headers/"module.h").is_file():
            raise SystemExit(f"Missing SDR++ headers under {headers}")
        flags += ["-I"+str(headers), "-I"+str(headers/"imgui")]
        if MAC:
            flags += ["-undefined", "dynamic_lookup"]
        if WINDOWS:
            libraries += ["-lws2_32"]
        if name == "panel":
            if MAC:
                libraries += ["-framework", "OpenGL", str(args.runtime/"Frameworks/libglfw.3.dylib")]
            else:
                libraries += ["-lglfw3", "-lopengl32"] if WINDOWS else ["-lglfw", "-lGL"]
    else:
        if not args.link:
            raise SystemExit("Supply the matching SDK library with --link")
        if not WINDOWS and not MAC:
            flags += ["-Wl,-z,defs"]
    flags.extend("-I"+str(i) for i in args.include)
    subprocess.run([args.compiler, *flags, ROOT/f"drivers/{name}.cpp", *libraries,
                    *args.link, "-o", output], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("targets", nargs="*", metavar="bridge|panel|harogic|rfnm|rtsa")
    parser.add_argument("--sdrpp", type=Path)
    parser.add_argument("--runtime", type=Path, default=Path("/Applications/SDR++.app/Contents"))
    parser.add_argument("--include", action="append", type=Path, default=[])
    parser.add_argument("--link", action="append", type=Path, default=[])
    parser.add_argument("--firmware", type=Path, help="Trusted SDDC FX3 image")
    parser.add_argument("--dest", type=Path, default=DEFAULT)
    parser.add_argument("--compiler", default=os.environ.get("CXX", "c++"))
    parser.add_argument("--replace", action="store_true")
    args = parser.parse_args()
    if not args.dest.is_absolute():
        parser.error("Use an absolute destination")
    if not args.targets and not args.firmware:
        for name in NAMES:
            path = args.dest/filename(name)
            print(path, "installed" if path.is_file() else "missing")
        return
    if set(args.targets)-NAMES.keys():
        parser.error("Unknown target")
    args.dest.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.dest) as temp:
        for name in args.targets:
            build(name, args, Path(temp)/filename(name))
        if args.firmware:
            if not args.firmware.is_file() or args.firmware.stat().st_size == 0:
                parser.error("Missing SDDC firmware image")
            shutil.copyfile(args.firmware, Path(temp)/"sddc.img")
        files = list(Path(temp).iterdir())
        for item in files:
            if not args.replace and (args.dest/item.name).exists():
                parser.error(f"{item.name} already exists. Use --replace to upgrade.")
        for item in files:
            destination = args.dest/item.name
            item.replace(destination)
            print(destination)


if __name__ == "__main__":
    main()
