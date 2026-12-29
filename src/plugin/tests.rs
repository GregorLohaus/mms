use std::sync::Arc;

use super::{PluginHost, PluginInfo, scan};
use crate::audio::dsp::{Block, Context, NoteOn, PluginProcessor, SLICE};
use crate::model::{PluginFormat, Project, Uid};

const SR: f32 = 48000.0;

/// The installed plugin called `name`, in a file called so too: no others are loaded, which may be many
/// and not made for being loaded by several tests at once.
fn find(format: PluginFormat, name: &str) -> Option<PluginInfo> {
    scan::bundles()
        .into_iter()
        .filter(|(f, p)| *f == format && p.file_name().is_some_and(|file| file.to_string_lossy().contains(name)))
        .filter_map(|(f, p)| scan::scan_in_process(f, &p).ok())
        .flatten()
        .find(|i| i.name.contains(name))
}

fn render(processor: &mut dyn PluginProcessor, values: &[f32], seconds: f32, note: Option<u8>) -> f32 {
    let mut peak = 0f32;
    let mut frame = 0u64;
    let beats_per_sample = 120.0 / 60.0 / SR as f64;
    let mut block = Block::default();
    for i in 0..(seconds * SR / SLICE as f32) as usize {
        let ctx = Context {
            sample_rate: SR,
            beat: frame as f64 * beats_per_sample,
            position: frame as f64 * beats_per_sample,
            beats_per_sample,
            len: SLICE,
            tempo: 120.0,
            playing: true,
            frame,
            scale: 0,
            swing: Default::default(),
            oversample: 4,
            behind: 0.0,
        };
        let notes: Vec<NoteOn> = match note {
            Some(pitch) if i == 0 => vec![NoteOn { pitch, velocity: 0.9, beat: 0.0, end: 1.0, channel: 0 }],
            _ => Vec::new(),
        };
        block.clear();
        processor.process(&ctx, &notes, values, &mut block, None);
        for s in 0..SLICE {
            assert!(block.l[s].is_finite() && block.r[s].is_finite());
            peak = peak.max(block.l[s].abs()).max(block.r[s].abs());
        }
        frame += SLICE as u64;
    }
    peak
}

fn exercise(format: PluginFormat) {
    let Some(info) = find(format, "Odin") else {
        eprintln!("skipping: no Odin2 {format:?} plugin installed");
        return;
    };
    assert!(info.instrument, "{info:?}");
    let mut host = PluginHost::new(Arc::new(|| {}));
    let device = host.create_device(Uid(10), &info).expect("instantiate");
    assert!(device.params.len() > 10, "only {} params", device.params.len());
    let values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
    let mut processor = host.processor(&device, SR).expect("activate");
    let silent = render(processor.as_mut(), &values, 0.2, None);
    let loud = render(processor.as_mut(), &values, 1.0, Some(60));
    assert!(silent < 0.01, "{format:?} idle peak {silent}");
    assert!(loud > 0.01, "{format:?} note peak {loud}");

    let mut project = Project::empty();
    project.add_track("Synth");
    project.tracks[0].devices.push(device);
    let saved = host.with_states(&project);
    let state = saved.tracks[0].devices[0].plugin.as_ref().unwrap().state.clone();
    assert!(state.as_ref().is_some_and(|s| !s.is_empty()), "{format:?} produced no state");
    drop(processor);

    let mut fresh = PluginHost::new(Arc::new(|| {}));
    let restored = fresh.processor(&saved.tracks[0].devices[0], SR);
    assert!(restored.is_some(), "{format:?} failed to restore from state");
}

#[test]
fn odin2_clap_and_vst3() {
    exercise(PluginFormat::Clap);
    exercise(PluginFormat::Vst3);
}

/// A `.vstpreset` of Odin2's puts it into what it was as that was written.
#[test]
fn odin2_takes_a_preset_file() {
    let Some(info) = find(PluginFormat::Vst3, "Odin") else {
        eprintln!("skipping: no Odin2 VST3 plugin installed");
        return;
    };
    let mut host = PluginHost::new(Arc::new(|| {}));
    let device = host.create_device(Uid(12), &info).expect("instantiate");
    let values = |host: &mut PluginHost| host.rescan_params(device.id).unwrap().iter().map(|p| p.value).collect::<Vec<_>>();
    let state = host.state(device.id).unwrap();
    let was = values(&mut host);
    let parts = |state: &[u8]| {
        let len = u64::from_le_bytes(state[..8].try_into().unwrap()) as usize;
        (state[8..8 + len].to_vec(), state[16 + len..].to_vec())
    };
    let (component, controller) = parts(&state);
    let file = std::env::temp_dir().join(format!("mms-odin-{}.vstpreset", std::process::id()));
    std::fs::write(&file, super::vst3_host::tests::preset_file(&info.id, &[(b"Comp", &component), (b"Cont", &controller)])).unwrap();
    let state = super::offered::state_in(PluginFormat::Vst3, &info.id, &file).unwrap();
    std::fs::remove_file(&file).unwrap();
    // Changed through what it plays, as the project does it.
    let turned: Vec<f32> = device.params.iter().enumerate().map(|(i, p)| if i == 5 { 1.0 - p.value } else { p.value }).collect();
    let mut processor = host.processor(&device, SR).expect("activate");
    render(processor.as_mut(), &was.iter().map(|v| *v as f32).collect::<Vec<_>>(), 0.1, None);
    render(processor.as_mut(), &turned, 0.1, None);
    let changed = host.state(device.id).unwrap();
    let before = host.load_state(device.id, &state).unwrap();
    assert_eq!(before, changed);
    assert_ne!(changed, state);
    for (is, was) in values(&mut host).iter().zip(&was) {
        assert!((is - was).abs() < 1e-4, "{is} was {was}");
    }
}

#[test]
#[ignore]
fn odin2_editor_with_param_changes() {
    for format in [PluginFormat::Clap, PluginFormat::Vst3] {
        let Some(info) = find(format, "Odin") else { continue };
        let mut host = PluginHost::new(Arc::new(|| {}));
        let device = host.create_device(Uid(20), &info).expect("instantiate");
        let mut values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let mut processor = host.processor(&device, SR).expect("activate");
        host.open_editor(Uid(20), "test").expect("editor");
        let (tx, rx) = std::sync::mpsc::channel::<Vec<f32>>();
        let audio = std::thread::spawn(move || {
            let mut current = rx.recv().unwrap();
            let mut peak = 0f32;
            for _ in 0..60 {
                while let Ok(v) = rx.try_recv() {
                    current = v;
                }
                peak = peak.max(render(processor.as_mut(), &current, 0.05, Some(60)));
            }
            processor.stop();
            peak
        });
        tx.send(values.clone()).unwrap();
        let start = std::time::Instant::now();
        let mut step = 0;
        while start.elapsed() < std::time::Duration::from_secs(3) {
            let (_events, _) = host.idle();
            values[0] = device.params[0].denormalize((step % 100) as f32 / 100.0);
            tx.send(values.clone()).ok();
            step += 1;
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let peak = audio.join().expect("audio thread panicked");
        host.close_editor(Uid(20));
        assert!(peak > 0.0, "{format:?}");
        eprintln!("{format:?} ok, peak {peak}");
    }
}

#[test]
#[ignore]
fn odin2_teardown_like_app() {
    for format in [PluginFormat::Clap, PluginFormat::Vst3] {
        let Some(info) = find(format, "Odin") else { continue };
        let mut host = PluginHost::new(Arc::new(|| {}));
        let device = host.create_device(Uid(30), &info).expect("instantiate");
        let values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let processor = host.processor(&device, SR).expect("activate");
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let audio = std::thread::spawn(move || {
            let mut p = processor;
            render(p.as_mut(), &values, 0.3, Some(60));
            wait.recv().unwrap();
            p.stop();
            p
        });
        host.retain(&Project::empty(), &[]);
        go.send(()).unwrap();
        let processor = audio.join().unwrap();
        drop(processor);
        eprintln!("{format:?} torn down");
        let again = host.create_device(Uid(31), &info).expect("reinstantiate");
        let p = host.processor(&again, SR).expect("reactivate");
        drop(p);
        host.retain(&Project::empty(), &[]);
        eprintln!("{format:?} recreated and torn down");
    }
}

#[test]
#[ignore]
fn odin2_both_formats_alive_then_torn_down() {
    let (Some(clap), Some(vst3)) = (find(PluginFormat::Clap, "Odin"), find(PluginFormat::Vst3, "Odin")) else { return };
    let mut host = PluginHost::new(Arc::new(|| {}));
    let a = host.create_device(Uid(40), &clap).expect("clap");
    let b = host.create_device(Uid(41), &vst3).expect("vst3");
    let va: Vec<f32> = a.params.iter().map(|p| p.denormalize(p.value)).collect();
    let vb: Vec<f32> = b.params.iter().map(|p| p.denormalize(p.value)).collect();
    let pa = host.processor(&a, SR).expect("clap activate");
    let pb = host.processor(&b, SR).expect("vst3 activate");
    let (pa, pb) = std::thread::spawn(move || {
        let (mut pa, mut pb) = (pa, pb);
        for _ in 0..10 {
            render(pa.as_mut(), &va, 0.05, Some(60));
            render(pb.as_mut(), &vb, 0.05, Some(60));
        }
        pa.stop();
        pb.stop();
        (pa, pb)
    })
    .join()
    .unwrap();
    let saved = {
        let mut project = Project::empty();
        project.add_track("t");
        project.tracks[0].devices.push(a.clone());
        project.tracks[0].devices.push(b.clone());
        host.with_states(&project)
    };
    host.retain(&Project::empty(), &[]);
    eprintln!("instances removed");
    drop(pa);
    eprintln!("clap processor dropped");
    drop(pb);
    eprintln!("vst3 processor dropped");
    let pa = host.processor(&saved.tracks[0].devices[0], SR).expect("clap restore");
    let pb = host.processor(&saved.tracks[0].devices[1], SR).expect("vst3 restore");
    drop((pa, pb));
    eprintln!("restored");
}

#[test]
#[ignore]
fn odin2_state_survives_remove_and_undo() {
    for format in [PluginFormat::Clap, PluginFormat::Vst3] {
        let Some(info) = find(format, "Odin") else { continue };
        let mut host = PluginHost::new(Arc::new(|| {}));
        let mut device = host.create_device(Uid(50), &info).expect("instantiate");
        let index = 3;
        let target = 0.37;
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let mut values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let processor = host.processor(&device, SR).expect("activate");
        let original = values.clone();
        values[index] = device.params[index].denormalize(target);
        let audio = std::thread::spawn(move || {
            let mut p = processor;
            render(p.as_mut(), &original, 0.01, None);
            render(p.as_mut(), &values, 0.05, None);
            wait.recv().unwrap();
            p.stop();
            p
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        device.params[index].value = target;
        let mut project = Project::empty();
        project.add_track("t");
        host.retain(&project, &[]);
        go.send(()).unwrap();
        drop(audio.join().unwrap());
        let restored = host.processor(&device, SR).expect("reinstantiate from graveyard");
        let value = host.rescan_params(Uid(50)).unwrap()[index].value as f32;
        let normalized = device.params[index].normalize(value);
        assert!((normalized - target).abs() < 0.01, "{format:?} graveyard restore gave {normalized}");
        drop(restored);

        let mut fresh = PluginHost::new(Arc::new(|| {}));
        let values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
        let mut processor = fresh.processor(&device, SR).expect("fresh instance");
        render(processor.as_mut(), &values, 0.05, None);
        processor.stop();
        drop(processor);
        let value = fresh.rescan_params(Uid(50)).unwrap()[index].value as f32;
        let normalized = device.params[index].normalize(value);
        assert!((normalized - target).abs() < 0.01, "{format:?} initial push gave {normalized}");
        eprintln!("{format:?} ok");
    }
}

fn render_events(processor: &mut dyn PluginProcessor, values: &[f32], seconds: f32, notes: &[NoteOn], playing: bool) -> f32 {
    let mut peak = 0f32;
    let mut block = Block::default();
    for i in 0..(seconds * SR / SLICE as f32) as usize {
        let ctx = Context { sample_rate: SR, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing, frame: (i * SLICE) as u64, scale: 0, swing: Default::default(), oversample: 4, behind: 0.0 };
        block.clear();
        processor.process(&ctx, if i == 0 { notes } else { &[] }, values, &mut block, None);
        for s in 0..SLICE {
            peak = peak.max(block.l[s].abs()).max(block.r[s].abs());
        }
    }
    peak
}

fn live_notes(format: PluginFormat) {
    let Some(info) = find(format, "Odin") else {
        eprintln!("skipping: no Odin2 {format:?} plugin installed");
        return;
    };
    let mut host = PluginHost::new(Arc::new(|| {}));
    let device = host.create_device(Uid(50), &info).expect("instantiate");
    let values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
    let mut processor = host.processor(&device, SR).expect("activate");
    let held = render_events(processor.as_mut(), &values, 2.0, &[NoteOn::held(57, 0.9)], false);
    assert!(held > 0.01, "{format:?} held note {held}");
    let sustained = render_events(processor.as_mut(), &values, 0.3, &[], false);
    assert!(sustained > 0.01, "{format:?} keeps holding while stopped {sustained}");
    processor.midi([0xE0, 0, 96]);
    processor.midi([0xB0, 1, 100]);
    render_events(processor.as_mut(), &values, 0.1, &[], false);
    render_events(processor.as_mut(), &values, 3.0, &[NoteOn::off(57)], false);
    let after = render_events(processor.as_mut(), &values, 0.3, &[], false);
    assert!(after < held * 0.05, "{format:?} released note still at {after}");
}

#[test]
#[ignore]
fn odin2_plays_live_notes_until_note_off() {
    live_notes(PluginFormat::Clap);
    live_notes(PluginFormat::Vst3);
}

#[test]
fn plugins_run_where_their_track_and_settings_put_them() {
    use super::{Process, places};
    use crate::model::{Device, DeviceKind, PluginRef};
    let plugin = |id: u64, plugin_id: &str| Device {
        samples: Vec::new(),
        sidechain: None,
        inputs: Vec::new(),
        extras: Vec::new(),
        modulators: Vec::new(),
        cycle: None,
        tuning: None,
        pattern: None,
        kit: None,
        sampler: None,
        script: None,
        branch: None,
            stands_in_for: None,
            spare: Default::default(),
            preset: None,
            folded: false,
            modulators_folded: false,
        id: Uid(id),
        name: plugin_id.into(),
        kind: DeviceKind::Instrument,
        enabled: true,
        params: Vec::new(),
        plugin: Some(PluginRef { format: PluginFormat::Clap, id: plugin_id.into(), path: "/x".into(), state: None }),
    };
    let mut project = Project::empty();
    let a = project.add_track("A");
    let b = project.add_track("B");
    project.track_mut(a).unwrap().devices = vec![plugin(100, "synth"), plugin(101, "crashy")];
    project.track_mut(b).unwrap().devices = vec![plugin(102, "synth")];
    project.track_mut(b).unwrap().own_process = true;

    let shared = places(&project, &[]);
    if cfg!(not(unix)) {
        // Only there can a plugin have a process of its own as yet: elsewhere such a project still plays.
        let placed = places(&project, &["clap:crashy".to_string()]);
        assert!(placed.len() == 3 && placed.values().all(|p| *p == Process::Shared), "{placed:?}");
        return;
    }
    assert_eq!(shared[&Uid(100)], Process::Shared, "plugins run in mms unless told otherwise");
    let placed = places(&project, &["clap:crashy".to_string()]);
    assert_eq!(placed[&Uid(101)], Process::Own(Uid(101)), "an isolated plugin gets a process of its own");
    assert_eq!(placed[&Uid(100)], Process::Shared);
    assert_eq!(placed[&Uid(102)], Process::Track(b), "a track in its own process takes all its plugins there");
}

/// A plugin that says its latency changed, as Serum 2 does when a preset is loaded in its editor.
struct Relatching {
    latency: Arc<std::sync::atomic::AtomicU32>,
    asks: Arc<std::sync::Mutex<Vec<super::PluginEvent>>>,
    activations: Arc<std::sync::atomic::AtomicUsize>,
}

struct Quiet;

impl PluginProcessor for Quiet {
    fn process(&mut self, _ctx: &Context, _notes: &[NoteOn], _params: &[f32], _buf: &mut Block, _key: Option<&Block>) {}
    fn release_all(&mut self) {}
    fn stop(&mut self) {}
}

impl super::Instance for Relatching {
    fn params(&mut self) -> Vec<super::ParamInfo> {
        Vec::new()
    }
    fn processor(&mut self, _sample_rate: f32, _param_ids: Vec<u32>, _send_initial: bool) -> Option<Box<dyn PluginProcessor>> {
        self.activations.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(Box::new(Quiet))
    }
    fn save_state(&mut self) -> Option<Vec<u8>> {
        Some(Vec::new())
    }
    fn load_state(&mut self, _data: &[u8]) -> bool {
        true
    }
    fn has_editor(&mut self) -> bool {
        true
    }
    fn open_editor(&mut self, _desktop: &super::Desktop, _title: &str) -> Result<super::Editor, String> {
        Err("no windows in tests".into())
    }
    fn close_editor(&mut self) {}
    fn editor_resized(&mut self, _width: u32, _height: u32) -> Option<(u32, u32)> {
        None
    }
    fn take_resize(&mut self) -> Option<(u32, u32)> {
        None
    }
    fn idle(&mut self, events: &mut Vec<super::PluginEvent>) -> Option<std::time::Duration> {
        events.append(&mut self.asks.lock().unwrap());
        None
    }
    fn set_param(&mut self, _id: u32, _plain: f64) {}
    fn latency(&mut self) -> u32 {
        self.latency.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[test]
fn a_latency_change_restarts_the_plugin_where_it_is_with_its_editor_open() {
    use std::sync::atomic::Ordering::SeqCst;
    let latency = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let asks = Arc::new(std::sync::Mutex::new(Vec::new()));
    let activations = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let id = Uid(50);
    let mut host = PluginHost::new(Arc::new(|| {}));
    let instance = Relatching { latency: latency.clone(), asks: asks.clone(), activations: activations.clone() };
    let plugin = crate::model::PluginRef { format: PluginFormat::Vst3, id: "relatching".into(), path: "/nowhere".into(), state: None };
    host.insert(id, super::Process::Shared, &plugin, Box::new(instance));
    let mut device = crate::model::Device::create("EQ", id).unwrap();
    device.params.clear();
    device.plugin = Some(plugin);
    let playing = host.processor(&device, SR).expect("activate");
    assert_eq!((activations.load(SeqCst), host.latency(id)), (1, 0));
    host.slots.get_mut(&id).unwrap().editor = Some(super::Editor { window: 0, resizable: false });

    // A preset with another latency is loaded in the plugin's editor.
    latency.store(64, SeqCst);
    asks.lock().unwrap().push(super::PluginEvent::Restart);
    let (_, wait) = host.idle();
    assert!(host.editor_open(id), "the editor closed for the restart");
    assert!(host.take_reloads().is_empty(), "the plugin was loaded again rather than restarted");
    assert_eq!(host.restarting().collect::<Vec<_>>(), [id]);
    assert!(wait.is_some_and(|w| w <= super::RESTART_POLL), "{wait:?}");

    // While the engine still plays its processor, it isn't activated again under it.
    assert!(host.processor(&device, SR).is_none());
    assert_eq!(activations.load(SeqCst), 1);

    // Once the engine has let go of it, it is, with its new latency, the same instance in the same window.
    drop(playing);
    let playing = host.processor(&device, SR).expect("activate again");
    assert_eq!((activations.load(SeqCst), host.latency(id)), (2, 64));
    assert_eq!(host.restarting().count(), 0);
    assert!(host.editor_open(id));

    // Saying so again with the latency it was activated with changes nothing.
    asks.lock().unwrap().push(super::PluginEvent::Restart);
    host.idle();
    assert_eq!((host.restarting().count(), host.deferred.len()), (0, 0));

    // The next preset, right after, has yet another: it restarts too, once its turn has come.
    latency.store(128, SeqCst);
    asks.lock().unwrap().push(super::PluginEvent::Restart);
    host.idle();
    assert_eq!(host.restarting().count(), 0);
    assert!(host.deferred.contains_key(&id));
    *host.deferred.get_mut(&id).unwrap() = std::time::Instant::now();
    host.idle();
    assert_eq!(host.restarting().collect::<Vec<_>>(), [id]);
    drop(playing);
    let _playing = host.processor(&device, SR).expect("activate again");
    assert_eq!((activations.load(SeqCst), host.latency(id)), (3, 128));
    assert!(host.editor_open(id));
}

/// Audio Units, on those of Apple's that every Mac has.
#[cfg(target_os = "macos")]
mod audio_units {
    use super::*;
    use crate::model::{Device, DeviceKind, PluginRef};
    use crate::plugin::{PluginEvent, installed, offered};

    fn unit(id: &str) -> PluginInfo {
        scan::audio_units().into_iter().find(|p| p.id == id).unwrap_or_else(|| panic!("no {id}"))
    }

    fn loaded(id: u64, unit_id: &str) -> (PluginHost, Device) {
        let mut host = PluginHost::new(Arc::new(|| {}));
        let device = host.create_device(Uid(id), &unit(unit_id)).expect("instantiate");
        (host, device)
    }

    fn values(device: &Device) -> Vec<f32> {
        device.params.iter().map(|p| p.denormalize(p.value)).collect()
    }

    /// How loud a sine at half of full scale comes out, once the unit has settled.
    fn through(processor: &mut dyn PluginProcessor, values: &[f32], hz: f32) -> f32 {
        let mut peak = 0f32;
        for i in 0..200 {
            let ctx = Context { sample_rate: SR, beat: 0.0, position: 0.0, beats_per_sample: 0.0, len: SLICE, tempo: 120.0, playing: false, frame: (i * SLICE) as u64, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
            let mut block = Block::default();
            for s in 0..SLICE {
                let x = 0.5 * (std::f32::consts::TAU * hz * (i * SLICE + s) as f32 / SR).sin();
                (block.l[s], block.r[s]) = (x, x);
            }
            processor.process(&ctx, &[], values, &mut block, None);
            if i >= 100 {
                peak = block.l[..SLICE].iter().chain(&block.r[..SLICE]).fold(peak, |p, x| p.max(x.abs()));
            }
        }
        peak
    }

    #[test]
    fn the_system_lists_them() {
        let dls = unit("aumu dls  appl");
        assert_eq!((dls.name.as_str(), dls.vendor.as_str(), dls.instrument), ("DLSMusicDevice", "Apple", true));
        assert_eq!(dls.path.as_os_str(), "", "a unit is in no file mms knows of");
        assert_eq!(unit("aufx lpas appl").kind(), DeviceKind::AudioFx);
        assert!(scan::audio_units().iter().all(|p| ["aumu", "aufx", "aumf"].contains(&&p.id[..4])));
    }

    #[test]
    fn a_note_on_a_synth_sounds() {
        let (mut host, device) = loaded(60, "aumu dls  appl");
        let values = values(&device);
        let mut processor = host.processor(&device, SR).expect("activate");
        assert!(render(processor.as_mut(), &values, 0.2, None) < 1e-4);
        assert!(render(processor.as_mut(), &values, 0.5, Some(60)) > 0.01);
        let after = render(processor.as_mut(), &values, 3.0, None);
        assert!(render(processor.as_mut(), &values, 0.2, None) < after * 0.1, "the note went on");
        // A live one lasts until its key is let go of.
        let held = render_events(processor.as_mut(), &values, 0.5, &[NoteOn::held(60, 0.9)], false);
        assert!(held > 0.01, "{held}");
        render_events(processor.as_mut(), &values, 2.0, &[NoteOn::off(60)], false);
        assert!(render_events(processor.as_mut(), &values, 0.2, &[], false) < held * 0.1);
    }

    #[test]
    fn an_effect_changes_what_reaches_it_as_its_parameters_say() {
        let (mut host, device) = loaded(61, "aufx lpas appl");
        let cutoff = device.params.iter().position(|p| p.name.to_lowercase().contains("cutoff")).unwrap_or_else(|| panic!("{:?}", device.params));
        let mut processor = host.processor(&device, SR).expect("activate");
        let mut values = values(&device);
        values[cutoff] = 15000.0;
        let open = through(processor.as_mut(), &values, 3000.0);
        assert!((0.4..0.6).contains(&open), "{open}");
        values[cutoff] = 200.0;
        let shut = through(processor.as_mut(), &values, 3000.0);
        assert!(shut < 0.05, "{shut}");
        // What the processor set isn't told back as the unit's own doing.
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!host.idle().0.iter().any(|(_, e)| matches!(e, PluginEvent::Value { .. })));
    }

    #[test]
    fn its_state_comes_back() {
        let (mut host, mut device) = loaded(62, "aufx lpas appl");
        let id = device.params[0].id;
        host.slots.get_mut(&device.id).unwrap().instance.set_param(id, 1234.0);
        let state = host.state(device.id).expect("state");
        device.plugin.as_mut().unwrap().state = Some(state.into());
        drop(host);
        let mut fresh = PluginHost::new(Arc::new(|| {}));
        fresh.processor(&device, SR).expect("activate");
        let value = fresh.rescan_params(device.id).unwrap()[0].value;
        assert!((value - 1234.0).abs() < 1.0, "{value}");
        assert!(!fresh.slots.get_mut(&device.id).unwrap().instance.load_state(b"not a property list"));
    }

    #[test]
    fn its_factory_presets_are_told_and_loaded() {
        let (mut host, device) = loaded(68, "aufx dist appl");
        let plugin = device.plugin.as_ref().unwrap();
        let (offers, _) = offered::of(plugin.format, &plugin.id);
        let lofi = offers.iter().find(|o| o.name.contains("Lo-Fi")).unwrap_or_else(|| panic!("{offers:?}"));
        let was: Vec<f64> = host.rescan_params(device.id).unwrap().iter().map(|p| p.value).collect();
        let now = |host: &mut PluginHost| host.rescan_params(device.id).unwrap().iter().map(|p| p.value).collect::<Vec<_>>();
        let before = host.load_offered(device.id, &lofi.origin).unwrap();
        assert_ne!(now(&mut host), was);
        host.load_state(device.id, &before).unwrap();
        assert_eq!(now(&mut host), was, "the state it was in brings it back");
        // While it plays, too.
        let mut processor = host.processor(&device, SR).expect("activate");
        through(processor.as_mut(), &values(&device), 440.0);
        host.load_offered(device.id, &lofi.origin).unwrap();
        assert_ne!(now(&mut host), was);
        assert!(host.load_offered(device.id, &offered::Origin::Factory(9999)).is_err());
        assert_ne!(now(&mut host), was, "one that isn't there leaves it as it is");
    }

    /// What is picked in its own window, which goes past the host, is told: by the unit, or by how much
    /// of it moves.
    #[test]
    fn a_preset_it_goes_to_by_itself_is_told() {
        let (mut host, device) = loaded(71, "aufx dist appl");
        let id = device.id;
        let mut project = Project::empty();
        project.add_track("Fx");
        project.tracks[0].devices.push(device);
        host.push_params(&project, 0.0);
        let start = host.state(id).unwrap();
        // What it says within a while of `act`, in whichever turns it does.
        let told = |host: &mut PluginHost, project: &mut Project, act: &mut dyn FnMut(&mut dyn super::super::Instance)| {
            std::thread::sleep(std::time::Duration::from_millis(150));
            host.idle();
            host.stand_still(id);
            act(&mut *host.slots.get_mut(&id).unwrap().instance);
            let mut said = Vec::new();
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(20));
                host.slots.get_mut(&id).unwrap().next_idle = std::time::Instant::now();
                said.extend(host.idle().0.into_iter().filter_map(|(_, e)| if let PluginEvent::Preset(p) = e { Some(p) } else { None }));
            }
            // The project goes along, as mms has it do.
            crate::plugin::follow(&mut project.tracks[0].devices[0], &host.rescan_params(id).unwrap());
            host.push_params(project, 0.0);
            said
        };
        assert_eq!(told(&mut host, &mut project, &mut |unit| unit.load_offered(&offered::Origin::Factory(3)).unwrap()), [Some(offered::Origin::Factory(3))]);
        assert_eq!(told(&mut host, &mut project, &mut |unit| assert!(unit.load_state(&start))), [None]);
        let one = project.tracks[0].devices[0].params[2].clone();
        assert_eq!(told(&mut host, &mut project, &mut |unit| unit.set_param(one.id, one.max as f64)), []);
        // Its state set by mms, nothing is.
        host.push_params(&project, 0.0);
        host.load_offered(id, &offered::Origin::Factory(5)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(!host.idle().0.iter().any(|(_, e)| matches!(e, PluginEvent::Preset(_))));
    }

    /// An `.aupreset` is a unit's state in a file, which says whose it is.
    #[test]
    fn preset_files_are_found_and_are_states() {
        let (mut host, device) = loaded(69, "aufx lpas appl");
        let id = device.params[0].id;
        host.slots.get_mut(&device.id).unwrap().instance.set_param(id, 432.0);
        let state = host.state(device.id).unwrap();
        let other = { let (mut host, device) = loaded(70, "aufx hpas appl"); host.state(device.id).unwrap() };
        let dir = std::env::temp_dir().join(format!("mms-aupresets-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Apple/AULowpass/Dark")).unwrap();
        std::fs::write(dir.join("Apple/AULowpass/Dark/Cellar.aupreset"), &state).unwrap();
        std::fs::write(dir.join("Apple/AULowpass/Theirs.aupreset"), other).unwrap();
        std::fs::write(dir.join("Apple/AULowpass/Broken.aupreset"), b"nothing").unwrap();
        let found = offered::in_files(PluginFormat::Au, "aufx lpas appl", std::slice::from_ref(&dir));
        assert_eq!(found.iter().map(|o| (o.group.as_str(), o.name.as_str())).collect::<Vec<_>>(), [("Dark", "Cellar")]);
        let offered::Origin::File(path) = &found[0].origin else { panic!() };
        host.slots.get_mut(&device.id).unwrap().instance.set_param(id, 5000.0);
        host.load_state(device.id, &offered::state_in(PluginFormat::Au, "aufx lpas appl", path).unwrap()).unwrap();
        let value = host.rescan_params(device.id).unwrap()[0].value;
        assert!((value - 432.0).abs() < 1.0, "{value}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_late_unit_says_how_late() {
        let (mut host, device) = loaded(63, "aufx lmtr appl");
        host.processor(&device, SR).expect("activate");
        let latency = host.latency(device.id);
        assert!((1..SR as u32 / 10).contains(&latency), "{latency}");
    }

    #[test]
    fn one_not_on_this_computer_says_so() {
        let mut host = PluginHost::new(Arc::new(|| {}));
        let mut device = Device::create("EQ", Uid(64)).unwrap();
        let plugin = PluginRef { format: PluginFormat::Au, id: "aumu none none".into(), path: Default::default(), state: None };
        assert!(!installed(&plugin) && installed(&PluginRef { id: "aumu dls  appl".into(), ..plugin.clone() }));
        device.plugin = Some(plugin);
        assert!(host.processor(&device, SR).is_none());
        assert!(host.errors[&device.id].contains("not installed on this computer"), "{}", host.errors[&device.id]);
    }

    /// Every one of Apple's can be made, played and let go of.
    #[test]
    #[ignore]
    fn all_of_apples_run() {
        for info in scan::audio_units().iter().filter(|p| p.vendor == "Apple") {
            let mut host = PluginHost::new(Arc::new(|| {}));
            let started = std::time::Instant::now();
            let Ok(device) = host.create_device(Uid(65), info) else {
                eprintln!("{}: didn't load", info.name);
                continue;
            };
            let values = values(&device);
            match host.processor(&device, SR) {
                Some(mut p) => {
                    let peak = render(p.as_mut(), &values, 0.3, Some(60));
                    eprintln!("{} ({}): {} params, latency {}, peak {peak:.3}, through {:.3}, {:?}", info.name, info.id, values.len(), host.latency(device.id), through(p.as_mut(), &values, 440.0), started.elapsed());
                }
                None => eprintln!("{}: {:?}", info.name, host.errors.values()),
            }
        }
    }

    #[test]
    fn serum_2() {
        let find = |id: &str| scan::audio_units().into_iter().find(|p| p.id == id);
        let (Some(synth), Some(effect)) = (find("aumu Xf2X XFER"), find("aumf Xf2Y XFER")) else {
            eprintln!("skipping: no Serum 2 Audio Units installed");
            return;
        };
        let mut host = PluginHost::new(Arc::new(|| {}));
        let started = std::time::Instant::now();
        let device = host.create_device(Uid(66), &synth).expect("Serum 2");
        eprintln!("Serum 2: {} parameters, loaded in {:?}", device.params.len(), started.elapsed());
        assert!(device.params.len() > 100);
        let before = values(&device);
        let mut processor = host.processor(&device, SR).expect("activate");
        assert!(render(processor.as_mut(), &before, 0.2, None) < 0.01);
        assert!(render(processor.as_mut(), &before, 0.5, Some(60)) > 0.01);
        let volume = device.params.iter().position(|p| p.name == "Main Vol").unwrap_or_else(|| panic!("{:?}", device.params.iter().map(|p| &p.name).take(40).collect::<Vec<_>>()));
        let mut silent = before.clone();
        silent[volume] = device.params[volume].min;
        render(processor.as_mut(), &silent, 1.0, None);
        assert!(render(processor.as_mut(), &silent, 0.5, Some(60)) < 0.001, "its volume does nothing");
        drop(processor);
        let mut project = Project::empty();
        project.add_track("Synth");
        project.tracks[0].devices.push(device);
        let saved = host.with_states(&project).tracks[0].devices[0].clone();
        let mut fresh = PluginHost::new(Arc::new(|| {}));
        fresh.processor(&saved, SR).expect("restore");
        let back = fresh.rescan_params(saved.id).unwrap()[volume].value as f32;
        assert!((back - silent[volume]).abs() < 1e-3, "{back}");

        let device = host.create_device(Uid(67), &effect).expect("Serum 2 FX");
        assert_eq!(device.kind, DeviceKind::AudioFx);
        let mut processor = host.processor(&device, SR).expect("activate");
        assert!(through(processor.as_mut(), &values(&device), 440.0) > 0.1);
    }
}

/// What the plugins installed here play when they rest, beside what the same play that never do, and how much of the
/// processor either takes with nothing to play. Those that move by themselves are never the same twice.
#[test]
fn installed_plugins_rest_and_sound_as_ever() {
    let mut tried: Vec<PluginInfo> = [(PluginFormat::Clap, "Odin"), (PluginFormat::Vst3, "Odin"), (PluginFormat::Vst3, "Serum")].into_iter().filter_map(|(format, name)| find(format, name)).collect();
    #[cfg(target_os = "macos")]
    tried.extend(scan::audio_units().into_iter().filter(|p| ["aumu Xf2X XFER", "aumu dls  appl"].contains(&p.id.as_str())));
    for info in tried {
        let mut host = PluginHost::new(Arc::new(|| {}));
        let mut played = Vec::new();
        for (uid, rests) in [(70, false), (71, false), (72, true)] {
            let device = host.create_device(Uid(uid), &info).expect("instantiate");
            let values: Vec<f32> = device.params.iter().map(|p| p.denormalize(p.value)).collect();
            let ids = device.params.iter().map(|p| p.id).collect();
            let mut processor = if rests { host.processor(&device, SR) } else { host.slots.get_mut(&device.id).unwrap().instance.processor(SR, ids, false) }.expect("activate");
            let (mut frame, mut out) = (0, Vec::new());
            let mut play = |seconds: f32, note: Option<u8>| {
                let started = std::time::Instant::now();
                let slices = (seconds * SR / SLICE as f32) as usize;
                for i in 0..slices {
                    let beat = frame as f64 * 2.0 / SR as f64;
                    let ctx = Context { sample_rate: SR, beat, position: beat, beats_per_sample: 2.0 / SR as f64, len: SLICE, tempo: 120.0, playing: true, frame, scale: 0, swing: Default::default(), oversample: 1, behind: 0.0 };
                    let notes: Vec<NoteOn> = note.filter(|_| i == 0).map(|pitch| NoteOn { pitch, velocity: 0.9, beat, end: beat + 1.0, channel: 0 }).into_iter().collect();
                    let mut block = Block::default();
                    processor.process(&ctx, &notes, &values, &mut block, None);
                    out.extend_from_slice(&block.l);
                    frame += SLICE as u64;
                }
                started.elapsed().as_secs_f64() / seconds as f64 * 100.0
            };
            play(3.0, Some(60));
            play(20.0, None);
            let share = play(20.0, None);
            play(3.0, Some(48));
            played.push((share, out));
        }
        let level = |x: &[f32]| 10.0 * (x.iter().map(|x| x * x).sum::<f32>() / x.len() as f32).max(1e-12).log10();
        let last = played[0].1.len() - (3.0 * SR) as usize;
        let apart = |a: &[f32], b: &[f32]| match a == b {
            true => "the same".to_string(),
            false => format!("{:.0} dB apart", level(&a.iter().zip(b).map(|(a, b)| a - b).collect::<Vec<_>>()) - level(a)),
        };
        let [(always, a), (_, b), (rested, c)] = &played[..] else { unreachable!() };
        let (a, b, c) = (&a[last..], &b[last..], &c[last..]);
        println!("{} {:?}: {always:.3}% of a processor with nothing to play, {rested:.3}% resting; the next note {}, two that never rest {}; {:.1} and {:.1} dB loud", info.name, info.format, apart(a, c), apart(a, b), level(a), level(c));
        assert!(level(a) > -80.0 && (level(a) - level(c)).abs() < 1.5f32.max((level(a) - level(b)).abs() * 2.0), "it doesn't sound as ever");
        assert!(rested < always, "{rested} {always}");
    }
}

/// AppKit goes on asking the windows a plugin has closed, whose classes are in its library.
#[cfg(target_os = "macos")]
#[test]
#[ignore]
fn odin2_library_stays_once_loaded() {
    use std::os::unix::ffi::OsStrExt;
    for format in [PluginFormat::Clap, PluginFormat::Vst3] {
        let Some(info) = find(format, "Odin") else { continue };
        let mut host = PluginHost::new(Arc::new(|| {}));
        host.create_device(Uid(50), &info).expect("instantiate");
        host.unload_all();
        let binary = std::path::Path::new(&info.path).join("Contents/MacOS/Odin2");
        let binary = std::ffi::CString::new(binary.as_os_str().as_bytes()).unwrap();
        let there = unsafe { libc::dlopen(binary.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD) };
        assert!(!there.is_null(), "{format:?} library was unloaded");
    }
}

#[test]
fn a_struck_note_keeps_the_longer_end_and_a_channel_has_all_its_pitches() {
    let mut tracker = super::NoteTracker::default();
    let note = |pitch, beat, end, channel| NoteOn { pitch, velocity: 0.8, beat, end, channel };
    let said = std::cell::RefCell::new(Vec::new());
    let mut slice = |beat: f64, notes: &[NoteOn]| {
        let off = |p: u8, _: u8| said.borrow_mut().push((false, p));
        tracker.offs(beat, off);
        tracker.ons(notes, off, |p, _, _| said.borrow_mut().push((true, p)));
        (said.take(), tracker.pitches_on(3).collect::<Vec<_>>())
    };
    // Two chords that share a note, the second over before the first is.
    assert_eq!(slice(0.0, &[note(60, 0.0, 4.0, 3), note(64, 0.0, 4.0, 3), note(67, 0.0, 4.0, 3)]).1, [60, 64, 67]);
    assert_eq!(slice(1.0, &[note(64, 1.0, 2.0, 2)]), (vec![(false, 64), (true, 64)], vec![60, 67]));
    assert_eq!(slice(3.0, &[]), (vec![], vec![60, 67]));
    assert_eq!(slice(4.0, &[]), (vec![(false, 60), (false, 64), (false, 67)], vec![]));
}

/// Prints what the plugins on this computer offer: `cargo test what_plugins_offer -- --ignored --nocapture`.
#[test]
#[ignore]
fn what_plugins_offer() {
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut infos: Vec<PluginInfo> = scan::bundles().into_iter().filter_map(|(f, p)| scan::scan_in_process(f, &p).ok()).flatten().collect();
    #[cfg(target_os = "macos")]
    infos.extend(super::au_host::list());
    for info in infos {
        if info.format == PluginFormat::Ofx {
            continue;
        }
        let mut host = PluginHost::new(Arc::new(|| {}));
        let offers = match host.create_device(Uid(1), &info) {
            Ok(_) => host.slots.get_mut(&Uid(1)).unwrap().instance.offers(),
            Err(e) => {
                println!("{:?} {}: {e}", info.format, info.name);
                continue;
            }
        };
        let found = if info.format == PluginFormat::Clap { super::clap_host::presets(&info.path, &info.id).unwrap() } else { Vec::new() };
        println!("{:?} {} ({}): tells {}, found {}", info.format, info.name, info.id, offers.len(), found.len());
        for o in offers.iter().chain(&found).take(12) {
            println!("    [{}] {} {:?} {:?}", o.group, o.name, o.about, o.origin);
        }
    }
}
