# Writing an Audio Script

An Audio Script is an effect: it takes the sound that comes into the device and returns another. It runs once, when it is written, and never while anything plays. What it calls puts together mms's own effects, filters and echoes, which then run at full speed; there is no callback and no way to reach single samples.

```lua
local amount = knob("Amount", { default = 35, max = 100, unit = Unit.Percent })
local tone = knob("Tone", { min = 500, max = 12000, default = 4000, unit = Unit.Hertz })
local echoes = input:feedback {
    time = Length.Eighth:dotted(),
    amount = 0.55,
    through = function(loop)
        return loop:lowpass { cutoff = tone }:saturate { drive = 6 }
    end,
}
return mix { input, echoes:level(amount) }
```

## How late things are

Nothing to do. Some effects need time (a limiter looks ahead, a pitch shifter has to hear first). How much is worked out from the script: sounds that are put together are held back until the latest is there, echoes still fall on their beat, what follows a sound or the song moves with it, and the mixer is told how late the whole is and makes up for it. Never add a `:delay` to line sounds up.

## The sound's way

- `input` is what comes in, `sidechain` the sound picked in the device's Sidechain (another track). `tone { pitch }` and `noise()` sound by themselves.
- With a colon, one thing after another: `input:highpass { cutoff = 200 }:distort { drive = 20 }`. Each gives a new sound and leaves the one it was called on as it was, so one sound can go several ways.
- `mix { a, b }` puts sounds together, `a:blend(b, 0.3)` goes from one to the other. Most effects give only what they make: `input:reverb {}` is the room alone, so `mix { input, input:reverb {}:level(0.2) }`. The same goes for `chorus` and `feedback`; `phaser` has the sound in it already.
- `local low, high = input:split(200)` parts a sound in two; `mix { low, high:saturate {} }` puts it together again.
- `:mid()` and `:side()` are what both sides share and what sets them apart: `mix { input:mid(), input:side():reverb {} }`.

## Round and round

`:feedback { time, amount, through }` gives the echoes, without the sound. What `through` does is done again on each round, so they get darker, higher or dirtier. `amount` is how loud each is against the one before; past 1 there is nothing to gain. A round can't be shorter than what is done in it takes, and about 2 ms: for a string or a flanger there are `:comb` and `:chorus { delay = 3, feedback = 0.6 }`.

```lua
local shimmer = input:reverb { decay = 5 }:feedback {
    time = milliseconds(180),
    amount = 0.5,
    through = function(loop)
        return loop:pitch { by = Interval.Octave }
    end,
}
return mix { input, shimmer:gain(-10) }
```

## Values that move

`Value` is a number or one that moves:

- `knob`, and `switch` for `:when(…)`.
- With the song: `wave`, `ramp`, `sequence`, `drift`. `ramp { from = 0, to = 1, over = Length.Quarter }` as a `:level` is the pumping of a sidechain without one.
- By its own speed: `lfo { rate = 0.4, from = 300, to = 3000 }`.
- With a sound: `input:envelope {}` is how loud it is, from 0 to 1; `sidechain:envelope {}` the other track.

They are reckoned with methods, not signs: `amount:times(0.5)`, never `amount * 0.5`. To go from one number to another with one that is 0 to 1 use `:across(from, to)`, after `:within(0, 1)` where it may go past them, and for frequencies `:sweep(from, to)`, which is even to the ear:

```lua
local open = input:envelope { attack = 3, release = 200 }
return input:lowpass { cutoff = open:times(2):within(0, 1):sweep(200, 8000), resonance = 0.5 }
```

An `if` can't ask a value, as the script has ended when sound plays: use `:when(…)`, `:blend(…)` or a `switch` with `:across`.

## Good to know

- `:gain` and drives are in dB (`-6` is half), `:level`, amounts and mixes from 0 to 1, frequencies in Hz, attacks and releases in milliseconds. A knob in `Unit.Percent` is 0 to 100 on the device and 0 to 1 in the script.
- `time` takes a note value (`Length.Eighth:triplet()`), `bars(1)`, `milliseconds(30)`, or milliseconds as a number or a knob.
- What picks how an effect works (`colour`, `shape`, `mode`, `voices`, `stages`, `makeup`) is fixed; the rest can move.
- Up to 64 parts, 16 effects, 4 reverbs and 12 delays and feedbacks. A part that isn't in what is returned costs nothing.
- Types to name in functions of your own: `Sound`, `Varying`, `Condition`, `Span`, `Length`, `Interval`. Those of options (`FilterOptions`) and `Value` can't be named.
