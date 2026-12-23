# Physical modelling: what J. O. Smith's waveguide paper changed

The paper: Julius O. Smith III, "Physical Modeling using Digital Waveguides", *Computer Music
Journal* 16(4), 1992 (revision of 3/16/93), <https://ccrma.stanford.edu/~jos/pmudw/pmudw.pdf>.
Page numbers below are the paper's own. For details it points to, JOS's online book *Physical Audio
Signal Processing* (PASP): "Thiran Allpass Interpolators", "Loop Filter Identification", "Damping
Filter Design", "Dispersion Filter Design".

What the paper covers: travelling waves on delay lines (pp. 3–5), with bandlimited interpolation
between samples (p. 5); lossy and frequency-dependent losses lumped at one point of the loop, a
zero- or linear-phase loss filter whose gain is never over 1 (pp. 10–12, 17–18); stiffness as
dispersion, done with allpass filters (pp. 12–13); rigid terminations, plucked and struck initial
conditions (pp. 13–16); Karplus–Strong as the simplest loss filter (p. 18); the single reed as a
memoryless reflection-coefficient table at the bore's end, the bell as a crossover, tone holes, and
brass lips as a mass–spring (p. 19); the bowed string as a nonlinear two-port (p. 20). It has no 2D
mesh, no Thiran interpolator and no commuted synthesis (those came later).

Everything was measured offline by rendering notes in scratch tests: tuning by the phase a
partial turns between two FFT windows 4096 samples apart (good to a hundredth of a cent), T60 per
partial by the slope of its level over 8192-sample windows, CPU as the best of several 2 s renders.

## String Synth: changed

**Finding (pp. 5, 11–12, 17–18).** The loop's losses should be the designed loss filter alone. The
string read its delays between samples with cubic (Catmull–Rom) interpolation, twice a round trip,
and a cubic read dulls the highs (at 4.2 kHz and half a sample, 0.998 a read). At the top of the
keys the wave goes round thousands of times a second, so that added up to more loss than the loss
filter's, and by where between samples each note's delay fell, so it changed from one semitone to
the next.

Before, undamped (Damping 0) at a 4 s Decay, 48 kHz:

| note | 84 | 85 | 86 | 87 | 88 | 89 | 90 | 91 | 92 | 93 | 94 | 95 | 96 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| T60 h1 (s) | 3.98 | 3.96 | 3.97 | 3.98 | 3.91 | 3.84 | 3.94 | 3.90 | 3.78 | 3.56 | 3.76 | 3.73 | 3.45 |
| T60 h2 (s) | 3.64 | 3.35 | 3.45 | 3.61 | 2.83 | 2.36 | 3.08 | 2.65 | 1.96 | 1.28 | 1.81 | 1.65 | 1.03 |
| T60 h3 (s) | 2.67 | 2.02 | 2.21 | 2.57 | 1.29 | 0.89 | 1.58 | 1.11 | 0.64 | 0.34 | 0.56 | 0.49 | 0.26 |

**Change.** The reads inside the loop (at the bridge, toward the nut, and through a touch) go
through a first-order Thiran allpass (PASP, "Thiran Allpass Interpolators": a₁ = −(Δ−1)/(Δ+1)), its
fraction kept between 0.5 and 1.5 (moving the whole samples only once it strays 0.1 past them, its
input moving on with them so the wave doesn't step). An allpass passes every frequency whole. What
it holds a frequency back by beyond its DC delay is worked out at the note and taken off the delay,
as the loss filter's phase already was. The reads outside the loop (the mics, what reaches the
bridge to be heard) stay cubic. New module `src/audio/thiran.rs`.

After, same settings:

| note | 84 | 85 | 86 | 87 | 88 | 89 | 90 | 91 | 92 | 93 | 94 | 95 | 96 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| T60 h1 (s) | 4.00 | 4.00 | 4.00 | 4.00 | 4.00 | 4.00 | 4.00 | 4.00 | 4.00 | 4.00 | 4.00 | 4.00 | 4.00 |
| T60 h2 (s) | 3.96 | 3.94 | 3.92 | 3.89 | 3.86 | 3.81 | 3.75 | 3.67 | 3.58 | 3.44 | 3.28 | 3.10 | 2.88 |
| T60 h3 (s) | 3.77 | 3.69 | 3.59 | 3.47 | 3.32 | 3.13 | 2.91 | 2.65 | 2.38 | 2.06 | 1.75 | 1.47 | 1.20 |

What is left is the loss filter's own response (a Butterworth lowpass capped at 16 kHz), smooth
from note to note. C6 at Damping 0 now keeps its 4th to 8th partials 3.3 to 0.7 s, against 1.6 to
0.16 s before. So the top of the keys is brighter than it was, as its Decay and Damping say. Higher
Damping still dulls it.

Unchanged by it: tuning (the fundamental within ±0.05 cent from C1 to C7 at 44.1 and 48 kHz;
+0.46 cent at C1 at 96 kHz, as before), partial frequencies below C6 (within 0.1 cent), and no
clicks under vibrato, tension or bowing (the worst jump in the highs 0.4 to 3.1 dB before and after
across A2, C5 and F♯6, against the 10 dB the tests allow). CPU: a cubic read and an allpass read
cost the same within the noise (7–15 ns each on a loaded machine). A note's cost is unchanged,
about 0.4 % of real time for a plucked voice and 0.5–2 % for three strings or a bow (best of seven
2 s renders, the machine shared with other builds).

**Considered, not changed** (then; the loss filter and the stiffness are others now, see below):

- *Linear-phase loss filter (p. 12).* At high Damping the Butterworth's phase flattens the 2nd
  and 3rd partials, by 8.6 and 12 cents at Damping 90, at every note. Those partials then ring
  only 0.2 to 1 s of a 4 s Decay. A linear-phase lowpass that steep would need hundreds of taps
  for low notes (about fs / (2.5 f₀), 590 at C1). PASP ("Damping Filter Design") says the loop
  filter's phase may be neglected while tuning is kept, and it is: the fundamental is within 0.05
  cent.
- *Stiffness dispersion fitted to a stiff string, f_n = n f₀ √(1 + B n²) (pp. 12–13).* The single
  first-order allpass stretches the partials less than quadratically: at full Stiffness C4's go
  +4, +10, +17, +24, +31, +37, +42 … +59 cents (2nd to 12th), and C6's level off near +100 cents
  from the 5th. A least-squares fit of a cascade of identical first-order allpasses to the n² law
  (scratch, B = 0.0008 at C4 growing as f₀^1.5) left these errors over partials 1–16: ±57, ±44,
  ±31 and ±19 cents at C4 for 1, 2, 4 and 8 stages; ±260 to ±90 cents at C6. It needs a
  higher-order design (Rauhala & Välimäki 2006; Abel, Vesa & Smith 2010) to be worth eight times
  the filtering. The present one is tested and calibrated as a piano's spread, so it stays.
- *Tuning.* Already within ±0.11 cent from C1 to C7 at 44.1/48 kHz and ±0.5 cent at 96 kHz, with
  or without stiffness and damping, so nothing to do.

## String Synth: how it dies away, stretches, is bowed and resounds

Measured again after the Butterworth loss filter had given way to a one-pole, the single stiffness
allpass to four and the bodies to sixteen modes and a small feedback delay network. Every number is
from notes rendered offline at 48 kHz, before and after.

**Losses.** A string's harmonics each ring for about as many cycles as its material lets them
(constant Q), so they die about as much faster as they are higher. The one-pole took too much from
the highs: the tenth harmonic of the Steel Guitar's C4 fell 60 dB in 0.3 s, and lay 46 dB under the
note 50 to 390 ms in. The loop now has two first-order shelves, at harmonics 3 and 21, that together
follow 1/Q within about a quarter up to the 40th: Q 7400 at Damping 0, 32 at 100. The same harmonic
now rings 0.6 s, 24 dB under. (At Damping 0 the highs do die sooner than the note, as they didn't: that
harmonic in 2 s, not 4.5.)

**Two stages.** A string moves up and down, which the bridge takes most of, and along the bridge,
which it takes less of (Weinreich 1977). The loop along it was fed by the other through the bridge, and
C4 at a 4 s Decay fell 16.5 dB a second at first and 11 later. It is now excited by the pluck or the
hammer itself, by a fifth and an eighth of what the other gets, and rings on after it: 21.5 dB a second
at first and 12 later, 20 dB in the first second and the next 40 in three.

**Along the keys.** Decay was every key's, so C7 rang as long as C2. It is C4's now, others' going as
the pitch to the −0.6: at 4 s, C3 rings 5.9 s, C5 2.6, C6 1.75, C7 1.24. (A piano's falls faster
than that, about as the pitch, a guitar's slower.)

**Stiffness.** Partial n is at n f₀ √(1 + B n²). Four first-order allpasses, their coefficient solved
from B so that the phase they turn matches it at low partials, follow that within about a third up to
where they run out of string: at full, B is 0.0015 at C4 (C4's eighth partial 57 cents sharp, C2's 22),
growing as f^1.5 above it and falling as f^0.8 below, about a piano's at half. Before, the Grand
Piano's C4 had its eighth partial 3 cents sharp; now 20.

**The bow.** The friction curve was as steep at any speed, so a slow start or a soft note could let
the string slip twice a round, and a harder bow was only louder (a little duller). The curve is now
steeper for a slower bow (by the root of how much), its hair grips within 4 ms, what it sends back is
capped at 0.82 (the string rolls under it), and the filter that rounds its push off opens with speed.
These were chosen together by a random search over some 250 settings, scored on the eight solo bowed
presets across their instruments' ranges and then on every semitone at six velocities:

| 1758 notes, 48 kHz | before | after |
|---|---|---|
| more than 4 dB off a sawtooth (harmonics 2 to 5) after 0.7 s | 6 % | 2 % |
| of the Double Bass's | 30 % | 1 % |
| time until one, median / 85 % of notes | 210 / 527 ms | 140 / 350 ms |
| centroid over the note at velocity 0.25 / 1 | 2.60 / 2.15 | 2.01 / 2.43 |

Tried and left: rounding the bow off outside the loop, where it is heard, in place of inside (at
best 29 % of notes off a sawtooth where this had 17, on a harder set of positions); a slope that
follows the speed whole (slower to settle). Near a seventh of the string from the bridge many notes
still slip twice, so the Viola, the String Section and the Hurdy-Gurdy are bowed at 13 % now, not 14
and 15 (6 of 57 of the Viola's notes, then none).

**The bodies.** Modes that overlap cancel between their peaks where their signs are alike or not, as
their phases have it; with signs that alternate, C♯6 to D6 on the Violin, Cello and Guitar fell 20 to
28 dB into a hole next to a loud semitone. The gains, signs and sides of the modes (their frequencies
and Q kept) were fitted so that no semitone from C2 to C8 lies far under its octave, left and right are
as loud in each band, and the whole is as loud as it was:

| | Guitar | Violin | Cello | Piano | Harp | Banjo | Koto | Bass |
|---|---|---|---|---|---|---|---|---|
| deepest semitone, mono, dB, before | −20 | −21 | −28 | −22 | −18 | −13 | −9 | −10 |
| after | −7 | −6 | −8 | −15 | −8 | −6 | −6 | −10 |
| right over left at most, dB, before | 4.5 | 5.7 | 3.7 | 6.5 | 3.5 | 7.1 | 5.3 | 4.2 |
| after | 1.1 | 1.1 | 1.6 | 2.1 | 1.7 | 0.9 | 1.1 | 0.5 |

CPU (best of seven 2 s renders on a busy machine, % of real time): a pluck 0.42 to 0.47, three struck
strings 0.86 to 0.93, a bow 0.47 to 0.52, eight notes of the Grand Piano 5.9 to 6.4.

## Wind Synth: changed

The paper's wind models (p. 19) are what the Wind Synth already is (from the STK): the reed as a
memoryless reflection table at the bore's end, the bell as a crossover (the reed's open-end lowpass
reflects, its complement is what is heard), the cone, the jet, brass lips as a resonator.

Measured: every instrument holds its note within ±0.1 cent from C2 to C7 at 48 and 96 kHz (it
learns its bore's length from its own period). The exceptions are brass at A6 (−1.8 cents) and C7
(−0.4), above a trumpet's range. Its bore read through the same allpass changed nothing measurable
(the 2nd and 3rd harmonics against the 1st matched the cubic read to the dB from C5 to C7 for all
four instruments), because its open end's lowpass takes the highs long before a cubic does. So it
stays cubic.

What was changed, measured the same way, "before" being the same model as above:

- **Registers.** The register was chosen by the pitch with its vibrato and onset in it, so a note
  just over a break (F4 on every cone, D5 on flutes and brass) went from one register to the other
  and back: saxes and double reeds from 692 cents below to 1250 above, a trumpet ±37, a flute ±30.
  It is chosen by the key now, and a bend has to go 0.35 semitones past a break.
- **Register hole.** It took a lowpass's share of the bore's fundamental out each trip and left the
  other modes in: a double reed's G#4 had -18 dB of what isn't its harmonics, D5 -23. It is a comb
  now, part of the wave read a period of the note sooner: what repeats every period is untouched,
  the modes between lose at least HOLE_LOSS. Both are at -50 dB or less, and a slur into a cone's
  upper register settles in 25 ms, which took 141 to 792.
- **Silent and wrong keys.** Of 1525 (every key from C1 to C7 at the ends and middle of Embouchure,
  Tone, softly and hard) the clarinet failed 86, sax 112, double reed 133, flute 126, whistle 160,
  trumpet 189, horn 192; now 7, 0, 0, 0, 0, 15, 7, all from G6 up. It was the Tone's lowpass closing
  below what the note needs, a whistle's jet too short when overblown, and lips tuned a quarter of
  an octave off.
- **Speech.** A bore starting from noise alone took two to three times the Attack. The breath's rise
  now drives it with a sine at the note for as long as it rises.
- **Where a cone is heard.** At the reed the pressure has a notch at one over the reed's place (the
  third harmonic at 0.36). The wave at the bell has none (as a bowed string's bridge force against
  its velocity at the bow). It is heard at the bell now, four fifths of it, with the reed at 0.28
  of the bore: a double reed's C4 had its third harmonic at -21 to -32 dB and has it at +2 to +7.
  Overblown the reed stays at 0.36, as 0.28 is near the middle of the note's own wave there and
  some keys sounded their octave over it.
- **Reeds' dynamics.** From a velocity of 0.2 to 1 a clarinet's C4 rose 4.5 dB and its spectrum's
  middle went from 364 to 384 Hz. A shelf over three times the note follows the breath, as brass's
  did: 8.5 dB, 299 to 440 Hz.
- **Brass brightness.** The steepening that counts happens on the way out, so the wave is also read
  sooner the higher it is where it leaves, by at most 15 % of a period, where a harder one folds
  (Msallam, Dequidt, Caussé and Tassart 2000, doing it on the radiated wave alone).

Tried and dropped: a jet further off the edge's middle, for a flute's even harmonics (0.2 slows the
speech and adds none, 0.3 stops it), so they are added to what is heard; lips of a Q of 5 (beats);
lips further open at rest (silent); cones blown at 0.22 to 0.25 (45 to 111 of the keys fail).

What it drifts by now (the breath 2.5 %, the pitch 2 cents) was there before but filtered to
nothing, so a note is within ±4 cents at any one moment instead of ±0.1.

CPU of one voice before and now, % of real time: clarinet 0.22 and 0.22, sax 0.21 and 0.22, double
reed 0.22 and 0.22, flute 0.27 and 0.28, whistle 0.26 and 0.27, trumpet 0.26 and 0.30, horn 0.27 and
0.30.

## Drum Synth: unchanged

The model (`src/audio/modal.rs`) is the exact modal solution of the ideal membrane (Bessel zeros),
the simply supported plate and the free bar, each mode an exactly stepped decaying phasor with the
mallet integrated into it. It sounds the same at any rate (tested to 1e-9). The paper's way to a
membrane would be a 2D waveguide mesh (only hinted at on p. 2, worked out by Van Duyne & Smith in
1993). A mesh is approximate, with direction- and frequency-dependent dispersion that mistunes its
upper modes, and costs a junction per grid point. Measured: the first modes within 0.02 cent of
the Bessel ratios (0.1 cent for the 4th membrane mode, by the estimator); 96 modes at 0.44 % of
real time a voice (a bar's 20 at 0.08 %). Its frequency-dependent damping (1/τ ∝ ratio^(1.5·
Damping)) plays the part of the paper's higher odd-order loss terms (p. 10). Nothing in the paper
improves it.
