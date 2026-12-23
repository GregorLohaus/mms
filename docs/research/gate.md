# The Gate: what it is built on

A short annotated bibliography, and what was measured in settling on how the Gate (`src/audio/gate.rs`)
works. The measurements are mms's own, from the tests named in brackets, which are in that file.
Where only a summary or a manual could be read, it says so.

## Sources

**M. Terrell, J. D. Reiss, M. Sandler, "Automatic Noise Gate Settings for Drum Recordings Containing
Bleed from Secondary Sources", *EURASIP J. Adv. Signal Process.* 2010, 465417.**
<https://joshreiss.github.io/documents/2010/TerrellReissSandler-AutomaticNoiseGateSettingsforDrumRecordingsContainingBleed.pdf>
(open access). Read in part.

- What a good setting is: "the attack is set to the fastest value which does not introduce any
  distortion artifacts", the hold as short as leaves one attack and one release phase a hit. mms does
  the first of the two by itself: see "Clicks" below. The second is what "opens once" means in the tests.
- The level of a low drum fluctuates about the threshold as it dies, which their hold of some 40 ms is
  there to bridge. Holding the level itself over half a cycle needs no more than 25 ms, and none of
  that is guessed from the material.

**D. Giannoulis, M. Massberg, J. D. Reiss, "Digital Dynamic Range Compressor Design", *JAES* 60(6),
2012**, as in [dynamics-and-crossovers.md](dynamics-and-crossovers.md).

- The order of things: level, in dB, then the curve, then smoothing of what the curve asks for.

**MathWorks, *Audio Toolbox*: `expander` and `noiseGate`.**
<https://www.mathworks.com/help/audio/ref/expander-system-object.html> (a manual).

- An expander's curve, T + (x − T)·R under the threshold, and a knee round it. Round it, the knee turns
  what is at the threshold down by (R − 1)·W/8: 1.5 dB at 2:1 with 12 dB of knee, but 148 dB at
  100:1, so a gate would open 6 dB over its threshold. mms's lies under the threshold (`expansion_db`),
  so at the threshold nothing is turned down at any ratio, and "opens at" is true at any knee.

**FabFilter, *Pro-G* help.** <https://www.fabfilter.com/help/pro-g/using/timecontrols> (a
manufacturer's manual).

- One device from expander to gate by ratio and range, hysteresis "where needed", a lookahead that
  opens up to 10 ms early, and an attack that depends on the programme. How any of it is done isn't said.

**Sound on Sound, "Using Your DAW's Gates & Expanders".**
<https://www.soundonsound.com/techniques/using-your-daws-gates-expanders> (an article).

- Attack "as fast as possible without causing a click", slow and low sounds clicking first; hold and
  a few dB of hysteresis against chatter; range rather than silence for breaths and spill; cuts on the
  key, and hearing it to set them.

## Hysteresis on the level

A Schmitt trigger has two states, and an expander has none: it is turned down by degrees. With one curve
for "open" and one for "closed", an expander steps from the one to the other by (R − 1) times the
hysteresis as it closes, and once half way down its gain follows every wobble of the level. mms's is on
the level instead (`Hysteresis`, what mechanics calls play): followed up at once, down only by what it
falls further than the hysteresis. The curve sees the level that much late on the way down, so

- a hard gate opens at the threshold and closes the hysteresis under it, as the trigger does
  [`it_opens_at_the_threshold_and_closes_the_hysteresis_under_it`],
- an expander goes down along the same curve moved over by the hysteresis, with no step, and
- a level that goes up and down by less than the hysteresis moves nothing, wherever on the curve it is.

Sounds dying away through −40 dB at 2:1, how often the gain turned round on its way down: a tremolo of
30% 6 times without, not once with 3 dB; a fifth on 55 and 82 Hz 14 times, and not once.
Open or shut, at the fastest attack and release and no Hold, each of six unsteady decays closes it once
[`what_dies_away_closes_it_once`].

## Clicks

How far a gain that goes from 0 to 1 leaves something beside a tone, over ten and over twenty times its
frequency, for the worst place in its cycle, by how many one-pole stages it goes through; its time to nine
tenths of the way as a share of the cycle (measured apart, before writing the device):

| Time | 1 stage | 2 | 3 | 4 | half a cosine |
| --- | --- | --- | --- | --- | --- |
| 1/20 | −18, −23 | −19, −27 | −18, −27 | −18, −27 | −20, −32 |
| 1/10 | −23, −28 | −26, −37 | −27, −40 | −27, −41 | −31, −46 |
| 1/4 | −30, −36 | −40, −52 | −43, −60 | −45, −65 | −49, −63 |
| 1/2 | −36, −42 | −51, −63 | −58, −77 | −62, −85 | −61, −75 |

- *Stages.* Four come as near the cosine as makes no difference, and unlike it can be turned round, or
  asked for something else on the way, without a corner.
- *How long.* It is the share of the cycle that counts, so no one shortest attack is right: 1 ms clicks
  at 50 Hz and wastes a hi-hat. The Gate takes a quarter of a cycle of what passes through it, or the
  Attack or Release when that is longer. What the cycle is it takes from how steep the waveform gets
  against how high (`Motion`): for a tone that is its frequency; where a hit starts, even out of a low
  note's tail, it is far steeper, and nothing holds the attack up. A 50 Hz tone that goes on, let
  through by a key of ticks at 0.05 ms, leaves −45 and −66 dB; one that swells over the threshold
  itself, from 40 to 200 Hz, less than that
  [`it_leaves_a_low_tone_without_a_click_at_its_fastest`], while a snare, a kick with a beater and a
  plain 808 lose under 0.05 dB of their first millisecond.
- *On the gain, not on dB.* Smoothed in dB, as the Compressor's is, a gate shutting to −80 dB would be
  20 dB down in four tenths of the time one shutting to −40 dB takes, and the Range would set how long a
  tail is heard. On the gain, it is the Release that does.

## Lookahead

The gate hears a hit that far ahead, so at 1 ms ahead a snare comes out whole at an attack of 0.5 ms
(without, its first millisecond loses 1.1 dB). Shutting has to wait as long again, or it would cut tails
that much short: the level is held longer by the lookahead, and it is shut at the same moment with any
[`hearing_ahead_it_loses_nothing_of_a_hit_and_closes_no_sooner`].
