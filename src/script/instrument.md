# Writing an Instrument Script

An Instrument Script says what one note sounds like. It runs once, when it is written, and never while anything plays: `voice` is called a single time, with a note that stands for whichever is played, and what it puts together is built once for each note that sounds. There is no callback and no way to reach single samples.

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
        return mix { sound, sound:chorus {}:level(0.3), sound:reverb { decay = 2 }:gain(-14) }
    end,
}
```

## A note and all of them

- `voice` makes one note. Whatever is in it there is once for each note that sounds, so it has only what is cheap: waves, things struck, strings, filters, envelopes.
- `after` takes all the notes together, once: every effect an Audio Script has (`reverb`, `chorus`, `feedback`, `compress`, `saturate`, `pitch` …). It can't go by anything of one note.
- `voices` is how many sound at once, `play` is `Playing.Poly`, `Mono` or `Legato`, `glide` how many milliseconds a note slides from the one before.

## How a note ends

It is over once nothing is heard of it. Waves and noise never stop by themselves, so they need `:amp { … }`, an envelope that is let go with the key; without one the script is wrong. `struck` and `pluck` die away by themselves and need none, but then ring on when the key is let go: `:amp { release = 150 }` damps them.

`:amp` is also what plays the velocity: `by` is `note.velocity` unless it says otherwise. Without an `:amp`, `:level(note.velocity)` does it.

In both `envelope` and `:amp`, `decay` without `sustain` falls to nothing; with neither, a note stays all the way up while it is held.

## What makes sound

- `sine`, `triangle`, `saw`, `square { width }`, `wavetable { table = Wavetable.Formant, position }`, each with `unison`, `detune` and `spread`. `noise()`.
- FM: `fm` is another wave that moves this one, `depth` how far, `feedback` how far it moves itself. With the other one's pitch at `note.pitch:partial(2)` it gives overtones, at `partial(3.5)` a bell. The depth on an envelope is what makes it alive:

```lua
return instrument {
    voice = function(note)
        local strike = envelope { decay = 900 }
        local ping = sine { pitch = note.pitch:partial(14), start = 0 }
        local tine = sine { pitch = note.pitch, fm = ping, depth = strike * note.velocity * 1.2 }
        return tine:amp { decay = 2500, release = 200 }
    end,
}
```

- `struck { shape = Struck.Bar }`: marimbas, bells, bowls, drums. `hardness = note.velocity` has it brighter the harder it is played.
- `pluck { }`: a string; `driven = noise():amp { decay = 30 }` sets it going by something else.

## Pitch

`pitch` takes the note's pitch or a number of Hz. `note.pitch + Interval.Fifth`, `note.pitch - 12`, `note.pitch + lfo { rate = 5, from = -0.2, to = 0.2 }` (semitones), `note.pitch:partial(3)` (times its frequency), and `note.pitch:hertz() * 4` as a cutoff that goes with the keys. Glide and pitch bend are in it already.

## Values that move

`envelope`, `lfo` (each note's own, from where it begins; `* envelope { attack = 800 }` has it come in late), `note.velocity`, `note.pressure`, `note.slide`, `note.octave`, `note:random(from, to)`, knobs, and what goes with the song: `wave`, `ramp`, `sequence`, `drift`. They are reckoned with as numbers are: `bright * 4000 + 200`. For frequencies `bright:sweep(200, 8000)` is even to the ear. An `if` can't ask one: use `:when(…)`, `:blend(…)` or a `switch` with `:across`.

## Good to know

- A sound as loud as can be is at -12 dB as it comes out, so a chord fits. Add several up with levels under 1.
- `:drive`, `:fold`, `:ladder` and FM make overtones; the voices then run faster than the output so nothing folds back. How late that makes the instrument, and what `after` does, is worked out and made up for by itself.
- A note has up to 32 parts, 32 waves counting each of a unison, 6 strings and things struck, and 24 envelopes. A script has 64 parts in all.
- Types to name in functions of your own: `Voice` for what a note is made of, `Sound` for what `after` does, `Pitch`, `PlayedNote`, `Varying`, `Condition`, `Span`, `Interval`.
