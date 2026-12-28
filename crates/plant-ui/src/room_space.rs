//! Appearance belongs to the viewer, not the project or the physical members.
use crate::RefU64;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Project-scoped membership. A shared wall may bound several rooms.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct RoomSpaceRegistry {
    pub labels: HashMap<RefU64, String>,
    pub panels: HashMap<RefU64, Vec<RefU64>>,
    pub rooms: HashMap<RefU64, Vec<RefU64>>,
}
impl RoomSpaceRegistry {
    pub fn new(
        rooms: HashSet<RefU64>,
        pairs: Vec<(RefU64, RefU64)>,
        labels: HashMap<RefU64, String>,
    ) -> Self {
        let mut reg = Self {
            labels,
            ..Default::default()
        };
        for room in rooms {
            reg.panels.entry(room).or_default();
        }
        for (panel, room) in pairs {
            let p = reg.panels.entry(room).or_default();
            if !p.contains(&panel) {
                p.push(panel);
                reg.rooms.entry(panel).or_default().push(room);
            }
        }
        for v in reg.rooms.values_mut().chain(reg.panels.values_mut()) {
            v.sort_unstable();
        }
        reg
    }
    pub fn from_rooms(src: &crate::room_tree::RoomsResponse) -> Self {
        let (rooms, pairs) = crate::room_tree::panel_room_registry(src);
        let labels = src
            .rooms
            .iter()
            .filter_map(|r| {
                let name = r.room_num.trim();
                if name.is_empty() {
                    return None;
                }
                Some((r.refno.parse::<RefU64>().ok()?, name.to_string()))
            })
            .collect();
        Self::new(rooms, pairs, labels)
    }
    pub fn name(&self, room: RefU64) -> String {
        self.labels
            .get(&room)
            .cloned()
            .unwrap_or_else(|| room.to_slash_string())
    }
    pub fn room_for(&self, id: RefU64, preferred: Option<RefU64>) -> Option<RefU64> {
        if self.panels.contains_key(&id) {
            return Some(id);
        }
        let owners = self.rooms.get(&id)?;
        preferred
            .filter(|r| owners.contains(r))
            .or_else(|| owners.first().copied())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomAppearance {
    pub front: u8,
    pub back: u8,
    pub edges: bool,
    pub label: bool,
}

impl Default for RoomAppearance {
    fn default() -> Self {
        Self::RECOMMENDED
    }
}

impl RoomAppearance {
    pub const RECOMMENDED: Self = Self {
        front: 9,
        back: 21,
        edges: true,
        label: true,
    };
    pub const OUTLINE: Self = Self {
        front: 0,
        back: 0,
        edges: true,
        label: false,
    };
    pub const FILL: Self = Self {
        front: 38,
        back: 38,
        edges: false,
        label: false,
    };
    pub const HIDDEN: Self = Self {
        front: 0,
        back: 0,
        edges: false,
        label: false,
    };

    pub fn normalized(mut self) -> Self {
        self.front = self.front.min(100);
        self.back = self.back.min(100);
        self
    }
    pub fn restored(self) -> Self {
        if self == Self::HIDDEN {
            Self::RECOMMENDED
        } else {
            self.normalized()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn membership_is_not_a_noun_and_keeps_all_owners() {
        let (a, b, p) = (RefU64(10), RefU64(11), RefU64(20));
        let reg =
            RoomSpaceRegistry::new(HashSet::new(), vec![(p, b), (p, a), (p, a)], HashMap::new());
        assert_eq!(reg.rooms[&p], vec![a, b]);
        assert_eq!(reg.room_for(p, Some(b)), Some(b));
        assert_eq!(reg.room_for(RefU64(21), None), None);
        assert_eq!(reg.panels[&a], vec![p]);
    }

    #[test]
    fn demo_presets_and_transient_hide() {
        let a = RoomAppearance::default();
        assert_eq!((a.front, a.back, a.edges, a.label), (9, 21, true, true));
        assert_eq!(RoomAppearance::HIDDEN.restored(), a);
        for style in [a, RoomAppearance::OUTLINE, RoomAppearance::FILL] {
            assert_eq!(style.restored(), style);
        }
        assert_eq!(RoomAppearance { front: 255, ..a }.restored().front, 100);
    }
}
