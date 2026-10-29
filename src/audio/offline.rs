use std::collections::HashSet;
use std::sync::Arc;

use super::render::Renderer;
use super::snapshot::{self, Snapshot};
use super::{Command, Meter, Shared};
use crate::media_cache::MediaCache;
use crate::model::Project;
use crate::plugin::{Instance, PluginHost};

pub struct Offline {
    renderer: Renderer,
    _commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Box<Snapshot>>,
    meters: rtrb::Consumer<Meter>,
    /// Frames still to throw away: the mix comes out this late, so the render starts after them.
    skip: usize,
}

impl Offline {
    pub fn new(snapshot: Box<Snapshot>, sample_rate: f32, start: f64) -> Self {
        let shared = Arc::new(Shared::default());
        shared.set_oversample(crate::config::settings().render_oversampling);
        let (mut commands, commands_rx) = rtrb::RingBuffer::new(8);
        let (garbage_tx, garbage) = rtrb::RingBuffer::new(8);
        let (meters_tx, meters) = rtrb::RingBuffer::new(64);
        let renderer = Renderer::new(sample_rate, 2, commands_rx, garbage_tx, meters_tx, shared);
        let skip = snapshot.latency as usize;
        let _ = commands.push(Command::Snapshot(snapshot));
        let _ = commands.push(Command::Seek { beat: start, seq: 1 });
        let _ = commands.push(Command::Play { count_in: 0.0 });
        Self { renderer, _commands: commands, garbage, meters, skip }
    }

    pub fn connect_probes(&mut self, probes: rtrb::Producer<(crate::model::Uid, super::Probe)>) {
        self.renderer.connect_probes(probes);
    }

    pub fn render(&mut self, out: &mut [f32]) {
        if self.skip > 0 {
            let mut early = vec![0.0; std::mem::take(&mut self.skip) * 2];
            self.renderer.process(&mut early);
        }
        self.renderer.process(out);
        while self.garbage.pop().is_ok() {}
        while self.meters.pop().is_ok() {}
    }
}

pub fn prepare(project: &Project, sample_rate: f32, plugins: &mut PluginHost, media: &mut MediaCache) -> (Box<Snapshot>, Vec<Box<dyn Instance>>) {
    plugins.begin_offline();
    let snapshot = snapshot::build(project, false, None, sample_rate, &mut HashSet::new(), Some(plugins), Some(media), &mut HashSet::new());
    (snapshot, plugins.end_offline())
}
