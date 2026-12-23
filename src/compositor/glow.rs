//! The Glow: what is bright in a picture shines out over what is around it.

use eframe::egui::ecolor::linear_from_gamma;
use eframe::egui_wgpu::wgpu;

use super::passes::{Depth, Fragment, Passes};
use super::Picture;
use crate::model::glow;

/// The Glow device. Threshold, knee, intensity, saturation, tint and stretch are fractions, 1 for
/// 100%.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glow {
    /// How bright the picture has to be to glow, in its own values.
    pub threshold: f32,
    /// How softly it starts to: how much of what is under the threshold bends into it.
    pub knee: f32,
    /// How far it reaches, in pixels of a 1080-line picture: nine tenths of it fall within.
    pub radius: f32,
    pub intensity: f32,
    pub saturation: f32,
    /// How much of the glow takes the tint's hue instead of its own colours.
    pub tint: f32,
    /// The tint's hue in degrees, red at 0.
    pub hue: f32,
    /// How far it is drawn out into a streak.
    pub stretch: f32,
    /// The way the streak runs in degrees, level at 0 and turning clockwise.
    pub angle: f32,
    pub blend: Blend,
    /// Shows the glow without the picture.
    pub alone: bool,
}

/// How a glow is laid over its picture, both as light. Behind it, it shows only where the picture is
/// see-through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Add,
    Screen,
    Lighten,
    Behind,
}

impl Blend {
    const ALL: [Blend; 4] = [Blend::Add, Blend::Screen, Blend::Lighten, Blend::Behind];
}

impl Glow {
    /// As a Glow device with these parameters has it, by their places in `model::glow`.
    pub fn new(value: impl Fn(usize) -> f32) -> Self {
        Self {
            threshold: value(glow::THRESHOLD) / 100.0,
            knee: value(glow::KNEE) / 100.0,
            radius: value(glow::RADIUS),
            intensity: value(glow::INTENSITY) / 100.0,
            saturation: value(glow::SATURATION) / 100.0,
            tint: value(glow::TINT) / 100.0,
            hue: value(glow::TINT_HUE),
            stretch: value(glow::STRETCH) / 100.0,
            angle: value(glow::ANGLE),
            blend: Blend::ALL[(value(glow::BLEND).round() as usize).min(Blend::ALL.len() - 1)],
            alone: value(glow::VIEW) >= 0.5,
        }
    }

    /// Whether it does anything to a picture.
    pub fn shows(&self) -> bool {
        self.intensity > 0.0 || self.alone
    }

    /// How far it reaches along its stretch and across it, in pixels of a 1080-line picture: at full
    /// stretch four times as far one way and an eighth as far the other.
    pub fn reach(&self) -> [f32; 2] {
        [self.radius * 4f32.powf(self.stretch), self.radius * 8f32.powf(-self.stretch)]
    }

    /// How far it has to be stretched to reach `across` pixels across.
    pub fn stretched(&self, across: f32) -> f32 {
        ((self.radius / across.max(1e-3)).ln() / 8f32.ln()).clamp(0.0, 1.0)
    }

    /// How much of a value of the picture glows, both 0..1 (as the shader has it).
    pub fn over(&self, value: f32) -> f32 {
        self.past(value) / self.past(1.0).max(1e-3)
    }

    /// How far a value is past the threshold, bent through the knee.
    fn past(&self, value: f32) -> f32 {
        let knee = self.threshold * self.knee;
        let bent = (value - self.threshold + knee).clamp(0.0, 2.0 * knee);
        (bent * bent / (4.0 * knee + 1e-5)).max(value - self.threshold)
    }

    /// The tint at its fullest, as the picture's own values.
    pub fn tint_color(&self) -> [f32; 3] {
        [0.0, 120.0, 240.0].map(|at| {
            let away = (self.hue - at + 180.0).rem_euclid(360.0) - 180.0;
            (2.0 - away.abs() / 60.0).clamp(0.0, 1.0)
        })
    }
}

/// The Glow's passes.
pub(super) struct Shader {
    light: Fragment,
    squeeze: Fragment,
    lay: Fragment,
}

impl Shader {
    pub fn new(passes: &Passes) -> Self {
        let shader = passes.shader("glow", include_str!("glow.wgsl"));
        Self { light: passes.fragment(&shader, "fs_light", 2, Depth::Light), squeeze: passes.fragment(&shader, "fs_squeeze", 1, Depth::Light), lay: passes.fragment(&shader, "fs_lay", 3, Depth::Picture) }
    }

    pub fn run(&self, passes: &Passes, encoder: &mut wgpu::CommandEncoder, picture: &Picture, glow: &Glow) -> Picture {
        // The glow is made at half the picture's size.
        let half = picture.size.map(|s| s.div_ceil(2));
        let [w, h] = picture.size.map(|s| s as f32 / 2.0);
        let [along, across] = glow.reach().map(|r| r * picture.size[1] as f32 / 1080.0 / 2.0);
        let longer = along / across;
        let turned = glow.stretch > 1e-3;
        // A thin streak is drawn finer than that, or its middle would be as long as a few texels of
        // it are: what is squeezed has the room, within the size it would have otherwise.
        let finer = if turned { (10.0 / across).clamp(1.0, longer.sqrt().clamp(1.0, 4.0)) } else { 1.0 };
        let (sin, cos) = glow.angle.to_radians().sin_cos();
        // Turned, the picture's corners stand out further. In steps, so that one turning as it plays
        // draws into the same few textures.
        let steps = |s: f32| (s.ceil() as u32).next_multiple_of(64);
        let squeezed = [steps((w * cos.abs() + h * sin.abs()) * finer / longer), steps((w * sin.abs() + h * cos.abs()) * finer)];
        let [r, g, b] = glow.tint_color().map(linear_from_gamma);
        #[rustfmt::skip]
        let numbers = [
            glow.threshold, glow.threshold * glow.knee, glow.past(1.0).max(1e-3).recip(), picture.mix,
            glow.saturation, glow.tint, if picture.premultiplied { 1.0 } else { 0.0 }, 0.0,
            r, g, b, glow.intensity,
            cos, sin, longer / finer, if turned { 1.0 / finer } else { 0.0 },
            w, h, squeezed[0] as f32, squeezed[1] as f32,
            glow.blend as usize as f32, if glow.alone { 1.0 } else { 0.0 }, 0.0, 0.0,
        ];
        let mut light = passes.run(encoder, &self.light, &numbers, &[&picture.a, &picture.b], half);
        if turned {
            light = passes.run(encoder, &self.squeeze, &numbers, &[&light], squeezed);
        }
        let spread = passes.spread(encoder, &light, across * finer);
        picture.made(passes.run(encoder, &self.lay, &numbers, &[&picture.a, &picture.b, &spread], picture.size))
    }
}
