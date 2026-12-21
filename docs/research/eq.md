# The EQ and "All About Audio Equalization"

V. Välimäki and J. D. Reiss, "All About Audio Equalization: Solutions and Frontiers",
*Applied Sciences* 6(5), 129, 2016. Page numbers below are the paper's.

The code is in `src/audio/eq.rs`, its tests at the bottom of it.

## What of the paper applies to a parametric EQ in a DAW

| Finding | Pages | Used |
|---|---|---|
| First- and second-order shelves have their midpoint at √G (half the gain in dB); a second-order shelf needs ω → G^¼ ω (eq. 15) for that, and boost and cut are each other's inverse | 3–7 | Already so: our shelves are eq. 15 and the higher orders Holters–Zölzer Butterworth shelves. Kept |
| Peak filter: bandwidth edges at √G, Q = ω<sub>c</sub>/B, boost and cut complementary | 8–10 | Already so (the analog prototype). Kept, now also near Nyquist |
| The digital peak filter's upper skirt is steeper near Nyquist because its gain there is forced to unity; Orfanidis prescribes the Nyquist gain instead | 9–10 | Yes: the Nyquist gain is now the analog's |
| High-order shelving and peak filters (Orfanidis; Holters–Zölzer) | 10–11 | Already our design for slopes other than 12; the bell above 12 dB an octave now has a closed-form gain (see below) |
| Bilinear centre-frequency relation (eq. 36) | 13 | It is what made bands squeezed at the top; replaced |
| The bilinear transform warps a filter badly near Nyquist; oversampling costs latency and filters; matched designs (Massberg) take the analog's gain at Nyquist and, near Nyquist, match at a lower point rather than at the band's own frequency, because going through two close points bends the skirt; peak and shelf filters can be matched the same way, and so can all the standard ones | 23–25 (§5.2) | Yes: the core of this change |
| FIR and linear-phase EQ bring latency and pre-echo; a minimum-phase IIR is low-latency and sounds like the analog EQ people know | 11, 20, 25 | Yes, as a reason *not* to add a linear-phase mode |
| 1/3-octave smoothing for analysers | 28 | Not done; it would apply to the analyser, not the EQ |

Not used: the graphic EQ and how its bands' interactions are compensated (12–20), FIR graphic EQ by fast convolution (20–21), EQ matched to a target response by Yule–Walker or equation error (21–23), linear-phase IIR by time reversal (25), dynamic EQ (25–26), tone controls, loudness compensation, and loudspeaker, room and headphone EQ (27–32), intelligent and autonomous EQ (33–35). Table 3 (36) summarises these. The paper says nothing about filters changing over time, smoothing, which structure to run them in, or precision: the structure and smoothing changes below come from measurement, not from it. References 154–245 (pp. 43–46) were not read.

Dynamic EQ (25–26) is not cheap here: it needs a level detector, attack and release, and threshold and ratio per band, which is a Multiband-sized device and its own design. It was left out.

## What changed and why

### 1. Bands follow their analog prototype up to Nyquist (pp. 9–10, 23–25)

Before, every second-order section was the analog one put through the bilinear transform, with its frequency prewarped. The bilinear transform maps the whole analog frequency axis into 0…Nyquist, so a band near the top is squeezed. Its gain at Nyquist is forced to that of the analog at infinity (unity for a bell, nothing for a high cut), and everything above about a quarter of the rate bends towards it.

Now each section is **matched**. Its poles go where the analog's are (z = e^{sT}) while they ring below 0.95 π; past that (a high shelf's above Nyquist) they are fitted to the analog's power. Its numerator's power, written as P0 φ0 + P1 φ1 + P2 φ2 with φ1 = sin²(ω/2) (Vicanek's 2016 representation of Massberg-style matching, not cited in the paper), is fitted to the analog's at 0 Hz, at Nyquist, and at the band's own frequency or 0.6 π if that is lower. The numerator is then factored to minimum phase.

- **Third match point.** The paper's warning on p. 24 (two close points bend the skirt) is why it isn't simply the band's frequency. Matched at 0.9 π, a +12 dB bell at 18 kHz came out 2 dB high at 8.7 kHz. At 0.6 π it is within 0.7 dB everywhere. I swept 0.35, 0.5, 0.6, 0.67, 0.75 and 0.9 π.
- **Exact zeros.** Zeros at 0 Hz (cuts, band-pass) and on the frequency axis (a notch) are kept exactly.
- **Which pair is mapped exactly.** Of poles and zeros, the less damped pair, or the lower of two damped alike, goes exactly where the analog's is, and the other is fitted. That pair is a cut's zeros, a boost's poles and a shelf's lower pair. Without this rule a cut bell's fitted poles left it up to 16 dB off.
- **Band-pass free zero.** A band-pass section's free zero rises from 0 Hz as the analog's does and is matched at the third point. Matched at Nyquist instead, a 48 dB band-pass at 15 kHz (eight sections) came out 7.3 dB high on its skirt at 5.4 kHz.
- **Fallback.** A section whose fit would not be stable falls back to the bilinear design.

**Bells at slopes other than 12** are flat-topped band shelves. Their inner gain is now set in closed form, so the centre is the band's gain: with x = (f/f<sub>low</sub>)<sup>2N</sup>, the centre's amplitude is (g x + 1)/(x + g), so g = (T x − 1)/(x − T), clamped to ±8 |gain| dB. Before, it was found by iteration on every design.

Worst |digital − analog| from 20 Hz to 20 kHz at 44.1 kHz:

| Band | Before (bilinear) | After (matched) |
|---|---|---|
| Bell +12 dB, Q 0.7, 15 kHz | −7.90 dB at 20 kHz | −0.79 |
| Bell +12 dB, Q 0.7, 18 kHz | −5.99 | −0.70 |
| Bell −12 dB, Q 2, 18 kHz | +8.43 | +1.40 |
| Bell +6 dB, Q 7, 18 kHz | −3.95 | −1.08 |
| Bell at 48 dB/oct, −9 dB, Q 1, 15 kHz | +6.29 | +1.18 |
| High shelf +12 dB, 15 kHz | +3.26 | +0.47 |
| High cut 6 dB/oct, 10 kHz | −11.0 | −0.55 |
| High cut 12 dB/oct, 15 kHz | −16.71 | −0.79 |
| High cut 48 dB/oct, 18 kHz | −40.72 | −3.19 |
| Band-pass 12 dB/oct, Q 2, 15 kHz | −22.52 | +2.64 |
| Notch Q 2, 15 kHz | +8.14 (too narrow) | −0.76 |
| Bell +12 dB, Q 0.7 or 18, 20 Hz | 0.00 | 0.00 |

At 48 kHz the 15 kHz bell went from −5.89 to +0.80 dB; at 96 kHz an 18 kHz bell from −0.84 to +0.26.

`bands_follow_their_analog_prototypes_up_to_nyquist` sweeps 44.1, 48 and 96 kHz; 30 Hz to 20 kHz; every slope and type; ±6 and ±15 dB; and Q 0.5, 2 and 7. It requires:

- **Bells and shelves:** within 2.5 dB up to 20 kHz and 1.5 dB up to 16 kHz. The worst case is a −15 dB, Q 7 bell at 20 kHz, 2.23 dB off at 19.96 kHz.
- **Cuts, band-passes and notches:** within 3 dB up to 16 kHz and 8.5 dB above. The worst case is a 48 dB/oct band-pass at 10 kHz, 8.2 dB off at 19.96 kHz, where it is already far down its skirt.
- **Low bands:** a band at a sixteenth of the rate or lower is within 0.5 dB up to an eighth of the rate.

What is left over is where a sharp band sits within a few kHz of Nyquist. No second-order section can follow an analog band there exactly, because the paper's p. 24 trade-off between the Nyquist gain and the skirt has to give somewhere.

### 2. The curve drawn is the curve played

The editor drew every curve at 48 kHz whatever the engine ran at, from its own formula. At 44.1 kHz, a 15 kHz bell was drawn 2.01 dB off what played, and a 24 dB/oct high cut at 16 kHz 12.92 dB off. Now the editor draws from the very coefficients the engine runs, at the engine's rate (`session.tap_rate`).

`the_drawn_curve_is_what_plays` puts an impulse through six bands at 44.1 and 48 kHz and checks its FFT against the drawn curve within 0.1 dB, at every bin from 20 Hz to 20 kHz where the curve is above −60 dB (over 20 000 bins).

### 3. Moving a band doesn't buzz

Before, a band's coefficients were designed every 16-sample stretch and jumped there, running in transposed direct form II. A swept band buzzed at the stretch rate. Now they step linearly every sample towards the next design. That is safe: the stability triangle in (a1, a2) is convex, so every point between two stable designs is stable. The sections also run in direct form I, whose state (past inputs and outputs) doesn't depend on the coefficients, so it carries a change more quietly than the transposed form's. A band changing its type or slope jumps, as before.

Energy above 12 kHz relative to the whole, for a sum of four tones at 110 Hz–2.5 kHz through a band moving every 64-sample block (lower is better):

| Case | Before | Direct form I only | Per-sample steps only | Both (now) |
|---|---|---|---|---|
| Bell swept 60 Hz–12 kHz | −82.2 dB | −95 | −122 | −135.4 |
| Bell dragged | −83.1 | −85 | −107 | −112.8 |
| Gain jumping 0/+24 dB | −98.4 | −117 | −130 | −145.9 |
| Q jumping 0.5/18 | −74.7 | −88 | −99 | −112.1 |
| 48 dB low cut swept | −82.7 | −97 | −131 | −145.1 |
| Low shelf ramping ±24 dB | −82.1 | −107 | −113 | −136.9 |

`bands_moved_fast_stay_stable_and_quiet` holds these to −120, −100, −130, −130 and −120 dB. `a_gain_moved_every_block_glides_rather_than_buzzing` still passes.

### 4. Low frequencies at high rates

A 20 Hz bell (Q 0.7 and Q 18) at 96 and 192 kHz lifts within 0.02 dB of its gain and is drawn within 0.01 dB (`low_bands_are_exact_at_high_rates`). Both the old and the new design were already exact here, in 64 bit. The paper's precision concerns don't arise.

### 5. Off and flat bands

Bands switched off, or bells and shelves at 0 dB, pass the signal as it is (`bands_off_or_flat_pass_the_signal_as_it_is`).

### 6. Mid/side in the editor

Each band's Place (Stereo, Mid, Side, Left, Right) was already in the engine and in a preset (Side Air), but the editor drew one curve as if every band worked on both sides. A Side shelf's lift was drawn on the middle too. Now:

- While every band is Stereo, one curve is drawn.
- With a band on the middle or the sides, two curves are drawn: the middle's (solid) and the sides' (dashed). Each is its Stereo bands plus its own bands.
- With a band on one side, the left's and the right's are drawn, dimmer.
- Each curve is named at its right end.
- A band not on both sides has its place's letter beside its handle, and its place in its heading, its hover and its right-click menu.

These curves are exact: a Stereo band filters the middle and the sides as it filters the left and the right, since a linear filter commutes with the sum and difference. The one exception is bands on the middle or the sides mixed with bands on one side, where some of what goes into one comes out of the other. The curves leave that out.

A Stereo band never takes the signal apart: every band Stereo, each side comes out bit for bit as the same EQ gives it on both sides (`stereo_bands_filter_each_side_as_it_is`). A Side band's cut and lift leave a mono signal bit for bit as it was, and a Mid band's leave one all sides so too (`a_side_band_leaves_the_middle_and_a_mid_band_the_sides`). Taking apart and putting back is exact within 4 ε (`mid_side_round_trip_is_exact`). Each place's curve matches an impulse's spectrum there within 0.1 dB, at 44.1 and 48 kHz, and nothing leaks into the other channel (`each_places_drawn_curve_is_what_plays_there`).

The analyser still shows the left and right summed. Showing the middle's and the sides' spectra would need the tap to keep both, which it doesn't, so it was left out.

## Not done, and why

- **Linear phase.** It adds latency and pre-echo (paper pp. 11, 20). A minimum-phase EQ that sounds like the analog one is what the paper recommends for mixing.
- **Oversampling.** It adds latency and anti-alias filters (p. 23). Matching gets nearly all of its benefit for none of the cost.
- **Dynamic EQ.** See above.
- **1/3-octave smoothing of the analyser** (p. 28). It would be an analyser change, left for another time.

## CPU

Nanoseconds a stereo sample for 8 bands of one kind on this machine. It was heavily loaded while measuring (load average about 48), so these are rough:

| Bands | Still, before | Still, now | All moving, before | All moving, now |
|---|---|---|---|---|
| Bell (12) | 21.8 | 35.6 | 32.6 | 89.2 |
| Bell at 24 dB/oct | 66.5 | 101.3 | 1409 | 579 |
| Bell at 48 dB/oct | 256 | 376 | 2363 | 858 |
| Shelf (12) | 21.5 | 33.4 | 84.4 | 91.0 |
| Cut at 48 dB/oct | 86.8 | 127 | 88.9 | 392 |

- **Still.** A still band costs about 1.5 times what it did. Direct form I has one more state read a section, and the per-sample tick checks whether a band is stepping.
- **Moving.** A moving band designs more per stretch than the bilinear design did (exponentials, a square root and a stability check a section), and steps five coefficients a sample. Moving steep bells got cheaper, because their inner gain is now closed form rather than iterated.

At 48 kHz, eight still 12 dB bells take 35.6 ns × 48 000 ≈ 1.7 ms of CPU a second (0.17%).

## Parameters

None changed. Presets play as they did, except near Nyquist, where they now sound as their analog filters do.
