use std::collections::HashSet;
use std::sync::Arc;

use super::ears::{Reported, Reports};
use super::heard::Spool;
use super::render::Renderer;
use super::snapshot::{self, Snapshot};
use super::{Command, Meter, Shared};
use crate::media_cache::MediaCache;
use crate::model::Project;
use crate::plugin::{Apart, Plugins};

pub struct Offline {
    renderer: Renderer,
    _commands: rtrb::Producer<Command>,
    garbage: rtrb::Consumer<Box<Snapshot>>,
    meters: rtrb::Consumer<Meter>,
    /// Frames still to throw away: the mix comes out this late, so the render starts after them.
    skip: usize,
    /// How many frames have been rendered, those thrown away among them.
    frames: u64,
    /// What the Audio modulators and Visualizers hear, when it is wanted (see `keep_heard`).
    heard: Option<Reported>,
}

/// How much is rendered at a time.
const CHUNK: usize = 1024;

impl Offline {
    /// On as many threads as there are, for what the user waits for.
    pub fn new(snapshot: Box<Snapshot>, sample_rate: f32, start: f64) -> Self {
        Self::with(super::crew::Crew::new(None), snapshot, sample_rate, start)
    }

    /// On a few that give way to what plays and draws, for what is worked out on the side.
    pub fn aside(snapshot: Box<Snapshot>, sample_rate: f32, start: f64) -> Self {
        Self::with(super::crew::Crew::aside(), snapshot, sample_rate, start)
    }

    fn with(crew: Option<super::crew::Crew>, snapshot: Box<Snapshot>, sample_rate: f32, start: f64) -> Self {
        let shared = Arc::new(Shared::default());
        shared.set_oversample(crate::config::settings().render_oversampling);
        let (mut commands, commands_rx) = rtrb::RingBuffer::new(8);
        let (garbage_tx, garbage) = rtrb::RingBuffer::new(8);
        let (meters_tx, meters) = rtrb::RingBuffer::new(64);
        let mut renderer = Renderer::new(sample_rate, 2, commands_rx, garbage_tx, meters_tx, shared);
        renderer.share(crew, true);
        let skip = snapshot.latency as usize;
        let _ = commands.push(Command::Snapshot(snapshot));
        let _ = commands.push(Command::Seek { beat: start, seq: 1 });
        let _ = commands.push(Command::Play { count_in: 0.0 });
        Self { renderer, _commands: commands, garbage, meters, skip, frames: 0, heard: None }
    }

    /// Lets out what is louder than full scale as it is, for what is played again before it is heard.
    pub fn unclipped(mut self) -> Self {
        self.renderer.unclipped();
        self
    }

    /// Has what each of the `telling` in the snapshot tells of kept from here on, for `take_heard`.
    pub fn keep_heard(&mut self, telling: usize) {
        // As many slices as a chunk has at most: a loop's end may cut one more.
        let room = telling.max(1) * (CHUNK / super::dsp::SLICE + 2);
        let (reports, reported) = Reports::new(room, room, room);
        self.renderer.connect_heard(reports);
        self.heard = Some(reported);
    }

    /// Sends what the ears hear on, as the running engine does.
    #[cfg(test)]
    pub fn connect_heard(&mut self, reports: Reports) {
        self.renderer.connect_heard(reports);
    }

    /// Renders what comes next with nothing of the start thrown away, as the running engine does.
    #[cfg(test)]
    pub fn play(&mut self, out: &mut [f32]) {
        self.renderer.process(out);
        while self.garbage.pop().is_ok() {}
        while self.meters.pop().is_ok() {}
    }

    pub fn connect_probes(&mut self, probes: rtrb::Producer<(crate::model::Uid, super::Probe)>) {
        self.renderer.connect_probes(probes);
    }

    pub fn render(&mut self, out: &mut [f32]) {
        let _ = self.render_heard::<std::io::Sink>(out, None);
    }

    /// Renders, and writes what was heard meanwhile (after `keep_heard`), marked with how far it goes.
    pub fn render_heard<W: std::io::Write>(&mut self, out: &mut [f32], mut spool: Option<&mut Spool<W>>) -> std::io::Result<()> {
        let mut early = [0.0; CHUNK * 2];
        while self.skip > 0 {
            let n = self.skip.min(CHUNK);
            self.skip -= n;
            self.process(&mut early[..n * 2], &mut spool)?;
        }
        out.chunks_mut(CHUNK * 2).try_for_each(|chunk| self.process(chunk, &mut spool))
    }

    fn process<W: std::io::Write>(&mut self, out: &mut [f32], spool: &mut Option<&mut Spool<W>>) -> std::io::Result<()> {
        self.renderer.process(out);
        self.frames += out.len() as u64 / 2;
        while self.garbage.pop().is_ok() {}
        while self.meters.pop().is_ok() {}
        let (Some(Reported { levels, sounds, shots }), Some(spool)) = (&mut self.heard, spool) else { return Ok(()) };
        while let Ok(level) = levels.pop() {
            spool.level(&level)?;
        }
        while let Ok(sound) = sounds.pop() {
            spool.sound(&sound)?;
        }
        while let Ok(shot) = shots.pop() {
            spool.shot(&shot)?;
        }
        spool.mark(self.frames)
    }
}

/// `project` to be rendered, once its plugins are loaded for it, which this waits for. They go with what it gives
/// beside it.
pub fn prepare(project: &Project, sample_rate: f32, plugins: &mut Plugins, media: &mut MediaCache) -> (Box<Snapshot>, Apart) {
    let mut apart = plugins.apart(project, sample_rate);
    apart.wait();
    (prepare_with(&mut apart, project, sample_rate, plugins, media), apart)
}

/// The same with the plugins in `apart`, which are to be loaded.
pub fn prepare_with(apart: &mut Apart, project: &Project, sample_rate: f32, plugins: &mut Plugins, media: &mut MediaCache) -> Box<Snapshot> {
    plugins.begin_apart(apart);
    let snapshot = snapshot::build(project, false, None, sample_rate, &mut Default::default(), Some(plugins), Some(media), &mut HashSet::new());
    plugins.end_apart(apart);
    snapshot
}
