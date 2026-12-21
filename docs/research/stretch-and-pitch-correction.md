# Stretching and pitch correction: two papers, and what came of them

## The papers

1. O. Perrotin and C. d'Alessandro, "Target Acquisition vs. Expressive Motion: Dynamic Pitch
   Warping for Intonation Correction", *ACM Transactions on Computer-Human Interaction* 23(3),
   Article 17, May 2016 (21 pp.). Referred to below as **DPW**.
2. G. Evangelista, "Time and Frequency Warping Musical Signals", chapter 11 of *DAFX – Digital
   Audio Effects*, ed. U. Zölzer, Wiley 2002, pp. 439–463. Referred to below as **Warping**.

### What each says that bears on mms

**DPW.**
- Pitch correction should tell *target acquisition* (a note held, aiming at a pitch) apart from
  *expressive motion* (vibrato, scoops, glides), and correct only the first (p. 17:1–17:2).
- Its test for a held note: the pitch stays within a detection interval *I* for a critical time
  *Tc*, so a note is held when it moves slower than *AVc = I/Tc* (p. 17:7–17:8).
  - Suggested settings are *I* = 0.1 semitone and *Tc* ≈ 250 ms.
  - A ±0.1-semitone vibrato at 5 Hz moves at about 2 semitones/s, far faster than *AVc*, so it
    is left alone (p. 17:8).
- The correction warps the pitch axis by a curve through the target note and the scale's notes
  either side (eq. 1, p. 17:7). The curve is straight at the neighbours and bent so the pitch at
  the trigger lands on the note (eq. 2, the curvature γ0).
  - The bend moves in over a transition time *Tt*, 50–140 ms in the experiments (p. 17:8–17:10).
  - The correction lets go when the next scale note is reached, where the curve meets the
    identity, so nothing jumps (p. 17:10, Algorithms 1–3 on p. 17:9).
- Onset correction and contour correction are separate cases (p. 17:7–17:8), with settings A, B
  and C in Table I (p. 17:10).

**Warping.**
- *Time warping*, s(θ(t)), is a resampling by any rising map θ (p. 440–441). A stretch is a
  time-warping map, and it may be reshaped freely as long as it keeps rising.
- *Frequency warping* by a chain of allpass sections (Laguerre / dispersive delay lines) moves
  every partial along a warping map θ(ω). With the √(dθ/dω) factor it preserves energy
  (eq. 11.1–11.2, p. 442–448).
  - Done by FFT it has quantization artifacts (p. 443–444).
  - The short-time Laguerre transform gives frequency-dependent time resolution: low partials
    long, high partials short (Fig. 11.8, p. 449–452). It costs O(N²) per frame.
- Time-varying warping, inharmonic pitch shifting (eq. 11.24, p. 456–458), and adding or removing
  vibrato by a time-varying warp driven by a pitch detector (§11.3.4, p. 460).

## Stretching

### The modes as they were

| Mode | How it works |
| --- | --- |
| Off / Repitch | A resampler: a Blackman-Harris windowed sinc with 16 zero crossings, lowpassed when reading faster. The pitch moves with the speed. |
| Beats | Slices at the transients found in the file, each played at its own speed with 2 ms / 4 ms fades. |
| Stretch | WSOLA: 1024-sample grains, a hop of 512, each grain searched ±384 samples for the best fit with what was laid down (unnormalised mono correlation). |
| Tonal | Phase vocoder: 4096-sample frames, a hop of 1024, identity phase locking around peaks, and every phase reset when a frame's energy rises more than 4×. |

### What applied

Both papers point the same way.
- From DPW: correct (here, stretch) only what is steady, and leave fast motion as it is.
- From Warping: a stretch is a time-warping map θ that may be reshaped while it keeps rising.

Stretch and Tonal smear transients because every grain or frame that overlaps a hit reads it
from a slightly different place on the map, so the hit comes out several times, smeared and
partly early.

The change is an *onset-locked map*:
- Around each transient found in the file (the existing analysis, unchanged), the map has
  slope 1 as far as a grain or frame reaches either side. In that span the file is read at its
  own pace:
  - Stretch: half a grain plus the search tolerance, 896 samples.
  - Tonal: half a frame, 2048 samples.
- The time this costs or gains is made up by stretching the steady parts between transients a
  little more. The map is interpolated linearly between the held spans, with ramps at the ends.
- Where transients are close or the stretch is strong, each hold shrinks to 0.4 × the gap ×
  min(pace, 1). The map never falls; a test (`the_held_map_keeps_rising`) checks this from 0.25×
  to 4×.
- Stretch copies held grains straight: no search, the grain taken where the map says.
- Tonal, in held frames, takes the file's own phase only in bins whose power rose more than 4×
  (twice as strong in amplitude) since the frame before. Other bins keep propagating. This is a
  per-bin transient reset (Röbel's idea, in the spirit of Warping's time-varying map), so a tone
  sounding through a hit goes on unbroken.
  - The global reset on a 4× energy rise is kept.

Not used:
- Frequency warping by Laguerre chains (Warping p. 445–452). It changes duration and formants
  together, its cost is O(N²) per frame, and its multi-resolution crossovers risk incoherence
  between bands. The onset lock gets the time resolution where it matters (at hits) for nothing.
- DPW has nothing for Repitch or Beats. Repitch is a resampler, which neither paper improves on,
  and Beats already plays every slice at its own pace. Both are unchanged.

### Measurements

All taken with a scratch probe at 48 kHz (removed before committing).
- Clicks: 5 ms noise bursts every 0.25 s.
  - *Span*: the time holding 90% of a click's energy (mean / worst).
  - *Pre-echo*: the energy arriving more than 1 ms before the click, against the click.
- Tone: 220 Hz with 20 partials.
  - *Off-harmonic*: the energy away from the partials.
- Clicks over a tone are measured above 8 kHz.

**Clicks alone, span (mean / worst) and pre-echo:**

| Speed | Repitch | Stretch before | Stretch after | Tonal before | Tonal after |
| --- | --- | --- | --- | --- | --- |
| 0.5 | 2.95 ms | 8.77 / 27.46 ms, −1.8 dB | 1.47–1.49 / ≤1.62 ms, −120 dB | 29.99 / 32.5 ms, −4.0 dB | 1.47–1.49 / ≤1.62 ms, −97 dB |
| 0.8 | 1.82 ms | 1.9–2.3 / 5.2–5.75 ms* | as above | 7.63 ms, −5.5 dB | as above |
| 1.25 | 1.17 ms | 1.9–2.3 / 5.2–5.75 ms* | as above | 5.02 ms, −6.7 dB | as above |
| 1.5 | 0.97 ms | 1.9–2.3 / 5.2–5.75 ms* | as above | 6.76 / 12.29 ms, −3.9 dB | as above |

\* The range over 0.8, 1.25 and 1.5 together.

**Clicks over the tone:**

| Speed | Stretch before | Stretch after | Tonal before | Tonal after |
| --- | --- | --- | --- | --- |
| 0.5 | 20.46 / 36.52 ms, −3.2 dB | 2.21 / 6.19 ms, −13.8 dB | 29.8 ms, −3.8 dB | 1.56 / 1.77 ms, −23.5 dB |
| 0.8 | 7.69 / 19.0 ms, −3.3 dB | 4.01 / 9.12 ms, −10.2 dB | 8.8 ms, −5.8 dB | 1.53 ms, −23.5 dB |

**The tone between the clicks is as it was:**
- Tonal: off-harmonic −80.3 / −82.8 dB after, against −76.5 / −86.1 dB before.
- Stretch: −47.9 / −43.0 dB after, against −44.4 / −44.3 dB before.

**A steady tone with no hits (Tonal):**
- Off-harmonic −76.5 / −87.4 / −86.7 / −83.7 dB before, −86.0 / −80.3 / −87.4 / −81.1 dB after
  (at 0.5 / 0.8 / 1.25 / 1.5).
- Harmonic levels unchanged (0.00 dB); pitch within 0.15 cent.

**One cost, in Stretch:**
- Where the analysis finds onsets in a pure tone (it rarely does), the straight-copied grains
  leave seams: about −16.5 dB off-harmonic and +6 cents at 0.8.
- With real hits the straight copy is what keeps them whole. Searching in held grains instead
  put a worst span of 95 ms and −3.3 dB of pre-echo back.

**CPU:** 20 s of stereo at 1.25×, test profile: Repitch 0.067 s, Beats 0.006 s, Stretch 0.15 s,
Tonal 0.14 s, about what it was.

**Analysis untouched:**
- Beat and transient analysis (`audio_data.rs`) is untouched, so quantization and beat grids
  cannot change.
- The snapshot now gives Stretch and Tonal the file's transients as their onsets (none while the
  analysis is pending). Beats keeps transients, falling back to markers. Off and Repitch get none.
