"""Offline decoder comparison. Only aggregate counts leave the temporary directory."""

import argparse
from pathlib import Path
from statistics import median
import subprocess
import tempfile
import time


def count(stream, decoder):
    seen = set()
    reports = mode_s = fixed = 0
    for line in stream:
        fields = line.rstrip().split("  ")
        if not fields[0]:
            continue
        reports += 1
        if decoder == "adsb" and "Mode S" in fields:
            mode_s += 1
        if decoder in ("adsb", "uat") and "corrected" in fields:
            fixed += 1
        if decoder != "same" and len(seen) < 4096:
            seen.add(fields[0])
    return reports, mode_s, fixed, len(seen)


def replay(exe, path, args):
    fmt = path.suffix.lower()[1:]
    cmd = [str(exe.resolve()), "--mode", "raw", "--address", str(path.resolve()),
           "--decoder", args.decoder, "--offset", str(args.offset)]
    if fmt == "wav":
        cmd += ["--source", "wav"]
    elif fmt in ("cu8", "cs8", "cs16", "cs32", "cf32"):
        cmd += ["--source", "raw", "--rate", str(args.rate), "--format", fmt]
    else:
        raise ValueError(f"Unrecognized sample format: {path.name}")
    with tempfile.TemporaryDirectory() as dest:
        log = Path(dest) / "reports.txt"
        start = time.perf_counter()
        result = subprocess.run(cmd + ["--decoder-out", str(log)], cwd=dest,
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        elapsed = time.perf_counter() - start
        if result.returncode:
            raise RuntimeError(f"{exe.name} failed on {path.name}. Check the decoder and sample rate.")
        with log.open(encoding="utf-8") as stream:
            return count(stream, args.decoder), elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("captures", nargs="+", type=Path)
    parser.add_argument("--binary", type=Path, default=Path("target/release/sdr-rs"))
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--rate", type=int, default=2_000_000, help="raw samples per second")
    parser.add_argument("--offset", type=int, default=0, help="VFO offset in Hz")
    parser.add_argument("--decoder", default="adsb",
                        choices=("adsb", "uat", "acars", "ais", "aprs", "same"))
    parser.add_argument("--repeat", type=int, default=3)
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    print("Capture   Build   Reports   Mode S   Corrected   IDs (up to 4096)   Median ms")
    for path in args.captures:
        for label, exe in (("old", args.baseline), ("new", args.binary)):
            if exe is None:
                continue
            times = []
            previous = None
            for _ in range(args.repeat):
                result, elapsed = replay(exe, path, args)
                if previous is not None and result != previous:
                    raise RuntimeError(f"Inconsistent counts for {path.name} ({label})")
                previous = result
                times.append(elapsed)
            print(path.name, label, *result, f"{median(times)*1000:.1f}", sep="   ")


if __name__ == "__main__":
    main()
