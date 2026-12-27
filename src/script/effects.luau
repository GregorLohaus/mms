-- What can be done to a sound, for a script that plays on one or makes one.
local Sound, Parts = {}, {}
local ears, turns = {}, {}
local function node(fields)
    return made(Sound, { node = part(fields) })
end
-- A part that gives what `of` is: a sound, or what a note's is made of.
local function like(of, fields)
    return made(getmetatable(of), { node = part(fields) })
end

-- One of mms's own effects: which, what is set for good, and what its parameters go by, each with
-- what a number is there for it to be in the parameter's own unit.
local function effect(of, device, fixed, moving, key)
    local sets = {}
    for _, one in moving do
        if one[2] ~= nil then
            table.insert(sets, { param = one[1], by = one[2], times = one[3] or 1 })
        end
    end
    local set = {}
    for param, to in fixed do
        table.insert(set, { param = param, to = to })
    end
    return node({ kind = "effect", of = of.node, device = device, fixed = set, sets = sets, key = if key then key.node else nil })
end

function Parts:gain(by) return like(self, { kind = "gain", of = self.node, by = by, decibels = true }) end
function Parts:level(times) return like(self, { kind = "gain", of = self.node, by = times, decibels = false }) end
function Parts:when(is) return like(self, { kind = "gain", of = self.node, by = is, decibels = false }) end
function Parts:invert() return like(self, { kind = "gain", of = self.node, by = -1, decibels = false }) end
function Parts:blend(other, amount) return like(self, { kind = "blend", of = self.node, with = other.node, amount = amount }) end
function Parts:ring(by) return like(self, { kind = "ring", of = self.node, with = by.node }) end
function Parts:pan(to) return like(self, { kind = "pan", of = self.node, to = to }) end
function Parts:width(to) return like(self, { kind = "width", of = self.node, to = to }) end
local function side(of, which) return like(of, { kind = "side", of = of.node, which = which }) end
function Parts:mid() return side(self, "mid") end
function Parts:side() return side(self, "side") end
function Parts:left() return side(self, "left") end
function Parts:right() return side(self, "right") end

local function filter(of, which, cutoff, resonance)
    return like(of, { kind = "filter", of = of.node, filter = which, cutoff = cutoff, resonance = resonance })
end
function Parts:lowpass(o) return filter(self, if o.steep then "Low-pass 24" else "Low-pass", o.cutoff, o.resonance or 0) end
function Parts:highpass(o) return filter(self, if o.steep then "High-pass 24" else "High-pass", o.cutoff, o.resonance or 0) end
function Parts:bandpass(o) return filter(self, if o.steep then "Band-pass 24" else "Band-pass", o.cutoff, o.resonance or 0) end
function Parts:ladder(o) return filter(self, "Ladder", o.cutoff, o.resonance or 0.5) end
function Parts:comb(o) return filter(self, "Comb", o.cutoff, o.resonance or 0.5) end
function Parts:vowel(o)
    -- Where a Formant filter has its vowels: from 20 Hz to 20 kHz, each as far from the next.
    return filter(self, "Formant", varying("times", 20, varying("power", 1000, o.vowel)), o.resonance or 0.5)
end
local function lift(of, shape, at, gain, q)
    return like(of, { kind = "lift", of = of.node, shape = shape, at = at, gain = gain, q = q })
end
function Parts:bell(o) return lift(self, "bell", o.at, o.gain, o.q or 1) end
function Parts:lowShelf(o) return lift(self, "low", o.at, o.gain, 0.7071) end
function Parts:highShelf(o) return lift(self, "high", o.at, o.gain, 0.7071) end
function Parts:split(at)
    local both = like(self, { kind = "split", of = self.node, at = at })
    return both, like(self, { kind = "above", of = both.node })
end

for name, does in Parts do
    Sound[name] = does
end

local function time(of)
    if getmetatable(of) == Span then
        return { span = of }
    end
    return { milliseconds = of }
end
function Sound:delay(o) return node({ kind = "delay", of = self.node, time = time(o.time) }) end
function Sound:feedback(o)
    local round = node({ kind = "round", of = self.node, time = time(o.time) })
    local done = if o.through then o.through(round) else round
    if getmetatable(done) ~= Sound then
        error("What is done on the way round returns its sound", 2)
    end
    return node({ kind = "feedback", of = self.node, round = round.node, through = done.node, amount = o.amount })
end

Colour = table.freeze(names({ "Tape", "Console", "Tube" }))
Distortion = table.freeze(names({ "Soft", "Hard", "Tube", "Fold", "Rectify", "Crush" }))
Pitching = table.freeze(names({ "Tonal", "Voice", "Grain" }))

function Sound:saturate(o)
    return effect(self, "Saturator", { Mode = (o.colour or Colour.Tape).name, Mix = 100 }, { { "Drive", o.drive }, { "Bias", o.bias, 100 }, { "Tone", o.tone, 100 } })
end
function Sound:distort(o)
    return effect(self, "Distortion", { Mode = (o.shape or Distortion.Soft).name, Mix = 100 }, { { "Drive", o.drive }, { "Bias", o.bias, 100 }, { "Tone", o.tone } })
end
function Sound:compress(o)
    return effect(self, "Compressor", { Mix = 100, ["Makeup Mode"] = if o.makeup then "Auto" else "Manual" }, {
        { "Threshold", o.threshold or -18 }, { "Ratio", o.ratio }, { "Attack", o.attack }, { "Release", o.release }, { "Knee", o.knee or 6 },
    }, o.key)
end
function Sound:limit(o)
    return effect(self, "Limiter", {}, { { "Ceiling", o.ceiling }, { "Gain", o.gain }, { "Release", o.release } })
end
function Sound:gate(o)
    return effect(self, "Gate", {}, {
        { "Threshold", o.threshold }, { "Attack", o.attack }, { "Hold", o.hold }, { "Release", o.release }, { "Range", o.range or 80 },
    }, o.key)
end
function Sound:punch(o)
    return effect(self, "Transient Shaper", { Mix = 100 }, { { "Attack", o.attack }, { "Sustain", o.sustain } })
end
function Sound:chorus(o)
    local voices = o.voices or 2
    check(voices >= 1 and voices <= 4 and voices == math.round(voices), "A chorus has 1 to 4 voices")
    return effect(self, "Chorus", { Voices = tostring(voices), Mix = 100 }, { { "Rate", o.rate }, { "Depth", o.depth }, { "Delay", o.delay }, { "Feedback", o.feedback, 100 } })
end
function Sound:phaser(o)
    local stages = o.stages or 6
    check(stages >= 2 and stages <= 12 and stages % 2 == 0, "A phaser has an even number of stages from 2 to 12")
    return effect(self, "Phaser", { Stages = tostring(stages) }, { { "Rate", o.rate }, { "Depth", o.depth }, { "Centre", o.centre }, { "Feedback", o.feedback, 100 } })
end
function Sound:rotary(o)
    return effect(self, "Rotary", { Mix = 100 }, { { "Speed", if o.fast then across(1, 2, o.fast) else 1 }, { "Drive", o.drive } })
end
function Sound:reverb(o)
    return effect(self, "Reverb", { Mode = "Hall", Mix = 100 }, {
        { "Decay", o.decay }, { "Size", o.size, 100 }, { "Damping", o.damping, 100 }, { "Pre-delay", o.predelay }, { "Low Cut", o.lowCut }, { "High Cut", o.highCut },
    })
end
function Sound:pitch(o)
    local by = if getmetatable(o.by) == Interval then o.by.semitones else o.by
    return effect(self, "Pitch Shifter", { Mode = (o.mode or Pitching.Tonal).name, Mix = 100 }, { { "Semitones", by }, { "Keep Formants", o.keepFormants, 100 } })
end
function Sound:shift(hertz)
    return effect(self, "Frequency Shifter", { Mix = 100 }, { { "Shift", hertz } })
end

function Sound:envelope(o)
    local attack, release = o.attack or 5, o.release or 150
    check(finite(attack) and attack >= 0 and finite(release) and release >= 0, "It takes no less than 0 milliseconds")
    table.insert(ears, { of = self.node, attack = attack, release = release })
    return varying("heard", #ears - 1)
end
function lfo(o)
    table.insert(turns, o.rate)
    return across(o.from, o.to, made(Varying, { op = "turns", a = #turns - 1, shape = (o.shape or Shape.Sine).name }))
end

-- All of `all` together, of whichever kind they are.
function mix(all)
    check(#all > 0, "There is nothing to put together")
    local of = {}
    for i, sound in all do
        check(getmetatable(sound) == getmetatable(all[1]), "What is put together is all of one kind")
        of[i] = sound.node
    end
    return like(all[1], { kind = "mix", of = of })
end
function stereo(o)
    return node({ kind = "stereo", left = o.left.node, right = o.right.node })
end

