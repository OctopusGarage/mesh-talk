//! Generation-local replay protection with room for reordered UDP audio.
#[derive(Default)]
pub struct SequenceWindow {
    newest: Option<u64>,
    // Bit zero represents the newest frame, bit one the preceding sequence.
    seen: u64,
}

impl SequenceWindow {
    /// Admit an authenticated sequence at most once. A frame may arrive up
    /// to 63 positions behind the newest. Wrapping needs a fresh track grant.
    pub fn accept(&mut self, sequence: u64) -> bool {
        let Some(newest) = self.newest else {
            self.newest = Some(sequence);
            self.seen = 1;
            return true;
        };
        if sequence > newest {
            let advance = sequence - newest;
            self.seen = if advance >= u64::BITS.into() {
                1
            } else {
                (self.seen << advance) | 1
            };
            self.newest = Some(sequence);
            return true;
        }
        let distance = newest - sequence;
        if distance >= u64::BITS.into() {
            return false;
        }
        let bit = 1u64 << distance;
        if self.seen & bit != 0 {
            return false;
        }
        self.seen |= bit;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_large_jumps_and_rollover() {
        let mut window = SequenceWindow::default();
        assert!(window.accept(64));
        assert!(window.accept(1));
        assert!(!window.accept(0));
        assert!(!window.accept(1));
        assert!(window.accept(65));
        assert!(!window.accept(64));
        assert!(window.accept(127));
        assert!(!window.accept(64));
        assert!(window.accept(126));
        assert!(window.accept(u64::MAX));
        assert!(!window.accept(127));
        assert!(window.accept(u64::MAX - 63));
        assert!(!window.accept(u64::MAX - 64));
        assert!(!window.accept(0));
        assert!(!window.accept(u64::MAX));
    }
}
