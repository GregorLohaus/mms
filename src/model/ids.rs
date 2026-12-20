//! Ids for what is new in a project: the next number up. In a project edited together everyone has
//! a seat and takes only every `SEATS`th number, so what two people make at once never gets the
//! same id.

use std::cell::Cell;

/// How many people can edit a project together.
pub const SEATS: u64 = 8;

thread_local! {
    static SEAT: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Takes `seat` (from 0) for the ids given on this thread from now on; None when the project being
/// edited isn't shared.
pub fn take_seat(seat: Option<u64>) {
    SEAT.set(seat.map(|s| s % SEATS));
}

/// The first id from `from` on that is this computer's to give.
pub fn next(from: u64) -> u64 {
    SEAT.get().map_or(from, |seat| from + (seat + SEATS - from % SEATS) % SEATS)
}

/// As `next`, for what is in a clip or a device.
pub fn next_inside(from: u32) -> u32 {
    next(from as u64) as u32
}

/// The first of them past every id in `taken`.
pub fn past(taken: impl Iterator<Item = u32>) -> u32 {
    next_inside(taken.max().map_or(1, |last| last.saturating_add(1)))
}

/// The id `n` after `first`, when `first` is this computer's.
pub fn later(first: u32, n: u32) -> u32 {
    first + n * SEAT.get().map_or(1, |_| SEATS as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_gives_an_id_another_gives() {
        let mut given = std::collections::HashSet::new();
        for seat in 0..SEATS {
            take_seat(Some(seat));
            let mut id = 100;
            for _ in 0..50 {
                id = next(id);
                assert!(id >= 100 && given.insert(id), "{id} given once");
                id += 1;
            }
            let third = later(next_inside(100), 3);
            assert_eq!(third, next_inside(third), "counted on, they stay one's own");
        }
        take_seat(None);
        assert_eq!((next(100), past([4, 9, 2].into_iter()), past(std::iter::empty())), (100, 10, 1), "alone, they count up");
    }
}
