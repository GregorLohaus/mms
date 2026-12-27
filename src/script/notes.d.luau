--- A key of the keyboard: Note.C3.
declare extern type Pitch with
    --- The pitch this far above it.
    function up(self, by: Interval): Pitch
    --- The pitch this far below it.
    function down(self, by: Interval): Pitch
end

--- What a step of a pattern plays.
declare extern type Step with
end

--- What a step of a rhythm does.
declare extern type Beat with
end

--- A step with nothing on it.
declare extern type Gap with
end

--- The order an arpeggio goes through the keys in.
declare extern type ArpOrder with
end

--- A scale: which notes there are over its root.
declare extern type ScaleKind with
end

--- The notes of the song's scale from one of them on.
declare extern type SongScale with
end

--- How a generator goes from one note to the next.
declare extern type Picking with
end

--- When a generator plays.
declare extern type Running with
end

--- How an arpeggio plays the keys held.
type ArpOptions = {
    --- The order it goes through the keys in; up without it.
    order: ArpOrder?,
    --- How long a step is.
    rate: Length,
    --- How many octaves it goes over, 1 to 4.
    octaves: Value?,
    --- How much of its step a note sounds: 1 is all of it, 0.6 without it.
    gate: Value?,
    --- How late every second step comes: 0 is straight, 1 a triplet's feel.
    swing: Value?,
    --- Goes on with the keys let go, until others are pressed.
    hold: boolean?,
}

--- How notes are drawn to a grid.
type QuantizeOptions = {
    --- The grid.
    grid: Length,
    --- How far towards it they go: 1 is all the way, as without it.
    amount: Value?,
}

--- How notes come again.
type EchoOptions = {
    --- How long after one another they come.
    every: Length,
    --- How many times, 1 to 32; 3 without it.
    times: Value?,
    --- How loud each is against the one before: 0.7 without it.
    fade: Value?,
    --- How far from the one before each is.
    transpose: Interval?,
}

--- How notes stray from what is written.
type HumanizeOptions = {
    --- How early or late they come at the most, in milliseconds: 12 without it.
    timing: Value?,
    --- How much harder or softer they are at the most, from 0 to 1: 0.1 without it.
    velocity: Value?,
    --- Another number, other strays.
    seed: number?,
}

--- How the notes of a chord come one after the other.
type StrumOptions = {
    --- How long the chord takes, in milliseconds.
    time: Value,
    --- From the highest note down.
    down: boolean?,
}

--- How a step plays its notes.
type StepOptions = {
    --- How hard, from 0 to 1.
    velocity: Value?,
    --- How likely it plays, from 0 to 1.
    chance: Value?,
    --- How long it sounds, whatever its step's length is.
    length: Span?,
    --- Sounds on into the next note, which a mono synth glides to.
    slide: boolean?,
    --- How many times it is struck within its step, 1 to 8.
    strikes: number?,
}

--- A pattern of steps.
type PatternOptions = {
    --- The steps, played one after the other and over again.
    steps: { Step | Gap },
    --- How long a step is.
    step: Span,
    --- When it plays: with the song, without it.
    runs: Running?,
    --- With Run.WhileHeld: the key that plays it as it is written. Others move it up or down.
    root: Pitch?,
    --- How hard notes are that don't say it themselves.
    velocity: Value?,
    --- How much of its step a note sounds: 1 is all of it, 0.9 without it.
    gate: Value?,
}

--- How a generator makes notes up.
type GenerateOptions = {
    --- The notes it takes: scale { }, songScale { } or a list.
    notes: { Pitch } | SongScale,
    --- How long a step is.
    step: Span,
    --- How it goes from note to note: at random, without it.
    pick: Picking?,
    --- How likely a step has a note, from 0 to 1.
    chance: Value?,
    --- The steps that may have notes, over and over: a list, or euclid.
    rhythm: { Beat | Gap }?,
    --- How hard its notes are, from 0 to 1.
    velocity: Value?,
    --- How much of its step a note sounds: 1 is all of it, 0.9 without it.
    gate: Value?,
    --- Another number, another melody.
    seed: number?,
    --- Plays the same again after this long; without it, it keeps changing.
    repeats: Span?,
    --- When it plays: with the song, without it.
    runs: Running?,
    --- With Run.WhileHeld: the key that plays it as it is. Others move it up or down.
    root: Pitch?,
}

--- Which notes of a scale.
type ScaleOptions = {
    --- Where it starts.
    root: Pitch,
    --- Which scale.
    kind: ScaleKind,
    --- How many octaves of it: 1 without it.
    octaves: number?,
}

--- Which notes of the song's scale.
type SongScaleOptions = {
    --- Where they start.
    from: Pitch,
    --- How many octaves of it: 1 without it.
    octaves: number?,
}

--- Notes on their way through: those that come in, or those a generator makes.
declare extern type Notes with
    --- Those for which this is so.
    function where(self, is: Condition): Notes
    --- Those from this pitch up.
    function from(self, pitch: Pitch): Notes
    --- Those below this pitch.
    function below(self, pitch: Pitch): Notes
    --- Each as likely as this, from 0 to 1.
    function chance(self, likely: Value): Notes
    --- Those that fall on a hit of a rhythm, each of its steps this long (a sixteenth without it).
    function rhythm(self, steps: { Beat | Gap }, step: Span?): Notes
    --- Moves them up, or down with an interval that goes down.
    function transpose(self, by: Interval): Notes
    --- Moves them by steps of the song's scale, less than 0 down.
    function scaleSteps(self, steps: number): Notes
    --- Moves those outside the song's scale to the nearest note in it.
    function snapToScale(self): Notes
    --- For notes written in C in this scale: plays them in the song's key, each on the same step of the song's scale. Where the song has no scale they stay as written.
    function inSongKey(self, written: ScaleKind): Notes
    --- Adds a note this far from each, for every interval in the list.
    function harmonize(self, with: { Interval }): Notes
    --- Sets how hard they are, from 0 to 1. Each.velocity is how hard they were.
    function velocity(self, to: Value): Notes
    --- Sets how long they are.
    function length(self, to: Span): Notes
    --- Plays them this much later.
    function delay(self, by: Span): Notes
    --- Plays the keys held one after the other.
    function arp(self, options: ArpOptions): Notes
    --- Draws them to a grid.
    function quantize(self, options: QuantizeOptions): Notes
    --- Plays them again, softer each time.
    function echo(self, options: EchoOptions): Notes
    --- Plays the notes of a chord one shortly after the other.
    function strum(self, options: StrumOptions): Notes
    --- Has them a little early or late, harder or softer, as players do.
    function humanize(self, options: HumanizeOptions): Notes
end

--- The notes that come into the device: a clip's, or those played on a keyboard. A script that leaves them out plays by itself.
declare input: Notes

--- What is known of each note, for numbers and conditions.
declare Each: {
    --- How hard it is, from 0 to 1.
    velocity: Varying,
    --- Its key, from 0 to 127: Note.C3 is 60.
    pitch: Varying,
    --- Where in its bar it falls, in beats from 0.
    beat: Varying,
    --- Which bar of the song it is in, from 1.
    bar: Varying,
}

--- The orders an arpeggio can go in.
declare Order: {
    --- From the lowest up.
    Up: ArpOrder,
    --- From the highest down.
    Down: ArpOrder,
    --- Up and back down.
    UpDown: ArpOrder,
    --- Down and back up.
    DownUp: ArpOrder,
    --- From the outer ones to the middle.
    Converge: ArpOrder,
    --- From the middle to the outer ones.
    Diverge: ArpOrder,
    --- As they were pressed.
    AsPlayed: ArpOrder,
    --- Any, each time.
    Random: ArpOrder,
    --- Each once before one comes again.
    Shuffle: ArpOrder,
    --- All at once.
    Chord: ArpOrder,
}

--- How a generator picks its notes.
declare Pick: {
    --- Any of them.
    Random: Picking,
    --- One after the other, up.
    Up: Picking,
    --- One after the other, down.
    Down: Picking,
    --- Up and back down.
    UpDown: Picking,
    --- Wanders from each to one near it, this many notes away at the most.
    Walk: (options: { furthest: number }) -> Picking,
}

--- When a generator plays.
declare Run: {
    --- While the song plays, by where it is: the same notes at the same place.
    WithSong: Running,
    --- While keys are held, from when they are pressed.
    WhileHeld: Running,
    --- Always, also while the song is stopped.
    Always: Running,
}

--- Nothing on this step.
declare rest: Gap
--- Holds the note before on through this step.
declare hold: Step
--- A step of a rhythm that is struck.
declare hit: Beat
--- One struck harder.
declare accent: Beat
--- A step that plays a note.
declare function play(pitch: Pitch, options: StepOptions?): Step
--- A step that plays several notes at once.
declare function chord(pitches: { Pitch }, options: StepOptions?): Step
--- Hits spread as evenly as they go over a number of steps. Turned starts it that many steps later.
declare function euclid(hits: number, steps: number, turned: number?): { Beat | Gap }
--- Plays steps, by itself or while keys are held.
declare function pattern(options: PatternOptions): Notes
--- Makes notes up, the same each time for the same seed.
declare function generate(options: GenerateOptions): Notes
--- Plays all of these together.
declare function merge(notes: { Notes }): Notes
--- The notes of a scale, for generate.
declare function scale(options: ScaleOptions): { Pitch }
--- The notes of the scale the song has where it is, for generate: the white keys where it has none.
declare function songScale(options: SongScaleOptions): SongScale
--- Drawn for each note, between these two.
declare function between(low: Value, high: Value): Varying
