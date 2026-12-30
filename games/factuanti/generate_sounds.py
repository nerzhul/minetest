#!/usr/bin/env python3
"""Factuanti sound palette synthesizer.

Generates the game's OGG Vorbis sound assets from pure DSP (Python stdlib
only — no numpy): material-specific dig / break / footstep / place one-shots
plus the three hardcoded player feedback sounds (player_jump, player_damage,
player_falling_damage — the names are hardcoded in src/client/sound_maker.cpp).

Each sound is a layered synthesis:

  * a transient (filtered noise click),
  * a resonant body — inharmonic partials for metal/glass/machine, harmonic
    partials for wood, a low thump for dirt/stone,
  * a debris tail (scattered grains) for the break sounds,
  * exponential-decay envelopes, a gentle tanh soft clip and edge fades.

Loudness is normalized with ffmpeg's two-pass EBU R128 loudnorm (target
I = -16 LUFS, TP = -1.5 dBTP) before Vorbis encoding (q:a 4, mono, 44.1 kHz).

Usage:
    python3 generate_sounds.py [output_dir]   # default: <game>/sounds

Requirements: ffmpeg (with libvorbis) on PATH. Generation is deterministic:
every sound is seeded from its own name. The generator and its documentation
live at the game root (games/factuanti/) — the served sounds/ dir must hold
media files only.
"""

import json
import math
import os
import random
import re
import struct
import subprocess
import sys
import tempfile
import wave

SR = 44100

# --------------------------------------------------------------------------
# DSP primitives (pure stdlib)
# --------------------------------------------------------------------------


def env_exp(n, tau, attack_s=0.001):
    """Linear attack then exponential decay envelope, length n samples."""
    atk = max(1, int(attack_s * SR))
    out = []
    for i in range(n):
        if i < atk:
            out.append(i / atk)
        else:
            out.append(math.exp(-(i - atk) / SR / tau))
    return out


def one_pole_lp(x, fc):
    a = 1.0 - math.exp(-2.0 * math.pi * fc / SR)
    y = 0.0
    out = []
    for s in x:
        y += a * (s - y)
        out.append(y)
    return out


def one_pole_hp(x, fc):
    lp = one_pole_lp(x, fc)
    return [s - l for s, l in zip(x, lp)]


def biquad_bp(x, f0, q):
    """RBJ bandpass, constant peak gain, state carried across the signal."""
    w0 = 2.0 * math.pi * f0 / SR
    cw = math.cos(w0)
    alpha = math.sin(w0) / (2.0 * q)
    a0 = 1.0 + alpha
    b0 = alpha / a0
    b2 = -alpha / a0
    a1 = -2.0 * cw / a0
    a2 = (1.0 - alpha) / a0
    x1 = x2 = y1 = y2 = 0.0
    out = []
    for s in x:
        y = b0 * s + b2 * x2 - a1 * y1 - a2 * y2
        out.append(y)
        x2, x1 = x1, s
        y2, y1 = y1, y
    return out


def sweep_bp(x, f_start, f_end, q, block=256):
    """Bandpass whose center frequency glides f_start -> f_end (blockwise)."""
    n = len(x)
    out = []
    x1 = x2 = y1 = y2 = 0.0
    for start in range(0, n, block):
        t = start / max(1, n)
        f0 = f_start * (f_end / f_start) ** t
        w0 = 2.0 * math.pi * f0 / SR
        cw = math.cos(w0)
        alpha = math.sin(w0) / (2.0 * q)
        a0 = 1.0 + alpha
        b0 = alpha / a0
        b2 = -alpha / a0
        a1 = -2.0 * cw / a0
        a2 = (1.0 - alpha) / a0
        for s in x[start:start + block]:
            y = b0 * s + b2 * x2 - a1 * y1 - a2 * y2
            out.append(y)
            x2, x1 = x1, s
            y2, y1 = y1, y
    return out


def additive(n, partials, pitch=1.0):
    """Sum of exponentially decaying sine partials.

    partials: list of (freq_hz, amp, tau_s).
    """
    out = [0.0] * n
    for f, amp, tau in partials:
        f *= pitch
        w = 2.0 * math.pi * f / SR
        env = env_exp(n, tau, attack_s=0.0005)
        for i in range(n):
            out[i] += amp * env[i] * math.sin(w * i)
    return out


def bend_sine(n, f_start, f_end, tau, pitch=1.0):
    """Sine with an exponential frequency glide f_start -> f_end."""
    out = []
    phase = 0.0
    for i in range(n):
        t = i / SR
        frac = 1.0 - math.exp(-t / (tau * 2.0))
        f = (f_start + (f_end - f_start) * frac) * pitch
        phase += 2.0 * math.pi * f / SR
        out.append(math.exp(-t / tau) * math.sin(phase))
    return out


def noise(rng, n):
    return [rng.uniform(-1.0, 1.0) for _ in range(n)]


def am_flutter(x, depth, rate_hz, rng):
    """Multiply by a smooth random LFO in [1-depth, 1.0] (granular feel)."""
    step = max(1, int(SR / rate_hz))
    target = 1.0
    cur = 1.0
    a = 1.0 - math.exp(-2.0 * math.pi * (rate_hz * 2.0) / SR)
    out = []
    for i, s in enumerate(x):
        if i % step == 0:
            target = 1.0 - depth * rng.random()
        cur += a * (target - cur)
        out.append(s * cur)
    return out


def mix(layers):
    """layers: list of (signal, gain). All signals must share the length."""
    n = len(layers[0][0])
    out = [0.0] * n
    for sig, gain in layers:
        for i in range(n):
            out[i] += gain * sig[i]
    return out


def place_grains(base, grains, rng, pitch=1.0):
    """Add small noise grains at random offsets.

    grains: list of (offset_s, duration_s, filter_fn, gain).
    """
    out = list(base)
    n = len(out)
    for off_s, dur_s, filt, gain in grains:
        start = int(off_s * SR)
        m = int(dur_s * SR)
        g = noise(rng, m)
        g = filt(g, pitch)
        env = env_exp(m, dur_s / 3.0, attack_s=0.0008)
        for i in range(m):
            j = start + i
            if 0 <= j < n:
                out[j] += gain * env[i] * g[i]
    return out


def finalize(x, drive=1.0, peak_dbfs=-3.0, fade_ms=4.0):
    """DC removal, tanh soft clip, edge fades, peak normalize."""
    mean = sum(x) / len(x)
    peak = 0.0
    out = []
    for s in x:
        s = (s - mean) * drive
        s = math.tanh(s)
        out.append(s)
        peak = max(peak, abs(s))
    fade = int(fade_ms * SR / 1000.0)
    for i in range(min(fade, len(out))):
        out[i] *= i / fade
        out[-(i + 1)] *= i / fade
    if peak > 1e-9:
        target = 10.0 ** (peak_dbfs / 20.0)
        k = target / peak
        out = [s * k for s in out]
    return out


def render(name, dur_s, builder, rng):
    n = int(dur_s * SR)
    x = builder(rng, n)
    return finalize(x)


def write_wav(path, x):
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        frames = bytearray()
        for s in x:
            v = int(max(-1.0, min(1.0, s)) * 32767)
            frames += struct.pack("<h", v)
        w.writeframes(bytes(frames))


# --------------------------------------------------------------------------
# Material recipes
# --------------------------------------------------------------------------
#
# Every dig sound stays under the ~0.286 s dig-animation cycle (the punch
# event re-triggers it — src/client/camera.cpp), footsteps stay short, and
# break sounds may be longer (played once).


def _thump(rng, n, f0, f1, tau, gain):
    return (bend_sine(n, f0, f1, tau) , gain)


def dig_dirt(rng, n):
    th = bend_sine(n, 135, 72, 0.05)
    crunch = one_pole_lp(noise(rng, n), 420)
    env = env_exp(n, 0.045)
    return mix([(th, 0.8), ([c * e for c, e in zip(crunch, env)], 0.55)])


def dig_sand(rng, n):
    gran = biquad_bp(noise(rng, n), 1800, 0.8)
    gran = am_flutter(gran, 0.55, 55, rng)
    env = env_exp(n, 0.055)
    th = bend_sine(n, 95, 70, 0.03)
    return mix([([g * e for g, e in zip(gran, env)], 0.7), (th, 0.25)])


def dig_stone(rng, n):
    click = one_pole_hp(noise(rng, n), 2200)
    env_c = env_exp(n, 0.007, attack_s=0.001)
    modes = additive(n, [(430, 0.5, 0.05), (905, 0.3, 0.032), (1560, 0.15, 0.02)])
    grains = []
    for _ in range(4):
        grains.append((rng.uniform(0.02, 0.14), 0.03,
                       lambda g, p: biquad_bp(g, 2800 * p, 1.2),
                       rng.uniform(0.15, 0.3)))
    x = mix([([c * e for c, e in zip(click, env_c)], 0.8), (modes, 0.6)])
    return place_grains(x, grains, rng)


def dig_wood(rng, n):
    transient = one_pole_lp(noise(rng, n), 1600)
    env_t = env_exp(n, 0.012, attack_s=0.0008)
    modes = additive(n, [(235, 0.7, 0.09), (470, 0.45, 0.06),
                         (705, 0.28, 0.04), (940, 0.15, 0.028)])
    body = bend_sine(n, 120, 95, 0.04)
    return mix([([t * e for t, e in zip(transient, env_t)], 0.5),
                (modes, 0.75), (body, 0.3)])


def dig_leaves(rng, n):
    rustle = biquad_bp(noise(rng, n), 4200, 0.7)
    rustle = am_flutter(rustle, 0.6, 90, rng)
    env = env_exp(n, 0.075, attack_s=0.008)
    shimmer = one_pole_hp(noise(rng, n), 6000)
    env_s = env_exp(n, 0.05, attack_s=0.01)
    return mix([([r * e for r, e in zip(rustle, env)], 0.6),
                ([s * e for s, e in zip(shimmer, env_s)], 0.15)])


def dig_metal(rng, n):
    click = one_pole_hp(noise(rng, n), 3000)
    env_c = env_exp(n, 0.005, attack_s=0.0006)
    ring = additive(n, [(1180, 0.5, 0.11), (2740, 0.32, 0.075),
                        (5010, 0.18, 0.05), (7920, 0.1, 0.032)])
    rock = bend_sine(n, 185, 150, 0.045)
    grit = one_pole_lp(noise(rng, n), 500)
    env_g = env_exp(n, 0.03)
    return mix([([c * e for c, e in zip(click, env_c)], 0.55), (ring, 0.6),
                (rock, 0.35), ([g * e for g, e in zip(grit, env_g)], 0.2)])


def dig_machine(rng, n):
    thud = bend_sine(n, 96, 70, 0.06)
    ring = additive(n, [(525, 0.5, 0.10), (1015, 0.3, 0.07),
                        (1790, 0.18, 0.045), (2680, 0.1, 0.03)])
    clank = biquad_bp(noise(rng, n), 950, 1.0)
    env_k = env_exp(n, 0.018, attack_s=0.0008)
    return mix([(thud, 0.75), (ring, 0.55), ([c * e for c, e in zip(clank, env_k)], 0.4)])


def dig_glass(rng, n):
    click = one_pole_hp(noise(rng, n), 4000)
    env_c = env_exp(n, 0.004, attack_s=0.0005)
    ring = additive(n, [(2450, 0.45, 0.085), (3630, 0.3, 0.06),
                        (6370, 0.18, 0.04), (9550, 0.1, 0.026)])
    return mix([([c * e for c, e in zip(click, env_c)], 0.4), (ring, 0.55)])


DIG_RECIPES = {
    "dirt": (dig_dirt, 0.26),
    "sand": (dig_sand, 0.24),
    "stone": (dig_stone, 0.26),
    "wood": (dig_wood, 0.30),
    "leaves": (dig_leaves, 0.24),
    "metal": (dig_metal, 0.30),
    "machine": (dig_machine, 0.30),
    "glass": (dig_glass, 0.24),
}


def render_dig(mat, rng, scale=1.0, pitch=1.0, gain=1.0, debris=True):
    """Render a dig sound; scale stretches decays, pitch shifts frequencies."""
    fn, dur = DIG_RECIPES[mat]
    n = int(dur * scale * SR)
    x = fn(rng, n)
    if pitch != 1.0:
        # crude pitch shift: resample by an integer-ish ratio via linear interp
        ratio = pitch
        m = int(n * ratio)
        out = []
        for i in range(m):
            j = i / ratio
            k = int(j)
            frac = j - k
            a = x[k] if k < n else 0.0
            b = x[k + 1] if k + 1 < n else 0.0
            out.append(a + (b - a) * frac)
        x = out
        n = m
    if debris and mat not in ("leaves",):
        grains = []
        for _ in range(7):
            grains.append((rng.uniform(0.05, 0.5) * scale, 0.035,
                           lambda g, p: one_pole_lp(biquad_bp(g, 2400 * p, 1.0), 3000),
                           rng.uniform(0.10, 0.24)))
        settle_f = {"dirt": (85, 55), "sand": (90, 60), "stone": (80, 52),
                    "wood": (95, 62), "metal": (88, 58), "machine": (82, 54),
                    "glass": (0, 0)}.get(mat, (85, 55))
        if settle_f[0]:
            x = place_grains(x, grains, rng, pitch)
            x = mix([(x, 1.0), (bend_sine(len(x), settle_f[0], settle_f[1], 0.09), 0.35 * gain)])
        else:
            x = place_grains(x, grains, rng, pitch)
    if gain != 1.0:
        x = [s * gain for s in x]
    return finalize(x)


def break_sound(mat, rng):
    """Block-break: the dig character stretched + debris + settle."""
    if mat == "leaves":
        n = int(0.55 * SR)
        rustle = biquad_bp(noise(rng, n), 3800, 0.7)
        rustle = am_flutter(rustle, 0.65, 70, rng)
        env = env_exp(n, 0.18, attack_s=0.01)
        x = mix([([r * e for r, e in zip(rustle, env)], 0.6)])
        grains = [(rng.uniform(0.05, 0.4), 0.03,
                   lambda g, p: biquad_bp(g, 3000 * p, 1.0),
                   rng.uniform(0.08, 0.18)) for _ in range(6)]
        x = place_grains(x, grains, rng)
        return finalize(x)
    if mat == "glass":
        n = int(0.7 * SR)
        ring = additive(n, [(2450, 0.4, 0.16), (3630, 0.28, 0.11),
                            (6370, 0.16, 0.07), (9550, 0.09, 0.05)])
        x = mix([(ring, 0.55)])
        grains = [(rng.uniform(0.0, 0.45), 0.025,
                   lambda g, p: biquad_bp(g, rng.uniform(3000, 9000) * p, 2.0),
                   rng.uniform(0.08, 0.2)) for _ in range(12)]
        x = place_grains(x, grains, rng)
        return finalize(x)
    scale = 2.4 if mat in ("stone", "metal", "machine") else 2.8
    x = render_dig(mat, rng, scale=scale, debris=True)
    # extra debris pass for a fuller tail
    n = len(x)
    grains = [(rng.uniform(0.15, 0.75), 0.04,
               lambda g, p: one_pole_lp(biquad_bp(g, 1800 * p, 1.0), 2600),
               rng.uniform(0.08, 0.2)) for _ in range(8)]
    x = place_grains(x, grains, rng)
    return finalize(x)


def footstep(mat, rng):
    x = render_dig(mat, rng, scale=0.72, pitch=0.88, gain=0.55, debris=False)
    x = one_pole_lp(x, 2600)
    return finalize(x, peak_dbfs=-4.0)


def place_stone(rng, n):
    th = bend_sine(n, 115, 70, 0.085)
    click = one_pole_hp(noise(rng, n), 1800)
    env_c = env_exp(n, 0.006, attack_s=0.0008)
    modes = additive(n, [(390, 0.4, 0.05), (820, 0.22, 0.03)])
    settle = one_pole_lp(noise(rng, n), 300)
    env_s = env_exp(n, 0.05)
    return mix([([c * e for c, e in zip(click, env_c)], 0.5), (modes, 0.5),
                (th, 0.85), ([s * e for s, e in zip(settle, env_s)], 0.3)])


def place_wood(rng, n):
    modes = additive(n, [(215, 0.75, 0.10), (430, 0.45, 0.065), (645, 0.25, 0.042)])
    transient = one_pole_lp(noise(rng, n), 1400)
    env_t = env_exp(n, 0.011, attack_s=0.0008)
    th = bend_sine(n, 105, 82, 0.045)
    return mix([([t * e for t, e in zip(transient, env_t)], 0.45),
                (modes, 0.7), (th, 0.4)])


def place_metal(rng, n):
    th = bend_sine(n, 100, 72, 0.07)
    ring = additive(n, [(615, 0.5, 0.12), (1190, 0.3, 0.08), (2090, 0.16, 0.05)])
    clank = biquad_bp(noise(rng, n), 1200, 1.0)
    env_k = env_exp(n, 0.016, attack_s=0.0008)
    return mix([(th, 0.8), (ring, 0.55), ([c * e for c, e in zip(clank, env_k)], 0.4)])


def place_failed(rng, n):
    # two detuned low sines beating + dull noise + a downward bend tail
    a = bend_sine(n, 142, 142, 0.13)
    b = [math.sin(2.0 * math.pi * 149 * i / SR) * math.exp(-i / SR / 0.13)
         for i in range(n)]
    dull = one_pole_lp(noise(rng, n), 320)
    env_d = env_exp(n, 0.055)
    tail = bend_sine(n, 142, 108, 0.08)
    return mix([(a, 0.3), (b, 0.3), ([d * e for d, e in zip(dull, env_d)], 0.4),
                (tail, 0.3)])


def player_jump(rng, n):
    whoosh = sweep_bp(noise(rng, n), 500, 2200, 0.9)
    env = env_exp(n, 0.12, attack_s=0.025)
    air = one_pole_hp(noise(rng, n), 3000)
    env_a = env_exp(n, 0.06, attack_s=0.02)
    return mix([([w * e for w, e in zip(whoosh, env)], 0.5),
                ([a * e for a, e in zip(air, env_a)], 0.12)])


def player_damage(rng, n):
    impact = one_pole_lp(noise(rng, n), 480)
    env_i = env_exp(n, 0.06, attack_s=0.002)
    bend = bend_sine(n, 165, 92, 0.13)
    return mix([([i * e for i, e in zip(impact, env_i)], 0.7), (bend, 0.6)])


def player_falling_damage(rng, n):
    bend = bend_sine(n, 112, 58, 0.19)
    impact = one_pole_lp(noise(rng, n), 380)
    env_i = env_exp(n, 0.09, attack_s=0.002)
    grains = [(rng.uniform(0.05, 0.25), 0.03,
               lambda g, p: one_pole_lp(g, 900), rng.uniform(0.12, 0.25))
              for _ in range(4)]
    x = mix([([i * e for i, e in zip(impact, env_i)], 0.75), (bend, 0.8)])
    x = place_grains(x, grains, rng)
    return finalize(x, drive=1.6)


# --------------------------------------------------------------------------
# Palette
# --------------------------------------------------------------------------

PALETTE = {}
for mat in DIG_RECIPES:
    PALETTE[f"factuanti_dig_{mat}"] = ("dig", mat)
    PALETTE[f"factuanti_dug_{mat}"] = ("break", mat)
for mat in ("dirt", "sand", "stone", "wood", "metal", "leaves"):
    PALETTE[f"factuanti_step_{mat}"] = ("step", mat)
PALETTE["factuanti_place_stone"] = ("custom", place_stone)
PALETTE["factuanti_place_wood"] = ("custom", place_wood)
PALETTE["factuanti_place_metal"] = ("custom", place_metal)
PALETTE["factuanti_place_failed"] = ("custom", place_failed)
PALETTE["player_jump"] = ("custom", player_jump)
PALETTE["player_damage"] = ("custom", player_damage)
PALETTE["player_falling_damage"] = ("custom", player_falling_damage)

CUSTOM_DUR = {
    "factuanti_place_stone": 0.38, "factuanti_place_wood": 0.32,
    "factuanti_place_metal": 0.36, "factuanti_place_failed": 0.30,
    "player_jump": 0.30, "player_damage": 0.36, "player_falling_damage": 0.50,
}


def build(name, kind, arg, rng):
    if kind == "dig":
        return render_dig(arg, rng)
    if kind == "break":
        return break_sound(arg, rng)
    if kind == "step":
        return footstep(arg, rng)
    dur = CUSTOM_DUR[name]
    n = int(dur * SR)
    x = arg(rng, n)
    return finalize(x, drive=1.6 if name == "player_falling_damage" else 1.0)


# --------------------------------------------------------------------------
# Encoding: two-pass EBU R128 loudnorm + Vorbis
# --------------------------------------------------------------------------

TARGET_I = -16.0
TARGET_TP = -1.5
TARGET_LRA = 11.0


def measure_loudnorm(wav_path):
    cmd = ["ffmpeg", "-hide_banner", "-nostats", "-i", wav_path,
           "-af", f"loudnorm=I={TARGET_I}:TP={TARGET_TP}:LRA={TARGET_LRA}"
                  ":print_format=json", "-f", "null", "-"]
    res = subprocess.run(cmd, capture_output=True, text=True)
    m = re.search(r"\{[^{}]*\"input_i\"[^{}]*\}", res.stderr, re.DOTALL)
    if not m:
        return None
    try:
        j = json.loads(m.group(0))
    except json.JSONDecodeError:
        return None
    try:
        meas_i = float(j["input_i"])
    except (KeyError, ValueError):
        return None
    if meas_i <= -69.0 or math.isnan(meas_i):
        return None  # too short to measure reliably
    return j


def encode(wav_path, ogg_path):
    j = measure_loudnorm(wav_path)
    if j is not None:
        af = (f"loudnorm=I={TARGET_I}:TP={TARGET_TP}:LRA={TARGET_LRA}"
              f":measured_I={j['input_i']}:measured_TP={j['input_tp']}"
              f":measured_LRA={j['input_lra']}:measured_thresh={j['input_thresh']}"
              f":offset={j['target_offset']}:linear=true")
    else:
        # very short one-shot: single-pass dynamic normalization
        af = f"loudnorm=I={TARGET_I}:TP={TARGET_TP}:LRA={TARGET_LRA}"
    cmd = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y",
           "-i", wav_path, "-af", af, "-c:a", "libvorbis", "-q:a", "4",
           "-ac", "1", "-ar", str(SR), ogg_path]
    subprocess.run(cmd, check=True)


def main():
    script_dir = os.path.dirname(os.path.abspath(__file__))
    out_dir = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
        script_dir, "sounds")
    os.makedirs(out_dir, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        for name in sorted(PALETTE):
            kind, arg = PALETTE[name]
            rng = random.Random(f"factuanti:{name}")
            x = build(name, kind, arg, rng)
            wav = os.path.join(tmp, name + ".wav")
            write_wav(wav, x)
            ogg = os.path.join(out_dir, name + ".ogg")
            encode(wav, ogg)
            print(f"{name}.ogg  {len(x) / SR:.2f}s  {os.path.getsize(ogg)} bytes")
    print(f"\n{len(PALETTE)} sounds written to {out_dir}")


if __name__ == "__main__":
    main()