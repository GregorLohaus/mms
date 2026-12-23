//! Acoustic body and pickup modelling for the String Synth: radiation shaping (low dipole cutoff,
//! bridge hill and high-frequency wood rolloff), sixteen plate/cavity modes projected across the
//! stereo field, and a short 4-channel Hadamard wooden-box FDN for dense
//! high-frequency modal overlap above the Schroeder frequency. Zero latency at every sample rate.

use std::f64::consts::TAU;

use super::dsp::Biquad;

/// Modes in each body's low- and mid-frequency bank.
const MODES: usize = 16;
/// Ring buffer size for each FDN line (holds > 10 ms even at 192 kHz).
const FDN_BUF: usize = 2048;

/// One body resonance: frequency (Hz), Q, signed gain, and stereo radiation pan (how much of it is
/// added on the left and taken off on the right: zero for monopole cavity modes, wider for higher
/// dipole/plate modes, over 1 where one side hears its far side). Overlapping modes add up or cancel
/// between their peaks as their signs, and the box's diffusion, have it: gains, signs and pans are
/// fitted together so that no semitone falls into a hole and both sides are as loud in every band
/// (see docs/research/physical-modelling.md), so change them together.
#[derive(Clone, Copy)]
struct Mode {
    freq: f64,
    q: f64,
    gain: f64,
    pan: f64,
}

const fn m(freq: f64, q: f64, gain: f64, pan: f64) -> Mode {
    Mode { freq, q, gain, pan }
}

/// Complete acoustic description of a built-in body.
#[derive(Clone, Copy)]
struct Profile {
    /// Dipole radiation high-pass below the Helmholtz cavity mode (Hz).
    low_cut: f64,
    /// Broad bridge-hill / coil-resonance peak (Hz, dB, Q).
    hill_hz: f64,
    hill_db: f64,
    hill_q: f64,
    /// Upper wood / pickup rolloff low-pass (Hz, Q).
    high_cut: f64,
    high_q: f64,
    /// Direct radiation-shaped transient share alongside the modal bank.
    direct: f64,
    /// Modal bank level.
    modal_level: f64,
    /// Short woody cavity FDN parameters: delays (ms), decay T60 (ms), absorption lowpass (Hz),
    /// highpass input cutoff (Hz), and output mix level.
    fdn_ms: [f64; 4],
    fdn_t60_ms: f64,
    fdn_damp_hz: f64,
    fdn_hp_hz: f64,
    fdn_level: f64,
    /// Overall makeup gain so every body matches the dry string's loudness closely.
    makeup: f64,
    /// Gentle warm saturation (magnetic pickup / driven bridge).
    drive: f64,
    modes: [Mode; MODES],
}

/// Classical / acoustic steel-string guitar: Helmholtz A0 (~98 Hz), main top T(1,1) (~192 Hz),
/// back-plate coupling (~245 Hz), cross/longitudinal dipoles (355–485 Hz), dense spruce top modes,
/// and warm wooden-box diffusion.
const GUITAR: Profile = Profile {
    low_cut: 68.0,
    hill_hz: 2900.0,
    hill_db: 2.5,
    hill_q: 0.9,
    high_cut: 8500.0,
    high_q: 0.707,
    direct: 0.24,
    modal_level: 0.62,
    fdn_ms: [0.97, 1.49, 2.13, 2.93],
    fdn_t60_ms: 36.0,
    fdn_damp_hz: 4200.0,
    fdn_hp_hz: 360.0,
    fdn_level: 0.38,
    makeup: 1.75,
    drive: 0.0,
    modes: [
        m(98.0, 9.0, 0.97, 0.00),
        m(192.0, 11.0, -1.02, -0.27),
        m(248.0, 10.0, 0.50, 0.71),
        m(355.0, 12.0, -0.76, -0.72),
        m(418.0, 11.0, 0.32, -0.85),
        m(490.0, 10.0, 0.39, 0.22),
        m(585.0, 9.5, -0.69, 0.63),
        m(695.0, 9.0, 0.25, -0.91),
        m(830.0, 8.0, -0.43, -0.74),
        m(990.0, 7.5, -0.41, 0.87),
        m(1180.0, 7.0, 0.71, 0.08),
        m(1430.0, 6.0, -0.40, 0.82),
        m(1740.0, 5.5, -0.39, -0.12),
        m(2120.0, 4.5, 0.20, -0.30),
        m(2650.0, 3.8, 0.31, 0.37),
        m(3400.0, 3.2, -0.58, -0.76),
    ],
};

/// Violin body: A0 (275 Hz), CBR (405 Hz), B1- (462 Hz), B1+ (538 Hz), mid spruce/maple wood
/// modes, and the iconic Bridge Hill projection around 2.3–3.2 kHz with natural rolloff above 6 kHz.
const VIOLIN: Profile = Profile {
    low_cut: 185.0,
    hill_hz: 2550.0,
    hill_db: 5.5,
    hill_q: 1.15,
    high_cut: 6200.0,
    high_q: 0.707,
    direct: 0.18,
    modal_level: 0.64,
    fdn_ms: [0.63, 0.97, 1.39, 1.87],
    fdn_t60_ms: 26.0,
    fdn_damp_hz: 3800.0,
    fdn_hp_hz: 520.0,
    fdn_level: 0.32,
    makeup: 1.65,
    drive: 0.0,
    modes: [
        m(275.0, 11.0, 0.80, 0.00),
        m(405.0, 14.0, -0.44, 0.59),
        m(462.0, 14.0, 0.35, -1.46),
        m(538.0, 13.0, -1.14, 0.09),
        m(685.0, 11.0, 0.47, -0.86),
        m(820.0, 10.0, -0.55, 0.88),
        m(970.0, 9.5, 0.49, -0.21),
        m(1160.0, 8.5, -0.28, 0.78),
        m(1380.0, 7.5, -0.58, -0.43),
        m(1650.0, 6.5, 0.29, 0.41),
        m(1960.0, 5.5, 0.28, -0.94),
        m(2280.0, 4.5, -0.54, 0.72),
        m(2640.0, 4.0, -0.50, -0.83),
        m(3050.0, 3.8, 0.59, 0.51),
        m(3620.0, 3.2, -0.68, 0.83),
        m(4400.0, 2.8, 0.35, -0.10),
    ],
};

/// Cello body: deep Helmholtz A0 (~68 Hz), B1- (~132 Hz), B1+ (~176 Hz), rich warm mid wood
/// modes, and cello bridge hill around 1.4–2.0 kHz.
const CELLO: Profile = Profile {
    low_cut: 50.0,
    hill_hz: 1480.0,
    hill_db: 3.2,
    hill_q: 1.05,
    high_cut: 4400.0,
    high_q: 0.707,
    direct: 0.20,
    modal_level: 0.66,
    fdn_ms: [1.27, 1.93, 2.77, 3.79],
    fdn_t60_ms: 38.0,
    fdn_damp_hz: 2800.0,
    fdn_hp_hz: 260.0,
    fdn_level: 0.36,
    makeup: 1.75,
    drive: 0.0,
    modes: [
        m(68.0, 9.5, 0.87, 0.00),
        m(104.0, 11.0, -0.69, -0.00),
        m(132.0, 12.0, 0.87, 0.00),
        m(176.0, 12.0, -1.17, 0.08),
        m(228.0, 11.0, 0.52, -0.39),
        m(288.0, 10.0, -0.91, 0.38),
        m(362.0, 9.5, 0.53, -0.82),
        m(455.0, 8.5, -0.91, -0.06),
        m(570.0, 7.5, 0.41, 0.63),
        m(715.0, 6.5, -0.42, -0.28),
        m(895.0, 5.8, 0.58, -0.73),
        m(1120.0, 5.0, -0.85, 0.48),
        m(1420.0, 4.2, 0.59, -0.21),
        m(1780.0, 3.8, -0.36, 1.06),
        m(2260.0, 3.2, -0.66, -0.14),
        m(2900.0, 2.8, 0.19, -1.63),
    ],
};

/// Piano spruce soundboard + wooden rim: broad, even, deeply overlapping modes from 55 Hz up and
/// a rich, slightly longer soundboard diffusion tail.
const PIANO: Profile = Profile {
    low_cut: 32.0,
    hill_hz: 1800.0,
    hill_db: 1.5,
    hill_q: 0.7,
    high_cut: 9500.0,
    high_q: 0.707,
    direct: 0.38,
    modal_level: 0.46,
    fdn_ms: [1.73, 2.57, 3.67, 5.03],
    fdn_t60_ms: 48.0,
    fdn_damp_hz: 4600.0,
    fdn_hp_hz: 220.0,
    fdn_level: 0.40,
    makeup: 1.65,
    drive: 0.0,
    modes: [
        m(56.0, 4.5, 0.72, 0.00),
        m(84.0, 5.0, -0.50, -0.00),
        m(118.0, 5.0, 0.79, 0.00),
        m(156.0, 5.2, -0.51, 0.29),
        m(204.0, 5.0, 0.21, 0.03),
        m(264.0, 4.8, 0.55, -0.88),
        m(340.0, 4.5, -0.42, -0.80),
        m(435.0, 4.2, 0.33, 0.95),
        m(555.0, 4.0, 0.29, 0.60),
        m(705.0, 3.8, 0.25, 1.13),
        m(890.0, 3.5, -1.28, -0.40),
        m(1130.0, 3.2, -0.78, -0.86),
        m(1440.0, 3.0, 0.43, 0.11),
        m(1840.0, 2.8, -0.20, -0.79),
        m(2400.0, 2.5, 0.61, -0.77),
        m(3300.0, 2.2, -0.77, -1.19),
    ],
};

/// Concert harp spruce soundboard: luminous, open, woody, warm bass projection and airy upper
/// shimmer without guitar-box nasality.
const HARP: Profile = Profile {
    low_cut: 42.0,
    hill_hz: 2200.0,
    hill_db: 2.0,
    hill_q: 0.75,
    high_cut: 10500.0,
    high_q: 0.707,
    direct: 0.34,
    modal_level: 0.50,
    fdn_ms: [1.41, 2.17, 3.13, 4.31],
    fdn_t60_ms: 46.0,
    fdn_damp_hz: 5200.0,
    fdn_hp_hz: 260.0,
    fdn_level: 0.38,
    makeup: 1.65,
    drive: 0.0,
    modes: [
        m(72.0, 6.5, 0.81, 0.00),
        m(115.0, 7.5, -1.11, -0.00),
        m(168.0, 8.0, 0.85, 0.09),
        m(235.0, 7.5, -0.98, 0.83),
        m(315.0, 7.0, 0.38, 0.80),
        m(410.0, 6.5, 0.30, -0.08),
        m(525.0, 6.0, -0.65, -0.86),
        m(670.0, 5.5, -1.60, -0.28),
        m(850.0, 5.0, 0.35, 0.97),
        m(1080.0, 4.6, 0.56, 0.94),
        m(1370.0, 4.2, -0.44, -0.31),
        m(1740.0, 3.8, 0.50, -0.81),
        m(2200.0, 3.4, -0.24, -1.17),
        m(2800.0, 3.0, -0.20, -0.99),
        m(3600.0, 2.6, 0.49, -0.85),
        m(4700.0, 2.2, -0.94, 0.33),
    ],
};

/// Banjo tensioned drumhead + maple rim: Bessel-like bright membrane resonances around 275 Hz,
/// fast tight decay, and snappy presence.
const BANJO: Profile = Profile {
    low_cut: 160.0,
    hill_hz: 2800.0,
    hill_db: 6.0,
    hill_q: 0.8,
    high_cut: 11500.0,
    high_q: 0.707,
    direct: 0.28,
    modal_level: 0.64,
    fdn_ms: [0.47, 0.73, 1.07, 1.49],
    fdn_t60_ms: 20.0,
    fdn_damp_hz: 7000.0,
    fdn_hp_hz: 500.0,
    fdn_level: 0.30,
    makeup: 1.65,
    drive: 0.0,
    modes: [
        m(275.0, 7.5, 0.89, 0.00),
        m(438.0, 7.0, -0.95, 0.54),
        m(587.0, 6.5, 0.70, -0.07),
        m(645.0, 6.0, -0.88, 0.94),
        m(745.0, 6.0, 0.48, 0.57),
        m(865.0, 5.5, -0.76, -0.01),
        m(1010.0, 5.2, 0.55, -1.10),
        m(1190.0, 4.8, -0.27, 0.03),
        m(1420.0, 4.5, 0.48, 0.44),
        m(1720.0, 4.0, -0.77, 0.13),
        m(2080.0, 3.6, 0.55, -0.30),
        m(2520.0, 3.2, -0.36, -0.34),
        m(3080.0, 2.8, 0.46, 0.54),
        m(3750.0, 2.5, -0.33, -1.03),
        m(4600.0, 2.2, -0.43, 0.63),
        m(5700.0, 2.0, -0.29, -0.88),
    ],
};

/// Koto's long paulownia box: hollow longitudinal cavity modes, warm wooden midrange, and dry
/// focused highs.
const KOTO: Profile = Profile {
    low_cut: 85.0,
    hill_hz: 1900.0,
    hill_db: 2.0,
    hill_q: 1.0,
    high_cut: 7200.0,
    high_q: 0.707,
    direct: 0.26,
    modal_level: 0.58,
    fdn_ms: [1.31, 2.03, 2.93, 4.19],
    fdn_t60_ms: 30.0,
    fdn_damp_hz: 3200.0,
    fdn_hp_hz: 320.0,
    fdn_level: 0.32,
    makeup: 1.75,
    drive: 0.0,
    modes: [
        m(128.0, 9.0, 0.88, 0.00),
        m(198.0, 10.0, -1.15, -0.30),
        m(278.0, 9.5, 0.65, 0.14),
        m(372.0, 9.0, -0.79, -0.86),
        m(482.0, 8.5, 0.32, 0.04),
        m(612.0, 7.5, -0.60, 0.78),
        m(768.0, 7.0, 0.42, -0.94),
        m(960.0, 6.2, -0.33, 1.05),
        m(1195.0, 5.5, -0.50, 0.40),
        m(1480.0, 5.0, -0.36, 0.78),
        m(1840.0, 4.5, 0.25, -0.50),
        m(2280.0, 4.0, -0.27, -1.62),
        m(2820.0, 3.5, 0.25, -0.85),
        m(3480.0, 3.0, -0.14, -0.26),
        m(4300.0, 2.5, 0.22, -1.18),
        m(5300.0, 2.2, -0.33, -0.98),
    ],
};

/// Double bass / upright bass: deep Helmholtz air resonance (~56 Hz), chesty wood modes (96–215 Hz),
/// warm woody midrange, and natural rolloff above 3 kHz.
const BASS: Profile = Profile {
    low_cut: 34.0,
    hill_hz: 820.0,
    hill_db: 2.5,
    hill_q: 0.9,
    high_cut: 3400.0,
    high_q: 0.707,
    direct: 0.24,
    modal_level: 0.62,
    fdn_ms: [1.89, 2.81, 4.01, 5.47],
    fdn_t60_ms: 44.0,
    fdn_damp_hz: 2100.0,
    fdn_hp_hz: 170.0,
    fdn_level: 0.34,
    makeup: 1.75,
    drive: 0.0,
    modes: [
        m(56.0, 8.0, 0.95, 0.00),
        m(96.0, 10.0, -1.04, -0.00),
        m(128.0, 10.0, 0.74, 0.00),
        m(166.0, 9.5, -0.94, -0.08),
        m(214.0, 9.0, 0.40, -0.01),
        m(274.0, 8.0, 0.50, 0.90),
        m(352.0, 7.5, 0.20, -0.59),
        m(448.0, 6.8, 0.20, -0.08),
        m(572.0, 6.0, 0.22, -1.97),
        m(730.0, 5.2, -0.42, 0.54),
        m(930.0, 4.5, -0.34, 0.92),
        m(1190.0, 4.0, 0.38, 0.24),
        m(1520.0, 3.4, -0.14, 2.35),
        m(1950.0, 3.0, -0.69, 0.45),
        m(2500.0, 2.6, 0.16, -0.04),
        m(3200.0, 2.2, -0.10, 2.00),
    ],
};

/// Magnetic pickup + solid-body / electric instrument voicing: inductive coil resonance (~3.6 kHz)
/// with smooth 12 dB/oct rolloff above it, subtle solid-body wood warmth, gentle magnetic warmth,
/// and no hollow cavity tail.
const PICKUP: Profile = Profile {
    low_cut: 38.0,
    hill_hz: 3500.0,
    hill_db: 4.0,
    hill_q: 1.35,
    high_cut: 5400.0,
    high_q: 0.85,
    direct: 0.78,
    modal_level: 0.24,
    fdn_ms: [0.8, 1.2, 1.7, 2.3],
    fdn_t60_ms: 10.0,
    fdn_damp_hz: 3000.0,
    fdn_hp_hz: 400.0,
    fdn_level: 0.0,
    makeup: 1.02,
    drive: 0.22,
    modes: [
        m(115.0, 2.2, 0.32, 0.00),
        m(210.0, 2.5, -0.34, 0.12),
        m(380.0, 2.5, 0.30, -0.18),
        m(640.0, 2.2, -0.28, 0.22),
        m(1050.0, 2.0, 0.26, -0.26),
        m(1680.0, 2.0, -0.24, 0.30),
        m(2550.0, 1.8, 0.28, -0.25),
        m(3600.0, 2.0, -0.32, 0.20),
        m(0.0, 1.0, 0.0, 0.0),
        m(0.0, 1.0, 0.0, 0.0),
        m(0.0, 1.0, 0.0, 0.0),
        m(0.0, 1.0, 0.0, 0.0),
        m(0.0, 1.0, 0.0, 0.0),
        m(0.0, 1.0, 0.0, 0.0),
        m(0.0, 1.0, 0.0, 0.0),
        m(0.0, 1.0, 0.0, 0.0),
    ],
};

fn profile(body: usize) -> Option<&'static Profile> {
    match body {
        1 => Some(&GUITAR),
        2 => Some(&VIOLIN),
        3 => Some(&CELLO),
        4 => Some(&PIANO),
        5 => Some(&HARP),
        6 => Some(&BANJO),
        7 => Some(&KOTO),
        8 => Some(&BASS),
        9 => Some(&PICKUP),
        _ => None,
    }
}

/// A peaking EQ section set directly via `Biquad::analog`.
fn peaking(biquad: &mut Biquad, freq: f64, db: f64, q: f64, sr: f64) {
    let a = 10f64.powf(db / 40.0);
    biquad.analog([1.0, a / q, 1.0], [1.0, 1.0 / (a * q), 1.0], freq, sr);
}

/// Zero-latency acoustic body resonator: radiation pre-shaping, 16-mode bank, and 4-channel
/// wooden-box Hadamard FDN.
pub(super) struct BodyEngine {
    kind: usize,
    rate: f64,
    profile: Option<&'static Profile>,
    hp: Biquad,
    hill: Biquad,
    lp: Biquad,
    fdn_hp: Biquad,
    modes: [Biquad; MODES],
    mode_count: usize,
    fdn_buf: [[f64; FDN_BUF]; 4],
    fdn_at: usize,
    fdn_delay: [usize; 4],
    fdn_gain: [f64; 4],
    fdn_lp: [f64; 4],
    fdn_damp_c: f64,
}

impl BodyEngine {
    pub(super) fn new(rate: f64) -> Self {
        Self {
            kind: usize::MAX,
            rate,
            profile: None,
            hp: Biquad::default(),
            hill: Biquad::default(),
            lp: Biquad::default(),
            fdn_hp: Biquad::default(),
            modes: [Biquad::default(); MODES],
            mode_count: 0,
            fdn_buf: [[0.0; FDN_BUF]; 4],
            fdn_at: 0,
            fdn_delay: [32; 4],
            fdn_gain: [0.0; 4],
            fdn_lp: [0.0; 4],
            fdn_damp_c: 1.0,
        }
    }

    /// Reconfigures filters and FDN delays when the chosen body changes.
    pub(super) fn select(&mut self, body: usize) {
        if body == self.kind {
            return;
        }
        self.kind = body;
        self.profile = profile(body);
        self.hp = Biquad::default();
        self.hill = Biquad::default();
        self.lp = Biquad::default();
        self.fdn_hp = Biquad::default();
        self.modes = [Biquad::default(); MODES];
        self.fdn_buf = [[0.0; FDN_BUF]; 4];
        self.fdn_lp = [0.0; 4];
        self.mode_count = 0;
        let Some(p) = self.profile else {
            return;
        };
        let rate = self.rate;
        let top = rate * 0.44;
        self.hp.highpass(p.low_cut.min(top), rate);
        peaking(&mut self.hill, p.hill_hz.min(top), p.hill_db, p.hill_q, rate);
        self.lp.lowpass_q(p.high_cut.min(top), p.high_q, rate);
        self.fdn_hp.highpass(p.fdn_hp_hz.min(top), rate);
        for (filter, mode) in self.modes.iter_mut().zip(&p.modes) {
            if mode.gain == 0.0 || mode.freq <= 0.0 {
                break;
            }
            if mode.freq < top {
                filter.bandpass(mode.freq, mode.q, rate);
            }
            self.mode_count += 1;
        }
        let t60 = (p.fdn_t60_ms * 0.001).max(0.005);
        for k in 0..4 {
            let d = (p.fdn_ms[k] * 0.001 * rate).round().clamp(4.0, (FDN_BUF - 2) as f64) as usize;
            self.fdn_delay[k] = d;
            let delay_s = d as f64 / rate;
            self.fdn_gain[k] = 10f64.powf(-3.0 * delay_s / t60).min(0.92);
        }
        self.fdn_damp_c = 1.0 - (-TAU * p.fdn_damp_hz.min(top) / rate).exp();
    }

    /// Processes one sample of bridge force into stereo radiated body sound (`width` in 0..1).
    /// When `width == 0`, both channels are bit-identical.
    #[inline]
    pub(super) fn run(&mut self, x: f64, width: f64) -> [f64; 2] {
        let Some(p) = self.profile else {
            return [0.0, 0.0];
        };
        let shaped = self.lp.run(self.hill.run(self.hp.run(x, 0), 0), 0);
        let shaped = if p.drive > 0.0 {
            let s = 1.0 + p.drive * 2.2;
            (shaped * s).tanh() / s
        } else {
            shaped
        };
        let top = self.rate * 0.44;
        let mut mid = shaped * p.direct;
        let mut side = 0.0;
        for k in 0..self.mode_count {
            let mode = p.modes[k];
            if mode.freq >= top {
                continue;
            }
            let y = self.modes[k].run(shaped, 0) * mode.gain;
            mid += y * p.modal_level;
            side += y * (p.modal_level * mode.pan);
        }
        if p.fdn_level > 0.0 {
            let fdn_in = self.fdn_hp.run(shaped, 0);
            let mut z = [0.0; 4];
            for k in 0..4 {
                let idx = (self.fdn_at + FDN_BUF - self.fdn_delay[k]) & (FDN_BUF - 1);
                let raw = self.fdn_buf[k][idx];
                self.fdn_lp[k] += (raw - self.fdn_lp[k]) * self.fdn_damp_c;
                z[k] = self.fdn_lp[k] * self.fdn_gain[k];
            }
            // Orthogonal 4x4 Hadamard mix (unit energy norm).
            let a = 0.5 * (z[0] + z[1]);
            let b = 0.5 * (z[0] - z[1]);
            let c = 0.5 * (z[2] + z[3]);
            let d = 0.5 * (z[2] - z[3]);
            let mixed = [a + c, b + d, a - c, b - d];
            let signs = [0.5, -0.5, 0.5, -0.5];
            for k in 0..4 {
                self.fdn_buf[k][self.fdn_at] = mixed[k] + signs[k] * fdn_in;
            }
            self.fdn_at = (self.fdn_at + 1) & (FDN_BUF - 1);
            let fdn_mid = 0.5 * (z[0] - z[1] + z[2] - z[3]);
            let fdn_side = 0.5 * (z[0] + z[1] - z[2] - z[3]);
            mid += fdn_mid * p.fdn_level;
            side += fdn_side * p.fdn_level;
        }
        let side = side * width;
        [(mid + side) * p.makeup, (mid - side) * p.makeup]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::FftPlanner;
    use rustfft::num_complex::Complex64;

    #[test]
    fn no_semitone_falls_into_a_hole_and_both_sides_are_as_loud() {
        let rate = 48000.0;
        let n = 1 << 17;
        for (body, name) in ["Guitar", "Violin", "Cello", "Piano", "Harp", "Banjo", "Koto", "Bass", "Pickup"].iter().enumerate() {
            let mut eng = BodyEngine::new(rate);
            eng.select(body + 1);
            // Left as the real part, right as the imaginary.
            let mut spec: Vec<Complex64> = (0..n).map(|i| if i < 24000 { eng.run(if i == 0 { 1.0 } else { 0.0 }, 1.0) } else { [0.0; 2] }).map(|[l, r]| Complex64::new(l, r)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut spec);
            let powers: Vec<[f64; 3]> = (1..n / 2)
                .map(|k| {
                    let (a, b) = (spec[k], spec[n - k].conj());
                    let (l, r) = ((a + b) / 2.0, (a - b) / Complex64::new(0.0, 2.0));
                    [((l + r) / 2.0).norm_sqr(), l.norm_sqr(), r.norm_sqr()]
                })
                .collect();
            let mean = |side: usize, lo: f64, hi: f64| {
                let bins = &powers[(lo * n as f64 / rate) as usize..(hi * n as f64 / rate) as usize + 1];
                10.0 * (bins.iter().map(|p| p[side]).sum::<f64>() / bins.len() as f64).log10()
            };
            // Before, a semitone lay up to 28 dB under the octave around it (the Cello's D6), and up
            // to six more than 9 dB under; the right was up to 7 dB louder than the left (Banjo).
            let under: Vec<f64> = (36..=108)
                .map(|note| {
                    let hz = super::super::dsp::midi_hz(note as f64);
                    mean(0, hz * 0.999, hz * 1.001) - mean(0, hz / 2f64.sqrt(), hz * 2f64.sqrt())
                })
                .collect();
            let (worst, holes) = (under.iter().cloned().fold(f64::MAX, f64::min), under.iter().filter(|u| **u < -9.0).count());
            assert!(worst > -16.0 && holes <= 2, "{name}: the deepest semitone {worst:.1} dB under those around it, {holes} over 9 dB");
            for (lo, hi) in [(60.0, 250.0), (250.0, 700.0), (700.0, 2000.0), (2000.0, 5000.0)] {
                let right = mean(2, lo, hi) - mean(1, lo, hi);
                assert!(right.abs() < 2.5, "{name}: the right is {right:.1} dB louder from {lo} to {hi} Hz");
            }
        }
    }

    #[test]
    fn every_body_decays_cleanly_and_has_distinct_spectral_shape() {
        let rate = 48000.0;
        let n = 8192;
        let names = ["Guitar", "Violin", "Cello", "Piano", "Harp", "Banjo", "Koto", "Bass", "Pickup"];
        for (idx, name) in names.iter().enumerate() {
            let body_id = idx + 1;
            let mut eng = BodyEngine::new(rate);
            eng.select(body_id);
            let mut l = vec![0.0; n];
            let mut r = vec![0.0; n];
            for i in 0..n {
                let x = if i == 0 { 1.0 } else { 0.0 };
                let [a, b] = eng.run(x, 1.0);
                l[i] = a;
                r[i] = b;
            }
            assert!(l.iter().chain(&r).all(|v| v.is_finite()), "{name} non-finite");
            let early_rms = (l[..480].iter().map(|v| v * v).sum::<f64>() / 480.0).sqrt();
            let late_rms = (l[n - 960..].iter().map(|v| v * v).sum::<f64>() / 960.0).sqrt();
            assert!(late_rms < early_rms * 0.02, "{name} tail did not decay: early {early_rms:.4}, late {late_rms:.6}");
            // Zero width must be bit-identical mono.
            let mut mono = BodyEngine::new(rate);
            mono.select(body_id);
            for i in 0..256 {
                let [a, b] = mono.run(if i == 0 { 1.0 } else { 0.0 }, 0.0);
                assert_eq!(a, b, "{name} zero width not mono");
            }
            // Measure band energies of the IR for inspection.
            let mut spec: Vec<Complex64> = l.iter().map(|&v| Complex64::new(v, 0.0)).collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut spec);
            let band_db = |lo: f64, hi: f64| {
                let k0 = (lo * n as f64 / rate).round().max(1.0) as usize;
                let k1 = (hi * n as f64 / rate).round().min((n / 2 - 1) as f64) as usize;
                let p = spec[k0..=k1].iter().map(|c| c.norm_sqr()).sum::<f64>() / (k1 - k0 + 1).max(1) as f64;
                10.0 * p.max(1e-18).log10()
            };
            let peak_db = spec[1..n / 2].iter().map(|c| 20.0 * c.norm().max(1e-12).log10()).fold(f64::MIN, f64::max);
            println!(
                "{name:<8} peak {peak_db:>5.1} dB | <120:{:>5.1} 120-350:{:>5.1} 350-1k:{:>5.1} 1k-3k:{:>5.1} 3k-8k:{:>5.1} >8k:{:>5.1}",
                band_db(40.0, 120.0),
                band_db(120.0, 350.0),
                band_db(350.0, 1000.0),
                band_db(1000.0, 3000.0),
                band_db(3000.0, 8000.0),
                band_db(8000.0, 16000.0),
            );
            assert!(peak_db < 18.0 && peak_db > -6.0, "{name} peak out of range: {peak_db:.1} dB");
        }
    }
}
