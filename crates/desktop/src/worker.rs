//! A thread for requests to other apps, which can hang.

use crate::{Error, Result};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(20);

type Work<T> = Box<dyn FnOnce(&mut T) + Send>;

/// Owns a `T` that never leaves its thread. The thread ends by itself after
/// this is dropped.
pub struct Worker<T> {
    work: mpsc::Sender<Work<T>>,
}

impl<T: 'static> Worker<T> {
    pub fn start(open: impl FnOnce() -> Result<T> + Send + 'static) -> Result<Self> {
        let (work, requests) = mpsc::channel::<Work<T>>();
        let (opened, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("handfast-controls".into())
            .spawn(move || match open() {
                Ok(mut state) => {
                    let _ = opened.send(Ok(()));
                    for work in requests {
                        work(&mut state);
                    }
                }
                Err(error) => {
                    let _ = opened.send(Err(error));
                }
            })
            .map_err(|error| Error::System {
                context: "could not start the accessibility thread",
                message: error.to_string(),
            })?;
        result.recv().map_err(|_| Error::SessionClosed)??;
        Ok(Self { work })
    }

    pub fn run<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut T) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        let deadline = Instant::now() + TIMEOUT;
        let (done, result) = mpsc::channel();
        let work: Work<T> = Box::new(move |state| {
            // An action must not happen long after its caller gave up.
            if Instant::now() < deadline {
                let _ = done.send(work(state));
            }
        });
        self.work.send(work).map_err(|_| Error::SessionClosed)?;
        result.recv_timeout(TIMEOUT).map_err(|_| Error::System {
            context: "the accessibility service did not answer in time",
            message: "an action may or may not have happened".into(),
        })?
    }
}

/// Up to `limit` UTF-16 units, and whether that is all of them.
pub fn shorten(text: &[u16], limit: usize) -> (String, bool) {
    let mut end = text.len().min(limit);
    // Do not cut a character in half.
    if end < text.len() && (0xdc00..0xe000).contains(&text[end]) {
        end -= 1;
    }
    (String::from_utf16_lossy(&text[..end]), end == text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_between_characters() {
        let utf16 = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        assert_eq!(shorten(&utf16("a🙂"), 3), ("a🙂".into(), true));
        assert_eq!(shorten(&utf16("a🙂"), 2), ("a".into(), false));
    }

    #[test]
    fn runs_requests_in_order_on_one_state() {
        let worker = Worker::start(|| Ok(Vec::new())).unwrap();
        for number in 0..3 {
            worker
                .run(move |list: &mut Vec<i32>| {
                    list.push(number);
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(worker.run(|list| Ok(list.clone())).unwrap(), [0, 1, 2]);
        assert!(Worker::<()>::start(|| Err(Error::PermissionDenied)).is_err());
    }
}
