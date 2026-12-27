--- What a saturation colours like.
declare extern type ColourKind with
end

--- What a distortion does to a wave.
declare extern type DistortionKind with
end

--- How a sound is moved in pitch.
declare extern type PitchKind with
end

--- How a filter lets go or takes away.
type FilterOptions = {
    --- Where it starts to take away, in Hz.
    cutoff: Value,
    --- How much it brings out what is there, from 0 to 1: none without it.
    resonance: Value?,
    --- Takes away 24 dB an octave past there, not 12.
    steep: boolean?,
}

--- A filter that is tuned.
type TunedOptions = {
    --- Where, in Hz.
    cutoff: Value,
    --- How much it brings out what is there, from 0 to 1: half without it.
    resonance: Value?,
}

--- Vowels a sound is said with.
type VowelOptions = {
    --- Which: 0 is A, then E, I and O, up to U at 1.
    vowel: Value,
    --- How clearly it is said, from 0 to 1: half without it.
    resonance: Value?,
}

--- Louder or softer about a frequency.
type BellOptions = {
    --- Where, in Hz.
    at: Value,
    --- By how much, in dB.
    gain: Value,
    --- How narrow: 1 is about an octave and a half, more is narrower. 1 without it.
    q: Value?,
}

--- Louder or softer from a frequency on.
type ShelfOptions = {
    --- Where, in Hz.
    at: Value,
    --- By how much, in dB.
    gain: Value,
}

--- Heard later.
type DelayOptions = {
    --- How much later: a length of time, or milliseconds as a number or a knob.
    time: Span | Value,
}

--- Sent round and round.
type FeedbackOptions = {
    --- How long it takes round, all that is done on the way in it: a length of time, or milliseconds as a number or a knob.
    time: Span | Value,
    --- How loud it is each time against the time before, from 0 to 1.
    amount: Value,
    --- What is done to it each time round. Without it, nothing.
    through: ((loop: Sound) -> Sound)?,
}

--- Warmth and thickness.
type SaturateOptions = {
    --- How hard it is driven, in dB: -12 to 36, 6 without it.
    drive: Value?,
    --- What it colours like: tape, without it.
    colour: ColourKind?,
    --- How lopsided it is, from -1 to 1: 0 without it.
    bias: Value?,
    --- Darker or brighter, from -1 to 1: 0 without it.
    tone: Value?,
}

--- A wave bent out of shape.
type DistortOptions = {
    --- How hard it is driven, in dB: 0 to 48, 12 without it.
    drive: Value?,
    --- How it is bent: softly, without it.
    shape: DistortionKind?,
    --- How lopsided it is, from -1 to 1: 0 without it.
    bias: Value?,
    --- What is over this is taken off after, in Hz: 12000 without it.
    tone: Value?,
}

--- Turned down where it is loud.
type CompressOptions = {
    --- From how loud on, in dB: -60 to 0, -18 without it.
    threshold: Value?,
    --- How far it is turned down: 4 lets a quarter of what is over through. 4 without it.
    ratio: Value?,
    --- How long it takes to turn down, in milliseconds: 10 without it.
    attack: Value?,
    --- How long it takes to come back, in milliseconds: 100 without it.
    release: Value?,
    --- How softly it starts about the threshold, in dB: 6 without it.
    knee: Value?,
    --- As loud after as before.
    makeup: boolean?,
    --- Goes by how loud this is in place of the sound itself.
    key: Sound?,
}

--- Never louder than this.
type LimitOptions = {
    --- The loudest it gets, in dB: -0.3 without it.
    ceiling: Value?,
    --- How much louder it is made first, in dB: 0 without it.
    gain: Value?,
    --- How long it takes to come back, in milliseconds: 100 without it.
    release: Value?,
}

--- Silent where it is soft.
type GateOptions = {
    --- From how loud on it is heard, in dB: -40 without it.
    threshold: Value?,
    --- How long it takes to open, in milliseconds: 0.2 without it.
    attack: Value?,
    --- How long it stays open after, in milliseconds: 50 without it.
    hold: Value?,
    --- How long it takes to close, in milliseconds: 150 without it.
    release: Value?,
    --- How far down it goes when it is closed, in dB: 80, silence, without it.
    range: Value?,
    --- Goes by how loud this is in place of the sound itself.
    key: Sound?,
}

--- How its hits start and ring.
type PunchOptions = {
    --- How much louder or softer hits start, in dB: 0 without it.
    attack: Value?,
    --- How much louder or softer they ring on, in dB: 0 without it.
    sustain: Value?,
}

--- As if played by several.
type ChorusOptions = {
    --- How fast it sways, in Hz: 0.6 without it.
    rate: Value?,
    --- How far it sways, in milliseconds: 2.5 without it.
    depth: Value?,
    --- How late the others are, in milliseconds: 9 without it. Under 5 with some feedback it is a flanger.
    delay: Value?,
    --- How many others there are, 1 to 4: 2 without it.
    voices: number?,
    --- How much goes round again, from 0 to 1: none without it.
    feedback: Value?,
}

--- Notches that sweep through a sound.
type PhaserOptions = {
    --- How fast it sweeps, in Hz: 0.3 without it.
    rate: Value?,
    --- How far it sweeps, in octaves: 1.5 without it.
    depth: Value?,
    --- What it sweeps about, in Hz: 900 without it.
    centre: Value?,
    --- How sharp it is, from -1 to 1: 0.4 without it.
    feedback: Value?,
    --- How many stages it has, an even number from 2 to 12: 6 without it.
    stages: number?,
}

--- A speaker that turns.
type RotaryOptions = {
    --- Fast, not slow.
    fast: Condition?,
    --- How hard its amplifier is driven, in dB: 6 without it.
    drive: Value?,
}

--- A room about a sound.
type ReverbOptions = {
    --- How long it rings, in seconds: 2.5 without it.
    decay: Value?,
    --- How large it is, from 0 to 1: 0.5 without it.
    size: Value?,
    --- How fast its highs die away, from 0 to 1: 0.4 without it.
    damping: Value?,
    --- How long before it is heard, in milliseconds: 0 without it.
    predelay: Value?,
    --- What is under this isn't in it, in Hz: 60 without it.
    lowCut: Value?,
    --- What is over this isn't in it, in Hz: 12000 without it.
    highCut: Value?,
}

--- Moved in pitch.
type PitchOptions = {
    --- How far: an interval, or semitones as a number or a knob, -24 to 24.
    by: Interval | Value,
    --- How it is moved: for chords and all there is, without it.
    mode: PitchKind?,
    --- How much of a voice's own colour stays where it is, from 0 to 1: none without it.
    keepFormants: Value?,
}

--- How loud a sound is from moment to moment.
type EnvelopeOptions = {
    --- How long it takes to rise, in milliseconds: 5 without it.
    attack: number?,
    --- How long it takes to fall, in milliseconds: 150 without it.
    release: number?,
}

--- A wave of its own speed.
type LfoOptions = {
    --- How fast, in Hz.
    rate: Value,
    --- The least it is.
    from: Value,
    --- The most it is.
    to: Value,
    --- Its shape: a sine, without it.
    shape: WaveShape?,
}

--- A tone.
type ToneOptions = {
    --- How high, in Hz.
    pitch: Value,
    --- Its shape: a sine, without it.
    shape: WaveShape?,
}

--- One side of one sound and the other of another.
type StereoOptions = {
    --- What is heard on the left: its left side.
    left: Sound,
    --- What is heard on the right: its right side.
    right: Sound,
}

--- A sound on its way through: what comes into the device, and all that is made of it. What is done to it gives another one, and it stays as it was. How late each is made up for by itself: what is put together is always in step.
declare extern type Sound with
    --- Louder or softer, in dB: -6 is half.
    function gain(self, by: Value): Sound
    --- As many times as loud: 0 is silence, 1 as it was.
    function level(self, times: Value): Sound
    --- Heard only while this is so.
    function when(self, is: Condition): Sound
    --- This one and another: 0 is only this, 1 only the other.
    function blend(self, other: Sound, amount: Value): Sound
    --- Multiplied by another sound, which rings.
    function ring(self, by: Sound): Sound
    --- Upside down: put together with what it was, there is nothing left.
    function invert(self): Sound
    --- To one side: -1 is left, 1 right.
    function pan(self, to: Value): Sound
    --- How far apart its sides are: 0 is mono, 1 as it was, 2 twice as far.
    function width(self, to: Value): Sound
    --- What both sides share.
    function mid(self): Sound
    --- What sets them apart.
    function side(self): Sound
    --- The left side, on both.
    function left(self): Sound
    --- The right side, on both.
    function right(self): Sound
    --- Lets through what is low.
    function lowpass(self, options: FilterOptions): Sound
    --- Lets through what is high.
    function highpass(self, options: FilterOptions): Sound
    --- Lets through what is about there.
    function bandpass(self, options: FilterOptions): Sound
    --- Lets through what is low as an old synth does: it sings by itself at full resonance.
    function ladder(self, options: TunedOptions): Sound
    --- Rings at a pitch, like a string.
    function comb(self, options: TunedOptions): Sound
    --- Says vowels.
    function vowel(self, options: VowelOptions): Sound
    --- Louder or softer about a frequency.
    function bell(self, options: BellOptions): Sound
    --- Louder or softer below a frequency.
    function lowShelf(self, options: ShelfOptions): Sound
    --- Louder or softer above a frequency.
    function highShelf(self, options: ShelfOptions): Sound
    --- Parts it in two at a frequency, in Hz: what is below and what is above. Put together they are as loud as it was.
    function split(self, at: Value): (Sound, Sound)
    --- Heard later: one echo, or a few milliseconds that set sounds apart.
    function delay(self, options: DelayOptions): Sound
    --- Echoes that go round, without the sound itself. What is done on the way is done again each time.
    function feedback(self, options: FeedbackOptions): Sound
    --- Warm and thick, as tape, a console or a tube.
    function saturate(self, options: SaturateOptions): Sound
    --- Bent out of shape.
    function distort(self, options: DistortOptions): Sound
    --- Turned down where it is loud.
    function compress(self, options: CompressOptions): Sound
    --- Never louder than this.
    function limit(self, options: LimitOptions): Sound
    --- Silent where it is soft.
    function gate(self, options: GateOptions): Sound
    --- Has its hits start harder or softer, and ring longer or shorter.
    function punch(self, options: PunchOptions): Sound
    --- As if played by several: only the others, without the sound itself.
    function chorus(self, options: ChorusOptions): Sound
    --- Notches that sweep through it.
    function phaser(self, options: PhaserOptions): Sound
    --- Through a speaker that turns.
    function rotary(self, options: RotaryOptions): Sound
    --- The room about it, without the sound itself.
    function reverb(self, options: ReverbOptions): Sound
    --- Higher or lower.
    function pitch(self, options: PitchOptions): Sound
    --- All of it moved by as many Hz, which puts it out of tune with itself.
    function shift(self, hertz: Value): Sound
    --- How loud it is from moment to moment, from 0 to 1, to move something with.
    function envelope(self, options: EnvelopeOptions): Varying
end

--- What comes into the device.
declare input: Sound
--- The sound picked in the device's Sidechain, another track's; silence while none is.
declare sidechain: Sound

--- What a saturation can colour like.
declare Colour: {
    --- A tape machine: round, and softer at the top.
    Tape: ColourKind,
    --- A mixing desk: subtle.
    Console: ColourKind,
    --- A tube: warm, and lopsided.
    Tube: ColourKind,
}

--- How a wave can be bent.
declare Distortion: {
    --- Rounded off.
    Soft: DistortionKind,
    --- Cut off.
    Hard: DistortionKind,
    --- As a tube does.
    Tube: DistortionKind,
    --- Folded back where it gets too far.
    Fold: DistortionKind,
    --- What is below turned up.
    Rectify: DistortionKind,
    --- In steps, as from an old sampler.
    Crush: DistortionKind,
}

--- How a sound can be moved in pitch.
declare Pitching: {
    --- For chords and all there is.
    Tonal: PitchKind,
    --- For one voice or one note at a time, and sooner heard.
    Voice: PitchKind,
    --- In small grains, rough, and soonest heard.
    Grain: PitchKind,
}

--- All of these together.
declare function mix(sounds: { Sound }): Sound
--- The left side of one sound and the right side of another.
declare function stereo(options: StereoOptions): Sound
--- A tone, as loud as can be.
declare function tone(options: ToneOptions): Sound
--- White noise, as loud as can be.
declare function noise(): Sound
--- Goes up and down between two numbers, so many times a second.
declare function lfo(options: LfoOptions): Varying
