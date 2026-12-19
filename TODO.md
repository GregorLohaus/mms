# Todo

- [x] Copy/paste of a time selection sliced doesn't work for audio clips (maybe crossfades)
- [x] Crossfade dragging snaps to the grid unless Option is held
- [x] Moving content within a slice (slip) is Shift+drag and snaps to the grid; Shift+Option+drag slips freely, as Option frees other drags
- [x] The remembered play position (set by clicking the timeline with the time tool) is shown at the top of the arranger
- [x] Shift+Space plays on from where the playhead is, not from the remembered position (and not snapped to the grid)
- [x] With the select tool, clicking a clip moves the remembered play position to the clip's start
- [x] With the select tool, clicking anywhere that isn't a clip doesn't move the play position
- [x] Clicking an automation lane in the arranger opens the automation editor instead of making a point
- [x] Automation points have no outline
- [x] Notes in the MIDI editor have no outline
- [x] The loop indicators on clips in the arranger are smaller and rounded
- [x] Fade-ins, fade-outs and crossfades show in the waveform
- [x] Swing shows in the arranger's grid
- [x] Audio and video clip details have the table look, without the long small explanations
- [x] Cmd+D does nothing on audio clips
- [ ] Regression: selecting time in a MIDI clip in clip mode closes the editor (the clip loses its selection?)
- [x] Timeline mode: the MIDI and audio slice strips share a widget ID (egui's "First/Second use of widget ID" warning)
- [x] Timeline mode: editing the looped part of an audio clip behaves oddly (Cmd+Shift+D), and the looped part of a MIDI clip can't be edited
- [x] Audio editor: a slice's length can't be dragged freely, only to the next slice's end or start
- [x] Fade and crossfade handles have no outline, and slices' fade handles aren't hidden under crossfade handles
- [x] Timeline mode shows where loops repeat
- [x] The audio editor has inner padding
- [x] Tracks get an invert-phase button (mixer and track header), on the track's final output
- [x] A sidechain can take any parallel chain of a multi-output device as its source
- [x] A layer container device: its input copied into several chains, mixed in the device
- [x] An instrument layer device: takes MIDI and plays it into several instruments, with a mixer
- [x] The hand cursor is drawn rounder
- [x] Cmd+J joins the selected time range into one new slice
- [x] Fade handles sit just inside the slice they belong to, not on the line between slices
- [x] The swing shown in the arranger's grid takes over from the selected grid size, which no longer shows
- [x] Automatic snap grid: the grid size changes with the zoom
- [x] The modulators' display doesn't have the table look
- [x] Lookahead for the built-in Compressor and Multiband, their latency reported and compensated like other devices'
- [x] A built-in Limiter device
- [x] The editor in timeline mode shows two playheads (the loop-pass lines looked like one)
- [x] MIDI clips' note previews in the arranger don't line up with the swing the grid shows
- [x] A Kick Synth through an Audio Layer (Reverb on one layer, EQ and Delay on the other), the track duplicated and one inverted: the two don't cancel out
- [x] A Transient controller device (Transient Shaper)
- [x] A beat-synced scope: a Scope device anywhere in a chain, shown in a Scope panel as each device's layer, their sum, or both
- [x] All built-in devices compute in 64 bit (their state and arithmetic; the blocks passed between devices stay 32 bit, as plugins take them)
- [x] EQ: no round-off noise (a 40 Hz bell added noise 59 dB under the signal at 96 kHz, 70 dB at 48 kHz); the Multiband's and Band Split's crossovers too
- [x] Multiband: its bands add back flat (the low band through an allpass at the high crossover, as the Band Split does); 1000/1500 Hz crossovers dipped 6.9 dB
- [x] Distortion: real oversampling, so a driven tone folds back little (sine fold folded back at −11 dB on a 5 kHz tone), no top-end loss when barely driven, and the dry lined up with the wet at any mix
- [x] Acid Synth: oversampled, so resonance doesn't fold back (−27 dB at C4, 90% resonance), its latency compensated
- [x] Drum Synth metal: band-limited squares, so it doesn't fold back and sounds the same at any sample rate
- [x] Drum Machine and the Kick's sample click read samples as clips do (windowed sinc), not by straight lines (a 15 kHz part came out 3.4 dB down with junk 11 dB under it)
- [x] Limiter: true peak, so peaks between samples stay under the ceiling (2.9 dB over on a worst-case tone)
- [x] Transient Shaper: a steady tone passes unchanged (+2.4 dB and bass distortion before)
- [x] Compressor and Multiband: fast settings don't distort bass (−22 dB THD at 50 Hz with 0.1/10 ms)
- [x] Delay and Time: delay lines read with a windowed sinc, so echoes don't dull by the tempo (−5 dB at 15 kHz per echo half a sample off)
- [x] Reverb: as bright at any sample rate (7 dB brighter at 96 kHz); its Decay was right all along (2.5 s rings 2.45–2.54 s in every band with Damp at 0; Damp shortens the highs, which is what made the 2.15 s I measured)
- [x] Parameters glide across a block instead of stepping every 64 samples (an LFO on a gain buzzed 46 dB under the tone)
- [x] Denormals flushed to zero on the audio and render threads
- [x] The Oversampling setting applies wherever a device oversamples (the Polysynth, Distortion, Acid Synth and the Limiter's true-peak search all take it from the block, live from the setting, renders from When rendering)
- [x] Polysynth's Granular oscillator shows what it is doing: where its grains read in the sample, how long and how many, as they play

## Drum Synth: more sounds

- [x] Noise types: White, Pink and Crackle (grains that thin out as the hit dies away, as a shaker's); noise as loud at any sample rate
- [x] Metal types: 808 (six squares), Ring (the squares multiplied in pairs) and Cowbell (two of them), band-limited at any rate
- [x] A physical model part: a struck Membrane, Plate or Bar, its modes ringing, with Pitch, Decay, Damping, Position, Hardness, Tension and Snares; exact at any sample rate
- [x] The editor and the Drum Machine's pad editor show them
- [x] Presets that use them (Cowbell, Shaker, Hand Drum, Concert Bass Drum, Gong, Glockenspiel, Acoustic Snare), the starter kit's Cowbell, Shaker and Conga too
- [x] README

## Instruments: pictures and MPE

- [x] Drum Synth: its hit's preview drawn with the existing wgpu waveform shader
- [x] Polysynth: an oscillator's warps (Fold, Crush, FM, Bend, Sync…) shown in its waveform picture
- [x] Polysynth: MPE dimensions (pressure, slide, pitch bend) mappable to any of its parameters

## EQ

- [x] A Band-pass type for a band
- [x] A slope for every band: how steep a Low Cut, High Cut or Band-pass falls (12 to 48 dB an octave), and what it means for the other types

## Instruments

- [x] A physically modelled string synth, with an editor whose preview the wgpu shader draws
- [x] More String Synth presets
- [x] A physically modelled wind synth (reed, flute, brass), with an editor and presets
- [x] String Synth: clicks, worst when bowed
- [x] String Synth: microphones as part of the model (where along the string, how far apart), for stereo
- [x] MPE modulators (Pressure, Timbre, Pitch) addable in every device's modulators panel
- [x] Wind Synth and String Synth: MPE mapping in their editors, as the Polysynth has (each note moving its own parameters)
- [x] Wind Synth: more realistic brass
- [x] Wind Synth: the Flute is harsh
- [x] Wind and String Synth presets carry sensible MPE mappings (presets keep modulators)
- [x] The modulators panel draws its own border beside the device's, two lines where they should share one

## Effects

- [x] A built-in chorus device, with a good editor
- [x] Drum Synth presets made better with the physical model, and more of them
- [x] Drum Synth: the Hi-Hat preset sounds unrealistic; open hi-hat presets for techno and house

## Wind Synth: a better model

- [x] Mono and Legato voice modes: a slurred note retunes the sounding bore while the breath goes on, with a Glide for a trombone's slide
- [x] A conical bore (Conical: saxophones, oboe, bassoon), its apex reflecting as a cone's, sounding every harmonic
- [x] Registers: Auto overblows as the instrument does above its break (a reed's twelfth, a flute's octave, brass's partials by the note), Low and High force one; the fundamental spoilt by the register hole, the flute's jet shortened
- [x] Articulation: Tongue (a pressure overshoot at the onset, sharper at higher velocity, re-tongued in Mono), Flutter (a 28 Hz tremor of the breath) and Growl (a note sung into the bore)
- [x] Breath noise: turbulence shaped round a few kHz, growing faster than the breath, through the bore and straight from the mouth, with a puff at the onset
- [x] Vibrato: breath and pitch blended as each instrument does it (flute breath, brass lips), coming in after the onset, its rate wandering a little
- [x] The brass bell: reflecting the lows and letting the highs out (a lowpass in the loop), Mutes (Straight, Cup, Harmon) as formants on the output, and the wave steepening in a loud bore
- [x] Tuning memory: tried, measured and dropped. The first 50 ms of a note is its transient, which the self-tuning never touches (its periods disagree), and starting from the bore correction learned last time left the pitch at 40 and 80 ms no better on average (worse for the cone)
- [x] Presets that use them (saxes, oboe, bassoon, a sliding trombone, muted trumpet, overblown flute), the editor's cards, tests and README

## String Synth: a better model

- [x] Stiffness: an allpass in the loop stretching the upper partials as a stiff string's are (a piano's, a bass's, a music box's tine)
- [x] Strings per note, slightly detuned (a piano's three, a 12-string's pairs), and sympathetic ringing between the sounding strings
- [x] Playing: left-hand Vibrato coming in after the onset, Mono and Legato with a Glide (a slur retunes the string, a bow change re-attacks it, a plucked slur is a hammer-on)
- [x] Tension: a hard pluck starts sharp and settles as it rings down; onset noise, the pick's scrape and the bow's hair
- [x] The bow: friction noise and a scratchy regime pressed hard before the note settles
- [x] Touch: natural harmonics by a light touch at a half, third or quarter; Finger damping at the nut end for fretless and bowed strings
- [x] Bodies: more modes, Piano, Banjo, Koto and Bass bodies, and a sampled body (an impulse response through the convolution engine, its latency reported)
- [x] Strum: chords spread across their notes, low to high
- [x] Presets that use them (piano, electric piano, 12-string, pedal steel, fretless bass, solo strings), the editor's cards, tests and README

## Drum Synth: a better drum

- [x] Velocity and Variation: velocity to the sweep, the noise, its cutoff and the drive, and a Variation that nudges pitch, level and cutoff on every hit
- [x] A sample layer: a one-shot in the device's sample slot with level, pitch, start and decay, over the synthesis (the Drum Machine's pads too)
- [x] The noise's cutoff envelope (amount and time) and a 24 dB option; an Attack for every part, up to 50 ms
- [x] FM between the tone and its overtone; a second pitch stage (Bend, its time) under the sweep
- [x] Flam (a grace hit before, its level and time); a pitch sweep on the metal
- [x] More bodies: Shell, Bell and Bowl; a Wash of noise through the model's modes for cymbals
- [x] Drive types (Soft, Hard, Fold, Crush) and a Tone tilt after it
- [x] Presets that use them (acoustic snare and tom with variation, 909 snare and clap, electronic and Simmons toms, brushes, zap, church bell, singing bowl, crash, ride, flam snare, crushed snare), the editor's cards, tests and README

## Kick Synth: a better kick

- [x] A second pitch stage (Bend, its time) under the sweep, and velocity on the sweep
- [x] A knock: a second oscillator at a ratio of the body with its own decay, and FM into the body
- [x] Velocity to the click, the drive and the decay; a Variation that wanders every hit
- [x] Gate with a Release, so a note's length cuts a long kick; Glide between overlapping key-tracked notes for 808 lines
- [x] Rumble: a dark feedback tail with level, decay and tone
- [x] Punch (a short gain burst before the drive) and a Low Cut
- [x] Width: the click's noise and the rumble spread, the sub in the middle
- [x] Presets that use them (909, Long 808, Trap 808, Techno Rumble, Punchy House, Knock), a nicer editor, tests and README

## Effects: better devices

- [x] Delay: Low Cut and High Cut in the feedback loop, Modulation (depth and rate), Duck (the echoes under the dry), an L/R time Offset, and Saturation in the loop
- [x] Compressor: a Knee, Peak or RMS detection, a high-pass on what it listens to, a Mix for parallel compression, and a sidechain key input as the Ducker has
- [x] Multiband: a Knee and a Mix
- [x] Limiter: Stereo Link, from each side on its own to both held by the louder
- [x] Transient Shaper: a Mix
- [x] Ducker: a Low Cut and High Cut on the key, so only the kick ducks
- [x] Distortion: Clean Lows, a crossover under which the signal passes the shaper untouched
- [x] Reverb: Diffusion and Freeze
- [x] EQ: each band placed Stereo, Mid, Side, Left or Right
- [x] Chorus: the Rate synced to a note value
- [x] Tests for each, the editors and README

## Presets for every device, and a usable Time map

- [x] Presets for the devices that had none: EQ, Compressor, Multiband, Limiter, Transient Shaper, Ducker, Arpeggiator, Key Filter, Quantize, Transpose, Band Split, Transform, Color, Blur and Chroma Key
- [x] Drum Machine kits (909, 808, Acoustic, Techno, Trap, Percussion), their pads starting from a Drum Synth's or Kick Synth's preset by name
- [x] The Time map remapped: along the top the input plays as it comes, down is further back (a cycle back half way down), sloping down slows, rising catches up
- [x] A grid of eighths of a cycle the points snap to, labelled from now to two cycles back; the shapes as presets (Straight, Reverse, Half Speed, Freeze, Stutter, Tape Stop, Slow Then Catch Up, Rewind) in place of the editor's buttons and the socket's `time preset`

## Bugs found while using

- [ ] Polysynth preset acid base produces infinite feedback when playing notes while playback is paused with Arpeggiator note fx until playback is resumed, bug is probably in arpegiator note effect since cant reproduce without it
