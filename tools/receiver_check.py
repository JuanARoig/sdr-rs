"""Opt-in hardware check. No speaker output or changes to persistent settings."""
from pathlib import Path
import argparse
import array
import math
import re
import socket
import subprocess
import tempfile
import time
import wave


def rig(address, request, expected):
    deadline = time.monotonic() + 3
    while True:
        try:
            sock = socket.create_connection(address, timeout=2)
            break
        except OSError:
            if time.monotonic() > deadline:
                raise
            time.sleep(.05)
    with sock, sock.makefile("rb") as replies:
        sock.sendall(request.encode())
        for want in expected:
            line = replies.readline().decode().strip()
            if line != want:
                raise RuntimeError((request, line, want))


def check(exe, directory, station, i, source, rates, gains):
    rate = rates[i % len(rates)]
    db = gains[(i // len(rates)) % len(gains)]
    gain = [] if db == "auto" else ["--gain", str(float(db))]
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        host, port = sock.getsockname()
    audio = directory / f"audio{i}.wav"
    args = [exe, *source, "--rate", str(rate), "--center", str(station - 245000),
            "--mode", "wfm", "--offset", "245000", "--seconds", "6",
            "--rigctl", f"{host}:{port}", "--audio-out", str(audio), *gain]
    with subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) as proc:
        try:
            rig((host, port), "f\nF bad\nf\n", [str(station), "RPRT -1", str(station)])
            rig((host, port), f"F {station + 25000}\nf\nF {station}\n",
                ["RPRT 0", str(station + 25000), "RPRT 0"])
            log = proc.communicate(timeout=12)[0]
        except Exception:
            proc.terminate()
            print(proc.communicate(timeout=4)[0])
            raise
    if proc.returncode or not re.search(rf"\b{rate*6} I/Q samples, 288000 stereo frames", log):
        raise RuntimeError(log)
    with wave.open(str(audio)) as wav:
        frames = array.array('h', wav.readframes(wav.getnframes()))
        if len(frames) != 576000 or wav.getframerate() != 48000 or max(frames) == min(frames):
            raise RuntimeError("Incomplete or silent recording")
        rms = math.sqrt(sum(x*x for x in frames) / len(frames))
        print(i+1, rate, gain or "auto", round(20*math.log10(rms/32768), 1), "dBFS", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe")
    parser.add_argument("--station", type=int, default=99900000)
    parser.add_argument("--cycles", type=int, choices=range(1, 101), default=10)
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--native", help="Local driver name such as limesdr or sdrplay")
    selection.add_argument("--soapy", help="SoapySDR device arguments")
    parser.add_argument("--rates", nargs="+", type=int)
    parser.add_argument("--gains", nargs="+", help="auto or numeric gain values")
    args = parser.parse_args()
    source = ["--source", "rtl"]
    if args.native or args.soapy:
        source = ["--source", "native" if args.native else "soapy", "--address", args.native or args.soapy]
        if not args.rates:
            parser.error("Specify receiver-supported --rates")
    else:
        subprocess.run([args.exe, "--list-devices"], check=True)
    rates = args.rates or [1024000, 2048000]
    if any(not 720000 <= rate <= 50000000 for rate in rates):
        parser.error("Use a rate between 720000 and 50000000 for this offset WFM test")
    gains = args.gains or (["auto"] if args.native or args.soapy else ["auto", "28"])
    with tempfile.TemporaryDirectory() as folder:
        for cycle in range(args.cycles):
            check(args.exe, Path(folder), args.station, cycle, source, rates, gains)
            time.sleep(.3)
