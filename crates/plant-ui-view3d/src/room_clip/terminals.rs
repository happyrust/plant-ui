//! A wall contact can terminate an interior run, but cannot start another one
//! on the far side of a cut. Only a real interior interval opens a run again.
use super::{CutEnds, DVec3, HashMap, HashSet, PartPlacement, RefU64};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    In,
    Out,
}

/// Route order is the source member order, never numerical refno order.
/// Implicit TUBI junctions override the neighbour inferred from that order.
#[derive(Default)]
pub(super) struct BranchCuts {
    parts: HashMap<RefU64, PartPlacement>,
    // A partial baked straight has two different sides, unlike a fitting.
    partial: HashMap<RefU64, CutEnds>,
    before: HashMap<RefU64, Side>,
    after: HashMap<RefU64, Side>,
}

impl BranchCuts {
    pub fn part(&mut self, id: RefU64, placement: PartPlacement) {
        self.parts
            .entry(id)
            .and_modify(|p| {
                self.partial.remove(&id);
                // Duplicate placements are handled independently in the viewport.
                // Never infer a known side through conflicting instances.
                if *p != placement {
                    *p = PartPlacement::Unknown;
                }
            })
            .or_insert(placement);
    }

    pub fn cut_component(&mut self, id: RefU64, cut: CutEnds) {
        // With two placements the adjacent fittings cannot identify a unique cut.
        if !self.parts.contains_key(&id) {
            self.partial.insert(id, cut);
        }
        self.part(id, PartPlacement::Unknown);
    }

    pub fn orient_components(
        &mut self,
        paths: &[Vec<RefU64>],
        anchors: &HashMap<RefU64, Option<DVec3>>,
    ) {
        if self.partial.is_empty() {
            return;
        }
        let anchor = |id: RefU64| anchors.get(&id).copied().flatten();
        for path in paths {
            // Skip non-rendered containers, never skip another physical straight.
            let mut members = path.iter().copied().filter(|id| self.parts.contains_key(id)).peekable();
            let mut previous = None;
            while let Some(id) = members.next() {
                let next = members.peek().copied();
                if let Some(cut) = self.partial.get(&id)
                    && let Some([left, right]) =
                        cut.in_route_order(previous.and_then(anchor), next.and_then(anchor))
                {
                    // An explicit TUBI connection takes precedence over route adjacency.
                    self.before.entry(id).or_insert(if left { Side::In } else { Side::Out });
                    self.after.entry(id).or_insert(if right { Side::In } else { Side::Out });
                }
                previous = Some(id);
            }
        }
    }

    pub fn link(&mut self, branch: RefU64, from: RefU64, to: RefU64, ends: [bool; 2]) {
        // Multiple implicit segments may share an endpoint pair. A surviving
        // connection to either is sufficient to keep the boundary fitting.
        for (map, id, reaches) in [
            (&mut self.after, from, ends[0]),
            (&mut self.before, to, ends[1]),
        ] {
            if id == branch {
                continue;
            }
            let side = if reaches { Side::In } else { Side::Out };
            map.entry(id)
                .and_modify(|s| {
                    if reaches {
                        *s = Side::In
                    }
                })
                .or_insert(side);
        }
    }

    pub fn stopped(&self, paths: &[Vec<RefU64>]) -> HashSet<RefU64> {
        let mut keep = HashSet::new();
        let mut stop = HashSet::new();
        let mut mark = |id, side| {
            if side == Side::In {
                keep.insert(id);
            } else {
                stop.insert(id);
            }
        };
        // Even an old service can tell us which end of a cut run is attached.
        for (&id, &side) in self.before.iter().chain(&self.after) {
            if self.parts.get(&id) == Some(&PartPlacement::Crossing) {
                mark(id, side);
            }
        }
        for path in paths {
            for reverse in [false, true] {
                let (incoming, outgoing) = if reverse {
                    (&self.after, &self.before)
                } else {
                    (&self.before, &self.after)
                };
                let mut side = None;
                for i in 0..path.len() {
                    let id = path[if reverse { path.len() - 1 - i } else { i }];
                    if let Some(&known) = incoming.get(&id) {
                        side = Some(known);
                    }
                    match self.parts.get(&id) {
                        Some(PartPlacement::Inside) => side = Some(Side::In),
                        Some(PartPlacement::Outside) => side = Some(Side::Out),
                        Some(PartPlacement::Crossing) => {
                            if let Some(current) = side {
                                mark(id, current);
                            }
                            // A contact is terminal in this direction, not proof of re-entry.
                            if side.is_some() {
                                side = Some(Side::Out);
                            }
                        }
                        Some(PartPlacement::Unknown) => side = None,
                        None => {} // Non-rendered container, not an assumed connection.
                    }
                    if let Some(&known) = outgoing.get(&id) {
                        side = Some(known);
                    }
                }
            }
        }
        stop.retain(|id| !keep.contains(id));
        stop
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PartPlacement::*;

    #[test]
    fn r124_two_exits_do_not_drop_the_middle_reentry_or_leave_tangent_stubs() {
        let ids = [70, 4, 501, 8, 2, 91, 33, 25, 11, 5, 6].map(RefU64::from);
        let mut cuts = BranchCuts::default();
        for (id, p) in ids.into_iter().zip([
            Inside, Crossing, Crossing, Outside, Crossing, Crossing, Inside, Inside, Crossing,
            Crossing, Outside,
        ]) {
            cuts.part(id, p);
        }
        let expected = HashSet::from([ids[2], ids[4], ids[9]]);
        assert_eq!(cuts.stopped(&[ids.to_vec()]), expected);
        assert_eq!(cuts.stopped(&[ids.into_iter().rev().collect()]), expected);
    }

    #[test]
    fn r124_cut_end_precedes_fitting_and_reentry_can_come_from_either_end() {
        let [branch, a, b, c, d] = [9, 8, 7, 6, 5].map(RefU64::from);
        let mut cuts = BranchCuts::default();
        for (id, p) in [(a, Inside), (b, Crossing), (c, Crossing), (d, Inside)] {
            cuts.part(id, p);
        }
        cuts.link(branch, a, b, [true, false]);
        cuts.link(branch, c, d, [false, true]);
        assert_eq!(cuts.stopped(&[vec![a, b, c, d]]), HashSet::from([b, c]));
        cuts.link(branch, b, c, [false, true]);
        assert_eq!(cuts.stopped(&[vec![a, b, c, d]]), HashSet::from([b]));
        assert_eq!(cuts.stopped(&[]), HashSet::from([b]));
    }
}
