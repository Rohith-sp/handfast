//! Images from systems that only answer "what is on the screen now".

use crate::{Error, Frame, Result, Size};
use std::{
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

/// How often to look for a change while waiting for a new image.
const INTERVAL: Duration = Duration::from_millis(30);

/// The newest image of each screen, to notice changes.
pub struct Frames(Vec<Mutex<Option<Frame>>>);

impl Frames {
    pub fn new(screens: usize) -> Self {
        Self((0..screens).map(|_| Mutex::default()).collect())
    }

    /// Does what [`crate::Desktop::frame`] promises. `capture` takes an image.
    pub fn next(
        &self,
        screen: usize,
        after: Option<u64>,
        timeout: Duration,
        capture: impl Fn() -> Result<(Size, Vec<u8>)>,
    ) -> Result<Frame> {
        let deadline = Instant::now() + timeout;
        let newest = self
            .0
            .get(screen)
            .ok_or_else(|| Error::OffScreen(format!("screen {screen}")))?;
        loop {
            {
                let mut newest = newest.lock().unwrap_or_else(PoisonError::into_inner);
                let (size, rgba) = capture()?;
                let sequence = match &*newest {
                    Some(last) if last.size == size && last.rgba == rgba => last.sequence,
                    Some(last) => last.sequence + 1,
                    None => 1,
                };
                let frame = Frame {
                    size,
                    rgba,
                    sequence,
                };
                *newest = Some(frame.clone());
                if after.is_none_or(|after| sequence > after) {
                    return Ok(frame);
                }
            }
            if Instant::now() + INTERVAL > deadline {
                return Err(Error::NoFrame);
            }
            std::thread::sleep(INTERVAL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn waits_for_a_change() {
        let frames = Frames::new(1);
        let size = Size {
            width: 1,
            height: 1,
        };
        let taken = Cell::new(0);
        // The third image differs.
        let capture = || {
            taken.set(taken.get() + 1);
            Ok((size, vec![u8::from(taken.get() >= 3); 4]))
        };
        let second = Duration::from_secs(1);
        let first = frames.next(0, None, second, capture).unwrap();
        let next = frames
            .next(0, Some(first.sequence), second, capture)
            .unwrap();
        assert_eq!((first.sequence, next.sequence, taken.get()), (1, 2, 3));
        let late = frames.next(0, Some(2), Duration::ZERO, capture);
        assert!(matches!(late, Err(Error::NoFrame)));
        let unknown = frames.next(1, None, second, capture);
        assert!(matches!(unknown, Err(Error::OffScreen(_))));
    }
}
