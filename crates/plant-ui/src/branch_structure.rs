//! 沿线自动测量的会话结果独立于手工保存的净距。
use crate::{RefU64, room_range::parse_id};
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Reading {
    #[serde(default)]
    pub classification_basis: Option<Basis>,
    #[serde(default)]
    pub pending_reason: Option<String>,
    pub kind: String,
    pub target: String,
    pub spec: i64,
    pub pending: bool,
    pub distance_mm: f32,
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub intersects: bool,
    pub witness: String,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Basis {
    pub site: Option<String>,
    pub zone: Option<String>,
    pub source: String,
    pub axis_from_vertical_deg: Option<f64>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Smart,
    All,
    Current,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mark(pub usize, pub usize);

pub fn folded_key() -> egui::Id {
    egui::Id::new("spatial-along-folded")
}

pub const KINDS: [(&str, &str); 6] = [
    ("wall", "墙"),
    ("column", "柱"),
    ("beam", "梁"),
    ("above", "上方楼板"),
    ("below", "下方楼板"),
    ("unclassified", "类别待核实"),
];
impl Reading {
    pub fn detail(&self) -> String {
        let mut parts = vec![
            match self.spec {
                5 => "土建",
                6 => "结构",
                _ => "专业未知",
            }
            .to_owned(),
        ];
        if let Some(b) = &self.classification_basis {
            if let Some(name) = &b.site {
                parts.push(format!("SITE {name}"));
            }
            if let Some(name) = &b.zone {
                parts.push(format!("ZONE {name}"));
            }
            parts.push(b.source.clone());
            if let Some(deg) = b.axis_from_vertical_deg {
                parts.push(format!("距竖直 {deg:.2}°"));
            }
        }
        if let Some(reason) = &self.pending_reason {
            parts.push(reason.clone());
        }
        if self.witness == "aabb-overlap-center" {
            parts.push("重叠盒中心仅供定位".into());
        }
        parts.join(" · ")
    }
    pub fn label(&self) -> String {
        let kind = KINDS
            .iter()
            .find(|p| p.0 == self.kind)
            .map_or("未分类", |p| p.1);
        let status = if self.pending && self.kind != "unclassified" { "待核实 " } else { "" };
        let mm = if self.intersects {
            "相交".into()
        } else {
            format!(
                "{}{:.2} mm",
                if self.witness == "bounds" { "≈" } else { "" },
                self.distance_mm
            )
        };
        format!("{status}{kind} {mm}")
    }
    fn valid(&self, preview: bool) -> bool {
        parse_id(&self.target).is_some()
            && matches!(self.spec, 0 | 5 | 6)
            && self.pending == (self.spec == 0 || self.kind == "unclassified")
            && KINDS.iter().any(|p| p.0 == self.kind)
            && self.distance_mm.is_finite()
            && self.distance_mm >= 0.
            && (!self.intersects || self.distance_mm == 0.)
            && matches!(
                self.witness.as_str(),
                "bounds" | "vertical-projection" | "aabb-overlap-center" | "closest-points"
            )
            && preview == (self.witness == "bounds")
            && self.from.iter().chain(&self.to).all(|v| v.is_finite())
    }
}
#[derive(Debug, Clone, Deserialize)]
pub struct Segment {
    #[serde(default)]
    pub excluded: usize,
    pub key: String,
    pub noun: String,
    pub order: u32,
    pub readings: Vec<Reading>,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Page {
    #[serde(default)]
    pub skipped_members: Vec<String>,
    pub unit: String,
    pub phase: String,
    pub branch: String,
    pub snapshot: String,
    pub total: usize,
    pub offset: usize,
    pub next: Option<usize>,
    pub segments: Vec<Segment>,
    pub warnings: Vec<String>,
    pub truncated: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub source: RefU64,
    pub radius: f32,
    pub angle: f32,
    pub snapshot: Option<String>,
    pub offset: usize,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Display(Mode),
    Current(usize),
    Focus(Mark),
    Run(Job),
    Clear,
    Stop,
    Filter([bool; 6], bool),
    Hover(Option<(usize, usize)>),
}
#[derive(Clone, Debug)]
pub struct Along {
    pub mode: Mode,
    pub current: usize,
    pub focus: Option<Mark>,
    pub epoch: u64,
    pub job: Option<Job>,
    pub report: Option<Page>,
    pub error: Option<String>,
    pub done: usize,
    pub merge: bool,
    pub filters: [bool; 6],
    pub hover: Option<(usize, usize)>,
}
impl Default for Along {
    fn default() -> Self {
        Self {
            mode: Mode::Smart,
            current: 0,
            focus: None,
            epoch: 0,
            job: None,
            report: None,
            error: None,
            done: 0,
            merge: true,
            filters: [true; 6],
            hover: None,
        }
    }
}
impl Along {
    pub fn clear(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.current = 0;
        self.focus = None;
        self.report = None;
        self.job = None;
        self.done = 0;
        self.error = None;
        self.hover = None;
    }
    pub fn accept(&mut self, mut p: Page) -> Result<(), String> {
        let j = self.job.as_ref().ok_or("计算已取消")?;
        let preview = j.snapshot.is_none();
        let end = j
            .offset
            .checked_add(p.segments.len())
            .ok_or("无效的管段进度")?;
        let branch = parse_id(&p.branch).ok_or("无效管道编号")?;
        let mut keys = std::collections::HashSet::new();
        if !p.segments.iter().all(|s| keys.insert(s.key.as_str()))
            || p.unit != "mm"
            || p.snapshot.is_empty()
            || p.offset != j.offset
            || p.segments.is_empty()
            || end > p.total
            || !p
                .segments
                .iter()
                .all(|s| !s.key.is_empty() && s.readings.iter().all(|r| r.valid(preview)))
        {
            return Err("沿线测量数据无效".into());
        }
        let next = p.next;
        if preview {
            if p.phase != "preview" || p.total != end || next != Some(0) {
                return Err("预览结果不完整".into());
            }
            self.report = Some(p);
        } else {
            let q = self.report.as_mut().ok_or("缺少预览")?;
            if p.phase != "exact"
                || p.branch != q.branch
                || p.total != q.total
                || p.snapshot != q.snapshot
                || next != (end < q.total).then_some(end)
                || p.segments
                    .iter()
                    .zip(&q.segments[j.offset..end])
                    .any(|(s, t)| s.key != t.key || s.order != t.order)
            {
                return Err("模型版本或管段已变，请重新测量".into());
            }
            q.truncated |= p.truncated;
            q.segments.splice(j.offset..end, p.segments.drain(..));
            if self.focus.is_some_and(|m| m.0 >= j.offset && m.0 < end) {
                self.focus = None;
            }
            self.done = end;
        }
        self.hover = None;
        self.job = next.map(|offset| Job {
            offset,
            snapshot: self.report.as_ref().map(|r| r.snapshot.clone()),
            source: branch,
            ..j.clone()
        });
        Ok(())
    }
    pub fn visible(&self, r: &Reading) -> bool {
        KINDS
            .iter()
            .position(|p| p.0 == r.kind)
            .is_some_and(|i| self.filters[i])
    }
    /// 按显示模式收集测量对象。合并文字或避让折叠不应撤下任一目标实体。
    pub fn scene_targets(&self) -> std::collections::HashSet<RefU64> {
        self.marks()
            .into_iter()
            .filter_map(|(_, _, reading)| parse_id(&reading.target))
            .collect()
    }

    pub fn text(&self, i: usize, j: usize, r: &Reading) -> String {
        let active = self.hover == Some((i, j)) || self.focus == Some(Mark(i, j));
        let incomplete = self
            .report
            .as_ref()
            .is_some_and(|p| p.truncated || !p.segments[i].warnings.is_empty());
        format!(
            "{}第{}段 {}{}",
            if active { "▶ " } else { "" },
            i + 1,
            if incomplete { "覆盖不全 " } else { "" },
            r.label()
        )
    }
    pub fn marks(&self) -> Vec<(usize, usize, &Reading)> {
        let mut result: Vec<(usize, usize, &Reading)> = vec![];
        let mut last = std::collections::HashMap::new();
        if let Some(p) = &self.report {
            for (i, s) in p.segments.iter().enumerate() {
                if self.mode == Mode::Current && i != self.current {
                    continue;
                }
                for (j, r) in s.readings.iter().enumerate() {
                    if !self.visible(r) {
                        continue;
                    }
                    let key = (&r.target, &r.kind, r.pending, i < self.done, r.intersects);
                    if self.mode == Mode::Smart
                        && self.merge
                        && !r.intersects
                        && let Some(&(prev, slot)) = last.get(&key)
                        && prev + 1 == i
                    {
                        let index: usize = slot;
                        if r.distance_mm < result[index].2.distance_mm {
                            result[index] = (i, j, r);
                        }
                        last.insert(key, (i, slot));
                    } else {
                        last.insert(key, (i, result.len()));
                        result.push((i, j, r));
                    }
                }
            }
        }
        if let Some((i, j)) = self.hover.or(self.focus.map(|m| (m.0, m.1)))
            && (self.mode != Mode::Current || i == self.current)
            && let Some(r) = self
                .report
                .as_ref()
                .and_then(|p| p.segments.get(i))
                .and_then(|s| s.readings.get(j))
            && self.visible(r)
            && !result.iter().any(|(x, y, _)| (*x, *y) == (i, j))
        {
            result.push((i, j, r));
        }
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserve_rows_but_merge_adjacent_dimensions_and_keep_attention_flags() {
        let row = |key: &str, dist: f32, target: &str| Segment {
            excluded: 0,
            key: key.into(),
            noun: "FTUB".into(),
            order: 0,
            warnings: vec![],
            readings: vec![Reading {
                classification_basis: None,
                pending_reason: None,
                kind: "wall".into(),
                target: target.into(),
                spec: 5,
                pending: false,
                distance_mm: dist,
                from: [0.; 3],
                to: [dist, 0., 0.],
                intersects: false,
                witness: "closest-points".into(),
            }],
        };
        let mut a = Along::default();
        a.report = Some(Page {
            skipped_members: vec![],
            unit: "mm".into(),
            phase: "exact".into(),
            branch: "1_2".into(),
            snapshot: "v".into(),
            total: 4,
            offset: 0,
            next: None,
            truncated: false,
            warnings: vec![],
            segments: vec![
                row("a", 52., "4_1"),
                row("b", 11., "4_1"),
                row("c", 15., "4_2"),
                row("d", 10., "4_1"),
            ],
        });
        a.done = 4;
        assert_eq!(
            a.marks().iter().map(|(i, _, _)| *i).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        let target = |n| RefU64::from_two_nums(4, n);
        assert_eq!(a.scene_targets(), std::collections::HashSet::from([target(1), target(2)]));
        a.mode = Mode::Current;
        a.current = 2;
        assert_eq!(a.scene_targets(), std::collections::HashSet::from([target(2)]));
        a.current = 1;
        assert_eq!(a.scene_targets(), std::collections::HashSet::from([target(1)]));
        assert_eq!(a.marks().len(), 1);
        a.mode = Mode::All;
        assert_eq!(a.marks().len(), 4);
        a.mode = Mode::Smart;
        a.merge = false;
        assert_eq!(a.marks().len(), 4);
        a.filters[0] = false;
        assert!(a.marks().is_empty());
        assert!(a.scene_targets().is_empty());
        a.filters[0] = true;
        a.report.as_mut().unwrap().segments[2].readings[0].pending = true;
        assert!(a.scene_targets().contains(&target(2)));
        a.clear();
        assert!(a.scene_targets().is_empty());
        assert!(a.report.is_none());
    }
    #[test]
    fn stale_batch_cannot_replace_preview() {
        let mut state = Along::default();
        state.job = Some(Job {
            source: RefU64::from_two_nums(1, 2),
            radius: 5000.,
            angle: 5.,
            offset: 0,
            snapshot: None,
        });
        let mut p = Page {
            skipped_members: vec![],
            phase: "preview".into(),
            branch: "1_2".into(),
            offset: 0,
            total: 1,
            next: Some(0),
            snapshot: "s".into(),
            unit: "mm".into(),
            truncated: false,
            warnings: vec![],
            segments: vec![Segment {
                excluded: 0,
                key: "a".into(),
                noun: "TUBI".into(),
                order: 1,
                readings: vec![],
                warnings: vec![],
            }],
        };
        state.accept(p.clone()).unwrap();
        p.phase = "exact".into();
        p.next = None;
        p.snapshot = "v2".into();
        assert!(state.accept(p.clone()).is_err());
        p.snapshot = "s".into();
        state.accept(p).unwrap();
        assert!(state.job.is_none());
        assert_eq!(state.done, 1);
    }
}
