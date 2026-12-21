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

## Pitch Correct

A new audio effect, `src/audio/pitch_correct.rs`, with its editor in `src/ui/pitch_editor.rs`.

### Finding the pitch

The pitch is found by YIN (de Cheveigné and Kawahara, 2002). Neither paper covers detection;
Warping §11.3.4 (p. 460) assumes a pitch detector drives the warp.
- A frame is found every 4 ms, from 70 to 1100 Hz.
- The difference function is computed through FFTs.
  - It is summed over a window 1.5 times the longest period, weighted by a Hann.
  - The square-window, one-period version read a ±30-cent vibrato at 80 Hz 5.3–5.7 cents off;
    the weighted, longer window reads it within 3.8.
- The first dip of the cumulative-mean-normalised difference under 0.15 is taken as the period
  (else the lowest dip), refined by a parabola.
- Voicing: a pitch starts where the dip is under 0.25 and goes on while it is under 0.35. Under
  −60 dBFS (mean square) is silence.

Accuracy, worst over a 1.5 s note, in cents:
- Sources: a band-limited sawtooth, and the same through three formants (700, 1220 and 2600 Hz;
  a vowel).
- Vibrato: none, or ±30 cents at 5.5 Hz.

| Hz | saw, steady | vowel, steady | saw, vibrato | vowel, vibrato |
| --- | --- | --- | --- | --- |
| 80 | 0.00 | 0.00 | 2.93 | 3.82 |
| 110 | 0.02 | 0.00 | 0.51 | 1.52 |
| 165 | 0.03 | 0.01 | 0.35 | 1.42 |
| 220 | 0.10 | 0.01 | 0.42 | 1.48 |
| 330 | 0.19 | 0.01 | 0.61 | 1.73 |
| 440 | 0.29 | 0.00 | 0.85 | 0.48 |
| 660 | 0.96 | 0.02 | 1.23 | 1.97 |
| 1000 | 0.00 | 0.00 | 1.61 | 0.35 |

White noise and silence are never voiced (`noise_and_silence_have_no_pitch`).

### What pitch it makes: Dynamic Pitch Warping

The correction follows DPW's Algorithms 1–3 (p. 17:9).
- **Curve.** Eq. 1 (p. 17:7) is put on the span from the scale note below the target to the one
  above: v = ln(1 + (e^c − 1)·u)/c.
  - The paper's notes are evenly spaced, so eq. 2 gives the bend in closed form. A scale's notes
    are not evenly spaced, so the bend that takes the pitch onto the note is found by bisection
    (the curve rises with c everywhere).
- **Trigger.** The paper's detection interval *I* and critical time *Tc* are the **Tolerance**
  and **Humanize** parameters. Its transition time *Tt* is **Speed**.
- **Release.** As in the paper, reaching the next scale note lets the correction go where the
  curve is straight, and the nearest note is aimed at afresh.
- **The one change from the paper.** The paper warps the pitch itself: at its settings a vibrato
  moves faster than *AVc* and is never corrected, which suits a performer steering a controller
  (p. 17:8).
  - A singer's vibrato around a flat centre should still be centred. So here the curve moves the
    pitch's average over the Humanize time (a triangle window, which lets 4% of a 5.5 Hz vibrato
    through at 300 ms), and the pitch moves with it.
  - Motion faster than Humanize (vibrato, scoops) is kept as sung, around a centre put on the
    note.
  - The paper notes the same behaviour once a correction is triggered before a vibrato (p. 17:12).
- **Hard Tune.** Speed and Humanize at 0 put every pitch on its note at once.

Measured:
- **A4 sung 35 cents sharp, A minor:**
  - Hard Tune comes out +0.01 cents on average, 2.04 at worst, from the moment the voice is heard.
  - Natural (Speed 60 ms, Humanize 300 ms) comes out +0.01 on average, 2.03 at worst, from about
    360 ms in.
- **A3 sung 25 cents flat with a ±30-cent, 5.5 Hz vibrato (depth 29.56 cents):**
  - Speed 120, Humanize 300: centred +0.18 cents, vibrato 28.81 cents deep (97%).
  - Hard Tune: 1.48 cents of vibrato left, centred −0.01.

### Moving the pitch: TD-PSOLA on the voice's pulses

The engine is not from either paper.
- It is time-domain pitch-synchronous overlap-add.
  - Two-period Hann grains are taken at analysis marks a period apart and laid down a corrected
    period apart.
  - The output is divided by the sum of the windows.
  - Reads between samples are cubic.
- Warping's frequency warping (p. 442–452) was considered and not used. It moves formants with
  the partials, so a voice changes size, and its short-time Laguerre transform costs O(N²) a frame.
- PSOLA keeps formants as long as each grain holds one pulse of the voice.
  - Marks first sat a period apart from wherever the voice began. A grain then held two
    half-pulses, which laid down a corrected period apart make a comb in the spectrum. Moved ±4
    semitones, a vowel's harmonics were 2.6–5.1 dB off its formants.
  - Each mark is now moved to where the sound is loudest (over a quarter period) within a quarter
    period of where it would be.

| Vowel | moved | formants off (marks a period apart) | formants off (marks on pulses) | a resampler |
| --- | --- | --- | --- | --- |
| 130 Hz | −4 st | 4.17 dB | 0.98 dB | 8.77 dB |
| 130 Hz | +4 st | 5.10 dB | 0.58 dB | 8.33 dB |
| 220 Hz | −4 st | 3.52 dB | 1.38 dB | 8.73 dB |
| 220 Hz | +4 st | 2.59 dB | 1.59 dB | 7.91 dB |

"Formants off" is the mean distance, from 300 Hz to 3.5 kHz, between the level of each harmonic
and the vowel's own response at that frequency. Both are taken against their means. The input
measures under 0.5 dB on itself.
- Unvoiced stretches get marks every 5 ms, laid down where they were taken.
- When the correction is under 0.005 semitone, grains are laid on the marks and drift back to
  where they were taken. The input then comes back exactly (`it_is_as_late_as_it_says`: a vowel
  at Amount 0 and noise both within 1e-6, to the sample).

### Latency

It is 2 × 686 + 172 + 4 = **1548 samples at 48 kHz** (32.25 ms), always the same:
- the YIN frame's reach past the middle it finds a pitch for, and a grain's reach past that (two
  periods of 70 Hz);
- a quarter period to look for the pulse in;
- the cubic's four samples.

It is what `builtin_latency` reports (the test checks both). The dry signal for Mix is held back
as long. Every parameter can be automated (none changes the latency).

CPU: 10 s of a 223 Hz tone took 0.15 s (test profile), about 1.5% of a core.

### Not done

- A MIDI target: in mms an audio effect is given no notes. The scale comes from the song's meter
  at that point (Scale: Song), or a scale and root picked on the device.
- A note that starts with a scoop, or whose vibrato grows, is corrected only once its average has
  settled within the Tolerance and then held for the Humanize time. With Natural, a C sung 22
  cents sharp after a 50-cent scoop, its vibrato growing over 0.4 s, was first corrected about
  0.65 s into the note. A steady note is corrected after 0.36 s.
