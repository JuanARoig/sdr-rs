"""Capture synthetic test cases from an installed SDR++ with the sdr-rs bridge.
No physical input, external network, audio output or changes to the user's profile.
"""

import argparse
import contextlib
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import tempfile
import threading
import time

MODES = {
    "FM": (0, 12500),
    "WFM": (1, 180000),
    "AM": (2, 10000),
    "DSB": (3, 5400),
    "USB": (4, 2700),
    "CW": (5, 500),
    "LSB": (6, 2700),
}


def capture(args, case):
    mode = case.stem.split("_")[0]
    index, width = MODES[mode]
    buf = case.read_bytes()
    if len(buf) != 2048000:
        raise ValueError("Generate the fixtures with the fidelity example first")
    with contextlib.ExitStack() as stack:
        folder = Path(stack.enter_context(tempfile.TemporaryDirectory()))

        def listen():
            s = stack.enter_context(socket.socket())
            s.bind(("127.0.0.1", 0))
            s.listen()
            s.settimeout(15)
            return s

        src, dst = listen(), listen()

        def save(name, obj):
            (folder / name).write_text(json.dumps(obj))

        plugins = args.plugins.resolve()
        bridge = args.bridge.resolve()
        instances = {
            "Network Source": "network_source",
            "Voice": "radio",
            "sdr-rs bridge": "sdr_rs_bridge",
        }
        files = [plugins / (m + bridge.suffix) for m in ("network_source", "radio")] + [
            bridge
        ]
        save(
            "config.json",
            dict(
                modulesDirectory=str(folder),
                resourcesDirectory=str(args.resources.resolve()),
                modules=list(map(str, files)),
                moduleInstances={
                    n: dict(module=m, enabled=True) for n, m in instances.items()
                },
                source="Network",
                frequency=100000000,
                vfoOffsets={"Voice": 125000},
                maximized=False,
                windowSize=dict(w=960, h=600),
            ),
        )
        save(
            "network_source_config.json",
            {
                "Network Source": dict(
                    host="127.0.0.1",
                    protocol="TCP (Client)",
                    port=src.getsockname()[1],
                    samplerate=1024000,
                    sampleType="Float32",
                )
            },
        )
        settings = dict(
            bandwidth=width,
            stereo=True,
            tone=700,
            deempMode="75us",
            squelchEnabled=False,
        )
        save("radio_config.json", {"Voice": {"selectedDemodId": index, mode: settings}})
        env = dict(
            os.environ,
            SDR_RS_BRIDGE_PORT=str(dst.getsockname()[1]),
            SDR_RS_BRIDGE_RETURN="audio=Voice",
        )
        proc = subprocess.Popen(
            [str(args.executable.resolve()), "--autostart", "-r", str(folder)],
            cwd=folder,
            env=env,
        )
        try:
            sink = stack.enter_context(dst.accept()[0])
            sink.settimeout(10)
            sink.sendall(struct.pack("<QiI", 100000000, 125000, 1))
            source = stack.enter_context(src.accept()[0])

            def write():
                try:
                    start = time.monotonic()
                    for n in range(1000):
                        i = (n % 50) * 40960
                        source.sendall(buf[i : i + 40960])
                        time.sleep(max(0, start + (n + 1) * 0.005 - time.monotonic()))
                except OSError:
                    pass

            threading.Thread(target=write, daemon=True).start()
            stream = stack.enter_context(sink.makefile("rb"))
            audio = bytearray()
            while len(audio) < 4 * 48000 * 8:
                tag, count = struct.unpack("<II", stream.read(8))
                if tag != 1 or not 0 < count <= 65536:
                    raise ValueError("Bad return stream")
                block = stream.read(count * 8)
                if len(block) != count * 8:
                    raise EOFError("Truncated return")
                audio.extend(block)
            case.with_suffix(".stereo").write_bytes(audio)
            print(case.stem, len(audio) // 8, "frames", flush=True)
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(3)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ["executable", "plugins", "resources", "bridge", "fixtures"]:
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    for case in sorted(args.fixtures.glob("*.cf32")):
        mode, _, variant = case.stem.partition("_")
        if (
            mode in MODES
            and variant in ("", "high", "offset", "left", "right", "noise")
            and not case.with_suffix(".stereo").exists()
        ):
            for attempt in range(3):
                try:
                    capture(args, case)
                    break
                except TimeoutError:
                    if attempt == 2:
                        raise
                    time.sleep(1)
            time.sleep(0.5)
