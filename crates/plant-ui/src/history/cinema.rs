use super::{Change, Frame, Id};
use std::collections::{HashMap, HashSet};
pub const SPEEDS: [f32; 5] = [1., 2., 4., 0.5, 8.];
pub const SPEED_NAMES: [&str; 5] = ["1×", "2×", "4×", "0.5×", "8×"];
pub fn speed(index: usize) -> f32 {
    SPEEDS.get(index).copied().unwrap_or(1.)
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Preparing,
    Empty,
    Reveal,
    Transition,
    Holding,
    Buffering,
    Ended,
    Failed,
}
impl Phase {
    pub fn key(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Preparing => "preparing",
            Self::Empty => "empty",
            Self::Reveal => "reveal",
            Self::Transition => "transition",
            Self::Holding => "holding",
            Self::Buffering => "buffering",
            Self::Ended => "ended",
            Self::Failed => "failed",
        }
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct MovieInput {
    pub enabled: bool,
    pub intro: bool,
    pub playing: bool,
    pub skip: bool,
    pub speed: usize,
    pub group: usize,
    pub paused_seek: bool,
}
#[derive(Debug, Clone, Default)]
pub struct MovieOutput {
    pub phase: Phase,
    pub progress: f32,
    pub visible: usize,
    pub total: usize,
    pub groups: std::sync::Arc<[Spot]>,
    pub group: usize,
    pub detail: bool,
    pub retained: usize,
    pub moved: usize,
    pub faded: usize,
    pub seed: Option<Id>,
    pub center: Option<[f32; 2]>,
    /// Design coordinates in mm, available only for a uniquely matched part.
    pub position: Option<[f32; 3]>,
    pub start: Option<[f32; 3]>,
}
#[derive(Debug, Clone)]
pub struct Spot {
    pub unit: Id,
    pub focus: Id,
    pub title: String,
    pub kind: String,
    pub changes: usize,
    pub nodes: Vec<Id>,
    pub owner: Option<(Id, Id)>,
}
#[derive(Default)]
pub struct Presentation {
    pub enabled: bool,
    pub intro: bool,
    pub looped: bool,
    pub full: bool,
    pub ended: bool,
    pub pause_after_seek: bool,
    pub skip: bool,
    pub group: usize,
    pub automatic: bool,
    pub hold_left: f32,
    pub last_tick: Option<web_time::Instant>,
    pub scroll_to: Option<Id>,
    pub revealed: HashSet<Id>,
}
impl Presentation {
    pub fn begin(&mut self) {
        self.enabled = true;
        self.intro = true;
        self.ended = false;
        self.automatic = true;
        self.pause_after_seek = false;
        self.skip = false;
        self.group = 0;
        self.hold_left = 0.;
        self.last_tick = None;
        self.scroll_to = None;
        self.revealed.clear();
    }
    pub fn committed(&mut self, at: web_time::Instant) {
        self.intro = false;
        self.skip = false;
        self.pause_after_seek = false;
        self.hold_left = 1.;
        self.last_tick = Some(at);
        self.automatic = false;
        self.group = 0;
        self.scroll_to = None;
        self.revealed.clear();
    }
    pub fn tick(&mut self, now: web_time::Instant, rate: usize, running: bool) -> bool {
        let previous = self.last_tick.replace(now).unwrap_or(now);
        if !running {
            return false;
        }
        self.hold_left = (self.hold_left
            - now.saturating_duration_since(previous).as_secs_f32() * speed(rate))
        .max(0.);
        self.hold_left <= 0.
    }
}
/// Use the same mapping for the thumb and hit testing, even on a two-save node.
pub fn timeline_position(index: usize, count: usize) -> f32 {
    if count < 2 {
        return count as f32;
    }
    index.min(count - 1) as f32 / (count - 1) as f32
}
pub fn change_label(kind: &str) -> &str {
    match kind {
        "added" => "新增",
        "deleted" => "删除",
        "left" => "迁出",
        "entered" => "迁入",
        "reparented" => "改挂",
        "metadata" => "仅属性",
        "modified" => "修改",
        "placement" => "位置变化",
        "mesh" => "几何变化",
        "noop" => "记录变化",
        "delivery" => "新增",
        "tombstone" => "删除",
        _ => kind,
    }
}
/// Stable presentation order within a single save. Never assigns fictitious timestamps.
pub fn reveal_order(f: &Frame) -> HashMap<Id, usize> {
    let mut order = HashMap::new();
    let mut stack = vec![f.manifest.root];
    let mut seen = HashSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if f.units.contains_key(&id) {
            order.insert(id, order.len());
        }
        if let Some(children) = f.tree.children.get(&id) {
            stack.extend(children.iter().rev().copied())
        }
    }
    for id in f.units.keys() {
        let next = order.len();
        order.entry(*id).or_insert(next);
    }
    order
}
pub fn spots(before: Option<&Frame>, after: &Frame) -> Vec<Spot> {
    let mut by_unit = HashMap::<Id, usize>::new();
    let mut result = Vec::<Spot>::new();
    let mut add = |c: &Change| {
        let node = after
            .tree
            .nodes
            .get(&c.refno)
            .or_else(|| before.and_then(|f| f.tree.nodes.get(&c.refno)));
        let unit = node
            .and_then(|n| n.unit)
            .or_else(|| {
                if after.units.contains_key(&c.refno)
                    || before.is_some_and(|v| v.units.contains_key(&c.refno))
                {
                    Some(c.refno)
                } else {
                    None
                }
            })
            .unwrap_or(c.refno);
        let title = || {
            format!(
                "{} {}",
                c.noun,
                c.name
                    .clone()
                    .or_else(|| node.and_then(|n| n.name.clone()))
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| c.refno.to_string())
            )
        };
        let key = *by_unit.entry(unit).or_insert_with(|| {
            result.push(Spot {
                unit,
                focus: c.refno,
                title: title(),
                kind: c.kind.clone(),
                changes: 0,
                nodes: vec![],
                owner: None,
            });
            result.len() - 1
        });
        let spot = &mut result[key];
        if spot.changes == 0 || priority(&c.kind) > priority(&spot.kind) {
            spot.focus = c.refno;
            spot.kind = c.kind.clone();
            spot.title = title();
            spot.owner = c.before_owner.zip(c.after_owner).filter(|(a, b)| a != b);
        }
        spot.nodes.push(c.refno);
        spot.changes += 1;
    };
    for c in &after.tree.changes {
        add(c)
    }
    result.sort_by_key(|s| std::cmp::Reverse((priority(&s.kind), s.changes)));
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thumb_and_seek_match_all_real_saves() {
        assert_eq!(timeline_position(0, 0), 0.);
        assert_eq!(timeline_position(0, 1), 1.);
        for n in [2, 4, 10, 499, 99546] {
            for i in 0..n {
                assert_eq!(
                    (timeline_position(i, n) * (n - 1) as f32).round() as usize,
                    i
                );
            }
        }
    }
}
fn priority(kind: &str) -> u8 {
    match kind {
        "reparented" => 6,
        "left" | "entered" => 5,
        "deleted" | "added" => 4,
        "modified" => 3,
        "metadata" => 2,
        _ => 1,
    }
}
