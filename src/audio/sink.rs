//! Where what plays tells of what it does, for the app's pictures: a ring that any of the threads that
//! play the tracks can put things into.

use std::sync::Mutex;

use rtrb::Producer;

/// Nothing goes in until it is connected, nor what there is no room for. The lock is only ever held for
/// a moment, by threads that render the same slice.
pub struct Sink<T>(Option<Mutex<Producer<T>>>);

impl<T> Default for Sink<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> From<Producer<T>> for Sink<T> {
    fn from(tx: Producer<T>) -> Self {
        Self(Some(Mutex::new(tx)))
    }
}

impl<T> Sink<T> {
    pub fn on(&self) -> bool {
        self.0.is_some()
    }

    pub fn push(&self, value: T) {
        self.with(|tx| {
            let _ = tx.push(value);
        });
    }

    /// Has `put` put several in, with nothing of another thread's between.
    pub fn with(&self, put: impl FnOnce(&mut Producer<T>)) {
        if let Some(mut tx) = self.0.as_ref().and_then(|tx| tx.lock().ok()) {
            put(&mut tx);
        }
    }
}
