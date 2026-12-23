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
What finds the pitch and lays the voice down again is in `src/audio/psola.rs`, which the Pitch
Shifter's Voice mode uses too.

### Finding the pitch

The pitch is found by YIN (de Cheveigné and Kawahara, 2002). Neither paper covers detection;
Warping §11.3.4 (p. 460) assumes a pitch detector drives the warp.
- A frame is found every 4 ms, from 70 to 1100 Hz.
- The difference function is computed through FFTs.
  - It is summed over a window 1.5 times the longest period, weighted by a Hann.
  - The square-window, one-period version read a ±30-cent vibrato at 80 Hz 5.3–5.7 cents off;
    the weighted, longer window reads it within 3.8.
- The period is the first dip of the cumulative-mean-normalised difference about as deep as any up
  to four times as long, refined by a parabola.
  - "About": at most 1.8 times as deep plus 0.04; plus 0.08 near the period before; plus 0.02 for a
    leap of an octave up.
  - It was the first dip under 0.15, else the lowest anywhere. A second harmonic on the first
    formant dips under 0.15 at half the period, and a breathy high voice dips deepest at some
    multiple of it.
- Voicing: a pitch starts where the dip is under 0.25 and goes on while it is under 0.35, or 0.5
  within 15% of the period before. Under −60 dBFS (mean square) is silence.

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
- **Trigger.** The paper's detection interval *I* is the **Tolerance**. Its critical time *Tc* is
  a third of the **Humanize** time for the pitch as it is sung, and all of it for the pitch's
  average, which is what a pitch with a vibrato holds. Its transition time *Tt* is **Speed**.
  - A third of Natural's 300 ms is longer than a ±30-cent vibrato stays within 15 cents of where it
    turns (76 ms at 5.5 Hz), so a turn isn't taken for a note.
- **Release.** As in the paper, reaching the next scale note lets the correction go where the
  curve is straight, and the nearest note is aimed at afresh.
- **Aim.** A pitch that comes to rest nearer another note than the one it was on (by 10 cents, so
  one right between two doesn't flicker) is aimed at that one. Without this a step up sung a little
  flat never reaches the next note and is held to the one before it.
- **The one change from the paper.** The paper warps the pitch itself: at its settings a vibrato
  moves faster than *AVc* and is never corrected, which suits a performer steering a controller
  (p. 17:8).
  - A singer's vibrato around a flat centre should still be centred. So here the curve moves the
    pitch's average over the Humanize time, and the pitch moves with it.
  - Two averages are taken. Whether it holds is told by one under a triangle, which lets 4% of a
    5.5 Hz vibrato through at 300 ms. What is moved is one that forgets by e in a third of the
    Humanize time. What is left of a vibrato about that is never more than was sung; about the
    triangle's, which lags it by half the time, it was 1.15 times as deep at a Humanize of 80 ms
    (and would be 1.46 times at 120).
  - The second stays within the Tolerance of the first. Else a step to another note was held back by
    the way it had gone until the first showed it: 85 cents off over a legato note's first 0.1 s and
    37 over the next, where it is 65 and 20 (55 and 13 as sung).
  - Both start where the pitch came to rest, so a scoop or the note before is no part of them.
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
  - Speed 120, Humanize 300: centred within a cent, vibrato 95% as deep.
  - Hard Tune: 1.48 cents of vibrato left, centred −0.01.

### Moving the pitch: TD-PSOLA on the voice's pulses

The engine is not from either paper.
- It is time-domain pitch-synchronous overlap-add.
  - Two-period Hann grains are taken at analysis marks a period apart and laid down a corrected
    period apart.
  - The output is divided by the sum of the windows.
  - Reads between samples go through a 16-tap windowed sinc.
- Warping's frequency warping (p. 442–452) was considered and not used. It moves formants with
  the partials, so a voice changes size, and its short-time Laguerre transform costs O(N²) a frame.
- PSOLA keeps formants as long as each grain holds one pulse of the voice.
  - Marks first sat a period apart from wherever the voice began. A grain then held two
    half-pulses, which laid down a corrected period apart make a comb in the spectrum. Moved ±4
    semitones, a vowel's harmonics were 2.6–5.1 dB off its formants.
  - Then each mark was moved to where the sound is loudest (over a quarter period) within a quarter
    period of where it would be. That is a whole sample, and where two moments of a period are about
    as loud it goes from one to the other, which is heard as a click.
  - Now two things are kept apart. A mark is where the waveform is most like it was at the last one
    (their correlation over a period, within 10% of the period found), between samples, so grains go
    together without a seam. The grain is centred on the pulse: where it is loudest plus a tenth of
    a period, following it by at most a tenth of a period a period.

| Vowel | moved | formants off (marks a period apart) | formants off (marks on pulses) | a resampler |
| --- | --- | --- | --- | --- |
| 130 Hz | −4 st | 4.17 dB | 0.98 dB | 8.77 dB |
| 130 Hz | +4 st | 5.10 dB | 0.58 dB | 8.33 dB |
| 220 Hz | −4 st | 3.52 dB | 1.38 dB | 8.73 dB |
| 220 Hz | +4 st | 2.59 dB | 1.59 dB | 7.91 dB |

These are from before marks followed the waveform; what it is now is under "Measured with a sung
voice". "Formants off" is the mean distance, from 300 Hz to 3.5 kHz, between the level of each
harmonic and the vowel's own response at that frequency. Both are taken against their means. The
input measures under 0.5 dB on itself.
- Unvoiced stretches get marks every 5 ms, laid down where they were taken.
- When the correction is under 0.005 semitone, grains are laid as far apart as they were taken. The
  input then comes back exactly (`it_is_as_late_as_it_says`: a vowel at Amount 0 and noise both
  within 1e-6, to the sample).
- After a correction the voice is up to half a period out of step with where it was taken. That is
  kept while it goes on, and dropped at once, over 5 ms, three grains into what has no pitch. It
  was drifted back a hundredth of a grain at a time: 17 cents off in a voice, and a comb over the
  first 200–300 ms of a sibilant.

### Latency

It is 2 × 686 + 172 + 4 = **1548 samples at 48 kHz** (32.25 ms), always the same:
- the YIN frame's reach past the middle it finds a pitch for, and a grain's reach past that (two
  periods of 70 Hz);
- a quarter period to look for the pulse in;
- four samples for reading between them.

It is what `builtin_latency` reports (the test checks both). The dry signal for Mix is held back
as long. Every parameter can be automated (none changes the latency).

CPU: 10 s of a 223 Hz tone took 0.15 s (test profile), about 1.5% of a core. The difference function
now takes two transforms instead of four, which pays for following the waveform: 1.1 to 1.2% where it was 1.25 to 1.4%, measured together.

### Measured with a sung voice

A scratch probe (removed before committing) sang phrases of 16 notes: glottal pulses with jitter and
shimmer and breath through five moving formants, sibilants, breaths, stops and nasals between the
notes or none, scoops up to 80 cents, vibrato of ±30, each note up to 35 cents off. Three voices
(plain, breathy, pressed) from a bass to a soprano. "Before" is the device as first made.

| | sung | before | now |
| --- | --- | --- | --- |
| Hard Tune, 0.2–0.3 s into a note: off it by | 16–18 ct | 28 ct (54 legato) | 1.5 ct |
| Hard Tune: share of the time on a wrong note | 0.7% | 12% (20% legato) | 0.4% |
| Natural, 0.2–0.3 s into a note: off it by | 16–18 ct | 18–21 ct | 8–9 ct |
| Natural: share of the time on a wrong note | 0.7% | 4–7% | 1.5–1.7% |
| Of the voiced: another octave or note found | | 3.4% | 1.1% |
| Of the voiced: no pitch found | | 1.4% | 0.9% |
| Roughest tenth: periodic over noise, a period on | 17 dB | 11–12 dB | 17.5 dB |

A clean vowel, moved:

| | before | now |
| --- | --- | --- |
| Between its harmonics, moved 0.35 st, 75–660 Hz | −29 to −48 dB | −63 to −81 dB |
| Harmonics off the same voice singing there, ±1 st | 2.4 dB, 18 at worst | 1.6 dB, 3.7 at worst |
| the same, ±4 st | 3.2 dB, 18 at worst | 2.6 dB, 6.4 at worst |
| At Amount 0, 70–90 Hz | off by up to 0.87 of full scale | the input |

### Not done

- A MIDI target: in mms an audio effect is given no notes. The scale comes from the song's meter
  at that point (Scale: Song), or a scale and root picked on the device.
- A breathy soprano is still taken an octave or more down for 3 to 4% of the time, where her first
  formant is under the note and noise is most of what is left.
- Hard Tune puts a note sung more than half way to the next one on that one, as any such device does.
- A voice that glides from a note is corrected as it was until its average has moved on: with
  Natural, a step up starts up to the last correction off the pitch sung.

## Moving pitch as a sound plays

`src/audio/shift.rs` moves the pitch of what comes in sample by sample, for the Pitch Shifter
(`src/audio/pitch_shifter.rs`) and whatever else is to. Its `Shifter` makes any number of moved voices
of one sound, in one of three ways:
- **Tonal** stands on `src/audio/stft.rs`: the frames taken apart (`Analysis`) and laid together
  again (`Synthesis`), with the finding of peaks the clips' Tonal stretch uses. Peaks are moved whole
  (Laroche and Dolson, WASPAA 1999), an attack's partials turned from where it starts (Röbel, DAFx
  2003), the formants the true envelope over them (Röbel and Rodet, DAFx 2005).
- **Voice** is the Pitch Correct's grains (`src/audio/psola.rs`). They differ in what Pitch Correct
  must not change: moved far down they leave silence between the pulses, moved no more they come back
  into step, and a voice starts on a grain that can rise from nothing.
- **Grain** reads faster or slower and is taken up anew where it fits best, by the clips' Stretch's
  search.

### Measured at 48 kHz

Sines and saws from 82 Hz, −24 to +24 semitones; "beside" is all there is that shouldn't be, against
what should. Chords are triads of saws, close, on C3 and on A2.

| | Tonal | Voice | Grain |
| --- | --- | --- | --- |
| Late | 6143 samples (128 ms) | 1548 (32 ms) | 1920 (40 ms) |
| Tuning of sines and saws | within 0.3 ct | 0.6 ct | 0.3 ct |
| Beside a saw at 220 Hz | −83 dB | −50 dB | −50 dB |
| Beside a chord, −12 / +7 st, C3 | −27 / −29 dB | not for chords | −9 / −6 dB |
| the same, A2 | −25 / −17 dB | | −7 / −3 dB |
| Before a hit (−32 dB as it came), ±7 st | −25 dB | −27 dB, −19 at worst | −31 dB |
| Formants kept, ±12 st, 110–330 Hz: off by | 1.1–4.9 dB | 0.3–5.1 dB | go along |
| Moved by nothing | −138 dB off the input | the input | the input |
| A core's time at rest / a fifth up | 0.7 / 0.8% (1.4% with formants kept) | 1.0 / 1.3% | 0.1 / 0.7% |

The Tonal way is as late as its frames are long, and they are that long for chords: a close triad on
C3 has partials 25 Hz apart, and a peak is 31 Hz wide in a frame of 6144 samples, twice that in one
half as long. The lower and closer a chord, the more its partials share peaks and beat.

## Voices beside a line: the Harmonizer

`src/audio/harmonizer.rs` makes its voices with that `Shifter`, the Voice way for a line and the Tonal
way for chords. What it adds is which note the line is on, how loose the voices are, and how loud
their breaths.

- **The note** (`src/audio/on_note.rs`). A third by the scale is three semitones over one note and four
  over the next, so a voice changes its interval with the note, and the nearest note alone would have it
  jump through every vibrato. The note holds until the pitch has been nearer another for as long as no
  vibrato is: 7 ms for one further off than 1.3 semitones that the pitch has slowed down at, 50 ms for
  one nearer, 120 ms where it has been about as far to the other side lately. The pitch is known 7 to
  14 ms before it is heard, so a step of a tone or more is followed within 10 ms of being there and one
  of a semitone within 50; vibratos of a semitone either way at 4 to 7 Hz, breaths and scoops change
  nothing.
- **Looseness.** Singers of a choir's part are 16 to 30 cents apart (Cuesta, Gómez, Martorell and
  Loáiciga, "Analysis of intonation in unison choir singing", ICMPC 2018). Each voice wanders in time and
  in pitch by where the song is. Later and later it is a tape slowing down, and would go flat, by up to
  70 cents at the longest Timing; it is moved up by as much as it is made, which leaves nothing of that.
- **Breaths.** What has no pitch the Voice way leaves as it is, so the voices' are one another's to the
  bit and add up to as many times as loud, where singers add up to the square root of that. They are
  turned down by as much, less the further apart in time or formants the voices are.

Over a vowel sung up C major, voices from an octave under it to an octave over it, their formants kept or
moved by three semitones, are within 0.1 cents of their notes on average and 0.2 at worst.
