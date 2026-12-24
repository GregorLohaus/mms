# Transient Shaper: what it is built on

The paper behind how mms's Transient Shaper (`src/audio/transient.rs`) finds a hit's attack and its
tail, what was taken from it and what wasn't, and what that changed, measured. The numbers are mms's
own, at 48 kHz, from the tests in `src/audio/transient.rs` (`tests`) and from a scratch probe run
against the device as it was before.

## The paper

**B. Thoshkahna, F. X. Nsabimana, K. R. Ramakrishnan, "A Transient Detection Algorithm for Audio Using
Iterative Analysis of STFT", *Proc. 12th ISMIR*, 203–208, 2011.**
<https://ismir2011.ismir.net/papers/PS2-6.pdf>. Read in full.

It finds transients in polyphonic music (for a tempo tracker and a transients + sines + residue
decomposition) as vertical lines in the spectrogram. Resampled to 16 kHz, 40 ms Blackman-Harris
frames 10 ms apart (§2, Table 2):

- T−(i,k) = |X(i,k)| − |X(i−1,k)| and T+(i,k) = |X(i,k)| − |X(i+1,k)| (eq. 3–4): a bin's rise from the
  frame before, and its fall to the frame after.
- F(i,j) sums the half-wave rectified T− and T+ over the neighbouring bins j−ν…j+ν, ν = 3 (eq. 5–6):
  only a rise that is spread over frequency counts, and "spurious changes (due to inflections in
  vocals/instrumentation) are suppressed" (Fig. 1).
- An adaptive threshold λ = β × the mean of F over ±τ frames, β = 2, τ = 3 (eq. 7–8); a frame is a
  transient where more than N/6 bins pass it (eq. 9).
- In a transient frame a share δ = 0.1 of the magnitude spectrum is moved into the transient signal P
  (eq. 10–11), and this is repeated M = 20 times (Algorithm 1), so about 88% of a flagged frame's
  magnitude ends up in P; P is turned back into sound "with the phase of the original signal"
  (p. 206). Frames under 5% of the largest energy are dropped. F-measure 0.91 on their polyphonic
  set, 0.90 on EBU-SQAM.

It is offline and non-causal (T+ needs the next frame, the threshold three frames ahead), and it
decides frame by frame, transient or not, for the whole spectrum at once.

## What was taken

The device before followed one level for the whole sound (the highest of both sides over 25 ms) with
four envelope followers, and turned the whole sound up and down by their differences. What the
paper offered it:

1. **Detect per frequency, not on the whole sound** (eq. 3–5). The shaper now works on 1024-sample
   frames (21 ms at 48 kHz, four to a frame), a gain for each bin, the phase left as it was (p. 206).
2. **Sum over neighbouring bins** (eq. 5, ν = 3, Fig. 1). Each bin's level is summed over its
   neighbours: a third of an octave around it, and ±75 Hz (the paper's ν = 3 at its 25 Hz bins) at
   least. A bin then counts by how much of what is around it rose or fell, so one bin's flicker, or
   a hit's spill beside a steady tone, counts for little.
3. **Blackman-Harris for listening** (§2). The frame that is listened to goes through a
   Blackman-Harris window (sidelobes 92 dB down); the frame that is shaped through a square-root
   Hann, which adds back up exactly.
4. **What rose is gained by its own amount** (eq. 10–11). Instead of 20 steps of δ = 0.1, each bin's
   rise over a follower catching up behind it (12 ms) is turned into a share of the Attack directly:
   none up to 3 dB (a steady sound's flicker, the role of the paper's β), all of it from 9 dB. Its
   fall under a follower dying away over 500 ms takes the Sustain the same way, from 1.5 dB on. So
   Attack and Sustain are now gains in dB (−24 to 24), what the onset and the tail get, instead of
   percentages of how far the followers were apart.
5. **A floor relative to the loudest** (p. 206, the 5% energy floor). A bin 80 dB under the frame's
   loudest is only that one's spill and shapes nothing.

Not taken: the iteration (the share is computed at once), T+ and the look ahead of the threshold
(it would add frames of latency; the tail is followed causally instead), the N/6 broadband rule
(it is exactly what keeps a hi-hat over a bass from being found on its own), and 16 kHz resampling.

Two things the paper doesn't cover had to be added for a shaper that must leave steady sounds alone:

- *A low tone in a short frame.* A 20–200 Hz tone's level in a 21 ms frame rises and falls with its
  phase (its image below 0 Hz falls in the same bins), which read as attacks: 60 Hz came out 0.85 dB
  up and 1 kHz near one 1.9 dB. The shaper listens to the input made complex instead, through two
  chains of three first-order allpasses 90° apart (within 1.5° from 18 Hz to 1.4 kHz), so a tone has no
  image and its level holds still.
- *Noise.* A bin's level flickers by several dB from frame to frame; with Attack and Sustain at +12
  white noise came out 5 dB up. Each bin's neighbourhood level is held at its highest over 25 ms (as
  the device before held its one level), which brings that to 0.5 dB.

## What the frames got wrong, and what was added for it

A frame has one gain for its 21 ms, and the followers know a level's past but not what it was. Four
things came of that, found with a second probe and fixed without more latency:

- *What sounds before a hit was lifted with it.* The frames a hit starts in reach up to 17 ms back.
  The hit's start is now found within the frame: what rose is turned back into sound (the paper's P),
  and the first piece of it 3 dB over the loudest of the frame's first part is the start, if it comes
  to 12 dB over that at all. Up to there, what rose keeps the gain it had before the hit; from there
  on (over the millisecond before) it has the hit's. A frame's sound can still be added to for three
  more frames before it is heard, so this waits until the hit has been seen whole, and the frames that
  only had its start in their end, and hardly heard it, are made up for. Equal hits thus get equal
  gains wherever they fall against the frames, and a hit in another's tail starts without that one's
  Sustain. What swells up without a clear start is shaped by whole frames, as before.
- *A soft hit after a loud one was the loud one's tail.* The follower behind a rise comes down in
  10 ms (it was 40), so the soft hit is a rise again, and any attack takes the follower behind the
  fall down with it, so each tail is measured from its own hit.
- *A long tail hardly took the Sustain.* An 808 or a piano string dies away about as fast as the
  follower behind it did (35 dB a second). That follower is now half as fast.
- *Beating was a tail.* Detuned voices, and noise low down where a bin has few neighbours, dip by
  10 dB and come back, and each dip took the Sustain. A fall now counts where its bin was struck, for
  as long as it goes on falling (that wears off over 350 ms while it holds), or where four fifths of
  what is around it, up to three times its frequency either way in even steps of hearing, falls along
  with it, as when a pad is let go: the paper's rule that a change counts by how much of its
  neighbourhood takes part, for tails.

| at ±12 dB, 48 kHz | before | after |
|---|---|---|
| A noise pad under a snare, 10–5 ms and 5–2 ms before it, Attack | +4.1, +7.8 dB | +0.2, +0.3 dB |
| Second of two snares in a room, its first ms: Sustain +12 / −12 | +4.4 / −1.9 dB, over up to 2.1 dB as it falls against the frames | +0.1 / 0.0 dB, over up to 0.8 dB |
| Same, Attack +12 | +10.0 dB, over 1.5 dB | +11.6 dB, over 0.5 dB |
| Snares in 16ths at 120, their first 5 ms, Attack +12 | +6.4 dB | +9.9 dB |
| A hi-hat 15 dB softer 125 ms after a loud one: Attack +12 / Sustain −12 | 0.0 / −12.0 dB | +9.4 / −0.1 dB |
| 45 Hz dying over 0.7 s, 1.6–2.4 s in, Sustain +12 | +3.8 dB | +10.2 dB |
| Seven-voice saws held on a chord, 400–800 Hz, Sustain +12: the gain's mean and deviation in their first second / after it | +4.6, 3.8 / +3.8, 3.6 dB | +2.9, 2.6 / +0.5, 0.6 dB |
| Steady white noise, 200–400 Hz, the same | +1.5, 1.7 / +1.7, 1.6 dB | +0.7, 0.7 / +0.2, 0.2 dB |
| CPU | 1 | 1.1–1.25 times |

What it still can't do: a hit that hardly stands over what still rings of the one before it (a snare
15 dB softer, 125 ms after a loud one) isn't a hit to it, and takes that one's Sustain;
a low hit over a tail in the same frequencies is placed only as well as so few bins can tell when; and
hits less than 16 ms apart are shaped as one.

## Measured, before and after the first change

At 48 kHz; Attack/Sustain at ±12 dB after, ±100% before (about ±22 dB on this hit's onset).

| | before | after |
|---|---|---|
| Steady sines 20 Hz–15 kHz, at ±24 dB | exact | within 0.002 dB |
| Hit (90 Hz dying over 90 ms), Attack: first 5 ms / 5–20 ms / 20–50 ms | +22.0 / +8.7 / +2.4 dB (at 100%) | +12.0 / +9.0 / +0.6 dB (at +12) |
| Same, Sustain: 50–100 ms / 100–300 ms | +2.0 / +8.0 dB (at 100%) | +5.1 / +11.2 dB (at +12); 200–350 ms within 0.6 dB of the set amount |
| Hi-hats at 0.15 over a 0.5 50 Hz bass, Attack: hats' onsets / bass moved | +0.5 dB (+19 alone) / up to +0.7 dB | +10.7 dB (as alone) / 0.01 dB |
| Hi-hats at 0.6 over the bass | +2.3 dB / bass up to +2.5 dB | +10.7 dB / 0.01 dB |
| 40 Hz with hits over it: what is made 55–600 Hz, under the tone | 26–33 dB | 50–62 dB |
| A hit on the left, steady 1 kHz on the right: the right moved | up to +7.4 dB | up to +2.5 dB |
| Noise hit over a steady 1 kHz: the 1 kHz moved | up to +14 dB (Attack), +16 dB (Sustain) | up to +0.45 dB, +0.08 dB |
| Steady white noise, Attack and Sustain on: level over 20 ms | within 0.02 dB | within 0.5 dB |
| Noise only between 100 and 200 Hz, Sustain on | up to +4.3 dB | up to +7.9 dB |
| Before a hit from silence (pre-echo, rms over 50 ms, hit peak 1) | 0 | 3·10⁻⁴ |
| Latency | 0 | 1023 samples (1024-sample frames at 44.1/48 kHz, 2048 at 96), reported, so the mix lines up |
| CPU, 20 s of stereo in a release build | 0.3–0.9% of real time | 1.1–3.7% (about four times) |

What got worse: steady noise is moved a little (0.5 dB) where before it wasn't, and narrow-band
low noise, which genuinely dips, has its dips lifted by the Sustain more than before; the device is
now a frame late; and a hit on one side still lifts a tone on the other where the hit's spill
reaches the tone's neighbourhood. Everything shaped is shaped in the frequencies it is in.
