--- A tone.
type ToneOptions = {
    --- How high, in Hz.
    pitch: Value,
    --- Its shape: a sine, without it.
    shape: WaveShape?,
}

--- What comes into the device.
declare input: Sound
--- The sound picked in the device's Sidechain, another track's; silence while none is.
declare sidechain: Sound

--- All of these together.
declare function mix(sounds: { Sound }): Sound
--- A tone, as loud as can be.
declare function tone(options: ToneOptions): Sound
--- White noise, as loud as can be.
declare function noise(): Sound
