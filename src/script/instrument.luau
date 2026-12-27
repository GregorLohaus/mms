-- What there is for an instrument: what a note is made of, and what is done to all of them after.
local Voice, Pitch, PlayedNote, Instrument, Sample = {}, {}, {}, {}, {}
for name, does in Parts do
    Voice[name] = does
end
local envelopes, samples, reads, draws = {}, {}, {}, 0
local function voice(fields)
    return made(Voice, { node = part(fields) })
end

-- A pitch is how many semitones up the keys it is, C3 being 60.
local function steps(by)
    return if getmetatable(by) == Interval then by.semitones else by
end
function Pitch:plus(by) return made(Pitch, { keys = varying("plus", self.keys, steps(by)) }) end
function Pitch:minus(by) return made(Pitch, { keys = varying("minus", self.keys, steps(by)) }) end
Pitch.__add, Pitch.__sub = Pitch.plus, Pitch.minus
function Pitch:partial(times)
    check(finite(times) and times > 0, "A partial is a number of times above 0")
    return self:plus(12 * math.log(times, 2))
end
function Pitch:hertz()
    return varying("times", 440, varying("power", 2, varying("times", varying("minus", self.keys, 69), 1 / 12)))
end
local function hertz(pitch)
    return if getmetatable(pitch) == Pitch then pitch:hertz() else pitch
end

local note = {
    pitch = made(Pitch, { keys = made(Varying, { op = "played" }) }),
    velocity = made(Varying, { op = "velocity" }),
    pressure = made(Varying, { op = "pressure" }),
    slide = made(Varying, { op = "slide" }),
}
note.octave = varying("times", varying("minus", note.pitch.keys, 60), 1 / 12)
function PlayedNote:random(from, to)
    draws += 1
    return across(from, to, varying("draw", draws))
end
note = made(PlayedNote, note)

local function oscillator(shape, o, moved, row)
    local unison, start = o.unison or 1, o.start or 0
    check(unison >= 1 and unison <= 8 and unison == math.round(unison), "A unison is 1 to 8 of it")
    check(finite(start), "It starts somewhere from 0 to 1")
    return voice({
        kind = "osc", shape = shape, table = row or 0, pitch = hertz(o.pitch), unison = unison, detune = o.detune or 15, spread = o.spread or 0.7,
        fm = if o.fm then o.fm.node else nil, depth = o.depth or 1, feedback = o.feedback or 0, start = start, moved = moved or 0,
    })
end
function sine(o) return oscillator("sine", o) end
function triangle(o) return oscillator("triangle", o) end
function saw(o) return oscillator("saw", o) end
function square(o) return oscillator("square", o, o.width or 0.5) end
local function numbered(list)
    local all = {}
    for i, name in list do
        all[name[1]] = made(Plain, { number = name[2] })
    end
    return table.freeze(all)
end
-- Which of the Polysynth's tables each is.
Wavetable = numbered({ { "Basic", 0 }, { "Harmonic", 2 }, { "Formant", 3 }, { "Sync", 4 }, { "Metal", 5 } })
Struck = numbered({ { "Skin", 0 }, { "Plate", 1 }, { "Bar", 2 }, { "Shell", 3 }, { "Bell", 4 }, { "Bowl", 5 } })
Playing = numbered({ { "Poly", 0 }, { "Mono", 1 }, { "Legato", 2 } })
function wavetable(o) return oscillator("table", o, o.position or 0, o.table.number) end
function noise() return voice({ kind = "noise" }) end
function struck(o)
    return voice({
        kind = "struck", shape = (o.shape or Struck.Bar).number, pitch = hertz(o.pitch), decay = o.decay or 1, damping = o.damping or 0.4,
        position = o.position or 0.3, hardness = o.hardness or 0.5, bend = o.bend or 0,
    })
end
function pluck(o)
    return voice({
        kind = "pluck", pitch = hertz(o.pitch), decay = o.decay or 4, damping = o.damping or 0.4, stiffness = o.stiffness or 0,
        position = o.position or 0.2, hardness = o.hardness or 0.5, driven = if o.driven then o.driven.node else nil,
    })
end

-- What the user puts in a slot of that name.
function sample(name)
    check(name ~= "", "A sample has a name")
    check(#samples < 8, "There are 8 samples at the most")
    for _, other in samples do
        check(other.name ~= name, "There are two samples of that name")
    end
    table.insert(samples, { name = name })
    return made(Sample, { slot = #samples })
end
Looping = numbered({ { "Round", "round" }, { "BackAndForth", "back" }, { "WhileHeld", "held" } })
local function share(n)
    return finite(n) and n >= 0 and n <= 1
end
-- What reads a sample, and by which knob it goes where it is played at a pitch: the key it was recorded at.
local function reading(self, kind, o, read, fields)
    local of = samples[self.slot]
    if o.pitch and not of.root then
        of.root = control(of.name .. " Root", { key = true, default = 60 })
    end
    read.slot = self.slot - 1
    table.insert(reads, read)
    fields.kind, fields.read, fields.speed = kind, #reads - 1, o.speed or 1
    if o.pitch then
        fields.pitch, fields.root = hertz(o.pitch), varying("knob", of.root)
    end
    return voice(fields)
end
function Sample:play(o)
    local back = o.backwards or false
    local to = o.to or (if back then 0 else 1)
    local first, last, fade = o.loopFrom or 0, o.loopTo or 1, o.fade or 20
    check(share(to) and share(first) and share(last), "A place in a sample is from 0, its start, to 1, its end")
    check(first < last, "A loop goes from loopFrom up to loopTo")
    check(finite(fade) and fade >= 0, "A fade takes some milliseconds, or none")
    check(not (back and o.loop), "What is played backwards doesn't loop")
    return reading(self, "sample", o, {
        to = to, backwards = back, looping = if o.loop then o.loop.number else "none", loop_from = first, loop_to = last, fade = fade,
    }, { from = o.from or (if back then 1 else 0) })
end
function Sample:grains(o)
    local unison = o.unison or 1
    check(unison >= 1 and unison <= 8 and unison == math.round(unison), "A unison is 1 to 8 of it")
    return reading(self, "grains", o, { to = 1, backwards = false, looping = "none", loop_from = 0, loop_to = 1, fade = 0 }, {
        position = o.position or 0, size = o.size or 80, density = o.density or 40, spray = o.spray or 0.01, jitter = o.jitter or 0,
        unison = unison, detune = o.detune or 15,
    })
end

local function rises(o)
    if #envelopes >= 24 then
        error("A note has 24 envelopes at the most", 3)
    end
    table.insert(envelopes, {
        attack = o.attack or 1, hold = o.hold or 0, decay = o.decay or 200, sustain = o.sustain or (if o.decay then 0 else 1), release = o.release or 80,
        curve = o.curve or 0, repeats = o.repeats or false,
    })
    return #envelopes - 1
end
function envelope(o) return varying("envelope", rises(o)) end
function Voice:amp(o) return voice({ kind = "amp", of = self.node, envelope = rises(o), by = o.by or note.velocity }) end
function Voice:drive(amount) return voice({ kind = "drive", of = self.node, amount = amount }) end
function Voice:fold(amount) return voice({ kind = "fold", of = self.node, amount = amount }) end

function instrument(o)
    local voices = o.voices or 8
    check(voices >= 1 and voices <= 16 and voices == math.round(voices), "An instrument has 1 to 16 voices")
    local sound = o.voice(note)
    check(getmetatable(sound) == Voice, "voice returns the note's sound")
    local after
    if o.after then
        after = o.after(node({ kind = "input" }))
        check(getmetatable(after) == Sound, "after returns its sound")
    end
    return made(Instrument, { voice = sound.node, after = if after then after.node else nil, voices = voices, play = (o.play or Playing.Poly).number, glide = o.glide or 0 })
end

return function(given)
    if getmetatable(given) ~= Instrument then
        error("A script ends by returning its instrument: return instrument { voice = … }", 0)
    end
    local out = {}
    write({
        knobs = knobs, nodes = nodes, ears = ears, turns = turns, envelopes = envelopes, samples = samples, reads = reads,
        voice = given.voice, after = given.after, voices = given.voices, play = given.play, glide = given.glide,
    }, out)
    return table.concat(out)
end
