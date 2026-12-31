"""Compare every stereo float sample, including delay, on matching I/Q replays.

Use cf32 files named MODE_description.cf32 at 1.024 MS/s, offset +125 kHz.
The signals should contain nonzero audio. No audio files are retained.
"""
import argparse
from pathlib import Path
import struct
import subprocess
import tempfile


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("baseline", type=Path)
    ap.add_argument("captures", type=Path)
    ap.add_argument("--binary", type=Path, default=Path("target/release/sdr-rs"))
    ap.add_argument("--offset", type=int, default=125000)
    ap.add_argument("--rate", type=int, default=1024000)
    args = ap.parse_args()
    count = frames = 0
    with tempfile.TemporaryDirectory() as dest:
        for path in sorted(args.captures.glob("*.cf32")):
            mode = path.stem.split("_")[0].lower()
            for nr in ("auto", "0", "65"):
                audio = []
                for i, binary in enumerate((args.baseline, args.binary)):
                    target = Path(dest) / f"{i}.wav"
                    subprocess.run([str(binary.resolve()), "--source", "raw", "--address",
                                    str(path.resolve()), "--format", "cf32", "--mode",
                                    "nfm" if mode == "fm" else mode, "--rate", str(args.rate),
                                    "--offset", str(args.offset), "--audio-format", "float32",
                                    "--audio-nr", nr, "--audio-out", str(target)], check=True,
                                   cwd=dest, stdout=subprocess.DEVNULL)
                    data = target.read_bytes()
                    target.unlink()
                    ix = data.index(b"data")
                    size = struct.unpack_from("<I", data, ix+4)[0]
                    samples = data[ix+8:ix+8+size]
                    if len(samples) != size or size < 8 or size % 8 or not any(samples):
                        raise ValueError(f"Invalid audio on {path.name}")
                    audio.append(samples)
                if audio[0] != audio[1]:
                    raise ValueError(f"Audio changed on {path.name}, NR {nr}")
                frames += len(audio[0]) // 8
                count += 1
    if not count:
        ap.error("No cf32 captures")
    print(count, "identical pairs,", frames, "stereo frames")


if __name__ == "__main__":
    main()
