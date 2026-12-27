-- What a script has at hand, as the definitions declare it. Nothing here plays: each call notes down
-- what it stands for, and what the script returns is written out for `plan.rs` or `sound.rs` to read.
-- After this comes what there is for notes or for sound alone.

local quote = mms_quote
-- A script doesn't get these; what is here goes on using them.
local getmetatable, setmetatable, all_names = getmetatable, setmetatable, _G
local Span, Interval, Varying, Condition, Plain = {}, {}, {}, {}, {}
local nodes, knobs = {}, {}

local function no_chance()
    error("Chance is what a script asks for by name, the same each time the song plays: drift, or for notes between, chance and generate", 2)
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
    return made(Span, { beats = self.beats * count, bars = self.bars * count, seconds = self.seconds * count })
end
local function length(index, feel)
    return made(Span, { beats = 4 / 2 ^ index * ({ 1, 1.5, 2 / 3 })[feel + 1], bars = 0, seconds = 0, index = index, feel = feel })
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
    return made(Span, { beats = 0, bars = count, seconds = 0 })
end
function beats(count)
    check(finite(count) and count > 0, "A length is more than 0")
    return made(Span, { beats = count, bars = 0, seconds = 0 })
end

function seconds(count)
    check(finite(count) and count > 0, "A length is more than 0")
    return made(Span, { beats = 0, bars = 0, seconds = count })
end
function milliseconds(count)
    check(finite(count) and count > 0, "A length is more than 0")
    return made(Span, { beats = 0, bars = 0, seconds = count / 1000 })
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
Interval.__add, Interval.__unm = Interval.plus, Interval.down
local intervals = {}
for i, name in { "Semitone", "Tone", "MinorThird", "MajorThird", "Fourth", "Tritone", "Fifth", "MinorSixth", "MajorSixth", "MinorSeventh", "MajorSeventh", "Octave" } do
    intervals[name] = semitones(i)
end
intervals.OctaveDown = semitones(-12)
all_names.Interval = table.freeze(intervals)

local function varying(op, a, b)
    return made(Varying, { op = op, a = a, b = b })
end
local function condition(op, a, b)
    return made(Condition, { op = op, a = a, b = b })
end
function Varying:times(by) return varying("times", self, by) end
function Varying:plus(other) return varying("plus", self, other) end
function Varying:minus(other) return varying("minus", self, other) end
-- The same with signs, whichever side the number is on.
Varying.__mul, Varying.__add, Varying.__sub = Varying.times, Varying.plus, Varying.minus
function Varying.__unm(value) return varying("times", value, -1) end
function Varying.__div(value, by)
    check(type(value) ~= "number" and type(by) == "number" and by ~= 0, "Only a number that isn't 0 divides one that moves")
    return varying("times", value, 1 / by)
end
function Varying:above(other) return condition("above", self, other) end
function Varying:below(other) return condition("above", other, self) end
function Condition:both(other) return condition("times", self, other) end
function Condition:either(other) return condition("either", self, other) end
function Condition:opposite() return condition("not", self) end
-- From `from` to `to` as `share` goes from 0 to 1.
local function across(from, to, share)
    return varying("plus", from, varying("times", varying("minus", to, from), share))
end
function Varying:within(least, most) return varying("least", varying("most", self, least), most) end
function Varying:across(from, to) return across(from, to, self) end
function Condition:across(from, to) return across(from, to, self) end
function Varying:sweep(from, to)
    check(finite(from) and finite(to) and from > 0 and to > 0, "It sweeps between two numbers above 0")
    return varying("times", from, varying("power", to / from, self))
end
function ramp(o)
    return across(o.from, o.to, varying("phase", o.over))
end
function wave(o)
    return across(o.from, o.to, made(Varying, { op = "wave", a = o.over, shape = (o.shape or Shape.Sine).name }))
end
function drift(o)
    return across(o.from, o.to, varying("drift", o.over, o.seed or 1))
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
Shape = table.freeze(names({ "Sine", "Triangle", "Square" }))
Unit = table.freeze(names({ "None", "Percent", "Milliseconds", "Semitones", "Seconds", "Decibels", "Hertz" }))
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

-- Notes a part down, and gives its place.
local function part(fields)
    if #nodes >= 64 then
        error("There are more parts than the device plays: 64 at the most", 3)
    end
    table.insert(nodes, fields)
    return #nodes - 1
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
