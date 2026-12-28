//! Where each file lies in the nebula. What it is like alone gives it a place (`Sound::place`,
//! `Picture::place`), the same in any library; from there it is drawn to the files most like it and
//! kept a little apart from all, which makes the clouds. As its own place goes on holding it, and only
//! its neighbours move it, a few more files or fewer change little but near them.

/// How many of the files most like it draw one.
pub const NEIGHBOURS: usize = 8;
/// First they are only drawn together, then pushed apart as well, in as many steps.
const GATHERING: usize = 60;
const SPREADING: usize = 100;
/// How far of the way to its neighbours' middle one goes in a step, and back to its own place.
const DRAWN: f32 = 0.9;
const HELD: f32 = 0.02;
/// How far off one still draws another, squared, and what the pull of all is weighed against: what is
/// like nothing else stays where it is.
const ALIKE: f32 = 0.5;
const WEIGHT: f32 = 0.3;
/// How much of a pull is left where only one of two has the other among those most like it: without it,
/// what lies between two groups would draw them into one.
const ONE_SIDED: f32 = 0.05;
/// How much room one has against what it would have were all spread out evenly, and how much at most.
const ROOM: f32 = 0.4;
const MOST_ROOM: f32 = 0.02;

/// How many numbers of a likeness tell most of those that are far apart: they come first.
const FIRST: usize = 8;

/// A file's place alone and what it is compared by.
pub struct Point<'a> {
    pub place: [f32; 2],
    pub likeness: &'a [f32],
}

/// How far apart two are.
pub fn apart(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum()
}

/// The `NEIGHBOURS` most like each of `points`, the most first, and how far apart they are. On a few
/// threads, as each is compared with every other.
fn neighbours(points: &[Point]) -> Vec<Vec<(u32, f32)>> {
    let Some(width) = points.first().map(|p| p.likeness.len()) else { return Vec::new() };
    let all: Vec<f32> = points.iter().flat_map(|p| p.likeness.iter().copied()).collect();
    let first = width.min(FIRST);
    let of = |from: usize, to: usize| {
        (from..to)
            .map(|i| {
                let one = &all[i * width..(i + 1) * width];
                let mut near: Vec<(u32, f32)> = Vec::with_capacity(NEIGHBOURS + 1);
                let mut furthest = f32::MAX;
                for (k, other) in all.chunks_exact(width).enumerate() {
                    let some = apart(&one[..first], &other[..first]);
                    if some >= furthest || k == i {
                        continue;
                    }
                    let far = some + apart(&one[first..], &other[first..]);
                    if far < furthest {
                        near.insert(near.partition_point(|n| n.1 <= far), (k as u32, far));
                        near.truncate(NEIGHBOURS);
                        if near.len() == NEIGHBOURS {
                            furthest = near[NEIGHBOURS - 1].1;
                        }
                    }
                }
                near
            })
            .collect::<Vec<_>>()
    };
    let each = points.len().div_ceil(super::threads()).max(256);
    std::thread::scope(|scope| {
        let parts: Vec<_> = (0..points.len())
            .step_by(each)
            .map(|from| {
                let of = &of;
                scope.spawn(move || {
                    crate::platform::background_thread();
                    of(from, (from + each).min(points.len()))
                })
            })
            .collect();
        parts.into_iter().flat_map(|p| p.join().unwrap_or_default()).collect()
    })
}

/// Where each of `points` lies, in the square from 0 to 1 or close by it. The order they come in is
/// that of ties, so it has to be the same for the same files.
pub fn lay_out(points: &[Point]) -> Vec<[f32; 2]> {
    let near = neighbours(points);
    // Who draws whom goes both ways: by how alike they are against the least alike of the neighbours.
    let mut links: Vec<Vec<(u32, f32)>> = vec![Vec::new(); points.len()];
    let near_of = |k: u32| &near[k as usize];
    for (i, near) in near.iter().enumerate() {
        let scale = near.last().map_or(1.0, |n| n.1).max(1e-9);
        for (k, far) in near {
            let pull = (-2.0 * far / scale - far / ALIKE).exp();
            // Where both draw, both add their part.
            let both = near_of(*k).iter().any(|n| n.0 == i as u32);
            let pull = if both { pull } else { pull * ONE_SIDED };
            links[i].push((*k, pull));
            links[*k as usize].push((i as u32, pull));
        }
    }
    let mut at: Vec<[f32; 2]> = points.iter().map(|p| p.place).collect();
    let most = (ROOM / (points.len().max(1) as f32).sqrt()).min(MOST_ROOM);
    for step in 0..GATHERING + SPREADING {
        let spreading = step.checked_sub(GATHERING).map(|s| (s + 1) as f32 / SPREADING as f32);
        let drawn = DRAWN * (1.0 - 0.5 * spreading.unwrap_or(0.0));
        let next: Vec<[f32; 2]> = at
            .iter()
            .enumerate()
            .map(|(i, here)| {
                let whole: f32 = links[i].iter().map(|l| l.1).sum();
                [0, 1].map(|c| {
                    let middle = if whole > 1e-9 { links[i].iter().map(|(k, pull)| at[*k as usize][c] * pull).sum::<f32>() / whole } else { here[c] };
                    here[c] + drawn * whole / (whole + WEIGHT) * (middle - here[c]) + HELD * (points[i].place[c] - here[c])
                })
            })
            .collect();
        at = match spreading {
            Some(done) => push_apart(&next, most * (done / 0.6).min(1.0)),
            None => next,
        };
    }
    at
}

/// Moves those closer to one another than `room` apart, each half of what they lack.
fn push_apart(at: &[[f32; 2]], room: f32) -> Vec<[f32; 2]> {
    // Those in each square of a grid as wide as the room: only those in the squares round one's own can
    // be too close to it.
    let least = [0, 1].map(|c| at.iter().map(|p| p[c]).fold(f32::MAX, f32::min));
    let most = [0, 1].map(|c| at.iter().map(|p| p[c]).fold(f32::MIN, f32::max));
    let size = [0, 1].map(|c| ((most[c] - least[c]) / room) as usize + 1);
    let square = |p: &[f32; 2]| [0, 1].map(|c| (((p[c] - least[c]) / room) as usize).min(size[c] - 1));
    let mut starts = vec![0u32; size[0] * size[1] + 1];
    let squares: Vec<usize> = at.iter().map(square).map(|[x, y]| y * size[0] + x).collect();
    squares.iter().for_each(|s| starts[s + 1] += 1);
    for i in 1..starts.len() {
        starts[i] += starts[i - 1];
    }
    let (mut sorted, mut next) = (vec![0u32; at.len()], starts.clone());
    for (i, s) in squares.iter().enumerate() {
        sorted[next[*s] as usize] = i as u32;
        next[*s] += 1;
    }
    let pushed = |i: usize, p: &[f32; 2]| {
        let [x, y] = square(p);
        let (mut push, mut count) = ([0.0f32; 2], 0);
        for row in y.saturating_sub(1)..=(y + 1).min(size[1] - 1) {
            let (from, to) = (row * size[0] + x.saturating_sub(1), row * size[0] + (x + 1).min(size[0] - 1));
            for k in sorted[starts[from] as usize..starts[to + 1] as usize].iter().map(|k| *k as usize) {
                let off = [p[0] - at[k][0], p[1] - at[k][1]];
                let far = off[0].hypot(off[1]);
                if k == i || far >= room {
                    continue;
                }
                // Copies of one file go off each its own way, by its number.
                let turn = i as f32 * 2.399_963;
                let way = if far > 1e-9 { off.map(|v| v / far) } else { [turn.cos(), turn.sin()] };
                push = [0, 1].map(|c| push[c] + way[c] * (room - far) * 0.5);
                count += 1;
            }
        }
        let share = 1.0 / (count.max(1) as f32).sqrt();
        [p[0] + push[0] * share, p[1] + push[1] * share]
    };
    at.iter().enumerate().map(|(i, p)| pushed(i, p)).collect()
}
