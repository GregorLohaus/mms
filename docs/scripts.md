# Scripts

## Script

A note effect written in a few lines of code. It says what happens to the notes that come in, plays patterns, or makes melodies up without any notes coming in:

```lua
local density = knob("Density", { default = 60, max = 100, unit = Unit.Percent })

local bass = pattern {
    step = Length.Sixteenth,
    steps = { play(Note.C2), rest, play(Note.Eb2, { slide = true }), play(Note.G2) },
}
local melody = generate {
    step = Length.Eighth,
    notes = scale { root = Note.C3, kind = Scale.MinorPentatonic, octaves = 2 },
    pick = Pick.Walk { furthest = 2 },
    chance = density,
    repeats = bars(4),
}
return merge { input:transpose(Interval.Octave), bass, melody }
```

The language is [Luau](https://luau.org), Lua with types. Notes, note values, intervals, scales and orders are values with names (`Note.C2`, `Length.Eighth`, `Interval.Fifth`), so what can be written is suggested as it is typed and a mistake is underlined where it is. Text is only for what the knobs are called.

**What there is**: `input` is the notes that come in. `pattern` plays steps, `generate` makes notes up, `merge` plays several together. All three give notes, and notes have what is done to them after a colon: `where`, `from`, `below`, `chance`, `transpose`, `scaleSteps`, `snapToScale`, `inSongKey`, `harmonize`, `velocity`, `length`, `delay`, `rhythm`, `arp`, `quantize`, `echo`, `strum` and `humanize`, the last five as the devices of those names do it. Numbers can move: a `knob`, a `ramp`, a `wave`, a `sequence`, one drawn for each note with `between`, or what `Each` note is. `src/script/common.d.luau` and `notes.d.luau` have all of it with what it does, as the editor tells it.

**When a pattern or a generator plays**: with `Run.WithSong`, as without anything said, while the song plays and by where it is, so the same bar has the same notes wherever playback starts; with `Run.WhileHeld` from when a key is pressed until it is let go, moved with the key where a `root` says which plays it as written; with `Run.Always` also while the song is stopped.

**In key**: `:inSongKey(Scale.Minor)` takes lines written in C minor to the song's key and scale, each note on the same step of it, section by section; in a song without a scale they stay as written.

A script runs once, when it is changed, and only describes what is to play; notes never wait for it. What is random is drawn from the place in the song and the `seed`, so a render has the notes that were heard. Where something is wrong in a script, the last one that was right plays on. Each `knob` is a parameter of the device, automated and modulated like any other, and keeps its value and its automation while the script is changed around it. A knob in percent is 0 to 1 in the script. A script has 64 parts at most, and one that runs for over a quarter of a second is stopped.

**In the editor** the list of what goes at the caret opens as letters, dots and colons are typed, or with Ctrl+Space; the arrow keys go through it, Enter or Tab takes one with the brackets it needs, and Escape closes it. The pointer over a word tells what it does. Under the script are its knobs and the notes going in and coming out. **Notes to Clip** writes what it plays over the time selected, the loop while it is on, or else the four bars at the playhead, into a clip on the track, over what is there, and turns the device off with the note effects before it. Its presets are examples to change: Four Chords, Bass Under the Chords, Arp Over the Chords and Hook, which play together on a track each; Acid Line, Endless Melody and Ambient Drift; House Beat, Dusty Break and Trap Beat for a Drum Machine; and for what is played on keys One-Finger Chords, Strummed Rhythm, Pumping Chords, Riff on a Key, Climbing Echoes and Bass Left, Arp Right.

## Audio Script

The same for sound: an effect put together in a few lines out of mms's own effects, filters, echoes and what moves them.

```lua
local amount = knob("Echo", { default = 40, max = 100, unit = Unit.Percent })
local tone = knob("Tone", { min = 600, max = 9000, default = 2600, unit = Unit.Hertz })

local echoes = input:feedback {
    time = Length.Eighth:dotted(),
    amount = 0.6,
    through = function(loop)
        return loop:lowpass { cutoff = tone }:saturate { drive = 9 }
    end,
}
return mix { input, echoes:level(amount) }
```

It is written, suggested, underlined and kept playing as a [Script](#script) is, and its knobs are parameters in the same way. The script never touches a sample: it runs once and says which parts there are and how they are joined, and those run as fast as the devices they are.

**How late it is** is never the script's concern. Each part knows how many samples it takes, for mms's own effects what that device tells the mixer. Where sounds meet, in a `mix`, a `blend`, a compressor's `key`, those that are there sooner wait for the latest, so a copy crushed through a limiter is in step with the drums beside it. In a `feedback` the time spent on the way round is taken off the echo's, so echoes with a pitch shifter in the loop still fall on their eighths. An `envelope` moves the moment of the sound it heard, and what goes with the song is where the song was when that sound was played. What is left, the slowest way through, is what the device tells the mixer, which has the other tracks wait; the editor says how much it is. The tests measure all of it with clicks and noise, and by taking a sound away from itself.

**What there is**: `input`, `sidechain` (another track, picked under the script), `tone` and `noise`; `gain`, `level`, `when`, `pan`, `width`, `mid`, `side`, `left`, `right`, `invert`, `ring`; `lowpass`, `highpass`, `bandpass`, `ladder`, `comb`, `vowel`, `bell`, `lowShelf`, `highShelf`, `split`; `delay` and `feedback`; `saturate`, `distort`, `compress`, `limit`, `gate`, `punch`, `chorus`, `phaser`, `rotary`, `reverb`, `pitch` and `shift` as the devices of those names do it; `mix`, `blend` and `stereo` to put sounds together. Beside what moves the numbers of a Script there are `lfo`, at a speed in Hz, and `:envelope`, how loud a sound is.

Changed by its numbers a script goes on as it was, echoes and all; one put together otherwise fades in over 30 ms while the one before rings out for up to three seconds. What goes round a loop is bent back where it passes full scale, so none runs away. A round takes at least about 2 ms and what is done on the way. There are at most 64 parts, 16 effects of mms's own among them, 4 reverbs, and 12 delays and feedbacks; what isn't in the sound returned is not played. Its presets: Dub Echo, Shimmer, Pump, Duck to Sidechain, Talking Filter, Gate Pattern, Lo-Fi Tape, Parallel Crush, Reese Widener, Ghost Choir, Robot Radio and Build-Up.

## Instrument Script

And the same for instruments: a script that says what one note sounds like, which is then played on the keys.

```lua
local tone = knob("Tone", { min = 200, max = 8000, default = 900, unit = Unit.Hertz })

return instrument {
    voice = function(note)
        local bright = envelope { attack = 2, decay = 350, sustain = 0.2 }
        local body = saw { pitch = note.pitch, unison = 5, detune = 14 }
        local sub = sine { pitch = note.pitch - Interval.Octave }
        return mix { body, sub:level(0.5) }
            :lowpass { cutoff = tone + bright * note.velocity * 5000, resonance = 0.3 }
            :amp { attack = 3, release = 300 }
    end,
    after = function(sound)
        return mix { sound, sound:reverb { decay = 2 }:level(0.2) }
    end,
}
```

**Samples** are named in the script and put in under it: `local vox = sample("Vox")` is a slot there to drop a recording or a video on. `vox:play { pitch = note.pitch }` plays it on the keys, at the key it was recorded at as it is (`Vox Root`, read from the file's name), without a `pitch` the same on all of them; from anywhere in it, up to anywhere, backwards, or round a loop. `vox:grains { … }` makes a cloud of short pieces of it, whose place in it an envelope can move without its pitch changing. They are read by the Sampler's own player, so nothing folds back and loops have no seam, and are kept by name when the script is rewritten, and in projects and presets.

`voice` is what each note goes through by itself, and has what is cheap enough for that; `after`, which can be left out, is what is done to all of them together, with everything an [Audio Script](#audio-script) has. It is written, suggested, underlined and kept playing as a [Script](#script) is. `voice` runs once, when the script is changed, with a note that stands for any: nothing of it waits for Luau while notes play.

**What makes sound**: `sine`, `triangle`, `saw`, `square` and `wavetable`, the Polysynth's, each as many as eight in a unison and each moved by another with `fm` and `depth` or by itself with `feedback`; `struck`, the Drum Synth's bars, skins, plates, shells, bells and bowls; `pluck`, a string that is plucked or `driven` by another sound; and `noise`. After a colon there are the Audio Script's filters, levels and places, and `drive`, `fold` and `amp`. A note has its `pitch`, with glide and bend in it, `velocity`, `pressure`, `slide`, `octave` and `random`, and there are `envelope` and `lfo`. `voices`, `play` and `glide` say how notes share the voices.

**How a note ends**: once nothing is heard of it. A script whose notes never would, a wave without an `:amp`, is wrong and says so; what is struck or plucked dies away by itself.

**How late it is** is worked out as an Audio Script's is. Waves that are moved, driven or folded, and saws and squares, run faster than the output, as the Oversampling setting lets them, which takes 12 samples; what is done after comes on top. Changed by its numbers a script goes on with the notes that sound; one put together otherwise plays the next notes, while those begun go on as they were until they end, and what was done after them rings out for up to three seconds. A note has at most 32 parts, 32 waves counting each of a unison, and 6 strings and things struck. A note as loud as can be peaks at about -12 dB, so that a chord fits.

Its presets: Glass Tines, Wide Saws, Rubber Bass, Prowling Reese Bass, Choir of Vowels, Marimba Grove, Temple Bells, Nylon Room, Bowed Drift, Hollow Flute, Folding Lead, Long 808, Dub Stab, Haunted Piano and Clockwork.
