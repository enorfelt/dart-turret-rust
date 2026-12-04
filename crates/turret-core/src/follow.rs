pub const PERIOD_MS: u64 = 500;

#[derive(Debug, Clone, Copy, Default)]
pub struct Announcer {
    last: Option<Option<u8>>,
    sent_ms: u64,
}

impl Announcer {
    pub const fn new() -> Self {
        Self {
            last: None,
            sent_ms: 0,
        }
    }

    pub fn poll(&mut self, now_ms: u64, selected: Option<u8>) -> Option<Option<u8>> {
        let due = self.last != Some(selected) || now_ms.saturating_sub(self.sent_ms) >= PERIOD_MS;
        if !due {
            return None;
        }
        self.last = Some(selected);
        self.sent_ms = now_ms;
        Some(selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_poll_sends() {
        assert_eq!(Announcer::new().poll(0, None), Some(None));
    }

    #[test]
    fn unchanged_selection_waits_for_the_period() {
        let mut announcer = Announcer::new();
        announcer.poll(0, Some(3));
        assert_eq!(announcer.poll(499, Some(3)), None);
        assert_eq!(announcer.poll(500, Some(3)), Some(Some(3)));
    }

    #[test]
    fn change_sends_at_once() {
        let mut announcer = Announcer::new();
        announcer.poll(0, Some(3));
        assert_eq!(announcer.poll(20, Some(4)), Some(Some(4)));
        assert_eq!(announcer.poll(40, None), Some(None));
    }
}
