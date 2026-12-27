-- What a note sounds like: a saw through a filter that closes. Type a colon after it to see what can be done to it.
return instrument {
    voice = function(note)
        local bright = envelope { decay = 400, sustain = 0.2 }
        return saw { pitch = note.pitch, unison = 3 }
            :lowpass { cutoff = bright:sweep(300, 6000), resonance = 0.2 }
            :amp { attack = 3, release = 200 }
    end,
}
