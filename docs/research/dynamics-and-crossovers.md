# Dynamics and crossovers: what the Compressor, Multiband and Band Split are built on

This is a short annotated bibliography: the papers behind how mms's Compressor, Multiband and Band
Split work, and the one finding taken from each. The measurements quoted are mms's own, from the
tests named in brackets: `src/audio/dsp.rs` (`dynamics_tests`) and `src/audio/split.rs` (`tests`).
Where only an abstract or a summary could be read, it says so.

## Compressors

**D. Giannoulis, M. Massberg, J. D. Reiss, "Digital Dynamic Range Compressor Design — A Tutorial and
Analysis", *J. Audio Eng. Soc.* 60(6), 399–408, 2012.**
<https://joshreiss.github.io/documents/2012/GiannoulisMassbergReiss-dynamicrangecompression-JAES2012.pdf>
(the authors' copy; AES E-Library 16354). Read in full.

- *Detector placement.* A detector in the linear domain ahead of the gain computer has attack lag (the
  level has to climb to the threshold first) and level-dependent times (its release is a constant
  number of dB per second, so longer for heavy compression). Their recommendation (§5): feed
  forward, place the detector "in the log domain after the gain computer, since this generates a
  smooth envelope, has no attack lag, and allows for easy implementation of variable knee width".
  mms now does this in the Compressor and every Multiband band (`Smooth` in `dsp.rs`). Measured on
  steps of a steady level, threshold −20 dB, 4:1: a 10 ms attack took 5.5 ms on a 40 dB step, 8.7 ms
  on 15 dB and 9.6 ms on 6 dB before; now 10.0 ms on all three. A 100 ms release took 149, 99 and
  95 ms (after the 25 ms hold) before; now 100.6 ms on all three
  [`attack_and_release_take_as_long_however_far_it_turns_down`].
- *Detector type.* Of the four peak detectors (decoupled, branching, smooth decoupled, smooth
  branching), they recommend the smooth decoupled one "for the compressor to have smooth performance
  on a wide variety of signals, with minimal artifacts": a release stage with instant attack, then
  a one-pole attack stage. It is the one with the least THD in their Fig. 9 and no break in slope
  between attack and release. Its measured release is about τR + τA, so mms runs its release stage at
  τR − τA (none when the attack is the longer, so the release is never shorter than the attack, as
  the paper notes is usual).
- *Time constants.* α = exp(−1/(τ·fs)): a step reaches 1 − 1/e (63%) in τ; 10–90% rise is τ·ln 9.
  mms's Attack and Release are τ, and the tests measure them that way.
- *Gain computer.* The soft knee, eq. (4): yG = xG + (1/R − 1)(xG − T + W/2)²/(2W) for 2|xG − T| ≤ W.
  `reduction_db` is exactly this; the static curve on steady 1 kHz tones from −60 to 0 dB matches it
  within 0.001 dB with and without a 12 dB knee
  [`the_compressor_follows_its_curve_on_steady_tones`].
- *Program-dependent release.* §2.3.2: the SSL bus compressor's peak detector has two release time
  constants, which "automatically increases the release time once the compression continues for a
  longer time period", giving "a shorter release time after compressing transients and a longer
  release time for steady state compression". mms's Auto Release is that: a second stage fills
  (time constant 0.5 s) while it compresses and releases ten times slower than the Release; the
  deeper of the two is followed. Measured at 100 ms release: back to 37% in 125 ms after a 50 ms hit
  (as without Auto), 519 ms after 0.3 s, 1114 ms after 2 s
  [`auto_release_lets_go_quickly_after_a_hit_and_slowly_after_long_compression`].
- *RMS and peak, feedback and feed-forward.* RMS sensing is closer to loudness; feedback designs can't
  look ahead or limit perfectly. mms keeps Peak and RMS and stays feed-forward.

**A. Wright, V. Välimäki, "Grey-Box Modelling of Dynamic Range Compression", *Proc. DAFx20in22*,
Vienna, 2022.**
<https://acris.aalto.fi/ws/portalfiles/portal/89253381/Wright_et_alii_GREY_BOX_MODELLING_OF_DYNAMIC_RANGE_COMPRESSION.pdf>
(CC BY). Read in full.

- Restates the Giannoulis gain computer, soft knee, one-pole time constant (1 − 1/e) and the
  smoothed-gain ("log-domain detector") structure as the basis of a learned model; the learned
  models kept that structure. Taken as a second, recent confirmation of the structure and of the
  time-constant definition. Its learned (RNN-modulated) time constants are a modelling device for
  particular analog units, not a better general design, so nothing of it is used.

**Z. Ma, B. De Man, P. D. L. Pestana, D. A. A. Black, J. D. Reiss, "Intelligent Multitrack Dynamic
Range Compression", *J. Audio Eng. Soc.* 63(6), 2015.**
<https://joshreiss.github.io/documents/2015/Ma%202015%20-%20Intelligent%20Multitrack%20Compression.pdf>
Read the parts on automatic time constants.

- Summarises the automation literature (Giannoulis et al. 2013, *Parameter Automation in a Dynamic
  Range Compressor*, JAES 61(10), whose full text could not be read): "if a signal is highly
  transient or percussive, shorter time constants are preferred", the time constants scaled by crest
  factor. Supports a release that lengthens on steady compression; mms does it with the dual time
  constant above rather than a crest-factor estimate, which needs a window of its own and would make
  the Release knob's meaning depend on the material.

**Low-frequency distortion and the hold** (Giannoulis et al. 2012, §4.1 and Fig. 9).

- With fast times a detector follows a low tone's waveform and the gain rides it: their Fig. 9 shows
  THD rising as the input frequency falls, smoothing lowering it. mms already held each level for
  half a cycle of 20 Hz (25 ms) before the release, the "Hold" control the paper lists among modern
  additions (§1). Checked: a 40 Hz tone at −6 dB through 8:1, 0.1 ms attack, 10 ms release comes out
  with everything else −150 dB under it from peaks, before and after this work. From RMS it was −33 dB
  (2.2%): the 10 ms mean square ripples at twice the tone (a one-pole of 10 ms passes 19% of it at
  80 Hz), and nothing held it. Now the RMS is held as the peaks are: −150 dB
  [`a_low_tone_comes_out_a_sine_from_peaks_and_from_rms`]. The price: held, the RMS reads the top of
  its ripple, so a steady low tone is read slightly loud (measured on the static curve, 4:1: 0.03 dB
  at 1 kHz, 0.25 dB at 100 Hz, 0.58 dB at 40 Hz, 1.0 dB at 20 Hz). A midrange of the window (half the
  highest and lowest mean square) would read true, but rises only halfway at a hit for 25 ms; rejected.

**Stereo link.** Not covered by these papers; the Compressor's Link follows mms's own Limiter (each
side by its own level and by the louder as far as linked), so the two dynamics devices behave alike.
Measured: a −26 dB right side beside a −1 dB left one, 10:1 from −20 dB, passes within 0.01 dB
unlinked and is held down 16+ dB linked [`linked_sides_are_turned_down_together_and_unlinked_each_by_its_own`].

## Crossovers

**S. H. Linkwitz, "Crossovers" (Linkwitz Lab).** <https://linkwitzlab.com/crossovers.htm> Read.
Also S. H. Linkwitz, "Active Crossover Networks for Noncoincident Drivers", *J. Audio Eng. Soc.*
24(1), 1976 (not read; the page summarises it).

- A Linkwitz-Riley crossover of order 2N is a Butterworth filter of order N twice on each side. The
  4th order's halves are "4 × 90 degrees out of phase at all frequencies, i.e. they are in-phase" and
  sum to a 2nd-order allpass; the 2nd order's are 180° apart, so "the polarity of one driver must be
  reversed to obtain allpass behavior" (the sum is then a 1st-order allpass). In general the sum is
  B(−s)/B(s), B the Butterworth polynomial, so an 8th order sums to a 4th-order allpass. mms's Band
  Split offers all three (Slope: 12, 24, 48 dB an octave), turning the 2nd order's high half over.
  Each band is at −6 dB at its crossover; two octaves above, the low band is down 24.6, 48.2 and
  96.3 dB as 1/(1 + 4^(2N)) says, within 1 dB [`each_slope_parts_the_bands_as_steeply_as_it_says`].
- *More than two bands.* Splitting the rest again at each crossover, the bands below a crossover must
  pass the same allpass that crossover's two halves add up to, or they meet the bands above out of
  phase (the Multiband dipped 6.9 dB at 1200 Hz without it, as its old test notes). mms gives each band
  the allpass of every crossover above it, of that crossover's order. Measured: the bands add up to
  the input within 0.01 dB (in fact under 1e-5 dB) from 20 Hz to 20 kHz for 2 to 5 bands at every
  slope [`the_bands_add_up_to_the_input_at_every_frequency`], as they already did at 24 dB before
  this work. The sum is an allpass: its group delay, with crossovers at 200 and 2500 Hz, peaks round
  the low one at about 1.7 ms (12 dB), 2.8 ms (24 dB) and 6.2 ms (48 dB).
- *Design detail.* Every section is the bilinear transform of its analog prototype, warped at the
  crossover, so the digital halves and allpasses keep the analog identities exactly. The first-order
  sections of the 12 dB slope are first-order (not a biquad with a pole at Nyquist cancelled by a
  zero, which never decays numerically).

**S. Cecchi, V. Bruschi, S. Nobili, A. Terenzi, V. Välimäki, "Crossover Networks: A Review",
*J. Audio Eng. Soc.* 71(9), 526–551, 2023.** <https://doi.org/10.17743/jaes.2022.0100> (open access
at the AES; the repository copies were behind bot checks, so only the abstract and summaries were
read).

- Recommends "an all-pass-filter-based Linkwitz-Riley crossover network" when a computationally
  efficient minimum-phase solution is wanted; linear-phase designs have a larger throughput delay.
  This is why mms keeps allpass-compensated Linkwitz-Riley crossovers in both the Band Split and the
  Multiband, and why it does not (yet) offer linear-phase ones: see below.

**FabFilter, *Pro-MB* help, "Processing mode".**
<https://www.fabfilter.com/help/pro-mb/using/processingmode> (a manufacturer's manual, not a paper).

- Linear-phase band splitting gives "much more transparent results" but costs "quite a bit of extra
  latency and possible pre-ringing artifacts"; minimum phase "does not introduce extra latency, but it
  will introduce static phase changes at the crossover frequencies instead".

## Considered and not done

- **Linear-phase crossovers** (FIR, or FFT convolution as the Reverb's). Their bands add up to a pure
  delay, but for crossovers as low as 30–40 Hz the filters need thousands of taps (tens of ms of
  latency, always on) and ring before every hit by as long; the reviews and manuals above say as much.
  The minimum-phase sum is already flat within 1e-5 dB, its phase turn smallest at 12 dB and its
  group delay a few ms. Worth adding as a Band Split mode only if someone asks for it.
- **Auto Makeup.** A static one (the gain that brings 0 dBFS back to 0 dBFS) over-compensates by the
  whole reduction at full scale, e.g. +9 dB at −12 dB 4:1; Giannoulis et al. 2013 argue it should
  follow loudness, which needs a loudness meter in the sidechain. Left out.
- **Feedback topology, ML-informed models.** Giannoulis et al. prefer feed-forward; the differentiable
  and learned compressors of recent work (e.g. Wright and Välimäki above) model particular units and
  bring no better general detector than the one used here.
