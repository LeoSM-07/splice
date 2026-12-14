#!/usr/bin/env python3
"""Offline check of the Labs audio modes' filter chains (see src/audio_modes.rs).

Generates two synthetic 30 s test clips in a temp directory -- a stereo clip with quiet dialogue
and loud booms, and a 5.1 clip whose dialogue sits in FC -- then runs the exact mpv/ffmpeg filter
graphs and reports:
  * night mode: integrated loudness, LRA and true peak before/after;
  * dialogue boost (stereo): RMS change in the 1-4 kHz speech band and the 60-300 Hz lows;
  * dialogue boost (5.1): RMS change of the pan downmix vs a standard 5.1 stereo downmix.

Usage: scripts/audio_modes_check.py
"""
import math, random, re, struct, subprocess, sys, tempfile, wave
from pathlib import Path

SR = 48000
DUR = 30.0
N = int(SR * DUR)

NIGHT = "acompressor=threshold=-24dB:ratio=4:attack=10:release=300:makeup=4,loudnorm=I=-20:TP=-2:LRA=7,aresample=48000"
SPEECH_EQ = "highpass=f=120:poles=2,equalizer=f=2500:t=q:w=0.7:g=4"
PAN_51 = "pan=stereo|FL=0.5*c0+0.9*c2+0.3*c4|FR=0.5*c1+0.9*c2+0.3*c5"
DEFAULT_51 = "pan=stereo|FL=0.414*c0+0.707*c2+0.414*c4|FR=0.414*c1+0.707*c2+0.414*c5"

def envelope(t):
    phrase = 0.0
    for start, end in ((0.5, 4.5), (6.5, 11.5), (13.5, 19.5), (21.5, 24.5), (26.0, 29.5)):
        if start <= t < end:
            edge = min(1.0, (t - start) / 0.15, (end - t) / 0.15)
            phrase = max(phrase, edge)
    syl = abs(math.sin(math.pi * 3.2 * t)) ** 0.8
    return phrase * (0.25 + 0.75 * syl)

def boom_env(t):
    for start, length in ((5.0, 1.2), (12.0, 1.2), (20.0, 1.3), (25.0, 0.8)):
        if start <= t < start + length:
            d = t - start
            return math.exp(-d * 2.3) * min(1.0, d / 0.01)
    return 0.0

def speech(t):
    f0 = 135.0 + 18.0 * math.sin(2 * math.pi * 0.7 * t)
    s = (0.30 * math.sin(2 * math.pi * f0 * t) + 0.35 * math.sin(2 * math.pi * 620.0 * t)
         + 0.28 * math.sin(2 * math.pi * 1250.0 * t) + 0.22 * math.sin(2 * math.pi * 2500.0 * t)
         + 0.12 * math.sin(2 * math.pi * 3300.0 * t))
    return s * envelope(t)

def write_wav(path, channels):
    with wave.open(str(path), "wb") as w:
        w.setnchannels(len(channels))
        w.setsampwidth(2)
        w.setframerate(SR)
        frames = bytearray()
        for i in range(N):
            for ch in channels:
                frames += struct.pack("<h", int(round(max(-1.0, min(1.0, ch[i])) * 32767)))
        w.writeframes(frames)

def make_clips(out):
    rnd = random.Random(7)
    sl, sr_ = [0.0] * N, [0.0] * N
    lp_l = lp_r = 0.0
    for i in range(N):
        t = i / SR
        sp, be = speech(t), boom_env(t)
        nl, nr = rnd.uniform(-1, 1), rnd.uniform(-1, 1)
        lp_l = 0.92 * lp_l + 0.08 * nl
        lp_r = 0.92 * lp_r + 0.08 * nr
        low = 0.30 * math.sin(2 * math.pi * 52.0 * t) + 0.14 * math.sin(2 * math.pi * 78.0 * t)
        sl[i] = 0.065 * sp + 0.035 * lp_l + be * (0.34 * nl + low)
        sr_[i] = 0.065 * sp + 0.035 * lp_r + be * (0.34 * nr + low)
    write_wav(out / "stereo.wav", [sl, sr_])

    fl, fr, fc, lfe, bl, br = ([0.0] * N for _ in range(6))
    lp = [0.0] * 4
    for i in range(N):
        t = i / SR
        sp, be = speech(t), boom_env(t)
        ns = [rnd.uniform(-1, 1) for _ in range(4)]
        for k in range(4):
            lp[k] = 0.92 * lp[k] + 0.08 * ns[k]
        low = math.sin(2 * math.pi * 52.0 * t) * 0.14
        fl[i] = 0.035 * sp + 0.08 * lp[0] + be * 0.35 * ns[0] + low * be
        fr[i] = 0.035 * sp + 0.08 * lp[1] + be * 0.35 * ns[1] + low * be
        fc[i] = 0.26 * sp + 0.03 * lp[2] + be * 0.30 * ns[2]
        lfe[i] = 0.25 * math.sin(2 * math.pi * 45.0 * t) * (0.3 + 0.7 * envelope(t)) + be * 0.55 * math.sin(2 * math.pi * 55.0 * t)
        bl[i] = 0.10 * lp[2] + be * 0.20 * ns[2]
        br[i] = 0.10 * lp[3] + be * 0.20 * ns[3]
    write_wav(out / "surround51.wav", [fl, fr, fc, lfe, bl, br])

def run(args):
    return subprocess.run(["ffmpeg", "-hide_banner", "-nostats", *args, "-f", "null", "-"],
                          capture_output=True, text=True)

def loudness(path, af="anull", graph=None):
    chain = graph if graph is not None else f"[0:a]{af},ebur128=peak=true[out]"
    r = run(["-i", str(path), "-filter_complex", chain, "-map", "[out]"])
    text = r.stderr
    def grab(pat):
        # ebur128 also prints a running line per second; the last match is the summary.
        vals = re.findall(pat, text)
        return float(vals[-1]) if vals else float("nan")
    return (grab(r"I:\s+(-?[\d.]+) LUFS"), grab(r"LRA:\s+(-?[\d.]+) LU"), grab(r"Peak:\s+(-?[\d.]+) dBFS"))

def band_rms(path, chain, start, length):
    r = run(["-ss", str(start), "-t", str(length), "-i", str(path),
             "-af", f"{chain},astats=metadata=0:reset=0"])
    vals = re.findall(r"RMS level dB:\s*(-?[\d.]+)", r.stderr)
    return sum(float(v) for v in vals) / max(1, len(vals))

def main():
    with tempfile.TemporaryDirectory(prefix="splice-audio-modes-") as tmp:
        d = Path(tmp)
        make_clips(d)
        stereo = d / "stereo.wav"
        surround = d / "surround51.wav"
        print("Test clips: synthetic 30 s stereo (quiet dialogue + 4 loud booms) and 5.1 (dialogue in FC)")

        base = loudness(stereo)
        night = loudness(stereo, NIGHT)
        both = loudness(stereo, f"{SPEECH_EQ},{NIGHT}")
        print(f"\nNight mode chain:\n  {NIGHT}")
        print(f"  input:     I {base[0]:.1f} LUFS, LRA {base[1]:.1f} LU, true peak {base[2]:+.1f} dBFS")
        print(f"  night:     I {night[0]:.1f} LUFS, LRA {night[1]:.1f} LU, true peak {night[2]:+.1f} dBFS")
        print(f"  LRA change: {night[1] - base[1]:+.1f} LU; peak change: {night[2] - base[2]:+.1f} dB")
        print(f"  dialogue+night: I {both[0]:.1f} LUFS, LRA {both[1]:.1f} LU, true peak {both[2]:+.1f} dBFS")

        sp0 = band_rms(stereo, "highpass=f=1000,lowpass=f=4000", 6.5, 5)
        sp1 = band_rms(stereo, f"{SPEECH_EQ},highpass=f=1000,lowpass=f=4000", 6.5, 5)
        lo0 = band_rms(stereo, "highpass=f=60,lowpass=f=300", 6.5, 5)
        lo1 = band_rms(stereo, f"{SPEECH_EQ},highpass=f=60,lowpass=f=300", 6.5, 5)
        all0 = band_rms(stereo, "anull", 6.5, 5)
        all1 = band_rms(stereo, SPEECH_EQ, 6.5, 5)
        print(f"\nDialogue boost (stereo chain):\n  {SPEECH_EQ}")
        print(f"  speech band 1-4 kHz RMS: {sp0:.2f} -> {sp1:.2f} dBFS ({sp1 - sp0:+.2f} dB)")
        print(f"  lows 60-300 Hz RMS:      {lo0:.2f} -> {lo1:.2f} dBFS ({lo1 - lo0:+.2f} dB)")
        print(f"  full-band RMS:           {all0:.2f} -> {all1:.2f} dBFS ({all1 - all0:+.2f} dB)")

        pan0 = band_rms(surround, DEFAULT_51, 8.0, 3)
        pan1 = band_rms(surround, PAN_51, 8.0, 3)
        print(f"\nDialogue boost (5.1 chain):\n  {PAN_51}")
        print(f"  speech phrase RMS: standard downmix {pan0:.2f} dBFS -> centre-weighted {pan1:.2f} dBFS ({pan1 - pan0:+.2f} dB)")

if __name__ == "__main__":
    sys.exit(main())
