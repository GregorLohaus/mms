-- What a script has at hand, as definitions.luau declares it. Nothing here plays: each call notes down
-- what it stands for, and what the script returns is written out for `plan.rs` to read.

local quote = mms_quote
-- A script doesn't get these; what is here goes on using them.
local getmetatable, setmetatable, all_names = getmetatable, setmetatable, _G
local Span, Interval, Pitch, Varying, Condition, Plain, Notes = {}, {}, {}, {}, {}, {}, {}
local nodes, knobs, draws = {}, {}, 0

local function no_chance()
    error("Chance is drawn by generate, between and chance, the same each time the song plays", 2)
end
math.random, math.randomseed = no_chance, no_chance

local function made(kind, fields)
    kind.__index = kind
    return table.freeze(setmetatable(fields, kind))
end
local function check(ok, why)
    -- The script's line: past this, and what called it.
    if not ok then
        error(why, 3)
    end
end
local function finite(n)
    return n == n and math.abs(n) < 1e6
end

function Span:times(count)
    check(finite(count) and count > 0, "A length is more than 0")
    return made(Span, { beats = self.beats * count, bars = self.bars * count })
end
local function length(index, feel)
    return made(Span, { beats = 4 / 2 ^ index * ({ 1, 1.5, 2 / 3 })[feel + 1], bars = 0, index = index, feel = feel })
end
function Span:dotted()
    return length(self.index, 1)
end
function Span:triplet()
    return length(self.index, 2)
end
Length = table.freeze({ Whole = length(0, 0), Half = length(1, 0), Quarter = length(2, 0), Eighth = length(3, 0), Sixteenth = length(4, 0), ThirtySecond = length(5, 0) })
function bars(count)
    check(finite(count) and count > 0, "A length is more than 0")
    return made(Span, { beats = 0, bars = count })
end
function beats(count)
    check(finite(count) and count > 0, "A length is more than 0")
    return made(Span, { beats = count, bars = 0 })
end

function semitones(count)
    check(finite(count) and count == math.round(count), "Semitones are whole numbers")
    return made(Interval, { semitones = count })
end
function Interval:down()
    return made(Interval, { semitones = -self.semitones })
end
function Interval:plus(other)
    return made(Interval, { semitones = self.semitones + other.semitones })
end
local intervals = {}
for i, name in { "Semitone", "Tone", "MinorThird", "MajorThird", "Fourth", "Tritone", "Fifth", "MinorSixth", "MajorSixth", "MinorSeventh", "MajorSeventh", "Octave" } do
    intervals[name] = semitones(i)
end
intervals.OctaveDown = semitones(-12)
all_names.Interval = table.freeze(intervals)

local function pitch(key)
    return made(Pitch, { pitch = key })
end
function Pitch:up(by)
    local key = self.pitch + by.semitones
    check(key >= 0 and key <= 127, "There is no key there")
    return pitch(key)
end
function Pitch:down(by)
    local key = self.pitch - by.semitones
    check(key >= 0 and key <= 127, "There is no key there")
    return pitch(key)
end
Note = {}
for name, key in NOTES do
    Note[name] = pitch(key)
end
table.freeze(Note)
Scale = {}
for name, over in SCALES do
    Scale[name] = made(Plain, { over = over })
end
table.freeze(Scale)

local function varying(op, a, b)
    return made(Varying, { op = op, a = a, b = b })
end
local function condition(op, a, b)
    return made(Condition, { op = op, a = a, b = b })
end
function Varying:times(by) return varying("times", self, by) end
function Varying:plus(other) return varying("plus", self, other) end
function Varying:minus(other) return varying("minus", self, other) end
function Varying:above(other) return condition("above", self, other) end
function Varying:below(other) return condition("above", other, self) end
function Condition:both(other) return condition("times", self, other) end
function Condition:either(other) return condition("either", self, other) end
function Condition:opposite() return condition("not", self) end
Each = table.freeze({ velocity = varying("velocity"), pitch = varying("pitch"), beat = varying("beat"), bar = varying("bar") })

-- From `from` to `to` as `share` goes from 0 to 1.
local function across(from, to, share)
    return varying("plus", from, varying("times", varying("minus", to, from), share))
end
local function drawn()
    draws += 1
    return varying("draw", draws)
end
function between(low, high)
    return across(low, high, drawn())
end
function ramp(o)
    return across(o.from, o.to, varying("phase", o.over))
end
function wave(o)
    return across(o.from, o.to, made(Varying, { op = "wave", a = o.over, shape = (o.shape or Shape.Sine).name }))
end
function sequence(o)
    check(#o.values > 0 and #o.values <= 256, "A sequence has 1 to 256 values")
    return varying("sequence", o.step, o.values)
end
function inBar(o)
    check(o.of >= 1 and o.number >= 1 and o.number <= o.of and o.of == math.round(o.of) and o.number == math.round(o.number), "The bar is one of those, counted from 1")
    return condition("in_bar", o.number, o.of)
end
function onGrid(grid)
    return condition("on_grid", grid)
end

local function names(list)
    local all = {}
    for _, name in list do
        all[name] = made(Plain, { name = name })
    end
    return all
end
Order = table.freeze(names({ "Up", "Down", "UpDown", "DownUp", "Converge", "Diverge", "AsPlayed", "Random", "Shuffle", "Chord" }))
Run = table.freeze(names({ "WithSong", "WhileHeld", "Always" }))
Shape = table.freeze(names({ "Sine", "Triangle", "Square" }))
Unit = table.freeze(names({ "None", "Percent", "Milliseconds", "Semitones" }))
Pick = names({ "Random", "Up", "Down", "UpDown" })
function Pick.Walk(o)
    check(o.furthest >= 1 and o.furthest <= 64, "A walk goes 1 to 64 notes at a time")
    return made(Plain, { name = "Walk", furthest = math.round(o.furthest) })
end
table.freeze(Pick)

local taken = {}
local function control(name, fields)
    if taken[name] or name == "" then
        error(if name == "" then "A knob has a name" else "There are two knobs of that name", 3)
    end
    if #knobs >= 32 then
        error("There are 32 knobs at the most", 3)
    end
    taken[name] = true
    fields.name = name
    table.insert(knobs, fields)
    return #knobs - 1
end
function knob(name, o)
    local percent = o.unit == Unit.Percent
    local min, max = o.min or 0, o.max or (if percent then 100 else 1)
    check(finite(min) and finite(max) and min < max, "A knob goes from its min up to its max")
    check(finite(o.default) and o.default >= min and o.default <= max, "A knob starts between its min and its max")
    local at = control(name, { min = min, max = max, default = o.default, unit = (o.unit or Unit.None).name, whole = o.whole or false })
    local value = varying("knob", at)
    return if percent then value:times(0.01) else value
end
function switch(name, on)
    return condition("knob", control(name, { switch = true, default = if on then 1 else 0 }))
end

local function node(fields)
    if #nodes >= 64 then
        error("There are more parts than the device plays: 64 at the most", 3)
    end
    table.insert(nodes, fields)
    return made(Notes, { node = #nodes - 1 })
end
local function act(of, what, by)
    return node({ kind = "each", of = of.node, act = what, by = by })
end
input = node({ kind = "input" })
function Notes:where(is) return act(self, "where", is) end
function Notes:from(p) return act(self, "where", Each.pitch:above(p.pitch - 0.5)) end
function Notes:below(p) return act(self, "where", Each.pitch:below(p.pitch - 0.5)) end
function Notes:chance(likely) return act(self, "where", drawn():below(likely)) end
function Notes:transpose(by) return act(self, "transpose", by.semitones) end
function Notes:scaleSteps(steps)
    check(math.abs(steps) <= 127 and steps == math.round(steps), "Steps are whole numbers")
    return act(self, "scale_steps", steps)
end
function Notes:snapToScale() return act(self, "snap") end
function Notes:inSongKey(written) return act(self, "in_song_key", written.over) end
function Notes:harmonize(with)
    check(#with > 0 and #with <= 12, "It adds 1 to 12 notes")
    local by = {}
    for i, interval in with do
        by[i] = interval.semitones
    end
    return act(self, "harmonize", by)
end
function Notes:velocity(to) return act(self, "velocity", to) end
function Notes:length(to) return act(self, "length", to) end
function Notes:delay(by) return act(self, "delay", by) end

rest, hit, accent = made(Plain, { beat = 0 }), made(Plain, { beat = 1 }), made(Plain, { beat = 2 })
hold = made(Plain, { hold = true })
local function rhythm(steps)
    local all = {}
    for i, step in steps do
        all[i] = step.beat
    end
    return all
end
function Notes:rhythm(steps, step)
    check(#steps > 0 and #steps <= 1024, "A rhythm has 1 to 1024 steps")
    return act(self, "rhythm", { steps = rhythm(steps), step = step or Length.Sixteenth })
end
function euclid(hits, steps, turned)
    check(steps >= 1 and steps <= 1024 and steps == math.round(steps), "A rhythm has 1 to 1024 steps")
    check(hits >= 0 and hits <= steps and hits == math.round(hits), "There are no more hits than steps")
    local all, by = {}, math.round(turned or 0)
    for i = 0, steps - 1 do
        all[(i + by) % steps + 1] = if i * hits % steps < hits then hit else rest
    end
    return all
end

function Notes:arp(o)
    return node({ kind = "arp", of = self.node, order = (o.order or Order.Up).name, rate = o.rate, octaves = o.octaves or 1, gate = o.gate or 0.6, swing = o.swing or 0, hold = o.hold or false })
end
function Notes:quantize(o)
    return node({ kind = "quantize", of = self.node, grid = o.grid, amount = o.amount or 1 })
end
function Notes:echo(o)
    return node({ kind = "echo", of = self.node, every = o.every, times = o.times or 3, fade = o.fade or 0.7, transpose = if o.transpose then o.transpose.semitones else 0 })
end
function Notes:strum(o)
    return node({ kind = "strum", of = self.node, time = o.time, down = o.down or false })
end
function Notes:humanize(o)
    return node({ kind = "humanize", of = self.node, timing = o.timing or 12, velocity = o.velocity or 0.1, seed = o.seed or 1 })
end

function chord(pitches, o)
    check(#pitches > 0 and #pitches <= 16, "A chord has 1 to 16 notes")
    local keys = {}
    for i, p in pitches do
        keys[i] = p.pitch
    end
    o = o or {}
    local strikes = o.strikes or 1
    check(strikes >= 1 and strikes <= 8 and strikes == math.round(strikes), "A step is struck 1 to 8 times")
    return made(Plain, { keys = keys, velocity = o.velocity, chance = if o.chance then drawn():below(o.chance) else nil, length = o.length, slide = o.slide or false, strikes = strikes })
end
function play(p, o)
    return chord({ p }, o)
end
local function runs(o)
    return (o.runs or Run.WithSong).name
end
function pattern(o)
    check(#o.steps > 0 and #o.steps <= 1024, "A pattern has 1 to 1024 steps")
    return node({ kind = "pattern", steps = o.steps, step = o.step, runs = runs(o), root = if o.root then o.root.pitch else nil, velocity = o.velocity, gate = o.gate or 0.9 })
end
function generate(o)
    local notes = o.notes
    if notes.song == nil then
        check(#notes > 0 and #notes <= 128, "It takes 1 to 128 notes")
        local keys = {}
        for i, p in notes do
            keys[i] = p.pitch
        end
        notes = { keys = keys }
    end
    check(o.rhythm == nil or #o.rhythm > 0 and #o.rhythm <= 1024, "A rhythm has 1 to 1024 steps")
    local pick = o.pick or Pick.Random
    return node({ kind = "generate", notes = notes, step = o.step, pick = pick.name, furthest = pick.furthest or 1, chance = if o.chance then drawn():below(o.chance) else nil, rhythm = if o.rhythm then rhythm(o.rhythm) else nil, velocity = o.velocity, gate = o.gate or 0.9, seed = o.seed or 1, repeats = o.repeats, runs = runs(o), root = if o.root then o.root.pitch else nil })
end
function merge(all)
    local of = {}
    for i, notes in all do
        of[i] = notes.node
    end
    return node({ kind = "merge", of = of })
end

function scale(o)
    local octaves, keys = o.octaves or 1, {}
    check(octaves >= 1 and octaves <= 10 and octaves == math.round(octaves), "A scale goes over 1 to 10 octaves")
    for octave = 0, octaves - 1 do
        for _, over in o.kind.over do
            local key = o.root.pitch + 12 * octave + over
            if key <= 127 then
                table.insert(keys, pitch(key))
            end
        end
    end
    if o.root.pitch + 12 * octaves <= 127 then
        table.insert(keys, pitch(o.root.pitch + 12 * octaves))
    end
    return keys
end
function songScale(o)
    local octaves = o.octaves or 1
    check(octaves >= 1 and octaves <= 10 and octaves == math.round(octaves), "A scale goes over 1 to 10 octaves")
    return made(Plain, { song = o.from.pitch, octaves = octaves })
end

-- Writes what was made as JSON.
local function write(value, out)
    local kind = type(value)
    if kind == "table" then
        if value[1] ~= nil or next(value) == nil then
            table.insert(out, "[")
            for i, v in ipairs(value) do
                if i > 1 then
                    table.insert(out, ",")
                end
                write(v, out)
            end
            table.insert(out, "]")
        else
            local first = true
            table.insert(out, "{")
            for key, v in value do
                if not first then
                    table.insert(out, ",")
                end
                first = false
                table.insert(out, quote(key))
                table.insert(out, ":")
                write(v, out)
            end
            table.insert(out, "}")
        end
    elseif kind == "string" then
        table.insert(out, quote(value))
    elseif kind == "number" then
        if value ~= value or math.abs(value) == math.huge then
            error("a number is out of bounds", 0)
        end
        table.insert(out, tostring(value))
    else
        table.insert(out, tostring(value))
    end
end
return function(notes)
    if getmetatable(notes) ~= Notes then
        error("A script ends by returning its notes: return input", 0)
    end
    local out = {}
    write({ knobs = knobs, nodes = nodes, plays = notes.node }, out)
    return table.concat(out)
end
