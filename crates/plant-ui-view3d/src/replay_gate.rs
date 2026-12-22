//! The first timed orbit must follow four uninterrupted ready frames.
#[derive(Default)]
pub(super) struct Readiness(u8);

impl Readiness {
    pub(super) fn observe(&mut self, ready: bool) -> bool {
        self.0 = if ready { self.0.saturating_add(1) } else { 0 };
        self.0 >= 4
    }
}

#[cfg(test)]
mod tests {
    use super::Readiness;

    #[test]
    fn interrupted_frames_do_not_count_toward_readiness() {
        let mut gate = Readiness::default();
        let trace = [true, true, false, true, true, true, true];
        assert_eq!(
            trace.map(|ready| gate.observe(ready)),
            [false, false, false, false, false, false, true]
        );
    }
}
