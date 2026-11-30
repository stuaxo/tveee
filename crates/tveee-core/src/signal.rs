//! How well messages get through to the TV: the signal meter at the top
//! right of `tveee ui`, for places where the wifi isn't good.
//!
//! Each exchange with the TV (a question and its answer, whatever the
//! transport) counts its retries: none is a full signal, and each one takes a
//! bar off. One that couldn't reach the TV at all (adb couldn't connect, curl
//! timed out) is dead. The meter shows the worst exchange of the last
//! [`WINDOW`], so a bad patch stays up long enough to be seen.
//!
//! What counts as a retry: adb reconnecting before a command, and a question
//! asked again because the answer wasn't a whole one. A refused HTTP
//! connection tried again while an app restarts its API isn't the wifi, so it
//! doesn't count; nor does a TV in standby refusing one.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a bad exchange stays on the meter.
pub const WINDOW: Duration = Duration::from_secs(10);

/// How well messages are getting through (worst first, so `min` is the
/// worse of two).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Signal {
    /// The TV couldn't be reached.
    Dead,
    /// Two retries or more.
    Weak,
    /// One retry.
    Fair,
    /// Through first time.
    #[default]
    Strong,
}

impl Signal {
    /// The signal of an exchange that took `retries` retries.
    pub fn from_retries(retries: u32) -> Signal {
        match retries {
            0 => Signal::Strong,
            1 => Signal::Fair,
            _ => Signal::Weak,
        }
    }

    /// The meter: three cells, bullseye style.
    pub fn glyphs(self) -> &'static str {
        match self {
            Signal::Dead => "◌⊗◌",
            Signal::Weak => "◎○○",
            Signal::Fair => "◉●○",
            Signal::Strong => "●●●",
        }
    }
}

/// The exchanges of the last [`WINDOW`], newest last.
#[derive(Debug, Default)]
pub struct Recent {
    seen: VecDeque<(Instant, Signal)>,
}

impl Recent {
    /// An exchange ended at `at`, with signal `s`.
    pub fn push(&mut self, at: Instant, s: Signal) {
        self.seen.push_back((at, s));
        self.forget(at);
    }

    /// The worst exchange within [`WINDOW`] of `now` (Strong if none).
    pub fn level(&mut self, now: Instant) -> Signal {
        self.forget(now);
        self.seen.iter().map(|&(_, s)| s).min().unwrap_or_default()
    }

    fn forget(&mut self, now: Instant) {
        while self.seen.front().is_some_and(|&(at, _)| now.saturating_duration_since(at) > WINDOW) {
            self.seen.pop_front();
        }
    }
}

static RECENT: Mutex<Recent> = Mutex::new(Recent { seen: VecDeque::new() });

/// How well messages are getting through now.
pub fn now() -> Signal {
    RECENT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).level(Instant::now())
}

/// The exchange under way on this thread: how deep (exchanges nest: a
/// question asked again runs adb again), its retries, and whether the TV
/// couldn't be reached.
#[derive(Clone, Copy, Default)]
struct Current {
    depth: u32,
    retries: u32,
    lost: bool,
}

thread_local! {
    static CURRENT: Cell<Current> = Cell::new(Current::default());
}

/// Run `f` as one exchange with the TV; the outermost one on this thread is
/// what's counted, with every retry inside it.
pub fn exchange<T>(f: impl FnOnce() -> T) -> T {
    /// Ends the exchange even if `f` panics.
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            let mut c = CURRENT.get();
            c.depth -= 1;
            if c.depth == 0 {
                let s = if c.lost { Signal::Dead } else { Signal::from_retries(c.retries) };
                RECENT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(Instant::now(), s);
                c = Current::default();
            }
            CURRENT.set(c);
        }
    }
    let mut c = CURRENT.get();
    if c.depth == 0 {
        c = Current::default();
    }
    c.depth += 1;
    CURRENT.set(c);
    let _end = End;
    f()
}

/// The exchange under way had to try again.
pub fn retried() {
    CURRENT.set(Current { retries: CURRENT.get().retries + 1, ..CURRENT.get() });
}

/// The exchange under way couldn't reach the TV.
pub fn lost() {
    CURRENT.set(Current { lost: true, ..CURRENT.get() });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_retry_is_one_bar_less() {
        assert_eq!(Signal::from_retries(0), Signal::Strong);
        assert_eq!(Signal::from_retries(1), Signal::Fair);
        assert_eq!(Signal::from_retries(2), Signal::Weak);
        assert_eq!(Signal::from_retries(5), Signal::Weak);
        assert!(Signal::Dead < Signal::Weak && Signal::Weak < Signal::Fair && Signal::Fair < Signal::Strong);
    }

    #[test]
    fn the_worst_of_the_window_shows_then_goes() {
        let t = Instant::now();
        let mut r = Recent::default();
        assert_eq!(r.level(t), Signal::Strong);
        r.push(t, Signal::Weak);
        r.push(t + Duration::from_secs(1), Signal::Strong);
        assert_eq!(r.level(t + Duration::from_secs(2)), Signal::Weak);
        r.push(t + Duration::from_secs(8), Signal::Fair);
        // the weak one has gone; the fair one hasn't
        assert_eq!(r.level(t + WINDOW + Duration::from_secs(1)), Signal::Fair);
        assert_eq!(r.level(t + Duration::from_secs(30)), Signal::Strong);
    }

    #[test]
    fn exchanges_nest_and_count_their_retries() {
        // a thread of its own: the count is per thread, the meter isn't
        std::thread::spawn(|| {
            exchange(|| {
                retried();
                exchange(retried);
                assert_eq!(CURRENT.get().retries, 2);
            });
            assert_eq!(CURRENT.get().depth, 0);
            exchange(lost);
            exchange(|| ());
            assert_eq!(CURRENT.get().retries, 0);
            assert!(!CURRENT.get().lost);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn meter_cells() {
        for s in [Signal::Dead, Signal::Weak, Signal::Fair, Signal::Strong] {
            assert_eq!(s.glyphs().chars().count(), 3);
        }
    }
}
