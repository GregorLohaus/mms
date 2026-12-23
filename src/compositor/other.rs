//! Another track's picture in an effect of a track: what a Mask is made of, and what moves a
//! Displace's pixels. A device chooses the track as a plugin's inputs are chosen, and whoever has
//! the tracks' pictures, the preview and the export, gives them to its effect
//! (`look::give_mattes`).

use std::sync::Arc;

use eframe::egui_wgpu::wgpu;

use super::passes::{Depth, Frame};
use super::{Camera, Compositor, Effect, Layer};
use crate::model::{Device, Uid};

/// Another track's picture, for an effect to take in.
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub track: Uid,
    /// What that track shows; none where it shows nothing.
    pub matte: Option<Arc<Matte>>,
}

/// A track's picture with all its own effects, on a clear canvas of this size.
#[derive(Clone, Debug, PartialEq)]
pub struct Matte {
    pub layers: Vec<Layer>,
    pub canvas: [u32; 2],
}

impl Other {
    /// The track chosen for `device`, its picture still to be given.
    pub fn of(device: &Device) -> Option<Self> {
        device.inputs.iter().find_map(|i| i.source).map(|track| Self { track, matte: None })
    }

    fn canvas(&self) -> [u32; 2] {
        self.matte.as_ref().map_or([1, 1], |m| m.canvas)
    }

    /// The layers of its picture that can be seen.
    pub fn layers(&self) -> impl Iterator<Item = &Layer> {
        self.matte.iter().flat_map(|m| &m.layers).filter(|l| l.shows())
    }

    /// How much of its canvas a picture `aspect` times as wide as high covers.
    pub fn covered(&self, aspect: f32) -> [f32; 2] {
        let [w, h] = self.canvas().map(|v| v as f32);
        covered(aspect, w / h)
    }
}

/// How much of a canvas a picture covers at rest, across and down, by how wide each is.
pub fn covered(picture: f32, canvas: f32) -> [f32; 2] {
    [(picture / canvas).min(1.0), (canvas / picture).min(1.0)]
}

impl Effect {
    /// The other track's picture it takes in.
    pub fn other(&self) -> Option<&Other> {
        match self {
            Effect::Mask(mask) => mask.other(),
            Effect::Displace(displace) => displace.other(),
            _ => None,
        }
    }

    pub fn other_mut(&mut self) -> Option<&mut Other> {
        match self {
            Effect::Mask(mask) => mask.other_mut(),
            Effect::Displace(displace) => displace.other_mut(),
            _ => None,
        }
    }
}

impl Compositor {
    /// Another track's picture on its canvas, premultiplied.
    pub(super) fn other(&self, encoder: &mut wgpu::CommandEncoder, other: &Other, camera: &Camera) -> Frame {
        let canvas = other.canvas();
        let frame = self.passes.frame(canvas, Depth::Picture);
        let layers: Vec<&Layer> = other.layers().collect();
        self.draw_layers(encoder, &self.raster_pipeline, &layers, canvas, camera, &frame.view, wgpu::Color::TRANSPARENT);
        frame
    }
}
