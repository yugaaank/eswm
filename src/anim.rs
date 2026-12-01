// Fixed animation clock and interpolation helpers for e15. This module starts
// as test-only RED: production entries are added by the GREEN step.

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn linear_progress_endpoints() {
        assert_eq!(ANIM_DURATION_MS, 150);

        let start = Instant::now();
        let half = start + Duration::from_millis(75);
        let full = start + ANIM_DURATION();
        let expired = full + Duration::from_secs(1);

        assert_eq!(linear(-1.0), 0.0);
        assert_eq!(linear(0.5), 0.5);
        assert_eq!(linear(2.0), 1.0);

        assert_eq!(progress(start, start), 0.0);
        assert_eq!(progress(start, half), 0.5);
        assert_eq!(progress(start, full), 1.0);
        assert_eq!(progress(start, expired), 1.0);
    }
}