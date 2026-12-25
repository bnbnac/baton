use crate::limits;
use std::time::Duration;

/// Whether output the remote produced earlier may still be waiting outside the core.
#[derive(Default)]
pub(crate) struct Backlog {
    // Last time the screen finished a frame, or the time reading paused.
    paused: Option<Duration>,
    settles_at: Option<Duration>,
}
impl Backlog {
    pub fn received(&mut self, kept: usize, now: Duration) {
        if kept >= limits::UI_PAUSE && self.paused.is_none() {
            self.paused = Some(now);
        }
    }
    pub fn acked(&mut self, kept: usize, now: Duration) {
        if self.paused.is_none() {
            return;
        }
        if kept >= limits::UI_PAUSE {
            self.paused = Some(now);
        } else {
            self.paused = None;
            self.settles_at = Some(now.saturating_add(limits::BACKLOG_SETTLE));
        }
    }
    pub fn paused(&self) -> bool {
        self.paused.is_some()
    }
    pub fn pending(&self, now: Duration) -> bool {
        self.paused() || self.settles_at.is_some_and(|end| now < end)
    }
    pub fn stall_deadline(&self) -> Option<Duration> {
        self.paused.map(|at| at.saturating_add(limits::UI_STALL))
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}
