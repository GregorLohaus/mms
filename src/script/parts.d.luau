    --- Louder or softer, in dB: -6 is half.
    function gain(self, by: Value): Itself
    --- As many times as loud: 0 is silence, 1 as it was.
    function level(self, times: Value): Itself
    --- Heard only while this is so.
    function when(self, is: Condition): Itself
    --- This one and another: 0 is only this, 1 only the other.
    function blend(self, other: Itself, amount: Value): Itself
    --- Multiplied by another sound, which rings.
    function ring(self, by: Itself): Itself
    --- Upside down: put together with what it was, there is nothing left.
    function invert(self): Itself
    --- To one side: -1 is left, 1 right.
    function pan(self, to: Value): Itself
    --- How far apart its sides are: 0 is mono, 1 as it was, 2 twice as far.
    function width(self, to: Value): Itself
    --- What both sides share.
    function mid(self): Itself
    --- What sets them apart.
    function side(self): Itself
    --- The left side, on both.
    function left(self): Itself
    --- The right side, on both.
    function right(self): Itself
    --- Lets through what is low.
    function lowpass(self, options: FilterOptions): Itself
    --- Lets through what is high.
    function highpass(self, options: FilterOptions): Itself
    --- Lets through what is about there.
    function bandpass(self, options: FilterOptions): Itself
    --- Lets through what is low as an old synth does: it sings by itself at full resonance.
    function ladder(self, options: TunedOptions): Itself
    --- Rings at a pitch, like a string.
    function comb(self, options: TunedOptions): Itself
    --- Says vowels.
    function vowel(self, options: VowelOptions): Itself
    --- Louder or softer about a frequency.
    function bell(self, options: BellOptions): Itself
    --- Louder or softer below a frequency.
    function lowShelf(self, options: ShelfOptions): Itself
    --- Louder or softer above a frequency.
    function highShelf(self, options: ShelfOptions): Itself
    --- Parts it in two at a frequency, in Hz: what is below and what is above. Put together they are as loud as it was.
    function split(self, at: Value): (Itself, Itself)
