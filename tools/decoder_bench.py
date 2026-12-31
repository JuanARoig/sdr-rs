"""Offline decoder comparison. Only aggregate counts leave the temporary directory."""

import argparse
import math
import os
import random
import sys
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
        cpu = rss = None
        with subprocess.Popen(cmd + ["--decoder-out", str(log)], cwd=dest,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as child:
            if hasattr(os, "wait4"):
                _, status, usage = os.wait4(child.pid, 0)
                child.returncode = os.waitstatus_to_exitcode(status)
                cpu = usage.ru_utime + usage.ru_stime
                rss = usage.ru_maxrss / (1048576 if sys.platform == "darwin" else 1024)
            else:
                child.wait()
        elapsed = time.perf_counter() - start
        if child.returncode:
            raise RuntimeError(f"{exe.name} failed on {path.name}. Check the decoder and sample rate.")
        if args.sensitivity:
            addresses = [int(line.split()[0], 16) for line in log.read_text().splitlines()]
            if len(set(addresses)) != len(addresses) or any(
                    address not in range(0x480100, 0x480200) for address in addresses):
                raise RuntimeError("Duplicate or unexpected aircraft on synthetic replay")
        with log.open(encoding="utf-8") as stream:
            return count(stream, args.decoder), elapsed, cpu, rss


def synthetic(rate, sigma):
    """Deterministic fractional sample phases and additive noise, 256 different IDs."""
    rng = random.Random(1447)
    data = bytearray()
    step = 2_000_000 / rate
    for address in range(0x480100, 0x480200):
        body = bytes([0x8d]) + address.to_bytes(3, "big") + bytes.fromhex("202cc371c32ce0")
        parity = 0
        for byte in body:
            for i in reversed(range(8)):
                feedback = (parity >> 23) ^ ((byte >> i) & 1)
                parity = (parity << 1) & 0xffffff
                if feedback:
                    parity ^= 0xfff409
        cells = [int(i in (0, 2, 7, 9)) for i in range(16)]
        for byte in body + parity.to_bytes(3, "big"):
            for i in reversed(range(8)):
                bit = (byte >> i) & 1
                cells.extend((bit, 1-bit))
        phase = rng.random()
        for sample in range(-130, round(240/step)+130):
            start = (sample + phase) * step
            j = math.floor(start)
            fraction = min(1., (1 - (start-j)) / step)
            power = (cells[j] * fraction if 0 <= j < 240 else 0.)
            if 0 <= j+1 < 240:
                power += cells[j+1] * (1-fraction)
            for component in (65 * math.sqrt(power), 0.):
                data.append(max(0, min(255, round(127.5+component+rng.gauss(0, sigma)))))
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("captures", nargs="*", type=Path)
    parser.add_argument("--sensitivity", action="store_true",
                        help="compare synthetic 1090 MHz traffic with four noise levels at each rate")
    parser.add_argument("--binary", type=Path, default=Path("target/release/sdr-rs"))
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--rate", type=int, default=2_000_000, help="raw samples per second")
    parser.add_argument("--offset", type=int, default=0, help="VFO offset in Hz")
    parser.add_argument("--decoder", default="adsb",
                        choices=("adsb", "uat", "acars", "ais", "aprs", "same"))
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--expect-silence", action="store_true",
                        help="fail on any report from a noise-only capture")
    parser.add_argument("--min-reports", type=int, default=0,
                        help="minimum report count for each new capture")
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    if args.sensitivity:
        if args.captures or args.decoder != "adsb" or args.offset or args.expect_silence:
            parser.error("--sensitivity needs centered ADS-B and no input files")
        print("Samples/s   Noise SD   Build   Unique of 256")
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "trial.cu8"
            for args.rate in (2_000_000, 2_400_000):
                for sigma in (0, 4, 10, 15):
                    path.write_bytes(synthetic(args.rate, sigma))
                    for name, exe in (("old", args.baseline), ("new", args.binary)):
                        if exe is not None:
                            result = replay(exe, path, args)[0]
                            print(args.rate, sigma, name, result[3], sep="   ")
        return
    if not args.captures:
        parser.error("Supply at least one capture or --sensitivity")
    print("Capture   Build   Reports   Mode S   Corrected   IDs (up to 4096)   Median ms   CPU ms   Peak MiB")
    for path in args.captures:
        for label, exe in (("old", args.baseline), ("new", args.binary)):
            if exe is None:
                continue
            times, cpus, peaks = [], [], []
            previous = None
            for _ in range(args.repeat):
                result, elapsed, cpu, rss = replay(exe, path, args)
                if previous is not None and result != previous:
                    raise RuntimeError(f"Inconsistent counts for {path.name} ({label})")
                previous = result
                times.append(elapsed)
                if cpu is not None:
                    cpus.append(cpu)
                    peaks.append(rss)
            print(path.name, label, *result, f"{median(times)*1000:.1f}",
                  f"{median(cpus)*1000:.1f}" if cpus else "-",
                  f"{max(peaks):.1f}" if peaks else "-", sep="   ")
            if args.expect_silence and result[0]:
                raise RuntimeError(f"Unexpected reports on {path.name} ({label})")
            if label == "new" and result[0] < args.min_reports:
                raise RuntimeError(f"Too few reports on {path.name}")


if __name__ == "__main__":
    main()
