"""Build adapters against the user's matching SDKs. Never start a receiver."""
import argparse
import json
import re
import platform
import struct
import ctypes.util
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


def architectures(path):
    """Read Mach-O, ELF and PE headers without executing the selected file."""
    with path.open("rb") as stream:
        data = stream.read(4096)
        def cpu(value):
            return {0x01000007:"x86_64", 0x0100000c:"arm64", 7:"x86", 12:"arm"}.get(value, "unknown")
        if data[:4] in (b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"):
            stride = 20 if data[3] == 0xbe else 32
            count = struct.unpack_from(">I", data, 4)[0]
            if not 0 < count <= 64 or 8 + count*stride > len(data):
                raise SystemExit(f"Invalid universal binary header in {path}")
            return {cpu(struct.unpack_from(">I", data, 8+i*stride)[0]) for i in range(count)}
        if data[:4] in (b"\xcf\xfa\xed\xfe", b"\xce\xfa\xed\xfe") and len(data)>=8:
            return {cpu(struct.unpack_from("<I", data, 4)[0])}
        if data.startswith(b"\x7fELF") and len(data)>=20:
            machine = int.from_bytes(data[18:20], "little" if data[5]==1 else "big")
            return {{62:"x86_64", 183:"arm64", 3:"x86", 40:"arm"}.get(machine,"unknown")}
        if data.startswith(b"MZ") and len(data)>=64:
            stream.seek(int.from_bytes(data[60:64], "little"))
            pe = stream.read(6)
            if pe[:4] == b"PE\0\0" and len(pe)==6:
                return {{0x8664:"x86_64",0xaa64:"arm64",0x14c:"x86"}.get(int.from_bytes(pe[4:],"little"),"unknown")}
    raise SystemExit(f"Unrecognized library format in {path}")


def check_arch(path):
    host = platform.machine().lower()
    host = {"amd64":"x86_64","aarch64":"arm64"}.get(host,host)
    available = architectures(path)
    if host not in available:
        raise SystemExit(f"{path.name} supports {', '.join(sorted(available))}. Install a matching {host} runtime and modules.")
    return host


def runtime_info(runtime, checkout=None):
    """Inspect a local SDR++ installation without loading its shared libraries."""
    for folder in ("Frameworks", "Resources", "Plugins"):
        if not (runtime / folder).is_dir():
            raise SystemExit(f"Missing {folder} in {runtime}")
    core = runtime / "Frameworks" / (("" if WINDOWS else "lib") + "sdrpp_core" + EXT)
    if not core.is_file():
        raise SystemExit(f"Missing {core}")
    arch = check_arch(core)
    for module in (runtime/"Plugins").glob("*"+EXT):
        check_arch(module)
    versions = {v.decode() for v in re.findall(rb"SDR\+\+ v(\d+\.\d+\.\d+)", core.read_bytes())}
    if len(versions) != 1:
        raise SystemExit(f"Cannot identify a unique SDR++ version in {core}")
    version = versions.pop()
    modules = sorted(p.stem for p in (runtime/"Plugins").glob("*"+EXT))
    if not modules:
        raise SystemExit("No runtime modules found")
    print(f"SDR++ {version}, {len(modules)} modules")
    if checkout:
        header = checkout / "core/src/version.h"
        match = re.search(r'#define\s+VERSION_STR\s+"([^"]+)"', header.read_text())
        if not match or match[1] != version:
            actual = match[1] if match else "unknown"
            raise SystemExit(f"Headers {actual} do not match runtime {version}. Use the corresponding SDR++ source tree.")
    return {"version": version, "modules": modules, "architecture": arch}


def diagnostics(dest):
    for name in NAMES:
        path = dest/filename(name)
        print(path, "installed" if path.is_file() else "missing")
    for name in ("sdrplay_api", "sddc", "SoapySDR", "portaudio"):
        print(name, ctypes.util.find_library(name) or "not found in system library paths")
    print("SDDC firmware", "present" if (dest/"sddc.img").is_file() else "not installed")
    print("SDRplay requires the vendor service and API 3.15. Detection does not open hardware.")


def setup(args):
    """Resolve a matching local desktop runtime. No downloads or package installs."""
    if not args.sdrpp:
        raise SystemExit("--setup requires --sdrpp pointing to the matching source checkout")
    args.targets = list(dict.fromkeys(["bridge", "panel", *args.targets]))
    for name in ("VOLK_INCLUDE", "FFTW_INCLUDE"):
        if os.environ.get(name):
            args.include.append(Path(os.environ[name]))
    for folder in (Path("/opt/homebrew/include"), Path("/usr/local/include")):
        if folder.is_dir() and folder not in args.include:
            args.include.append(folder)
    if MAC and args.runtime is None:
        header = args.sdrpp / "core/src/version.h"
        if not header.is_file():
            raise SystemExit(f"Missing {header}")
        match = re.search(r'#define\s+VERSION_STR\s+"([^"]+)"', header.read_text())
        if not match:
            raise SystemExit("Missing SDR++ header version")
        for root in (Path("/Applications"), Path.home()/"Applications"):
            for app in (f"SDR++ {match[1]}.app", "SDR++.app"):
                candidate = root/app/"Contents"
                if not candidate.is_dir():
                    continue
                try:
                    runtime_info(candidate, args.sdrpp)
                except SystemExit:
                    continue
                args.runtime = candidate
                break
            if args.runtime is not None:
                break
        if args.runtime is None:
            raise SystemExit(f"No matching SDR++ {match[1]} installation. Specify --runtime explicitly.")
    if args.runtime is not None:
        info = runtime_info(args.runtime, args.sdrpp)
        if "network_source" not in info["modules"]:
            raise SystemExit("Install the SDR++ network_source module before setup.")
        installed = args.dest/"sdrpp-runtime"
        if installed.exists():
            runtime_info(installed, args.sdrpp)
        else:
            args.install_runtime = True


def install_bundle(bundle, dest):
    """Install a trusted, self-contained adapter folder without an SDK."""
    bundle = bundle.resolve(strict=True)
    if dest.exists() or dest.resolve().is_relative_to(bundle):
        raise SystemExit("Choose a new adapter folder outside the bundle")
    runtime = bundle / "sdrpp-runtime"
    info = runtime_info(runtime)
    if "network_source" not in info["modules"]:
        raise SystemExit("Bundle lacks the network source")
    if json.loads((runtime / "runtime.json").read_text()) != info:
        raise SystemExit("Bundle metadata differs from its SDR++ runtime")
    for name in ("bridge", "panel"):
        check_arch(bundle / filename(name))
    for p in runtime.rglob("*"):
        if p.is_symlink() and not p.resolve(strict=True).is_relative_to(runtime):
            raise SystemExit("Runtime links must stay inside the bundle")
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as temp:
        stage = Path(temp) / "adapters"
        shutil.copytree(runtime, stage / "sdrpp-runtime", symlinks=True)
        for name in ("bridge", "panel"):
            shutil.copy2(bundle / filename(name), stage / filename(name))
        stage.rename(dest)
    print(dest)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("targets", nargs="*", metavar="bridge|panel|harogic|rfnm|rtsa")
    parser.add_argument("--sdrpp", type=Path)
    parser.add_argument("--from-bundle", type=Path, help="Install a trusted adapter folder with its runtime, without compiling")
    parser.add_argument("--setup", action="store_true", help="Check and install both desktop adapters and a matching portable runtime when available")
    parser.add_argument("--check", action="store_true", help="Check adapters, runtime and header version without installing")
    parser.add_argument("--install-runtime", action="store_true", help="Copy a trusted complete runtime into the adapter folder")
    parser.add_argument("--runtime", type=Path)
    parser.add_argument("--include", action="append", type=Path, default=[])
    parser.add_argument("--link", action="append", type=Path, default=[])
    parser.add_argument("--firmware", type=Path, help="Trusted SDDC FX3 image")
    parser.add_argument("--dest", type=Path, default=DEFAULT)
    parser.add_argument("--compiler", default=os.environ.get("CXX", "c++"))
    parser.add_argument("--replace", action="store_true")
    args = parser.parse_args()
    if not args.dest.is_absolute():
        parser.error("Use an absolute destination")
    if args.from_bundle:
        if args.setup or args.targets or args.check or args.install_runtime or args.firmware:
            parser.error("Use --from-bundle with a new --dest only")
        install_bundle(args.from_bundle, args.dest)
        return
    if args.setup:
        setup(args)
    if args.runtime is None:
        args.runtime = Path("/Applications/SDR++.app/Contents")
    if args.check or (not args.targets and not args.firmware and not args.install_runtime):
        diagnostics(args.dest)
        if args.check:
            runtime_info(args.runtime, args.sdrpp)
        return
    runtime = None
    if args.install_runtime or ({"panel", "bridge"} & set(args.targets) and args.runtime.is_dir()):
        runtime = runtime_info(args.runtime, args.sdrpp)
    installed = args.dest / "sdrpp-runtime"
    if args.install_runtime:
        if installed.exists():
            parser.error("Runtime already present. Choose a new destination to keep the installed version.")
        if args.dest.resolve().is_relative_to(args.runtime.resolve()):
            parser.error("Choose a destination outside the runtime.")
    if set(args.targets)-NAMES.keys():
        parser.error("Unknown target")
    args.dest.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.dest) as temp:
        for name in args.targets:
            build(name, args, Path(temp)/filename(name))
            check_arch(Path(temp)/filename(name))
        if args.firmware:
            if not args.firmware.is_file() or args.firmware.stat().st_size == 0:
                parser.error("Missing SDDC firmware image")
            shutil.copyfile(args.firmware, Path(temp)/"sddc.img")
        if args.install_runtime:
            stage = Path(temp) / "sdrpp-runtime"
            stage.mkdir()
            for name in ("Frameworks", "Resources", "Plugins"):
                shutil.copytree(args.runtime/name, stage/name, symlinks=True)
            (stage/"runtime.json").write_text(json.dumps(runtime, indent=2)+"\n")
            runtime_info(stage, args.sdrpp)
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
