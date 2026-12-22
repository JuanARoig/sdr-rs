"""Check FM demodulation, recording and stream continuity with speakers off."""
import argparse
from array import array
import cmath
import math
from pathlib import Path
import random
import re
import socket
import subprocess
import tempfile
import threading
import time
import wave

RATE = 480000
AUDIO = 48000


def signal(path, noise, adjacent):
    rng = random.Random(17)
    phase = other = 0
    data = array('f')
    for n in range(RATE):
        t = math.tau*n/RATE
        mono = 0.12*math.sin(1000*t)
        mpx = mono*(1+math.sin(38000*t)) + .09*math.sin(19000*t)
        phase += math.tau*75000*mpx/RATE
        other += math.tau*(190000+25000*math.sin(3200*t))/RATE
        z = 0.25*cmath.exp(1j*phase) + adjacent*cmath.exp(1j*other)
        data.extend([z.real+noise*rng.gauss(0, 1), z.imag+noise*rng.gauss(0, 1)])
    with path.open('wb') as stream:
        for _ in range(3):
            data.tofile(stream)


def levels(frames):
    def db(x):
        return 20*math.log10(max(1e-12, x))

    def tone(v, freq):
        step = -1j*math.tau*freq/AUDIO
        return abs(sum(x*cmath.exp(step*i) for i, x in enumerate(v)))*2/len(v)

    left = frames[-AUDIO*2::2]
    right = frames[-AUDIO*2+1::2]
    peak = tone(left, 1000)
    rms = math.sqrt(sum(x*x for x in left)/len(left))
    residual = math.sqrt(max(0, rms**2 - peak**2/2))
    metrics = dict(tone_dbfs=db(peak), separation_db=db(peak)-db(tone(right, 1000)),
                   sinad_db=db(rms)-db(residual), adjacent_tone_rejection_db=db(peak)-db(tone(left, 3200)),
                   clipped=sum(abs(x) >= .9999 for x in left))
    print(" ".join(f"{k}={v:.2f}" for k, v in metrics.items()), flush=True)
    return metrics


def test_fm(exe, folder):
    for label, noise, adjacent in [('clean', 0, 0), ('noisy', 0.09, 0), ('adjacent', 0, .6)]:
        iq = folder/(label+'.cf32')
        out = folder/(label+'.wav')
        signal(iq, noise, adjacent)
        subprocess.run([exe, '--source', 'raw', '--address', iq, '--format', 'cf32',
                        '--rate', str(RATE), '--mode', 'wfm', '--bandwidth', '150000',
                        '--fm-follow-bandwidth', '--audio-out', out],
                       check=True, capture_output=True, timeout=30)
        with wave.open(str(out)) as f:
            assert f.getnframes() == AUDIO*3 and f.getframerate() == AUDIO
            data = array('h', f.readframes(AUDIO*3))
        print(label, end=' ')
        m = levels([i/32768 for i in data])
        if m['tone_dbfs'] < -65 or m['clipped'] or (label == 'clean' and m['separation_db'] < 10):
            raise RuntimeError(f"Check failed for {label}")


def soak(exe, folder, duration):
    output = folder/'mix.wav'
    sizes = []
    times = []
    with socket.socket() as server:
        server.bind(('127.0.0.1', 0))
        server.listen()
        server.settimeout(10)

        def collect():
            with server.accept()[0] as stream:
                while chunk := stream.recv(65536):
                    times.append(time.monotonic())
                    sizes.append(len(chunk))

        thread = threading.Thread(target=collect, daemon=True)
        thread.start()
        start = time.monotonic()
        command = [exe, '--seconds', str(duration), '--realtime', '--mode', 'wfm',
                   '--vfo', 'nfm:60000', '--vfo', 'am:-60000', '--fft', '16384',
                   '--audio-out', output, '--tcp-audio', '127.0.0.1:'+str(server.getsockname()[1]),
                   '--tcp-connect']
        run = subprocess.run(command, text=True, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, timeout=duration+30)
        thread.join(10)
    if run.returncode or not times:
        raise RuntimeError(run.stdout)
    with wave.open(str(output)) as f:
        count = f.getnframes()
    print(f"{duration}s, recording={count} frames, TCP={sum(sizes)//4} frames, "
          f"first packet={times[0]-start:.3f}s, elapsed={time.monotonic()-start:.2f}s")
    if count != duration*AUDIO or sum(sizes) != 4*count or re.search("dropping|underrun", run.stdout):
        raise RuntimeError(run.stdout)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('exe')
    parser.add_argument('--soak', type=int, default=0, metavar='SECONDS')
    parser.add_argument('--keep', type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        target = args.keep or Path(temp)
        if args.keep:
            target.mkdir()
        test_fm(args.exe, target)
        if args.soak:
            soak(args.exe, target, args.soak)
