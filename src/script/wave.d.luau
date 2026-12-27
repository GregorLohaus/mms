    --- How high: the note's pitch, or Hz.
    pitch: Pitch | Value,
    --- How many of it play a little out of tune with each other, 1 to 8: 1 without it.
    unison: number?,
    --- How far out of tune the outermost of them are, in cents: 15 without it.
    detune: Value?,
    --- How far apart they are to the left and the right, from 0 to 1: 0.7 without it.
    spread: Value?,
    --- Another wave that moves this one: FM. At the note's pitch:partial(…) it gives overtones, elsewhere bells and metal.
    fm: Voice?,
    --- How far that moves it: 1 is mellow, 4 bright, 12 harsh. 1 without it.
    depth: Value?,
    --- How far it moves itself, from 0 to 1: a sine nears a saw, then noise. 0 without it.
    feedback: Value?,
    --- Where in its wave each note starts, from 0 to 1: 0 without it.
    start: number?,
