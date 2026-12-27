--- How high something sounds: a note's own pitch, or one so far from it.
declare extern type Pitch with
    --- Higher by an interval, or by semitones as a number or one that moves. The same as pitch + Interval.Octave.
    function plus(self, by: Interval | Value): Pitch
    --- Lower by as much. The same as pitch - Interval.Octave.
    function minus(self, by: Interval | Value): Pitch
    --- So many times its frequency: 2 is an octave up, 3 a twelfth, 0.5 an octave down. What moves another wave is at one of these.
    function partial(self, times: number): Pitch
    --- Its frequency, in Hz: note.pitch:hertz() * 4 is a cutoff that goes with the keys.
    function hertz(self): Varying
    function __add(self, by: Interval | Value): Pitch
    function __sub(self, by: Interval | Value): Pitch
end

--- The note being played.
declare extern type PlayedNote with
    --- How high it is, gliding and bent as it is played.
    pitch: Pitch
    --- How hard it was struck, from 0 to 1.
    velocity: Varying
    --- How hard its key is pressed by now, from 0 to 1.
    pressure: Varying
    --- How far up its key the finger is, from 0 to 1: 0.5 in the middle, and where there is no such thing.
    slide: Varying
    --- How many octaves over C3 it is, less than 0 under it: for what is brighter or shorter up the keys.
    octave: Varying
    --- Somewhere between two numbers, elsewhere for each note and there for as long as it lasts.
    function random(self, from: Value, to: Value): Varying
end

--- What is struck.
declare extern type StruckKind with
end

--- A row of waves, one turning into the next.
declare extern type WavetableKind with
end

--- How notes share the voices.
declare extern type PlayingKind with
end

--- An instrument.
declare extern type Instrument with
end

--- A sine.
type SineOptions = {
    @wave
}

--- A triangle.
type TriangleOptions = {
    @wave
}

--- A saw.
type SawOptions = {
    @wave
}

--- A square, or a pulse.
type SquareOptions = {
    @wave
    --- How wide its upper half is, from 0.04 to 0.96: 0.5, a square, without it. Moved, it swims.
    width: Value?,
}

--- A row of waves.
type WavetableOptions = {
    @wave
    --- Which row.
    table: WavetableKind,
    --- Where in it, from 0 to 1: 0 without it.
    position: Value?,
}

--- Something struck.
type StruckOptions = {
    --- How high: the note's pitch, or Hz.
    pitch: Pitch | Value,
    --- What it is: a bar, without it.
    shape: StruckKind?,
    --- How long its lowest tone rings, in seconds: 1 without it.
    decay: Value?,
    --- How much sooner its high tones die away, from 0 to 1: 0.4 without it.
    damping: Value?,
    --- Where it is struck: 0 in its middle, 1 near its edge. 0.3 without it.
    position: Value?,
    --- How hard the mallet is, from 0 to 1: 0.5 without it. Going by note.velocity it is brighter the harder it is played.
    hardness: Value?,
    --- How many semitones higher it starts, as a drum hit hard: 0 without it.
    bend: Value?,
}

--- A string.
type StringOptions = {
    --- How high: the note's pitch, or Hz.
    pitch: Pitch | Value,
    --- How long it rings at C3, in seconds, higher ones shorter: 4 without it.
    decay: Value?,
    --- How much its highs die away sooner, from 0, steel, to 1, gut: 0.4 without it.
    damping: Value?,
    --- How stiff it is, from 0 to 1, which spreads its overtones as a piano's: 0 without it.
    stiffness: Value?,
    --- Where along it it is plucked, from 0.02 at the bridge to 0.5 in its middle: 0.2 without it.
    position: Value?,
    --- How hard what plucks it is, from a thumb at 0 to a pick at 1: 0.5 without it.
    hardness: Value?,
    --- This sets it going in place of a pluck: a burst of noise, or a breath of it that lasts.
    driven: Voice?,
}

--- How something rises and falls with a note.
type NoteEnvelopeOptions = {
    @stages
}

--- How loud a note is as it is played.
type AmpOptions = {
    @stages
    --- How loud it is against as loud as can be, from 0 to 1: note.velocity, without it.
    by: Value?,
}

--- What one note sounds like so far. What is done to it gives another one, and it stays as it was.
declare extern type Voice with
    @parts
    --- As loud as the note is: up over the attack, down to the sustain, and away once it is let go; and by how hard it was struck. What never dies away by itself needs one, which is how a note ends.
    function amp(self, options: AmpOptions): Voice
    --- Driven into a soft limit, from 0, as it is, to 1, all but a square.
    function drive(self, amount: Value): Voice
    --- Folded back where it gets too far, from 0, not at all, to 1, many times over. Moved by an envelope it opens up as a filter does.
    function fold(self, amount: Value): Voice
end

--- What an instrument is.
type InstrumentOptions = {
    --- What one note sounds like: called with a note, gives its sound. Each note played has all of this to itself.
    voice: (note: PlayedNote) -> Voice,
    --- What is done to all the notes together: effects, echoes, a room.
    after: ((sound: Sound) -> Sound)?,
    --- How many notes sound at once, 1 to 16: 8 without it.
    voices: number?,
    --- How notes share them: each its own, without it.
    play: PlayingKind?,
    --- How long a note takes to slide from the one before, in milliseconds: not at all, without it.
    glide: Value?,
}

--- What can be struck.
declare Struck: {
    --- The skin of a drum.
    Skin: StruckKind,
    --- A plate of metal.
    Plate: StruckKind,
    --- A bar, as a marimba's or a glockenspiel's.
    Bar: StruckKind,
    --- The wood of a drum and the air in it.
    Shell: StruckKind,
    --- A church bell.
    Bell: StruckKind,
    --- A singing bowl.
    Bowl: StruckKind,
}

--- Rows of waves.
declare Wavetable: {
    --- From a sine by a triangle and a saw to a square.
    Basic: WavetableKind,
    --- One overtone more after the other, as an organ's drawbars.
    Harmonic: WavetableKind,
    --- Vowels, from A to U.
    Formant: WavetableKind,
    --- A saw that starts over ever more often.
    Sync: WavetableKind,
    --- A sine moved by another, ever further.
    Metal: WavetableKind,
}

--- Ways to play.
declare Playing: {
    --- Each note has a voice of its own.
    Poly: PlayingKind,
    --- One at a time, each starting afresh.
    Mono: PlayingKind,
    --- One at a time, sliding into the next while a key is held.
    Legato: PlayingKind,
}

--- What a script returns: an instrument that plays its voice for each note.
declare function instrument(options: InstrumentOptions): Instrument
--- A sine: one tone and nothing over it. Moved by another, all of FM.
declare function sine(options: SineOptions): Voice
--- A triangle: soft and hollow.
declare function triangle(options: TriangleOptions): Voice
--- A saw: bright, with all there is for a filter to take away.
declare function saw(options: SawOptions): Voice
--- A square, hollow, or a narrower pulse, nasal.
declare function square(options: SquareOptions): Voice
--- A wave out of a row of them, moving along it.
declare function wavetable(options: WavetableOptions): Voice
--- White noise.
declare function noise(): Voice
--- Something struck: bars, bells, skins, plates. It rings and dies away by itself.
declare function struck(options: StruckOptions): Voice
--- A string that is plucked, or set going by another sound. It rings and dies away by itself.
declare function pluck(options: StringOptions): Voice
--- Rises and falls with the note, from 0 to 1: to move a cutoff, a pitch, how far one wave moves another.
declare function envelope(options: NoteEnvelopeOptions): Varying
--- All of these together: what one note is made of, or what is done after.
declare function mix<Kind>(sounds: { Kind }): Kind
