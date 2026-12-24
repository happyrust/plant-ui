use super::{MovieInput, MovieOutput, Phase, speed};
use web_time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Intent {
    #[default]
    Paused,
    Playing,
    Ended,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Transfer {
    #[default]
    Idle,
    Reading(Option<u32>),
    Rendering {
        scene: u64,
        save: u32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Arrival {
    Intro,
    SkipIntro,
    #[default]
    Animate,
    Exact,
}

#[derive(Default, Debug)]
pub struct PlaybackState {
    intent: Intent,
    transfer: Transfer,
    arrival: Arrival,
    hold_left: f32,
    last_tick: Option<Instant>,
    resume_on_retry: bool,
}

impl PlaybackState {
    pub fn playing(&self) -> bool {
        self.intent == Intent::Playing
    }
    pub fn ended(&self) -> bool {
        self.intent == Intent::Ended
    }
    pub fn loading(&self) -> bool {
        self.transfer != Transfer::Idle
    }
    pub fn preparing(&self) -> bool {
        matches!(self.transfer, Transfer::Rendering { .. })
    }
    pub fn target(&self) -> Option<u32> {
        match self.transfer {
            Transfer::Idle => None,
            Transfer::Reading(at) => at,
            Transfer::Rendering { save, .. } => Some(save),
        }
    }
    pub fn intro(&self) -> bool {
        matches!(self.arrival, Arrival::Intro | Arrival::SkipIntro)
    }
    pub fn exact(&self) -> bool {
        self.arrival == Arrival::Exact
    }
    pub fn start(&mut self, intro: bool) {
        *self = Self {
            intent: Intent::Playing,
            arrival: if intro {
                Arrival::Intro
            } else {
                Arrival::Animate
            },
            ..Default::default()
        };
    }
    pub fn omit_intro(&mut self) {
        if self.intro() {
            self.arrival = Arrival::Animate;
        }
    }
    pub fn skip_intro(&mut self) {
        if self.intro() {
            self.arrival = Arrival::SkipIntro;
        }
    }
    pub fn resume(&mut self, now: Instant) {
        self.intent = Intent::Playing;
        self.last_tick = Some(now);
        self.resume_on_retry = false;
    }
    pub fn pause(&mut self) {
        if !self.ended() {
            self.intent = Intent::Paused;
        }
        self.last_tick = None;
        self.resume_on_retry = false;
    }
    pub fn stop_at_target(&mut self) {
        self.pause();
        self.intent = Intent::Paused;
        self.arrival = Arrival::Exact;
    }
    pub fn finish(&mut self) {
        self.intent = Intent::Ended;
        self.last_tick = None;
        self.arrival = Arrival::Animate;
        self.transfer = Transfer::Idle;
    }
    pub fn cancel(&mut self) {
        self.stop_at_target();
        self.transfer = Transfer::Idle;
    }
    pub fn interrupt(&mut self) {
        self.resume_on_retry = self.playing() || self.resume_on_retry;
        self.intent = Intent::Paused;
        self.last_tick = None;
        self.transfer = Transfer::Idle;
    }
    pub fn retry(&mut self) {
        if self.resume_on_retry {
            self.resume(Instant::now());
        }
    }
    pub fn read(&mut self, target: Option<u32>) {
        self.transfer = Transfer::Reading(target);
    }
    pub fn seek(&mut self, at: u32, auto: bool) {
        if !auto {
            self.stop_at_target();
        } else if !self.intro() {
            self.arrival = Arrival::Animate;
        }
        self.read(Some(at));
    }
    pub fn received(&mut self) {
        if matches!(self.transfer, Transfer::Reading(_)) {
            self.transfer = Transfer::Idle;
        }
    }
    pub fn stage(&mut self, scene: u64, save: u32) {
        self.transfer = Transfer::Rendering { scene, save };
    }
    pub fn commit(&mut self, scene: u64, save: u32, displayed: Option<u64>, now: Instant) -> bool {
        if displayed != Some(scene) || self.transfer != (Transfer::Rendering { scene, save }) {
            return false;
        }
        self.transfer = Transfer::Idle;
        self.arrival = Arrival::Animate;
        self.resume_on_retry = false;
        self.hold(now);
        true
    }
    pub fn hold(&mut self, now: Instant) {
        self.hold_left = 1.;
        self.last_tick = Some(now);
    }
    pub fn values_arrived(&mut self) {
        self.hold_left = 1.;
        self.last_tick = None;
    }
    pub fn tick(&mut self, now: Instant, rate: usize, ready: bool) -> bool {
        let previous = self.last_tick.replace(now).unwrap_or(now);
        if !self.playing() || self.loading() || !ready {
            return false;
        }
        self.hold_left = (self.hold_left
            - now.saturating_duration_since(previous).as_secs_f32() * speed(rate))
        .max(0.);
        self.hold_left <= 0.
    }
    pub fn phase(
        &self,
        has_scene: bool,
        confirmed: bool,
        failed: bool,
        output: &MovieOutput,
    ) -> Phase {
        if failed {
            return Phase::Failed;
        }
        if self.ended() {
            return Phase::Ended;
        }
        if self.loading() || !confirmed {
            if self.preparing()
                && matches!(
                    output.phase,
                    Phase::Empty | Phase::Reveal | Phase::Transition
                )
            {
                return output.phase;
            }
            return if has_scene {
                Phase::Buffering
            } else {
                Phase::Preparing
            };
        }
        output.phase
    }
    pub fn motion(&self, enabled: bool, speed: usize, group: usize) -> MovieInput {
        MovieInput {
            enabled,
            intro: self.intro(),
            playing: self.playing(),
            speed,
            skip: self.arrival == Arrival::SkipIntro,
            group,
            paused_seek: self.exact(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_matching_display_receipt_commits_once() {
        let mut p = PlaybackState::default();
        let now = Instant::now();
        p.start(false);
        p.seek(10, true);
        p.stage(41, 10);
        p.pause();
        assert_eq!(p.target(), Some(10));
        assert!(!p.playing());
        p.stop_at_target();
        assert!(p.exact());
        assert!(p.preparing());
        p.seek(15, false);
        p.stage(42, 15);
        assert!(!p.commit(41, 10, Some(41), now));
        assert!(!p.commit(42, 15, Some(41), now));
        assert_eq!(p.target(), Some(15));
        assert!(p.commit(42, 15, Some(42), now));
        assert!(!p.commit(42, 15, Some(42), now));
        assert!(!p.playing() && !p.loading());
    }
    #[test]
    fn explicit_pause_survives_confirmation_and_failure() {
        let mut p = PlaybackState::default();
        p.start(true);
        p.read(Some(5));
        p.interrupt();
        p.retry();
        assert!(p.playing());
        p.pause();
        p.interrupt();
        p.retry();
        assert!(!p.playing());
        p.start(false);
        p.read(Some(10));
        p.interrupt();
        p.pause();
        p.retry();
        assert!(!p.playing());
        p.stage(7, 10);
        p.cancel();
        assert!(!p.commit(7, 10, Some(7), Instant::now()));
    }
}
