use crate::room_tree::*;
use aios_core::RefU64;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    Point([f64; 3]),
    Object(RefU64, bool),
}
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub origin: Origin,
    pub metres: f64,
    pub cube: bool,
    pub intersections: bool,
}
impl Query {
    pub fn validate(&self) -> Result<(), String> {
        if !(0.001..=100.).contains(&self.metres) {
            return Err("距离须为 0.001 至 100 米".into());
        }
        match self.origin {
            Origin::Point(p) if !p.iter().all(|v| v.is_finite()) => {
                Err("请输入有效的毫米坐标".into())
            }
            Origin::Object(r, _) if !r.is_valid() => Err("请选择构件或输入有效编号".into()),
            _ => Ok(()),
        }
    }
}
#[derive(Debug, Clone, Default)]
pub struct Results {
    pub serial: u64,
    pub query: Option<Query>,
    pub loading: bool,
    pub error: Option<String>,
    pub tree: Option<TreeResponse>,
    pub nodes: Vec<RoomTreeNode>,
    pub summary: String,
}
impl Results {
    pub fn reset(&mut self) {
        *self = Self {
            serial: self.serial.wrapping_add(1),
            ..Default::default()
        }
    }
    pub fn receive(&mut self, serial: u64, response: Result<TreeResponse, String>) {
        if serial != self.serial || !self.loading {
            return;
        }
        self.loading = false;
        let tree = match response {
            Err(e) => {
                self.error = Some(e);
                return;
            }
            Ok(t) => t,
        };
        let tree = if let Some(old) = &self.tree {
            if old.tree_revision.is_none()
                || old.tree_revision != tree.tree_revision
                || old.match_revision != tree.match_revision
            {
                self.error = Some("结果版本发生变化或缺少版本信息，请重新查询".into());
                return;
            }
            merge_tree_leaves(old, &tree)
        } else {
            tree
        };
        let mut specs = HashSet::new();
        let mut units = HashSet::new();
        let mut rooms = 0;
        self.nodes.clear();
        for entry in &tree.rooms {
            for spec in &entry.specs {
                specs.insert(spec.spec_value);
                for group in &spec.unit_types {
                    for unit in &group.units {
                        units.insert(&unit.refno);
                    }
                }
            }
            let assigned = entry.refno != "unassigned";
            let id = if assigned {
                let Some(id) = entry.refno.parse::<RefU64>().ok().filter(RefU64::is_valid) else {
                    self.error = Some("存在无效房间编号".into());
                    continue;
                };
                rooms += 1;
                id
            } else {
                RefU64(0)
            };
            let mut node = flatten_entry(id, &tree, None, entry);
            if !assigned {
                node.refno = None;
                node.label = "未归属房间".into();
                node.hover = node.label.clone()
            }
            if assigned
                && entry.intersects_range
                && entry.count == 0
                && entry.tube_count.unwrap_or(0) == 0
            {
                node.meta = "仅范围相交".into();
                node.children.clear()
            }
            self.nodes.push(node);
        }
        self.summary = format!(
            "{} 房间 · {} 专业 · {} 单元 · {} 构件",
            rooms,
            specs.len(),
            units.len(),
            tree.total_count
        );
        self.tree = Some(tree)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries() {
        let mut q = Query {
            origin: Origin::Point([0.; 3]),
            metres: 0.001,
            cube: false,
            intersections: true,
        };
        for m in [0.001, 5., 100.] {
            q.metres = m;
            assert!(q.validate().is_ok())
        }
        for m in [0., 100.1, f64::NAN] {
            q.metres = m;
            assert!(q.validate().is_err())
        }
    }
    #[test]
    fn empty_room_and_stale_reply() {
        let mut r = Results {
            loading: true,
            ..Default::default()
        };
        r.receive(1, Err("旧查询".into()));
        assert!(r.loading);
        r.receive(0,Ok(serde_json::from_str(r#"{"room_intersections":"complete","rooms":[{"refno":"7997_320","room_num":"R320","count":0,"intersects_range":true},{"refno":"unassigned","room_num":"","count":0}]}"#).unwrap()));
        assert_eq!(r.nodes[0].meta, "仅范围相交");
        assert!(r.nodes[0].children.is_empty());
        assert!(r.nodes[1].refno.is_none());
        assert!(r.summary.starts_with("1 房间"));
    }
}
