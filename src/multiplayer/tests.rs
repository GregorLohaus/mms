//! Several people in one room: first only the room and their copies, then over connections on this
//! computer.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::net::{Route, WRONG, host_over, join_over};
use super::room::{Input, Out, Room};
use super::*;
use crate::changes::tests::{Dice, edit};
use crate::changes::{Place, diff, same};
use crate::file::document;
use crate::history::History;
use crate::media_store;
use crate::model::{Clip, ClipContent, MediaRef, Project, Uid, ids};
use crate::session::Selection;

fn doc(project: &Project) -> Element {
    document(project, &Selection::default(), false)
}

/// The first thing in `doc` that isn't as in `other`, to say what went wrong.
fn difference(doc: &Element, other: &Element) -> String {
    diff(doc.clone(), other, personal).first().map_or("nothing".into(), |op| op.to_string())
}

/// Someone's mms, with what is on its way to it and from it.
struct Someone {
    seat: u8,
    project: Project,
    selection: Selection,
    history: History,
    copy: Copy,
    coming: Arc<Mutex<VecDeque<Arc<Told>>>>,
    going: VecDeque<Said>,
}

impl Someone {
    fn join(room: &mut Room, name: &str) -> Self {
        let coming: Arc<Mutex<VecDeque<Arc<Told>>>> = Arc::default();
        let inbox = coming.clone();
        let out = move |out| {
            if let Out::Told(told) = out {
                inbox.lock().unwrap().push_back(told);
            }
            true
        };
        let (tx, mut seat) = tokio::sync::oneshot::channel();
        room.take(Input::Join { key: None, name: name.into(), system: "a test".into(), out: Box::new(out), seat: tx });
        let seat = seat.try_recv().unwrap().expect("there is a seat");
        let Told::Welcome(welcome) = &*coming.lock().unwrap().pop_front().unwrap() else { panic!("the project comes first") };
        assert_eq!(welcome.seat, seat);
        let (mut project, selection) = crate::file::read_document(&welcome.doc).unwrap();
        project.reserve_ids(welcome.next_id);
        let mut history = History::start(&project, &selection, "Join");
        history.share();
        Self { seat, project, selection, history, copy: Copy::new(welcome.doc.clone()), coming: coming.clone(), going: VecDeque::new() }
    }

    /// What its mms does each frame, when `arrived` of what is on its way to it has come.
    fn frame(&mut self, arrived: usize) {
        ids::take_seat(Some(self.seat as u64));
        for _ in 0..arrived {
            let Some(told) = self.coming.lock().unwrap().pop_front() else { break };
            self.going.extend(self.copy.hear(&told));
        }
        self.history.commit(&mut self.project, &self.selection, false, None);
        let said = self.copy.sync(&mut self.history, &mut self.project, &mut self.selection, false).unwrap();
        self.going.extend(said);
    }

    /// Lets the room hear the next thing it said.
    fn tell(&mut self, room: &mut Room) -> bool {
        let Some(said) = self.going.pop_front() else { return false };
        ids::take_seat(Some(0));
        room.take(Input::Said { seat: self.seat, said });
        true
    }
}

/// Lets everything that is on its way arrive.
fn settle(room: &mut Room, people: &mut [Someone]) {
    for round in 0.. {
        assert!(round < 200, "it goes on and on");
        let mut busy = false;
        for p in people.iter_mut() {
            p.frame(usize::MAX);
            while p.tell(room) {
                busy = true;
            }
        }
        if !busy && people.iter().all(|p| p.copy.is_quiet() && p.coming.lock().unwrap().is_empty()) {
            return;
        }
    }
}

#[test]
fn everyone_has_the_same_project_whatever_they_do_at_once() {
    for seed in 1..=25 {
        let mut dice = Dice(seed * 104_729);
        let mut room = Room::new(&Project::demo(), "Demo".into(), false);
        let mut people: Vec<Someone> = ["Anna", "Ben", "Cleo"].map(|name| Someone::join(&mut room, name)).into();
        for _ in 0..150 {
            let who = dice.roll(people.len());
            let p = &mut people[who];
            match dice.roll(10) {
                0..4 => {
                    ids::take_seat(Some(p.seat as u64));
                    edit(&mut p.project, &mut dice);
                }
                4..6 => {
                    p.tell(&mut room);
                }
                6 => p.history.undo(&mut p.project, &mut p.selection),
                7 => p.history.redo(&mut p.project, &mut p.selection),
                _ => p.frame(dice.roll(4)),
            }
        }
        settle(&mut room, &mut people);
        for p in &people {
            let name = p.seat;
            assert!(same(p.copy.room(), room.doc(), personal), "seed {seed}, seat {name}: {}", difference(p.copy.room(), room.doc()));
            let here = doc(&p.project);
            assert!(same(&here, room.doc(), personal), "seed {seed}, seat {name}: {}", difference(&here, room.doc()));
        }
    }
    ids::take_seat(None);
}

#[test]
fn clips_two_people_put_in_one_place_dont_lie_over_one_another() {
    let mut room = Room::new(&Project::demo(), "Demo".into(), false);
    let mut people: Vec<Someone> = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name)).into();
    settle(&mut room, &mut people);
    let track = people[0].project.tracks[0].id;
    let clips: Vec<Uid> = [(200.0, 8.0), (204.0, 8.0)]
        .into_iter()
        .zip(&mut people)
        .map(|((start, length), p)| {
            ids::take_seat(Some(p.seat as u64));
            let clip = p.project.new_clip(crate::model::ClipKind::Midi, start, length);
            let id = clip.id;
            p.project.track_mut(track).unwrap().clips.push(clip);
            id
        })
        .collect();
    settle(&mut room, &mut people);
    for p in &people {
        let places = clips.iter().map(|id| p.project.clip(*id).map(|c| (c.start, c.end()))).collect::<Vec<_>>();
        assert_eq!(places, [Some((200.0, 204.0)), Some((204.0, 212.0))], "the one that came last is whole");
    }
    // A long one over the other's, which it goes around: the rest of it is a clip with an id no one
    // else gives.
    ids::take_seat(Some(people[1].seat as u64));
    let long = people[1].project.new_clip(crate::model::ClipKind::Midi, 300.0, 16.0);
    let short = {
        ids::take_seat(Some(people[0].seat as u64));
        people[0].project.new_clip(crate::model::ClipKind::Midi, 304.0, 4.0)
    };
    people[1].project.track_mut(track).unwrap().clips.push(long);
    people[1].frame(0);
    people[1].tell(&mut room);
    people[0].project.track_mut(track).unwrap().clips.push(short);
    settle(&mut room, &mut people);
    for p in &people {
        let mut places: Vec<(f64, f64)> = p.project.track(track).unwrap().clips.iter().filter(|c| c.start >= 300.0).map(|c| (c.start, c.end())).collect();
        places.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(places, [(300.0, 304.0), (304.0, 308.0), (308.0, 316.0)]);
        assert_eq!(p.project.track(track).unwrap().clips.iter().filter(|c| c.id.0 % ids::SEATS == 0 && c.start == 308.0).count(), 1, "the room made it");
    }
    ids::take_seat(None);
}

#[test]
fn everyone_has_the_same_clip_bank() {
    use crate::model::ClipKind;
    for kind in ClipKind::ALL {
        let mut room = Room::new(&Project::demo(), "Demo".into(), false);
        let mut people: Vec<Someone> = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name)).into();
        settle(&mut room, &mut people);
        let banks = |people: &[Someone]| people.iter().map(|p| p.project.bank.clone()).collect::<Vec<_>>();
        let start = people[0].project.bank.len();
        // Anna makes a clip: it comes into everyone's bank.
        ids::take_seat(Some(people[0].seat as u64));
        let mut clip = people[0].project.new_clip(kind, 400.0, 4.0);
        match &mut clip.content {
            ClipContent::Midi(m) => {
                m.add(crate::model::Note::new(61, 0.0, 1.0, 0.7));
            }
            ClipContent::Audio(m) | ClipContent::Video(m) => *m = MediaRef { id: Some("abc123".into()), path: Some("take.wav".into()), ..MediaRef::default() },
            ClipContent::Animation(d) => d.frames.push(crate::model::Frame { beat: 0.0, strokes: Arc::new(Vec::new()), tween: false }),
        }
        let id = clip.id;
        people[0].project.tracks[1].clips.push(clip);
        settle(&mut room, &mut people);
        let bank = banks(&people);
        assert_eq!(bank[0].len(), start + 1, "{kind:?}");
        assert_eq!(bank[0], bank[1], "{kind:?}");
        let entry = bank[0].last().unwrap().id();
        // Ben edits it: the entry is made anew for both.
        ids::take_seat(Some(people[1].seat as u64));
        people[1].project.clip_mut(id).unwrap().name = "Ben's".into();
        settle(&mut room, &mut people);
        for p in &people {
            assert_eq!(p.project.bank_entry(entry).map(|e| e.clip.name.as_str()), Some("Ben's"), "{kind:?}");
        }
        // Anna deletes it: it stays in both banks.
        ids::take_seat(Some(people[0].seat as u64));
        people[0].project.remove_clips(&[id]);
        settle(&mut room, &mut people);
        assert!(people.iter().all(|p| p.project.clip(id).is_none() && p.project.bank_entry(entry).is_some()), "{kind:?}");
        // Ben puts it back from the bank, then takes that back.
        ids::take_seat(Some(people[1].seat as u64));
        let placed = people[1].project.place_from_bank(entry, Some(0), 500.0).unwrap();
        settle(&mut room, &mut people);
        assert!(people.iter().all(|p| p.project.clip(placed).is_some_and(|c| c.kind() == kind)), "{kind:?}");
        assert_eq!(banks(&people)[0], banks(&people)[1]);
        let Someone { history, project, selection, .. } = &mut people[1];
        history.undo(project, selection);
        settle(&mut room, &mut people);
        assert!(people.iter().all(|p| p.project.clip(placed).is_none() && p.project.bank_entry(entry).is_some()), "{kind:?}");
        // Anna takes it out of the bank.
        people[0].project.remove_from_bank(&[entry]);
        settle(&mut room, &mut people);
        assert!(people.iter().all(|p| p.project.bank_entry(entry).is_none()), "{kind:?}");
        assert_eq!(banks(&people)[0], banks(&people)[1]);
        for p in &people {
            assert!(same(&doc(&p.project), room.doc(), personal), "{kind:?}: {}", difference(&doc(&p.project), room.doc()));
        }
    }
    ids::take_seat(None);
}

/// Taking back what one made leaves what others put in it meanwhile: a frame, a clip, a track.
#[test]
fn undo_leaves_what_others_put_into_what_one_made() {
    use crate::model::{ClipKind, Note, Stroke};
    let stroke = |x: f32| Stroke::plain([0, 0, 0, 255], 4.0, vec![[x, 0.5]]);
    let mut room = Room::new(&Project::demo(), "Demo".into(), false);
    let mut people: Vec<Someone> = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name)).into();
    settle(&mut room, &mut people);
    // `who` does `edit`, a step of theirs, and everyone gets it.
    let mut act = |who: usize, edit: &mut dyn FnMut(&mut Someone)| {
        ids::take_seat(Some(people[who].seat as u64));
        edit(&mut people[who]);
        settle(&mut room, &mut people);
        assert!(same(&doc(&people[0].project), &doc(&people[1].project), personal));
        people[0].project.clone()
    };
    let undo = &mut |p: &mut Someone| p.history.undo(&mut p.project, &mut p.selection);
    let redo = &mut |p: &mut Someone| p.history.redo(&mut p.project, &mut p.selection);
    let draw = |p: &mut Someone, id: Uid, beat: f64, x: f32| {
        let ClipContent::Animation(d) = &mut p.project.clip_mut(id).unwrap().content else { panic!() };
        d.add_stroke(beat, stroke(x));
    };
    // What is drawn in a clip: each frame's beat and where its strokes are.
    let drawn = |p: &Project, id: Uid| {
        let ClipContent::Animation(d) = &p.clip(id).unwrap().content else { panic!() };
        d.frames.iter().map(|f| (f.beat, f.strokes.iter().map(|s| (s.points[0][0] * 10.0).round() as i32).collect())).collect::<Vec<(f64, Vec<i32>)>>()
    };
    let pitches = |p: &Project, id: Uid| {
        let ClipContent::Midi(m) = &p.clip(id).unwrap().content else { panic!() };
        m.notes.iter().map(|n| n.pitch).collect::<Vec<_>>()
    };

    // Ben's frame, in which Anna draws too.
    let mut id = Uid(0);
    act(0, &mut |p| {
        let clip = p.project.new_clip(ClipKind::Animation, 400.0, 4.0);
        id = clip.id;
        p.project.tracks[1].clips.push(clip);
    });
    act(1, &mut |p| draw(p, id, 1.0, 0.1));
    act(0, &mut |p| draw(p, id, 1.0, 0.2));
    assert_eq!(drawn(&act(1, undo), id), [(1.0, vec![2])], "hers stays");
    assert_eq!(drawn(&act(1, redo), id), [(1.0, vec![1, 2])], "and his comes again under it");
    assert_eq!(drawn(&act(1, undo), id), [(1.0, vec![2])]);
    act(1, redo);
    assert_eq!(drawn(&act(0, undo), id), [(1.0, vec![1])], "her own goes with hers");
    assert_eq!(drawn(&act(1, undo), id), [], "and with nothing of others' in it the frame does");
    // The other way round: first his, then hers, and both again.
    act(1, redo);
    act(0, redo);
    assert_eq!(drawn(&act(1, undo), id), [(1.0, vec![2])]);
    assert_eq!(drawn(&act(0, undo), id), [], "no blank frame stays");
    assert_eq!(drawn(&act(0, redo), id), [(1.0, vec![2])]);
    assert_eq!(drawn(&act(1, redo), id), [(1.0, vec![1, 2])]);

    // Ben's clip with notes, one of which is Anna's, and the clip in the bank as it is.
    act(1, &mut |p| {
        let mut clip = p.project.new_clip(ClipKind::Midi, 500.0, 4.0);
        let ClipContent::Midi(m) = &mut clip.content else { panic!() };
        m.add(Note::new(60, 0.0, 1.0, 0.8));
        m.add(Note::new(62, 1.0, 1.0, 0.8));
        id = clip.id;
        p.project.tracks[1].clips.push(clip);
    });
    act(0, &mut |p| {
        let ClipContent::Midi(m) = &mut p.project.clip_mut(id).unwrap().content else { panic!() };
        m.add(Note::new(72, 2.0, 1.0, 0.8));
    });
    let now = act(1, undo);
    assert_eq!(pitches(&now, id), [72]);
    let banked = now.bank.iter().find(|e| e.follows == id).expect("it is in the bank");
    assert!(matches!(&banked.clip.content, ClipContent::Midi(m) if m.notes.len() == 1), "as it is now");
    assert_eq!(pitches(&act(1, redo), id), [60, 62, 72]);

    // Ben's linked copy of it gets what Anna adds to the first: that isn't put into the copy.
    let mut copy = Uid(0);
    act(1, &mut |p| {
        copy = p.project.duplicate_clips(&[id])[0];
        p.project.link_clips(&[id, copy]);
    });
    act(0, &mut |p| {
        for clip in [id, copy] {
            let ClipContent::Midi(m) = &mut p.project.clip_mut(clip).unwrap().content else { panic!() };
            m.add(Note::new(74, 3.0, 1.0, 0.8));
        }
    });
    let now = act(1, undo);
    assert!(now.clip(copy).is_none(), "the copy goes");
    assert_eq!(pitches(&now, id), [60, 62, 72, 74]);

    // Ben's track, with a clip of his and one Anna puts there.
    let (mut track, mut his, mut hers) = (Uid(0), Uid(0), Uid(0));
    act(1, &mut |p| {
        track = p.project.add_track("Ben's");
        let clip = p.project.new_clip(ClipKind::Midi, 0.0, 4.0);
        his = clip.id;
        p.project.track_mut(track).unwrap().clips.push(clip);
    });
    act(0, &mut |p| {
        let clip = p.project.new_clip(ClipKind::Midi, 8.0, 4.0);
        hers = clip.id;
        p.project.track_mut(track).unwrap().clips.push(clip);
    });
    let now = act(1, undo);
    assert!(now.track(track).is_some() && now.clip(hers).is_some() && now.clip(his).is_none());
    let now = act(1, redo);
    assert!(now.clip(hers).is_some() && now.clip(his).is_some());
    ids::take_seat(None);
}

#[test]
fn everyone_has_the_same_clip_launcher() {
    use crate::model::ClipKind;
    for kind in ClipKind::ALL {
        let mut room = Room::new(&Project::demo(), "Demo".into(), false);
        let mut people: Vec<Someone> = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name)).into();
        settle(&mut room, &mut people);
        let slots = |people: &[Someone]| people.iter().map(|p| p.project.slots.clone()).collect::<Vec<_>>();
        // Anna makes a clip, which comes into the bank, and puts it in a slot.
        ids::take_seat(Some(people[0].seat as u64));
        let mut clip = people[0].project.new_clip(kind, 400.0, 4.0);
        crate::model::launcher_fill(&mut clip, 7);
        people[0].project.tracks[1].clips.push(clip);
        settle(&mut room, &mut people);
        let entry = people[0].project.bank.last().unwrap().id();
        let (a, b) = (people[0].project.tracks[1].id, people[0].project.tracks[2].id);
        ids::take_seat(Some(people[0].seat as u64));
        let id = people[0].project.fill_slot(a, 0, entry).unwrap();
        settle(&mut room, &mut people);
        assert!(people.iter().all(|p| p.project.slot(a, 0).is_some_and(|s| s.clip.id == id && s.clip.kind() == kind)), "{kind:?}");
        // Ben moves it, Anna copies it back.
        ids::take_seat(Some(people[1].seat as u64));
        people[1].project.move_slot((a, 0), (b, 3), false).unwrap();
        settle(&mut room, &mut people);
        ids::take_seat(Some(people[0].seat as u64));
        let copy = people[0].project.move_slot((b, 3), (a, 1), true).unwrap();
        settle(&mut room, &mut people);
        assert!(people.iter().all(|p| p.project.slot(b, 3).is_some() && p.project.slot(a, 1).is_some_and(|s| s.clip.id == copy)), "{kind:?}");
        // Ben clears one, and takes that back.
        ids::take_seat(Some(people[1].seat as u64));
        people[1].project.clear_slot(b, 3);
        settle(&mut room, &mut people);
        assert!(people.iter().all(|p| p.project.slot(b, 3).is_none()), "{kind:?}");
        let Someone { history, project, selection, .. } = &mut people[1];
        history.undo(project, selection);
        settle(&mut room, &mut people);
        assert!(people.iter().all(|p| p.project.slot(b, 3).is_some()), "{kind:?}");
        // Both fill the same slot at once: both have the same one there.
        for (who, n) in [(0, 8), (1, 9)] {
            ids::take_seat(Some(people[who].seat as u64));
            let mut clip = people[who].project.new_clip(kind, 0.0, 2.0);
            crate::model::launcher_fill(&mut clip, n);
            people[who].project.set_slot(a, 5, clip);
            people[who].frame(0);
        }
        settle(&mut room, &mut people);
        let there: Vec<Uid> = people.iter().map(|p| p.project.slot(a, 5).unwrap().clip.id).collect();
        assert_eq!(there[0], there[1], "{kind:?}");
        assert_eq!(slots(&people)[0], slots(&people)[1], "{kind:?}");
        for p in &people {
            assert!(same(&doc(&p.project), room.doc(), personal), "{kind:?}: {}", difference(&doc(&p.project), room.doc()));
        }
    }
    ids::take_seat(None);
}

#[test]
fn what_was_on_its_way_when_the_connection_was_lost_arrives_once() {
    for (arrived, confirmed) in [(false, false), (true, false), (true, true)] {
        let mut room = Room::new(&Project::demo(), "Demo".into(), false);
        let mut people: Vec<Someone> = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name)).into();
        settle(&mut room, &mut people);
        let tracks = people[0].project.tracks.len();
        // Ben adds a track, and then can't be heard any more.
        ids::take_seat(Some(people[1].seat as u64));
        let track = people[1].project.add_track("Ben's");
        people[1].project.tempo = 87.0;
        people[1].frame(0);
        if arrived {
            people[1].tell(&mut room);
        }
        if confirmed {
            people[1].frame(usize::MAX);
        }
        room.take(Input::Left(people[1].seat));
        people[1].going.clear();
        people[1].coming.lock().unwrap().clear();
        // Meanwhile both go on.
        people[0].frame(usize::MAX);
        ids::take_seat(Some(people[0].seat as u64));
        people[0].project.tempo = 140.0;
        people[0].frame(usize::MAX);
        people[0].tell(&mut room);
        people[1].project.track_mut(track).unwrap().name = "Renamed".into();
        people[1].frame(0);
        people[1].going.clear();
        // He comes back.
        let back = Someone::join(&mut room, "Ben");
        assert_ne!(back.seat, people[1].seat, "another may have got that seat");
        let welcome = Told::Welcome(Box::new(Welcome { seat: back.seat, project: String::new(), doc: room.doc().clone(), next_id: 0, states: Vec::new(), reports: false }));
        let ben = &mut people[1];
        (ben.seat, ben.coming) = (back.seat, back.coming);
        ben.going.extend(ben.copy.hear(&welcome));
        settle(&mut room, &mut people);
        for p in &people {
            assert!(same(&doc(&p.project), room.doc(), personal), "{}", difference(&doc(&p.project), room.doc()));
            assert_eq!(p.project.tracks.len(), tracks + 1, "it is there once");
            assert_eq!(p.project.track(track).unwrap().name, "Renamed");
        }
    }
    ids::take_seat(None);
}

#[test]
fn everyone_sees_the_steps_of_all_but_takes_back_only_their_own() {
    use crate::history::{self, Row};
    let mut room = Room::new(&Project::demo(), "Demo".into(), false);
    let mut people: Vec<Someone> = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name)).into();
    settle(&mut room, &mut people);
    let (anna, ben) = (people[0].seat, people[1].seat);
    people[0].project.tempo = 100.0;
    settle(&mut room, &mut people);
    ids::take_seat(Some(ben as u64));
    people[1].project.add_track("Ben's");
    settle(&mut room, &mut people);
    // A knob he turns over many frames is one step of his.
    for i in 0..30 {
        people[1].project.tracks[0].volume.value = i as f32 / 30.0;
        settle(&mut room, &mut people);
    }
    let theirs = |p: &Someone| p.history.theirs().iter().map(|t| (t.seat, t.by.clone(), t.label.clone())).collect::<Vec<_>>();
    assert_eq!(theirs(&people[0]), [(ben, "Ben".into(), "Add Track".into()), (ben, "Ben".into(), "Volume".into())]);
    assert_eq!(theirs(&people[1]), [(anna, "Anna".into(), "Tempo".into())]);
    // In the order it was done.
    assert_eq!(people[0].history.rows(), [Row::Mine(0), Row::Mine(1), Row::Mine(2), Row::Theirs(0), Row::Theirs(1)]);
    assert_eq!(people[1].history.rows(), [Row::Mine(0), Row::Mine(1), Row::Theirs(0), Row::Mine(2), Row::Mine(3)]);
    // Anna takes back her tempo, not his track, and no more than that.
    let a = &mut people[0];
    a.history.undo(&mut a.project, &mut a.selection);
    assert!(!a.history.can_undo());
    settle(&mut room, &mut people);
    for p in &people {
        assert_eq!((p.project.tempo, p.project.tracks.len()), (Project::demo().tempo, Project::demo().tracks.len() + 1));
    }
    assert_eq!(theirs(&people[1])[1], (anna, "Anna".into(), "Undo Tempo".into()));
    // What she saw stays with her copy of the project once she saves it.
    let a = &people[0];
    let saved = history::from_element(&history::to_element(&a.history), &mut |_| None).unwrap().unwrap();
    let restored = History::restore(saved, &a.project, &a.selection);
    assert_eq!((restored.theirs(), restored.rows()), (a.history.theirs(), a.history.rows()));
    assert!(!restored.can_undo() && restored.replay(1).is_err());
    ids::take_seat(None);
}

#[test]
fn everyone_knows_where_the_others_are() {
    let mut room = Room::new(&Project::demo(), "Demo".into(), false);
    let [anna, ben] = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name));
    let at = |beat: f64| Cursor { spot: Some(Spot { on: On::Ruler, x: beat, y: 0.5 }), ..Default::default() };
    let told = |p: &Someone| p.coming.lock().unwrap().iter().filter_map(|t| if let Told::Cursor { seat, cursor } = &**t { Some((*seat, *cursor)) } else { None }).collect::<Vec<_>>();
    for beat in [4.0, 5.0] {
        room.take(Input::Said { seat: anna.seat, said: Said::Cursor(at(beat)) });
    }
    assert_eq!(told(&ben), [(anna.seat, at(4.0)), (anna.seat, at(5.0))]);
    assert!(told(&anna).is_empty(), "where one is oneself is no news");
    // Numbers that aren't a place are seen as none by whoever gets them.
    let nowhere = [f64::NAN, f64::INFINITY, -1e300].map(|x| Cursor { spot: Some(Spot { on: On::Ruler, x, y: 0.5 }), ..Default::default() });
    assert!(at(1e6).is_somewhere() && nowhere.iter().all(|c| !c.is_somewhere()) && !Cursor { playhead: f64::NAN, ..Default::default() }.is_somewhere());
    // Who comes later hears where the others are now, after who they are.
    let cleo = Someone::join(&mut room, "Cleo");
    assert_eq!(told(&cleo), [(anna.seat, at(5.0))]);
    assert!(matches!(&**cleo.coming.lock().unwrap().front().unwrap(), Told::People(people) if people.len() == 3));
    ids::take_seat(None);
}

#[test]
fn what_is_each_persons_own_stays_theirs() {
    let mut room = Room::new(&Project::demo(), "Demo".into(), false);
    let mut people: Vec<Someone> = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name)).into();
    settle(&mut room, &mut people);
    let anna = &mut people[0];
    anna.project.tracks[1].solo = true;
    anna.project.tracks[1].arm = true;
    anna.project.tracks[2].height += 40.0;
    anna.project.loop_range = (4.0, 12.0);
    anna.project.settings.metronome = !anna.project.settings.metronome;
    anna.selection.tracks = vec![anna.project.tracks[1].id].into_iter().collect();
    anna.frame(usize::MAX);
    assert!(anna.going.is_empty(), "nobody is told");
    // Others' changes leave it alone.
    people[1].project.tracks[1].mute = true;
    people[1].project.tracks[1].name = "Ben was here".into();
    settle(&mut room, &mut people);
    let anna = &people[0];
    assert!(anna.project.tracks[1].solo && anna.project.tracks[1].arm && anna.project.tracks[1].mute);
    assert_eq!((anna.project.loop_range, anna.project.tracks[1].name.as_str()), ((4.0, 12.0), "Ben was here"));
    assert!(!anna.selection.tracks.is_empty());
    assert!(!people[1].project.tracks[1].solo && people[1].project.loop_range == Project::demo().loop_range);
    ids::take_seat(None);
}

#[test]
fn a_room_takes_nothing_that_breaks_the_project() {
    let mut room = Room::new(&Project::demo(), "Demo".into(), false);
    let mut people: Vec<Someone> = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name)).into();
    settle(&mut room, &mut people);
    let before = room.doc().clone();
    let path = |keys: &[&str]| -> Vec<String> { keys.iter().map(|k| k.to_string()).collect() };
    let set = |p: &[&str], key: &str, new: &str| Op::Set { path: path(p), key: key.into(), old: None, new: Some(new.into()) };
    let plugin = Element::new("device")
        .attr("id", 5001)
        .attr("type", "Theirs")
        .attr("kind", "audio-fx")
        .attr("enabled", true)
        .attr("pluginFormat", "vst3")
        .attr("pluginId", "x")
        .attr("pluginPath", "/tmp/theirs.vst3");
    let track = format!("track#{}", people[0].project.tracks[0].id.0);
    let said = [
        vec![set(&["project"], "tempo", "fast")],
        vec![Op::Remove { path: Vec::new(), key: "project".into(), place: Place::default(), element: Element::new("project") }],
        vec![set(&["selection"], "tracks", "1")],
        vec![set(&["project"], "nextId", "18446744073709551615")],
        vec![Op::Insert { path: path(&["project", "tracks", &track, "devices"]), key: "device#5001".into(), place: Place::default(), element: plugin }],
    ];
    for ops in said {
        ids::take_seat(Some(0));
        room.take(Input::Said { seat: people[1].seat, said: Said::Change { ops, label: String::new() } });
    }
    settle(&mut room, &mut people[..1]);
    let anna = &people[0].project;
    // The plugin went in, without the path it was said to be at.
    let device = anna.tracks[0].devices.iter().find(|d| d.id == Uid(5001)).expect("a device");
    assert!(!String::from_utf8(room.doc().to_xml()).unwrap().contains("theirs.vst3") && device.plugin.as_ref().is_none_or(|p| !p.path.to_string_lossy().contains("theirs")));
    for op in diff(room.doc().clone(), &before, personal) {
        assert!(op.path().contains(&track), "nothing else changed: {op}");
    }
    ids::take_seat(None);
}

#[test]
fn a_code_is_read_however_it_is_typed() {
    let code = Code::random();
    let text = code.to_string();
    assert_eq!(text.len(), 11);
    assert_ne!(code, Code::random());
    for typed in [text.clone(), text.to_lowercase(), text.replace('-', " "), format!("  {}\n", text.replace('-', ""))] {
        assert_eq!(Code::parse(&typed), Some(code.clone()), "{typed}");
    }
    assert_eq!(Code::parse("oil0O-1234567"), None);
    assert_eq!(Code::parse("OIL00-12345"), Code::parse("01100-12345"));
    assert!(["", "12345", "ABCDE-FGHJU", "ABCDE-FGHJKM"].iter().all(|t| Code::parse(t).is_none()));
}

/// Waits for something that threads do.
fn wait<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let since = Instant::now();
    loop {
        if let Some(t) = ready() {
            return t;
        }
        assert!(since.elapsed() < Duration::from_secs(10), "waited for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// One end of a line, with what it was told and hasn't looked at yet.
struct End {
    line: Line,
    events: VecDeque<Event>,
}

impl End {
    fn new(line: Line) -> Self {
        Self { line, events: VecDeque::new() }
    }

    /// Waits for an event that `pick` wants, past those it doesn't.
    fn next<T>(&mut self, what: &str, mut pick: impl FnMut(Event) -> Option<T>) -> T {
        wait(what, || {
            self.events.extend(self.line.events());
            while let Some(event) = self.events.pop_front() {
                if let Some(t) = pick(event) {
                    return Some(t);
                }
            }
            None
        })
    }

    fn told<T>(&mut self, what: &str, mut pick: impl FnMut(&Told) -> Option<T>) -> T {
        self.next(what, |event| match event {
            Event::Told(told) => pick(&told),
            _ => None,
        })
    }

    fn welcome(&mut self) -> Welcome {
        self.told("the project", |t| if let Told::Welcome(w) = t { Some((**w).clone()) } else { None })
    }

    fn people(&mut self, how_many: usize) -> Vec<Person> {
        self.told(&format!("{how_many} people"), |t| if let Told::People(p) = t { (p.len() == how_many).then(|| p.clone()) } else { None })
    }

    fn over(&self, why: &str) -> String {
        wait(&format!("the end, as {why}"), || if let Phase::Over(why) = self.line.phase() { Some(why) } else { None })
    }
}

fn who(name: &str) -> Who {
    Who { name: name.into(), system: "a test".into() }
}

fn waker() -> crate::plugin::Waker {
    Arc::new(|| {})
}

fn open(project: &Project, password: &str) -> (Hosting, End, Route) {
    let nowhere = Route::Local("127.0.0.1:0".parse().unwrap());
    let (hosting, line) = host_over(nowhere, project, "Demo".into(), who("Anna"), password, true, waker());
    let route = Route::Local(hosting.address());
    let mut end = End::new(line);
    assert_eq!(end.welcome().seat, HOST);
    (hosting, end, route)
}

#[test]
fn joining_takes_the_code_and_the_password() {
    let project = Project::demo();
    let (hosting, mut anna, route) = open(&project, "snare roll");
    assert_eq!(wait("being open", || Some(anna.line.phase()).filter(|p| *p == Phase::Open)), Phase::Open);
    let stranger = join_over(route.clone(), &hosting.code, "snare rol", who("Stranger"), waker());
    assert_eq!(End::new(stranger).over("the password was wrong"), WRONG);
    let mut ben = End::new(join_over(route.clone(), &hosting.code, " snare roll ", who("Ben"), waker()));
    let welcome = ben.welcome();
    assert_eq!((welcome.project.as_str(), welcome.reports), ("Demo", true));
    assert!(same(&welcome.doc, &doc(&project), personal));
    assert_eq!(ben.line.phase(), Phase::Open);
    // What one does the other hears, and is told it went in.
    let op = Op::Set { path: vec!["project".into()], key: "tempo".into(), old: None, new: Some("99".into()) };
    ben.line.say(Said::Change { ops: vec![op.clone()], label: "Tempo".into() });
    let (by, ops, label) = anna.told("Ben's change", |t| if let Told::Change { by, ops, label } = t { Some((*by, ops.clone(), label.clone())) } else { None });
    assert_eq!((by, ops, label.as_str()), (welcome.seat, vec![op], "Tempo"));
    ben.told("that it went in", |t| matches!(t, Told::Taken(_)).then_some(()));
    // A state too long to go with what is said comes as well, and a report with a picture.
    let state = State { device: 77, number: 0, state: (0..400_000u32).map(|i| ((i * 31) >> 7) as u8).collect::<Vec<_>>().into() };
    ben.line.say(Said::State(state.clone()));
    let got = anna.told("the state", |t| if let Told::State(s) = t { Some(s.clone()) } else { None });
    assert_eq!((got.device, got.number, got.state), (77, 1, state.state));
    let report = Report { message: "It clicks".into(), text: "…".into(), project: Err("too big".into()), window: Some(vec![3; 500_000].into()), shots: vec![(2, vec![4; 100].into())] };
    ben.line.say(Said::Report(Box::new(report.clone())));
    let (from, got) = anna.next("the report", |e| if let Event::Report(from, report) = e { Some((from, report)) } else { None });
    assert_eq!((from.name.as_str(), from.system.as_str(), *got), ("Ben", "a test", report));
    anna.line.say(Said::Reported { seat: from.seat, result: Ok(()) });
    ben.told("that it was taken", |t| (*t == Told::Reported(Ok(()))).then_some(()));
    anna.line.say(Said::Tell { seat: from.seat, title: "Done".into(), text: "Fixed".into() });
    ben.told("the answer", |t| (*t == Told::Notice { title: "Done".into(), text: "Fixed".into() }).then_some(()));
    // Two with one name are told apart.
    let mut other = End::new(join_over(route.clone(), &hosting.code, "snare roll", who("Ben"), waker()));
    let people = other.people(3);
    assert_eq!(people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Anna", "Ben", "Ben 2"]);
    // One leaves, one is sent away, and the room closes.
    drop(other);
    assert_eq!(anna.told("two left", |t| if let Told::People(p) = t { (p.len() == 2).then(|| p.clone()) } else { None }).len(), 2);
    ben.line.say(Said::Remove(HOST));
    anna.line.say(Said::Remove(welcome.seat));
    assert_eq!(ben.over("he was removed"), "Anna removed you from the session");
    let mut last = End::new(join_over(route, &hosting.code, "snare roll", who("Cleo"), waker()));
    last.welcome();
    drop(hosting);
    assert_eq!(last.over("the session is"), "Anna stopped sharing the project");
}

#[test]
fn a_lost_connection_is_made_again() {
    let (hosting, mut anna, route) = open(&Project::demo(), "hat");
    let mut ben = End::new(join_over(route, &hosting.code, "hat", who("Ben"), waker()));
    let first = ben.welcome();
    anna.people(2);
    hosting.lose_everyone();
    wait("noticing", || matches!(ben.line.phase(), Phase::Trouble(_)).then_some(()));
    // Said into the void: it isn't said again when the connection is back, as the copy does that.
    let tempo = |to: &str| Said::Change { ops: vec![Op::Set { path: vec!["project".into()], key: "tempo".into(), old: None, new: Some(to.into()) }], label: "Tempo".into() };
    ben.line.say(tempo("50"));
    let second = ben.welcome();
    assert_eq!(first.seat, second.seat, "he is who he was");
    assert_eq!(ben.line.phase(), Phase::Open);
    assert_eq!(anna.people(2)[1].name, "Ben", "he is there once");
    ben.line.say(tempo("60"));
    let heard = anna.told("what he says now", |t| if let Told::Change { ops, .. } = t { Some(ops.clone()) } else { None });
    assert!(matches!(&heard[..], [Op::Set { new: Some(new), .. }] if new == "60"), "{heard:?}");
}

/// A file in this process's media store, and a clip that plays it.
fn with_file(project: &mut Project, name: &str, bytes: &[u8]) -> (String, Clip) {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let dir = media_store::store_dir().unwrap().join(format!("made-{}", COUNT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    let id = media_store::id_for(&path);
    let mut clip = project.new_clip(crate::model::ClipKind::Audio, 64.0, 4.0);
    clip.content = ClipContent::Audio(MediaRef { path: Some(path), id: Some(id.clone()), ..MediaRef::default() });
    (id, clip)
}

#[test]
fn a_recording_reaches_everyone_and_its_takes_files_are_asked_for() {
    let mut room = Room::new(&Project::demo(), "Demo".into(), false);
    let mut people: Vec<Someone> = ["Anna", "Ben"].map(|name| Someone::join(&mut room, name)).into();
    // Anna records a clip with a take over it (loop recording), and comps it.
    let anna = &mut people[0];
    ids::take_seat(Some(anna.seat as u64));
    let (own, mut clip) = with_file(&mut anna.project, "Voice.wav", b"RIFF first pass");
    let (take, _) = with_file(&mut anna.project, "Voice 2.wav", b"RIFF second pass");
    let ClipContent::Audio(m) = &mut clip.content else { unreachable!() };
    m.takes.push(crate::model::AudioTake { id: 1, path: media_store::resolve(&take), media: Some(take.clone()), shift: 2.0, pitch: Default::default() });
    m.comp_range(1, 0.0, 2.0);
    let id = clip.id;
    anna.project.tracks[2].input = crate::model::TrackInput::System;
    anna.project.tracks[2].clips.push(clip);
    settle(&mut room, &mut people);
    let ben = &people[1];
    let ClipContent::Audio(m) = &ben.project.clip(id).expect("Ben has the clip").content else { panic!() };
    assert_eq!((m.takes.len(), m.comp.len()), (1, 1));
    assert_eq!(ben.project.tracks[2].input, crate::model::TrackInput::System, "the choice of input is the project's");
    // Both files are what Ben's mms asks for when it hasn't them.
    let media = crate::file::media_in(room.doc());
    assert!(media.contains(&own) && media.contains(&take), "{media:?}");
    ids::take_seat(None);
}

/// What the files of the test below have in them: more than fits in one part of what is sent.
fn contents(seed: u32) -> Vec<u8> {
    (0..700_001u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 ^ seed as u8).collect()
}

/// The guest of `files_go_both_ways`, which runs it as a process of its own: this one has the host's
/// files already.
#[test]
#[ignore = "the other end of files_go_both_ways"]
fn guest_with_files() {
    let Ok(told) = std::env::var("MMS_TEST_GUEST") else { return };
    let (code, address) = told.split_once(' ').unwrap();
    let mut ben = End::new(join_over(Route::Local(address.parse().unwrap()), &Code::parse(code).unwrap(), "ride", who("Ben"), waker()));
    let welcome = ben.welcome();
    let media = crate::file::media_in(&welcome.doc);
    assert!(media.len() == 1 && media_store::resolve(&media[0]).is_none(), "the file isn't here yet");
    ben.line.say(Said::Want(media.clone()));
    let came = ben.next("the file", |e| if let Event::File(id) = e { Some(id) } else { None });
    let path = media_store::resolve(&came).unwrap();
    assert_eq!((came, std::fs::read(&path).unwrap()), (media[0].clone(), contents(1)));
    assert_eq!(path.file_name().unwrap(), "Loop.wav");
    // Now one of his own.
    let (mut project, _) = crate::file::read_document(&welcome.doc).unwrap();
    let (_, clip) = with_file(&mut project, "Voice.wav", &contents(2));
    let before = doc(&project);
    project.tracks[0].clips.push(clip);
    ben.line.say(Said::Change { ops: shareable(diff(before, &doc(&project), personal)), label: "Add Clip".into() });
    ben.told("that it went in", |t| matches!(t, Told::Taken(_)).then_some(()));
    assert_eq!(ben.over("the session is"), "Anna stopped sharing the project");
}

#[test]
fn files_go_both_ways() {
    let mut project = Project::demo();
    let (_, clip) = with_file(&mut project, "Loop.wav", &contents(1));
    project.tracks[0].clips.push(clip);
    let (hosting, mut anna, Route::Local(address)) = open(&project, "ride") else { panic!() };
    let mut guest = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "multiplayer::tests::guest_with_files", "--ignored", "--nocapture"])
        .env("MMS_TEST_GUEST", format!("{} {address}", hosting.code))
        .spawn()
        .unwrap();
    let came = anna.next("the guest's file", |e| if let Event::File(id) = e { Some(id) } else { None });
    assert_eq!(std::fs::read(media_store::resolve(&came).unwrap()).unwrap(), contents(2));
    drop(hosting);
    assert!(guest.wait().unwrap().success(), "all was well on the other end");
    assert!(anna.line.transfers().is_empty());
}
