//! A scene belongs to exactly one hand-off state. The last acknowledged
//! scene stays in Studio until the renderer confirms the matching id and save.
use super::{Arc, Instant, PlaybackState, Scene};

#[derive(Default)]
pub(super) enum SceneTransfer {
    #[default]
    Idle,
    Waiting(Arc<Scene>, Instant),
    Failed(Arc<Scene>),
}

impl SceneTransfer {
    pub(super) fn begin(&mut self, scene: Arc<Scene>, playback: &mut PlaybackState) {
        playback.stage(scene.id, scene.b.sesno());
        *self = Self::Waiting(scene, Instant::now());
    }

    pub(super) fn pending(&self) -> Option<&Arc<Scene>> {
        match self {
            Self::Waiting(scene, _) => Some(scene),
            _ => None,
        }
    }

    pub(super) fn fail(&mut self, id: u64) -> bool {
        let Some(scene) = self.pending().filter(|s| s.id == id) else {
            return false;
        };
        *self = Self::Failed(scene.clone());
        true
    }

    pub(super) fn retry(&mut self) -> Option<Arc<Scene>> {
        if !matches!(self, Self::Failed(_)) {
            return None;
        }
        match std::mem::take(self) {
            Self::Failed(scene) => Some(scene),
            _ => unreachable!(),
        }
    }

    pub(super) fn acknowledge(
        &mut self,
        playback: &mut PlaybackState,
        displayed: Option<u64>,
    ) -> Option<(Arc<Scene>, Instant)> {
        let Self::Waiting(scene, start) = self else {
            return None;
        };
        if !playback.commit(scene.id, scene.b.sesno(), displayed, Instant::now()) {
            return None;
        }
        let result = (scene.clone(), *start);
        *self = Self::Idle;
        Some(result)
    }
}
