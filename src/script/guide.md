# Writing a Script

A script describes notes and returns them. It runs once, when it is written, and never while notes play, so there is no callback for each note and nothing to wait for: what changes over time is said with values that move (below).

```lua
local density = knob("Density", { default = 70, max = 100, unit = Unit.Percent })
local melody = generate {
    step = Length.Eighth,
    notes = scale { root = Note.C3, kind = Scale.MinorPentatonic, octaves = 2 },
    pick = Pick.Walk { furthest = 1 },
    chance = density,
    repeats = bars(4),
    seed = 11,
}
return merge { input, melody:inSongKey(Scale.Minor) }
```

## Where notes come from

- `input`: the notes that come into the device, from a clip or a keyboard. Without it in what is returned, they aren't heard.
- `pattern { step, steps }`: a line written out, step by step: `play(Note.C2)`, `chord { … }`, `rest`, `hold`.
- `generate { step, notes }`: a line made up. The same `seed` makes the same one; `repeats` has it start over.
- `merge { a, b }`: several together.

`runs` says when a pattern or a generator plays: `Run.WithSong` (as without it), `Run.WhileHeld` (`root` is the key that plays it as written, others move it) or `Run.Always`, also while the song is stopped.

## What is done to them

With a colon, one after the other: `input:below(Note.C3):transpose(Interval.OctaveDown)`. Each gives new notes and leaves those it was called on as they were, so one line can be used twice.

## Values that move

`Value` is a number or one that moves: a `knob`, `ramp`, `wave`, `sequence`, `between` (drawn for each note) or `Each.velocity`, `Each.pitch`, `Each.beat`, `Each.bar`. They are reckoned with methods, not signs: `Each.velocity:times(0.5)`, never `Each.velocity * 0.5`. Conditions come from `:above`, `:below`, `inBar`, `onGrid` and `switch`, and go into `:where(…)`; an `if` can't ask them, as the script has ended when notes play. A bar in every eighth: `:where(inBar { number = 8, of = 8 })`.

## In key

Write lines in C and end them with `:inSongKey(Scale.Minor)`, or whichever scale they are written in: they play on the same steps of the song's scale, in its key, and as written in a song without one. Leave drums out of it: their pitches are the kit's keys.

## Plain Lua

Functions, tables and loops work as in Lua and are the way to a longer pattern. A list that starts empty needs its type.

```lua
local steps: { Step | Gap } = {}
for _, root in { Note.C1, Note.Ab1, Note.F1, Note.G1 } do
    for _, one in { play(root), rest, play(root:up(Interval.Octave), { velocity = 0.6 }), rest } do
        table.insert(steps, one)
    end
end
return pattern { step = Length.Eighth, steps = steps }:inSongKey(Scale.Minor)
```

`math.random` isn't there: chance is `between`, `:chance(0.5)`, `chance =` in a step, and `generate`.

## Good to know

- Velocities and chances go from 0 to 1. A knob in `Unit.Percent` is 0 to 100 on the device and 0 to 1 in the script.
- `Note.C3` is MIDI note 60; `Note.C1` (36) is a drum kit's kick. Sharps are `Note.Fs1`, flats `Note.Eb3`.
- `rate`, `grid` and `every` take a note value (`Length.Eighth:dotted()`); `step`, `delay` and `over` also take `bars(2)` or `beats(3)`.
- A function's own types are named like this: `Pitch`, `Interval`, `Length`, `Span`, `Notes`, `Step`, `Gap`, `Beat`, `Varying`, `Condition`. Those of options (`StepOptions`) and `Value` can't be named in a script.
- Up to 64 parts, counting every method called, and 32 knobs.
