use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use super::{ParamSpec, Stage, describe, identifiers, render_frame};
use crate::model::Uid;

pub const SUBCOMMAND: &str = "--probe-ofx";

const SIZE: [usize; 2] = [96, 54];

fn pattern() -> Vec<u8> {
    let [w, h] = SIZE;
    (0..w * h)
        .flat_map(|i| {
            let (x, y) = (i % w, i / w);
            [(x * 255 / w) as u8, (y * 255 / h) as u8, if (x / 8 + y / 8) % 2 == 0 { 220 } else { 40 }, 255]
        })
        .collect()
}

fn nudged(p: &ParamSpec) -> f64 {
    if !p.labels.is_empty() {
        return if p.default.round() as usize + 1 < p.labels.len() { p.default.round() + 1.0 } else { 0.0 };
    }
    let span = p.max - p.min;
    let up = p.default + span * 0.3;
    if up <= p.max { up } else { p.default - span * 0.3 }
}

fn difference(a: &[u8], b: &[u8]) -> f64 {
    a.iter().zip(b).map(|(x, y)| (*x as i64 - *y as i64).unsigned_abs()).sum::<u64>() as f64 / a.len().max(1) as f64
}

fn render(path: &Path, id: &str, values: Vec<(u32, f64)>, input: &Arc<Vec<u8>>) -> Result<Vec<u8>, String> {
    let main = describe(path, id).ok().and_then(|d| d.inputs.into_iter().find(|i| i.main).map(|i| i.clip));
    let stage = Stage { device: Uid(77), path: path.to_path_buf(), id: id.to_string(), values, state: None, inputs: Vec::new(), main, extras: Vec::new() };
    render_frame(input.clone(), SIZE, 10.0, 25.0, &[super::Step::Plugin(stage)], Vec::new(), video())
}

fn video() -> Option<PathBuf> {
    std::env::var_os("MMS_PROBE_VIDEO").map(PathBuf::from)
}

fn radial() -> Vec<u8> {
    let [w, h] = SIZE;
    (0..w * h)
        .flat_map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32 - 0.5, (i / w) as f32 / h as f32 - 0.5);
            let v = (255.0 * (1.0 - (x * x + y * y).sqrt() * 2.0).clamp(0.0, 1.0)) as u8;
            [v, 255 - v, v / 2, 255]
        })
        .collect()
}

fn render_connected(path: &Path, id: &str, values: Vec<(u32, f64)>, input: &Arc<Vec<u8>>, clips: &[String]) -> Result<Vec<u8>, String> {
    let picture = Arc::new(radial());
    let inputs: Vec<(String, Uid)> = clips.iter().enumerate().map(|(k, c)| (c.clone(), Uid(1000 + k as u64))).collect();
    let images = inputs.iter().map(|(_, t)| (*t, picture.clone(), SIZE)).collect();
    let main = describe(path, id).ok().and_then(|d| d.inputs.into_iter().find(|i| i.main).map(|i| i.clip));
    let stage = Stage { device: Uid(78), path: path.to_path_buf(), id: id.to_string(), values, state: None, inputs, main, extras: Vec::new() };
    render_frame(input.clone(), SIZE, 10.0, 25.0, &[super::Step::Plugin(stage)], images, video())
}

pub fn run(args: &[String]) -> i32 {
    let Some(bundle) = args.first().map(PathBuf::from) else {
        eprintln!("usage: mms {SUBCOMMAND} <bundle> [plugin id]");
        return 2;
    };
    let Some(id) = args.get(1) else {
        return match identifiers(&bundle) {
            Ok(ids) => {
                for id in ids {
                    println!("{id}");
                }
                0
            }
            Err(e) => {
                println!("error\t{e}");
                1
            }
        };
    };
    let started = Instant::now();
    let description = match describe(&bundle, id) {
        Ok(d) => d,
        Err(e) => {
            println!("describe-failed\t{id}\t{e}");
            return 1;
        }
    };
    let input = Arc::new(pattern());
    let defaults: Vec<(u32, f64)> = description.params.iter().map(|p| (p.id, p.default)).collect();
    let base = match render(&bundle, id, defaults.clone(), &input) {
        Ok(out) => out,
        Err(e) => {
            println!("render-failed\t{id}\t{}\t{} params\t{e}", description.name, description.params.len());
            return 1;
        }
    };
    let changed = difference(&base, &input);
    let clips: Vec<String> = description.inputs.iter().filter(|i| !i.main).map(|i| i.clip.clone()).collect();
    let generator = description.inputs.iter().find(|i| i.main).is_none_or(|i| i.optional);
    let connected = if clips.is_empty() {
        String::new()
    } else {
        match render_connected(&bundle, id, defaults.clone(), &input, &clips) {
            Ok(out) => format!("\tinputs {} connected ok, change {:.1}", clips.join("+"), difference(&out, &base)),
            Err(e) => format!("\tinputs {} connected FAILED: {e}", clips.join("+")),
        }
    };
    let mut effective = 0;
    let mut broken = Vec::new();
    let quick = std::env::var_os("MMS_PROBE_QUICK").is_some();
    for p in description.params.iter().filter(|_| !quick) {
        let values: Vec<(u32, f64)> = defaults.iter().map(|&(pid, v)| if pid == p.id { (pid, nudged(p)) } else { (pid, v) }).collect();
        let result = render(&bundle, id, values, &input);
        if std::env::var_os("MMS_PROBE_VERBOSE").is_some() {
            let change = result.as_ref().map(|out| difference(out, &base));
            eprintln!("  {} [{}..{}] {} -> {}: {change:?}", p.name, p.min, p.max, p.default, nudged(p));
        }
        match result {
            Ok(out) if difference(&out, &base) > 0.05 => effective += 1,
            Ok(_) => {}
            Err(e) => broken.push(format!("{}: {e}", p.name)),
        }
    }
    println!(
        "ok\t{id}\t{}\t{}{} params\t{effective} change the image\tdefault change {changed:.1}\t{} ms{connected}{}",
        description.name,
        if generator { "generator\t" } else { "" },
        description.params.len(),
        started.elapsed().as_millis(),
        if broken.is_empty() { String::new() } else { format!("\tbroken: {}", broken.join("; ")) }
    );
    0
}
