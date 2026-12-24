# Dynamics and crossovers: what the Compressor, Multiband, Limiter, Band Split and De-esser are built on

This is a short annotated bibliography: the papers behind how mms's Compressor, Multiband, Limiter,
Band Split and De-esser work, and the one finding taken from each. The measurements quoted are mms's own, from the
tests named in brackets: `src/audio/dsp.rs` (`dynamics_tests`), `src/audio/bands.rs`,
`src/audio/split.rs` and `src/audio/de_esser.rs` (`tests`).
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
Read the parts on automatic time constants and on make-up gain.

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

**How long a peak lasts, and the attack.** The hold has a cost the papers don't go into. A decoupled
detector's attack stage goes on toward the highest level for as long as the release stage keeps it,
and a held level keeps it for 25 ms more, so the attack hardly told a click from a sound: with 15 dB
asked for, a 30 ms attack and 200 ms release, one sample at 0 dBFS turned the sound after it down
11.8 dB, noise of 1, 3 and 10 ms 11.9, 12.0 and 12.4 dB, and of 100 ms 14.8 dB. In an analog detector
the capacitor charges only while the rectifier conducts, so a peak counts for as long as it lasts.
Dropping the hold would bring that back, and the distortion of low tones with it.

- What the Compressor does instead (`Smooth::next_lasting`): the attack goes at its pace while the
  mean square just now (over a quarter of the attack, 2 ms at most) is within 9 dB of the power held,
  as it is for a tone, a voice or steady noise, and slower in proportion under that; and once nothing asks for a peak's reduction any more, it lets go from where it has come to
  rather than from where the peak asked for. The five now come to 0.1, 1.9, 3.3, 5.9 and 14.5 dB
  [`a_hit_shorter_than_the_attack_turns_the_sound_down_only_as_far_as_it_lasts`].
- Only the pace changes, not how far down it goes: the static curve is what it was for any steady
  sound, pulses 17 dB over their RMS among them
  [`how_long_peaks_last_sets_how_soon_they_are_turned_down_not_how_far`], a low tone is as clean, and
  steady noise, a pad, a bass line and a voice are turned down as far on average as before within
  0.5 dB at attacks up to 30 ms. The attack takes up to 2% longer on a 1 kHz tone. A drum loop at
  30 ms is turned down 0.7 dB less on average, the snare's body after a crack of 3 ms 2.2 dB rather
  than 6.6 dB.
- *Tried and not done:* reading a peak at most so far over the mean square (it lets a click by as
  well, but turns pulses, plucks and drums down less for good), and letting the difference die away
  over the mean square's window rather than at once (a click still took 2 dB off).
- With a lookahead as long as the attack, a drum loop's peaks come out up to 1.4 dB higher than they
  did (10 ms each, 8:1); an attack a third of the lookahead or less catches them as before, within 0.2 dB.
- The Multiband still attacks as before (`Smooth::next`).

**Stereo link.** Not covered by these papers. Each side is turned down by its own level and by the
louder's as far as linked, in dB of reduction. It used to be the levels that were mixed, as in the
Limiter, which put most of the link in the first quarter of the knob: 14.3 dB of reduction on the left
reached a quiet right side by 6.2 dB at 25% and 10.1 dB at 50%; now by 3.6 and 7.1 dB. Measured: a
−26 dB right side beside a −1 dB left one, 10:1 from −20 dB, passes within 0.01 dB unlinked and is
held down 16+ dB linked [`linked_sides_are_turned_down_together_and_unlinked_each_by_its_own`].

## The Limiter

Its parts, in order: the gain each sample asks for, the least of them over the lookahead, a release, a
moving average over the lookahead. Tests in `dynamics_tests` and `lookahead_tests` of
`src/audio/dsp.rs`.

**G. Luff, "Designing a straightforward limiter", Signalsmith Audio, 2022.**
<https://signalsmith-audio.co.uk/writing/2022/limiter/> (an article, not a paper).

- The same order: a moving minimum, then the release, then a finite smoothing filter, since "if the
  moving-average is finite, the output will be strictly below the input". It adds a fixed hold (15 ms
  in its example) by lengthening the moving minimum: "if there are lots of peaks in a row, this
  prevents our gain envelope from fluttering".
- *Hold.* Without one the gain let go between the peaks of a low tone: 40 Hz, 6 dB over, 1 ms ahead,
  came out with the rest 19, 25 and 36 dB under it at 5, 20 and 100 ms of release. A fixed 25 ms, as
  the Compressor's, cures it, but holds every drum hit as long: 0.8 to 1 LU quieter and 25 to 70%
  more pumping on the demo song pushed 12 dB. So it looks back for a peak only over 1.7
  times the longest the last ones were apart (peaks within 2 dB of what it is turned down by), at most
  25 ms: −150 dB on the steady tone, and a 40 Hz tone dying at 20 dB/s has its gain rise without ever
  being pulled down again (it fell by up to 2.3 dB) [`the_limiter_turns_a_low_tone_down_without_bending_it`].

**FabFilter, *Pro-L 2* help, "Advanced settings".**
<https://www.fabfilter.com/help/pro-l/using/advancedsettings> (a manufacturer's manual).

- Apart from its fast transient stage it has "a slower 'release' envelope stage that responds to the
  average dynamics of the incoming audio". That is Giannoulis et al.'s program-dependent release
  (above) with the fast stage quicker still. mms's lets go in half the Release, and in five times it
  (at most 1.5 s) from a second stage that fills with a time constant of 0.2 s
  [`the_limiter_lets_go_quickly_after_a_hit_and_slowly_after_holding_down_for_long`].
- The half and the five were chosen so that a mix comes out as loud as it did at the same Release (the
  demo song pushed 3, 6 and 12 dB at 100 ms: within 0.05 LU). Pumping (the gain in dB between 0.5 and
  20 Hz, one standard deviation) went from 0.83 to 0.56 dB pushed 6 dB and from 1.79 to 1.39 dB pushed
  12; what faster movement of the gain adds, K-weighted, from −23.0 to −23.5 and −16.6 to −17.6 dB.

**Peaks between samples.** The copy at four times the rate reads a peak that falls between its own
samples low (at 0.4 of the rate, up to 0.42 dB; at twice the rate 1.23 dB at a third of it). The top
of the parabola through three of its samples leaves 0.03 and 0.23 dB
[`a_limiter_keeps_peaks_between_samples_under_its_ceiling`]. What lies above 0.4 of the rate is still
heard low, as the copy's lowpass falls off there (24 samples long): full-band white noise in bursts
12 dB over comes out up to 1 dB over. A longer lowpass would make the device later.

**Tried and left out.** A second average after the first takes the corners off the slide: at 5 ms ahead
what it adds above 1 kHz to a low tone went from 70 to 84 dB under it, neither to be heard, while at
1 ms it added 3 dB more between 500 and 1000 Hz. A quicker stage for lone peaks multiplied with the
slow one overshot (15.7 dB down where 12.2 were asked) and distorted more.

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
  the low one at about 1.8 ms (12 dB), 3.0 ms (24 dB) and 6.7 ms (48 dB).
- *Design detail.* Every section is the bilinear transform of its analog prototype, warped at the
  crossover, so the digital halves and allpasses keep the analog identities exactly. The first-order
  sections of the 12 dB slope are first-order (not a biquad with a pole at Nyquist cancelled by a
  zero, which never decays numerically). As the halves add up to the allpass exactly, the high one is
  what the low one leaves of it, which takes fewer sections; it falls as steeply as one filtered on its
  own [`each_slope_parts_the_bands_as_steeply_as_it_says`].

- *Lows in the middle.* The Utility's Mono Below parts the mid and the side by the 4th-order crossover
  and leaves out the side's low half (`stereo::LowMono`). The mid's halves add up to the allpass, which
  turns it as the side's high half is turned, so the two stay in step. Measured on a tone on the left
  alone, from 30 Hz to 9 kHz: mixed to one within 0.02 dB of what went in, the right never turned
  against the left [`the_lows_go_to_the_middle_in_step_and_mixed_to_one_stay_as_loud`]. A highpass on the
  side alone, the mid left as it is, would leave the mono sum untouched but be half a turn against it
  at the crossover: the tone comes out at a quarter on the left and three quarters on the right.

**A. Wishnick, "Time-Varying Filters for Musical Applications", *Proc. DAFx-14*, Erlangen, 2014.**
<https://dafx.de/paper-archive/details/yfd4LbdXr2Cywsqxfby8ug> Only a summary of the abstract could be
read. The filters themselves are V. Zavalishin's (*The Art of VA Filter Design*, not read for
this), as in the Polysynth.

- Argues for the state-variable filter where a filter is moved while it plays, with a proof that it
  stays stable. The crossovers were biquads (transposed direct form II), whose state is weighed by the
  coefficients it was made with, set anew every 16 samples: moved, they ticked and could blow up. They
  are now state-variable filters on the trapezoidal rule, moved sample by sample through two smoothing
  stages of 5 ms each.
- *Measured.* What is over 2 kHz under a full-scale 100 Hz sine through three bands at 24 dB, the lower
  crossover moved and the upper half again above it: dragged from 60 to 2000 Hz in 60 steps a second
  −42 dB before, now under −120 dB; by an LFO from 50 to 3200 Hz at 10 Hz −33 dB, now under −100;
  thrown between 100 and 1000 Hz −18 dB, now under −80 [`a_crossover_moves_without_ticking`]. All four
  crossovers of five bands somewhere else every 64 samples, under noise peaking at 1: it came out
  peaking at 600 (24 dB) to 3200 (48 dB), now at 2.8 at most [`crossovers_thrown_about_never_blow_up`].
- *Why the sum holds while it moves.* All of a crossover's sections share its frequency at every sample,
  so to them a moving crossover is time running faster or slower: the halves add up to the allpass on
  the way as they do at rest. A high half filtered on its own and one taken from the allpass measured
  the same to 0.1 dB, moving or not.
- *Another number of bands or slope* takes other filters. Starting them over, or taking up again what
  they held from before, popped at −4 to −7 dB (over 2 kHz, as above); now the new ones start from rest
  under the old and fade in over 30 ms, −106 dB [`another_number_of_bands_or_slope_fades_in`]. The two
  are turned differently in phase, so a tone where they are half a turn apart dips by up to 11 dB for
  some milliseconds of the fade.

**S. Cecchi, V. Bruschi, S. Nobili, A. Terenzi, V. Välimäki, "Crossover Networks: A Review",
*J. Audio Eng. Soc.* 71(9), 526–551, 2023.** <https://doi.org/10.17743/jaes.2022.0100> (open access
at the AES; the repository copies were behind bot checks, so only the abstract and summaries were
read).

- Recommends "an all-pass-filter-based Linkwitz-Riley crossover network" when a computationally
  efficient minimum-phase solution is wanted; linear-phase designs have a larger throughput delay.
  This is why mms keeps allpass-compensated Linkwitz-Riley crossovers in the Band Split, whose bands
  go through chains of their own and so have to be parted, and why it does not (yet) offer
  linear-phase ones: see below. The Multiband only turns its bands up and down, and does without
  parting them: see "The Multiband's bands".

**FabFilter, *Pro-MB* help, "Processing mode".**
<https://www.fabfilter.com/help/pro-mb/using/processingmode> (a manufacturer's manual, not a paper).

- Linear-phase band splitting gives "much more transparent results" but costs "quite a bit of extra
  latency and possible pre-ringing artifacts"; minimum phase "does not introduce extra latency, but it
  will introduce static phase changes at the crossover frequencies instead", which with steep slopes
  it calls "virtually unusable for mastering purposes".
- Its default, "Dynamic Phase", doesn't part the sound: "Minor phase effects will only be introduced
  when the gain of a band is actually changed". How it is done isn't said; mms's own way to the same
  end is below.

## The Multiband's bands

**Turning them, not parting them** (`Shelves` in `src/audio/bands.rs`). The Multiband parted its sound
with the crossovers above and added the bands up again: flat, but an allpass, turning the phase
right round at each crossover whether anything was compressed or not. At 200 and 2500 Hz with nothing
turned down, 100 Hz came out 2.8 ms late, a drum loop peaked 2.4 dB higher and a square wave up to
4.9 dB, and beside its dry in a parallel chain the drums lost 1.8 dB, the two against each other at
the crossovers.

- Gains `a` and `b` on a 4th-order Linkwitz-Riley crossover's halves add up to
  `(a + b s⁴) / (s² + √2 s + 1)²`. The same size at every frequency, in minimum phase, is
  `((√a + √2 ⁴√(ab) s + √b s²) / (s² + √2 s + 1))²`: two state-variable sections alike, whose poles
  stay at the crossover and whose zeros the gains move. So the bands are as steep, and as loud at every
  frequency, as they were (within 0.03 dB of the Band Split's with the same gains,
  [`the_shelves_turn_each_band_as_a_linkwitz_riley_crossover_would`]), and where the gains are alike the
  zeros lie on the poles and the sound passes to the bit
  [`where_nothing_is_turned_down_the_multiband_passes_a_sound_as_it_was`].
- Nothing the gains do reaches the filters' poles, so they may move every sample. The crossovers glide
  there sample by sample, through two smoothing stages of 5 ms. What is over 2 kHz under a full-scale
  100 Hz sine at 1:1, from biquads set every 16 samples: 75 dB under it with the lower crossover
  dragged from 60 to 1000 Hz in 60 steps a second, 51 dB with an LFO at 10 Hz, 17 dB thrown between 100
  and 1000 Hz; now nothing at 1:1, and 124 dB under at worst with the bands' gains at −12, 0 and +6 dB
  [`crossovers_thrown_about_do_not_tick`].
- *The price.* By Bode's relation a filter this steep turns the phase somewhere: parted, always and
  by the same amount; turned, only while the bands' gains differ, and moving with them. So a steady
  tone is swayed a little by what is turned down in the band next to it. At the heaviest tried (bursts
  turned down 21 dB, −30 dB 8:1 at 1/60 ms) what that adds to a tone two octaves from the crossover is
  21 dB under it, and to one an octave from it 13 dB; parted, it was 61 and 37 dB. Under mids swaying
  at the default settings it is 26 to 50 dB under a bass, a turn of 4° at most. Taken as the better
  bargain, since most settings turn down a few dB, and the crossovers turned everything round at
  every one.

**Hearing them** (`Ears`). **E. Lindemann, T. L. Worrall, "Continuous frequency dynamic range audio
compressor", US patent 6,097,824, 2000.** <https://patents.google.com/patent/US6097824A/en> Read in
part. Bands that meet at −6 dB hear a tone at their crossover 6 dB down in each, so both turn it down
too little: at 4:1 it comes out 4.5 dB over one in the middle of a band. Their cure is more overlap
(many more bands, for them).

- Measured in the Multiband on tones at −6 dB: 4.5 dB at −20 dB 4:1, 4.0 dB at its default, over an
  octave either side: with crossovers at 120 to 200 Hz, the very notes of a bass line.
- Each band now hears through filters of its own, 4th-order Butterworth (3 dB down at their corner, not
  6), a sixth of an octave past the crossover: 1.5 dB down there, 20 dB an octave past it (24.6 by the
  crossover's own). The tones are now within 1.7 and 2.1 dB
  [`a_note_at_a_multibands_crossover_is_turned_down_as_those_beside_it`]. Further past, the bump goes on
  shrinking (0.9 dB at 0.4 of an octave) but a band hears its neighbour 15 dB down an octave away, and a
  kick would press the mids. What is spread over the spectrum is heard a little louder by it: a mix
  comes out about 0.5 dB lower at the same settings.
- The upper bands hold a level for half a cycle an octave below their crossover, not at it, as they
  still hear a bass there: 100 Hz through 0.1/10 ms had −49 dB beside it, now −130. And they hear
  halfway between samples (a windowed sinc of six), as a tone near a simple fraction of the rate beat
  against its samples by up to 3 dB: 7990 Hz at 48 kHz had −37 dB beside it, now −50
  [`the_multibands_upper_bands_leave_a_tone_a_tone`].

## The De-esser

- **dbx, "De-esser", Canadian patent CA 1157953.** The difference of two RMS levels in dB, the highs' and
  the whole sound's, measured with the same time constants, says how sibilant a voice is however loud it
  is. *Taken:* the ratio of the band's power to the rest's, both means over 10 ms.
- **Linhard, Bulling and Wolf, "Frequency Domain De-Essing for Hands-free Applications", DAGA 2017.**
  A threshold of −10 to −6 dB for the band against all of a voice over 200 Hz. *Taken:* that an ess starts at −8 dB. *Not taken:* the
  whole voice as the rest. An ess is most of the whole, so it can't stand out from it by much; against
  what is more than an octave under the band it stands out by 25 to 40 dB, a vowel stays 40 dB under,
  and there is room to go down by the whole Amount [`what_an_ess_is_stands_far_from_what_is_none`].
- **The band** is turned by one shelf wrapped round its middle, the fourth-order Butterworth the
  Multiband's bands are turned with. Parted with Linkwitz-Riley crossovers and added up again, the sound
  would come back with its phase turned even where nothing is turned down; here it comes back to the bit
  [`doing_nothing_it_passes_a_sound_to_the_bit`], and a narrow band's middle still goes down by all that
  is asked [`a_span_turns_its_middle_by_all_of_its_gain_however_narrow_and_as_it_is_drawn`].

**Measured** [`esses_come_down_by_what_is_asked_and_vowels_stay_however_loud_the_voice`]: sung vowels at
110 to 700 Hz with esses of filtered noise between them, at −10, −30 and −60 dB: Whole takes an ess down
by the 3, 8 or 16 dB asked within 0.05 dB, Split by within a seventh of it (its edges and what lies past
them come down less).

## Considered and not done

- **Linear-phase crossovers** (FIR, or FFT convolution as the Reverb's). Their bands add up to a pure
  delay, but for crossovers as low as 30–40 Hz the filters need thousands of taps (tens of ms of
  latency, always on) and ring before every hit by as long; the reviews and manuals above say as much.
  The minimum-phase sum is already flat within 1e-5 dB, its phase turn smallest at 12 dB and its
  group delay a few ms. Worth adding as a Band Split mode only if someone asks for it.
- **A static auto makeup** (the gain that brings 0 dBFS back to 0 dBFS) over-compensates by the
  whole reduction at full scale, e.g. +9 dB at −12 dB 4:1, on material that never gets there. Not
  done; the loudness-matched makeup below is done instead.
- **Feedback topology, ML-informed models.** Giannoulis et al. prefer feed-forward; the differentiable
  and learned compressors of recent work (e.g. Wright and Välimäki above) model particular units and
  bring no better general detector than the one used here.

## Auto makeup: matching loudness

The Compressor and Multiband have a Makeup Mode: Manual (the Makeup or Output knob alone) or Auto,
which brings what they let out back to the loudness of what came in, the knob a trim on top
(`src/audio/makeup.rs`, `AutoMakeup`). Tests in `dynamics_tests`.

**Source.** Ma et al. 2015 (above), §2.2 and §4: their Assumption 5, "make-up gain should be set so
that output loudness equals input loudness", set as G(m) = L_in(m) − L_out(m), "the loudness
difference between the input and output of the DRC, measured following the EBU loudness standard"
(BS.1770). They cite Giannoulis et al. 2013 (*Parameter Automation*, full text not read) for the
finding that a makeup from the average control voltage, the usual commercial one, gives a perceived
loudness that varies, and that in their listening test the loudness-based makeup was closer to how
engineers set it. And a warning, followed here: "an adaptive time-changing make-up gain acts as an
auto-leveller and may neutralize the compression effect. Therefore, real-time implementation implies
a very delicate choice of time constants for the adaptation process and a convergence strategy using
cumulative values". EBU R 128 / BS.1770-4 for the measurement itself.

**What it measures.** The input and the compressed signal before any makeup, both K-weighted in
steps of 100 ms by the same code the Meters panel's loudness uses (`meter::KPower`, factored out of
its `Loudness`). The input is taken as late as the output (through the lookahead), so the two differ
only by what the compression did. The Multiband measures the sound with every band compressed but
before each band's Gain, and applies one makeup to all of them: per band it would undo the change in
tone the compression makes, and the band Gains stay what they say, trims like Output. Switched on or
off, the Multiband's makeup fades in or out over 20 ms: it jumped by all of it, a click.

**Window.** The makeup is 10·log10 of the ratio of the summed powers in and out, every step counting
once (so it is the difference of the two integrated loudnesses over what it remembers), each step
weighed down with a time constant of 10 s. That is the "cumulative values" Ma et al. ask for, long
against the 3 s short-term loudness: a makeup that matched every 3 s would keep the loudness range
the compressor is there to narrow, which is the auto-levelling they warn of. Remembering for ever
(BS.1770's integrated loudness) would never follow a change of settings, so instead it measures
afresh once the settings that change what it lets out (not the trim, the mode or Mix) have changed
and then stayed for 400 ms; while they keep moving (automation, a modulator) it goes on remembering.
The first 300 ms of a measurement don't count, as there is no 400 ms block yet: they are a fresh
device's attack from rest, which let 20 ms through unturned-down and, counted, held the makeup up
to 0.5 dB low for over five seconds.

**Gate.** As BS.1770 gates: a step counts only if its 400 ms block is over −70 LUFS and no more than
20 LU under the loudness of what it remembers (BS.1770's relative gate is −10 LU for programme
loudness; −20, as EBU Tech 3342 has for the range, keeps quiet verses counting and only leaves out
pauses, tails and fades). What doesn't count holds the makeup where it is, so it never rises in
silence.

**Smoothing and range.** The makeup glides to what the measurement says with a time constant of 1 s,
quicker (from 0.1 s) while it has measured less than a second, so a fresh device or a fresh
measurement is followed at once. It is held between 0 and +24 dB: a compressor only turns down, so
the ratio is never under 1 but for rounding, and 24 dB is the Makeup knob's range.

**Latency.** It uses only what has already gone out, so it holds nothing back and adds no latency;
the devices' latency is still only their lookahead. A makeup that looked ahead (knowing the loudness
of what is coming) would need a lookahead of the whole window, seconds, and was not considered.

**Measured** [`auto_makeup_brings_it_back_to_the_loudness_it_came_in_at`, `..._holds_through_silence_and_quiet_passages`,
`..._measures_afresh_once_its_settings_are_changed`, `the_latency_a_compressor_reports_is_how_late_it_is`]:

- Pink noise (by its RMS) and a synthesised drum loop (by its peak) at −30, −18 and −6 dBFS through
  three Compressor settings (−20 dB 4:1; −30 dB 8:1 with 1 ms attack and 50 ms release; −12 dB 2:1
  with a 12 dB knee, RMS and Auto Release) and two Multiband ones (every band −18 dB 3:1, −30 dB 6:1),
  15 s each: from 5 s on, out is as loud as in within 0.054 LU (BS.1770 integrated), making up from 0
  to 22 dB. The one exception is pink noise at −6 dBFS through −30 dB 8:1, turned down 29.5 dB: it
  makes up its most, 24 dB.
- Settling from a fresh device, to within 0.5 dB of where it ends up: 2.7 s at most (drums, 15.6 dB
  made up), most under 2 s.
- Over a steady passage (5–15 s) the makeup moves 0.105 dB at most (pink noise) and 0.08 dB on the
  drums: no pumping.
- Silence for 20 s after a passage, then the drums 40 dB down: the makeup holds within 0.03 dB.
- A change of threshold from −20 to −30 dB (4:1, pink noise at −12 dBFS): the makeup goes from 13.6 to
  21.0 dB, within 0.5 dB of what a fresh device finds, in 1.8 s.
- Latency: at every Lookahead (Off, 1, 5, 10 ms), Manual and Auto, on both devices, a click after
  two seconds of compressed noise comes out exactly the reported latency late, to the sample, and in
  Auto louder than in Manual by the makeup the probe shows (within 0.01 dB).
