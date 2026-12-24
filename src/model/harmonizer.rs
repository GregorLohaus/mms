//! The Harmonizer: up to four voices added to a sung or played line, each so many steps of a scale
//! or so many semitones from it (see `audio::harmonizer`).

use super::Param;
use super::device::Curve;
use super::{NOTE_NAMES, Scale, ScaleKind, scale};

/// Whether it hears one line, whose note it follows, or a chord, which has none.
pub const MODE: usize = 0;
/// The scale steps are counted in, one of `scale::choices`, and the root of one of its own.
pub const SCALE: usize = 1;
pub const ROOT: usize = 2;
/// How long a voice takes from one interval to the next.
pub const GLIDE: usize = 3;
/// How much of what has no pitch (breath, consonants) the voices have.
pub const BREATH: usize = 4;
/// How much of each voice's Pan it has.
pub const SPREAD: usize = 5;
pub const DRY: usize = 6;
pub const VOICES: usize = 7;
const VOICE_BASE: usize = 8;
/// Each voice's own, from `voice`.
pub const BY: usize = 0;
pub const STEPS: usize = 1;
pub const SEMITONES: usize = 2;
pub const LEVEL: usize = 3;
pub const PAN: usize = 4;
/// How far its formants are moved, on their own.
pub const FORMANT: usize = 5;
pub const DETUNE: usize = 6;
pub const DELAY: usize = 7;
/// How much later than its Delay it may sing, wandering, and how far off its pitch.
pub const TIMING: usize = 8;
pub const DRIFT: usize = 9;
const VOICE_PARAMS: usize = 10;

/// The most voices.
pub const COUNT: usize = 4;
pub const MODES: [&str; 2] = ["Line", "Chords"];
pub const LINE: usize = 0;
pub const CHORDS: usize = 1;
/// What a voice's interval is counted in, or that it is silent.
pub const COUNTED: [&str; 3] = ["Off", "Steps", "Semitones"];
pub const OFF: usize = 0;
pub const BY_STEPS: usize = 1;
pub const BY_SEMITONES: usize = 2;
/// As low as a level goes, which is silence.
pub const SILENT: f64 = -60.0;
/// The latest a Delay and a Timing make a voice, in milliseconds.
pub const MOST_DELAY: f32 = 500.0;
pub const MOST_TIMING: f32 = 60.0;

pub fn voice(k: usize, field: usize) -> usize {
    VOICE_BASE + k * VOICE_PARAMS + field
}

pub fn params() -> Vec<Param> {
    let level = |name: &str, default| Param::new(name, SILENT as f32, 6.0, default, "dB");
    let mut params = vec![
        Param::choice("Mode", &MODES, LINE),
        Param::choice("Scale", &scale::choices(), 0),
        Param::choice("Root", &NOTE_NAMES, 0),
        Param::with_curve("Glide", 0.0, 500.0, 40.0, "ms", Curve::Square),
        Param::new("Breath", 0.0, 100.0, 100.0, "%"),
        Param::new("Spread", 0.0, 100.0, 100.0, "%"),
        level("Dry", 0.0),
        level("Voices", -6.0),
    ];
    // A third over the line and a fourth under it make a triad with it; then a fifth over it and an
    // octave under it.
    for (k, (by, steps, semitones, pan)) in [(BY_STEPS, 2.0, 4.0, -50.0), (BY_STEPS, -3.0, -5.0, 50.0), (OFF, 4.0, 7.0, -80.0), (OFF, -7.0, -12.0, 80.0)].into_iter().enumerate() {
        let name = |what: &str| format!("Voice {} {what}", k + 1);
        params.extend([
            Param::choice(&name("Moves By"), &COUNTED, by),
            Param::with_curve(&name("Steps"), -14.0, 14.0, steps, "", Curve::Steps),
            Param::with_curve(&name("Semitones"), -24.0, 24.0, semitones, "st", Curve::Steps),
            level(&name("Level"), 0.0),
            Param::new(&name("Pan"), -100.0, 100.0, pan, "%"),
            Param::new(&name("Formant"), -12.0, 12.0, 0.0, "st"),
            Param::new(&name("Detune"), -50.0, 50.0, 0.0, "ct"),
            Param::with_curve(&name("Delay"), 0.0, MOST_DELAY, 0.0, "ms", Curve::Square),
            Param::with_curve(&name("Timing"), 0.0, MOST_TIMING, 12.0, "ms", Curve::Square),
            Param::with_curve(&name("Drift"), 0.0, 50.0, 6.0, "ct", Curve::Square),
        ]);
    }
    params
}

/// The notes of the scale its steps are counted in, a bit for each of the twelve, with those of the
/// song's in `song`; none for a chord, which is on no note to count from.
pub fn mask(params: &[f32], song: u16) -> u16 {
    let picked = |index: usize| params.get(index).map_or(0, |v| v.round().max(0.0) as usize);
    if picked(MODE) == CHORDS { 0 } else { scale::mask(picked(SCALE), picked(ROOT), song) }
}

/// How far from the line voice `k` is while the line is on `note`, in semitones, with the scale's
/// notes in `mask`; none for a voice that is off. Every note being in it, there is no scale to count
/// in: a step is a major scale's on `note`, so two are a third and seven an octave all the same.
pub fn interval(params: &[f32], k: usize, mask: u16, note: i64) -> Option<i32> {
    let picked = |field: usize| params.get(voice(k, field)).map_or(0, |v| v.round() as i32);
    match picked(BY) as usize {
        BY_STEPS => {
            let (mask, note) = match mask & 0xFFF {
                0 | 0xFFF => (Scale { root: 0, kind: ScaleKind::Major }.mask(), 0),
                mask => (mask, note as i32),
            };
            Some(scale::stepped(note, picked(STEPS), mask) - note)
        }
        BY_SEMITONES => Some(picked(SEMITONES)),
        _ => None,
    }
}

/// What musicians call `steps` of a scale of `notes` notes: "a third up". A scale of other than
/// seven has no such names.
pub fn called(steps: i32, notes: u32) -> String {
    const NAMES: [&str; 15] = ["unison", "a second", "a third", "a fourth", "a fifth", "a sixth", "a seventh", "an octave", "a ninth", "a tenth", "an eleventh", "a twelfth", "a thirteenth", "a fourteenth", "two octaves"];
    let far = steps.unsigned_abs() as usize;
    match (far, NAMES.get(far)) {
        (0, _) => NAMES[0].to_string(),
        (_, Some(name)) if notes == 7 => format!("{name} {}", if steps > 0 { "up" } else { "down" }),
        _ => format!("{far} note{} {}", if far == 1 { "" } else { "s" }, if steps > 0 { "up" } else { "down" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_parameter_is_where_its_name_says() {
        let params = params();
        assert_eq!(params.len(), voice(COUNT, 0));
        for (index, name) in [(GLIDE, "Glide"), (SPREAD, "Spread"), (DRY, "Dry"), (VOICES, "Voices"), (voice(0, BY), "Voice 1 Moves By"), (voice(1, SEMITONES), "Voice 2 Semitones"), (voice(3, DRIFT), "Voice 4 Drift")] {
            assert_eq!(params[index].name, name);
        }
    }

    #[test]
    fn a_step_is_the_scales_over_each_note() {
        let steps = |mask, note, steps: i32| {
            let mut params: Vec<f32> = params().iter().map(|p| p.denormalize(p.value)).collect();
            params[voice(0, STEPS)] = steps as f32;
            interval(&params, 0, mask, note).unwrap()
        };
        let c_major = Scale { root: 0, kind: ScaleKind::Major }.mask();
        // A third over each note of C major, and a fourth under it.
        assert_eq!([60, 62, 64, 65, 67, 69, 71].map(|n| steps(c_major, n, 2)), [4, 3, 3, 4, 4, 3, 3]);
        assert_eq!([60, 62, 64, 65, 67, 69, 71].map(|n| steps(c_major, n, -3)), [-5, -5, -5, -5, -5, -5, -6]);
        assert_eq!([7, -7, 0, 14].map(|k| steps(c_major, 62, k)), [12, -12, 0, 24]);
        let a_minor_pentatonic = Scale { root: 9, kind: ScaleKind::MinorPentatonic }.mask();
        assert_eq!([57, 60, 62, 64, 67].map(|n| steps(a_minor_pentatonic, n, 2)), [5, 4, 5, 5, 5]);
        for none in [0, 0xFFF] {
            assert_eq!([2, 4, -2, -3, 7].map(|k| steps(none, 61, k)), [4, 7, -3, -5, 12], "without a scale, a major scale's");
        }
        assert_eq!(interval(&params().iter().map(|p| p.denormalize(p.value)).collect::<Vec<_>>(), 2, c_major, 60), None, "one that is off");
    }

    #[test]
    fn intervals_have_their_names() {
        assert_eq!([2, -3, 7, 0].map(|k| called(k, 7)), ["a third up", "a fourth down", "an octave up", "unison"]);
        assert_eq!(called(-2, 5), "2 notes down");
        assert_eq!(called(1, 6), "1 note up");
    }
}
