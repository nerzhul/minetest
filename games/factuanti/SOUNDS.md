# Factuanti sound assets

All game sounds are **synthesized** by `generate_sounds.py` (game root —
Python stdlib DSP + ffmpeg for loudness normalization and Vorbis encoding).
The served `sounds/` dir holds media files only (the media protocol announces
every file in it). No third-party samples are used — the assets are original
generated content, released with the game (CC0 dedication).

## Regenerating

```sh
python3 generate_sounds.py          # writes *.ogg into sounds/
```

Requirements: `python3` (stdlib only) and `ffmpeg` with `libvorbis` on `PATH`.
The DSP synthesis is deterministic: every sound is seeded from its own name, so
regenerating without DSP changes reproduces identical audio. The OGG container
serial number varies per run (ffmpeg muxer) — re-encoding yields functionally
identical files with new content hashes (the media cache re-downloads them
once).

## Design

Each sound is a layered one-shot: a filtered-noise transient, a resonant body
(inharmonic partials for metal/glass/machine, harmonic partials for wood, low
thumps for dirt/stone), a debris tail for break sounds, exponential-decay
envelopes, a gentle tanh soft clip and edge fades. Loudness targets EBU R128
I = -16 LUFS / TP = -1.5 dBTP (two-pass `loudnorm`; single-pass fallback for
one-shots below the 400 ms gating window). Mono, 44.1 kHz, Vorbis q:a 4.

Timing constraints:

- dig sounds stay under the ~0.286 s dig-animation cycle (the engine re-triggers
  the punch sound once per cycle — `src/client/camera.cpp`);
- footsteps stay short (they fire per view-bob step);
- break sounds (0.55–0.85 s) are played once and may carry a longer tail.

## Naming and wiring

| Pattern | Played when | Engine field |
|---|---|---|
| `factuanti_dig_<mat>` | repeated while mining | `ContentFeatures.sound_dig` |
| `factuanti_dug_<mat>` | block breaks | `ContentFeatures.sound_dug` |
| `factuanti_step_<mat>` | walking on the node | `ContentFeatures.sound_footstep` |
| `factuanti_place_<mat>` | placing the node item | `ItemDefinition.sound_place` |
| `factuanti_place_failed` | a placement is refused | `ItemDefinition.sound_place_failed` |
| `player_jump` / `player_damage` / `player_falling_damage` | player feedback | hardcoded names in `src/client/sound_maker.cpp` |

The sound names are assigned per node in `factory_rust/src/nodes.rs` and cross
the Rust→C++ bridge through the `SoundSpecPod` fields of `NodeDefPod`
(`src/factuanti/node_registration.h`). Playback gains live in the same
`SoundSpecPod` (dig/step are trimmed down — they repeat; break/place are
near unity). A Rust guard test rejects any diggable node without a dig sound.