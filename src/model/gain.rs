//! How loud a clip, a slice or a sample is of its own: kept as what its sound is multiplied by, and
//! shown and set in dB, from off to as far up as a sample goes.

use super::Param;

/// The dB from which on down it is off.
pub const OFF: f32 = Param::OFF;
pub const MOST: f32 = Param::SAMPLE_GAIN;

/// `gain` in dB, `OFF` where nothing is heard.
pub fn db(gain: f32) -> f32 {
    if gain > 0.0 { (20.0 * gain.log10()).clamp(OFF, MOST) } else { OFF }
}

pub fn of_db(db: f32) -> f32 {
    if db <= OFF { 0.0 } else { 10f32.powf(db.min(MOST) / 20.0) }
}

/// As shown: to a tenth of a dB, "Off" where it is.
pub fn told(gain: f32) -> String {
    let db = db(gain);
    // A tenth that rounds to nothing has no sign.
    if db <= OFF { "Off".into() } else { format!("{:+.1} dB", (db * 10.0).round() / 10.0 + 0.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dbs_go_there_and_back_and_down_to_nothing() {
        for x in [-59.9, -12.3, -0.1, 0.0, 6.0, MOST] {
            assert!((db(of_db(x)) - x).abs() < 1e-3, "{x}");
        }
        assert_eq!((of_db(OFF), db(0.0), of_db(0.0)), (0.0, OFF, 1.0));
        assert_eq!((told(0.0), told(1.0), told(of_db(-3.2))), ("Off".into(), "+0.0 dB".into(), "-3.2 dB".into()));
    }
}
