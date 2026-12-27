--- A length of time: a note value, or a number of bars, beats, seconds or milliseconds.
declare extern type Span with
    --- So many of it one after the other: Length.Eighth:times(3).
    function times(self, count: number): Span
end

--- A note value: Length.Sixteenth.
declare extern type Length extends Span with
    --- Half as long again.
    function dotted(self): Length
    --- Three in the time of two.
    function triplet(self): Length
end

--- How far one pitch is from another: Interval.Fifth.
declare extern type Interval with
    --- The same way in the other direction: Interval.Fifth:down().
    function down(self): Interval
    --- This and another one on top.
    function plus(self, other: Interval): Interval
    function __add(self, other: Interval): Interval
    function __unm(self): Interval
end

--- A number that moves: a knob, a ramp, something drawn for each note. It is reckoned with as numbers are: amount * 0.5 + 1.
declare extern type Varying with
    --- Multiplied by a number, or by another that moves.
    function times(self, by: Value): Varying
    --- With this added.
    function plus(self, other: Value): Varying
    --- With this taken away.
    function minus(self, other: Value): Varying
    --- No less than one number and no more than another.
    function within(self, least: Value, most: Value): Varying
    --- For one that goes from 0 to 1: from one number to another as it does.
    function across(self, from: Value, to: Value): Varying
    --- For one that goes from 0 to 1: from one number to another as the ear hears it, an octave as fast wherever it is. For frequencies.
    function sweep(self, from: number, to: number): Varying
    --- True while it is more than this.
    function above(self, other: Value): Condition
    --- True while it is less than this.
    function below(self, other: Value): Condition
    function __mul(self, by: Value): Varying
    function __add(self, other: Value): Varying
    function __sub(self, other: Value): Varying
    function __div(self, by: number): Varying
    function __unm(self): Varying
end

--- A number, or one that moves.
type Value = number | Varying

--- Something that is so for a note or isn't.
declare extern type Condition with
    --- True where both are.
    function both(self, other: Condition): Condition
    --- True where one of the two is, or both.
    function either(self, other: Condition): Condition
    --- True where it isn't.
    function opposite(self): Condition
    --- The first number where it isn't so, the second where it is.
    function across(self, from: Value, to: Value): Varying
end

--- The shape of a wave.
declare extern type WaveShape with
end

--- What a knob's number is of.
declare extern type KnobUnit with
end

--- A way from one number to another.
type RampOptions = {
    from: Value,
    to: Value,
    --- How long it takes; then it starts over.
    over: Span,
}

--- A wave between two numbers.
type WaveOptions = {
    --- Its shape: a sine, without it.
    shape: WaveShape?,
    from: Value,
    to: Value,
    --- How long one wave takes.
    over: Span,
}

--- A way that wanders.
type DriftOptions = {
    --- The least it is.
    from: Value,
    --- The most it is.
    to: Value,
    --- How long it takes from one place to the next.
    over: Span,
    --- Another number, another way.
    seed: number?,
}

--- Numbers one after the other.
type SequenceOptions = {
    --- The numbers, one a step and over again.
    values: { number },
    --- How long each lasts.
    step: Span,
}

--- Bars out of several.
type InBarOptions = {
    --- Which bar, from 1.
    number: number,
    --- Out of how many.
    of: number,
}

--- How a knob turns.
type KnobOptions = {
    --- The lowest it goes: 0 without it.
    min: number?,
    --- The highest it goes: 1 without it, 100 in percent.
    max: number?,
    --- Where it starts.
    default: number,
    --- What its number is of. A knob in percent gives 0 to 1.
    unit: KnobUnit?,
    --- Goes in whole numbers.
    whole: boolean?,
}

--- Note values.
declare Length: {
    Whole: Length,
    Half: Length,
    Quarter: Length,
    Eighth: Length,
    Sixteenth: Length,
    ThirtySecond: Length,
}

--- Distances between pitches.
declare Interval: {
    --- 1 semitone.
    Semitone: Interval,
    --- 2 semitones.
    Tone: Interval,
    --- 3 semitones.
    MinorThird: Interval,
    --- 4 semitones.
    MajorThird: Interval,
    --- 5 semitones.
    Fourth: Interval,
    --- 6 semitones.
    Tritone: Interval,
    --- 7 semitones.
    Fifth: Interval,
    --- 8 semitones.
    MinorSixth: Interval,
    --- 9 semitones.
    MajorSixth: Interval,
    --- 10 semitones.
    MinorSeventh: Interval,
    --- 11 semitones.
    MajorSeventh: Interval,
    --- 12 semitones.
    Octave: Interval,
    --- 12 semitones down.
    OctaveDown: Interval,
}

--- Shapes of waves.
declare Shape: {
    Sine: WaveShape,
    Triangle: WaveShape,
    Square: WaveShape,
}

--- What a knob's number is of.
declare Unit: {
    --- Nothing: a number.
    None: KnobUnit,
    --- Percent. In the script it is from 0 to 1.
    Percent: KnobUnit,
    --- Milliseconds.
    Milliseconds: KnobUnit,
    --- Semitones.
    Semitones: KnobUnit,
    --- Seconds.
    Seconds: KnobUnit,
    --- Decibels: 0 is as loud as it was, 6 twice as much, -6 half.
    Decibels: KnobUnit,
    --- Hertz. With a min above 0 an octave is as far on the knob wherever it is.
    Hertz: KnobUnit,
}

--- So many bars.
declare function bars(count: number): Span
--- So many beats.
declare function beats(count: number): Span
--- So many seconds, whatever the tempo.
declare function seconds(count: number): Span
--- So many milliseconds, whatever the tempo.
declare function milliseconds(count: number): Span
--- So many semitones, less than 0 down.
declare function semitones(count: number): Interval
--- A knob on the device, to turn, automate and modulate.
declare function knob(name: string, options: KnobOptions): Varying
--- A switch on the device.
declare function switch(name: string, on: boolean): Condition
--- Goes from one number to another, over and over with the song.
declare function ramp(options: RampOptions): Varying
--- Goes up and down between two numbers with the song.
declare function wave(options: WaveOptions): Varying
--- Wanders between two numbers, on to another place each time so long has gone by.
declare function drift(options: DriftOptions): Varying
--- One number after the other with the song.
declare function sequence(options: SequenceOptions): Varying
--- So in one bar out of several: inBar { number = 4, of = 4 } is every fourth.
declare function inBar(options: InBarOptions): Condition
--- So for notes that fall on this grid.
declare function onGrid(grid: Span): Condition
