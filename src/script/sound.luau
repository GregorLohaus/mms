-- What there is for an effect alone: what comes into it, and what it gives.
input = node({ kind = "input" })
sidechain = node({ kind = "sidechain" })

function tone(o)
    return node({ kind = "tone", pitch = o.pitch, shape = (o.shape or Shape.Sine).name })
end
function noise()
    return node({ kind = "noise" })
end

return function(sound)
    if getmetatable(sound) ~= Sound then
        error("A script ends by returning its sound: return input", 0)
    end
    local out = {}
    write({ knobs = knobs, nodes = nodes, ears = ears, turns = turns, plays = sound.node }, out)
    return table.concat(out)
end
