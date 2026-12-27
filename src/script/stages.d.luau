    --- How long it takes to rise, in milliseconds: 1 without it.
    attack: Value?,
    --- How long it stays all the way up, in milliseconds: 0 without it.
    hold: Value?,
    --- How long it takes to fall to its sustain, in milliseconds: 200 without it.
    decay: Value?,
    --- Where it stays while the note is held, from 0 to 1. Without it 0 where a decay is given, else 1.
    sustain: Value?,
    --- How long it takes to die away once the note is let go, in milliseconds: 80 without it.
    release: Value?,
    --- How it is bent, from -1 to 1: more is a slower start and a quicker fall. 0 without it.
    curve: Value?,
    --- Rises and falls over and over while the note is held.
    repeats: boolean?,
