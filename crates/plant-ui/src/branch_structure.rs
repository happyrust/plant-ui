//! 沿线自动测量的会话结果独立于手工保存的净距。
use crate::route_settings::{LabelRange, Library, Scope, Settings};
use crate::{RefU64, TubeSegment, room_range::{Scene, parse_id}};
use serde::{Deserialize, Serialize};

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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Smart,
    All,
    Current,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mark(pub usize, pub usize);

pub fn folded_key() -> egui::Id {
    egui::Id::unique("spatial-along-folded")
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
        let status = if self.pending && self.kind != "unclassified" {
            "待核实 "
        } else {
            ""
        };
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
pub struct Reference {
    pub target: String,
    pub kind: String,
    pub spec: i64,
    pub pending: bool,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Segment {
    #[serde(default)]
    pub references: Vec<Reference>,
    #[serde(default)]
    pub excluded: usize,
    pub key: String,
    pub noun: String,
    pub order: u32,
    pub readings: Vec<Reading>,
    pub warnings: Vec<String>,
}
impl Segment {
    fn hidden(&self, scene: &Scene, branch: Option<RefU64>) -> bool {
        // 管件有自己的模型编号。隐式直段的键是 BRAN:起点~终点:序号。
        if let Some(id) = parse_id(&self.key) {
            return scene.hit_hidden(id, None);
        }
        let Some(bran) = branch else { return false };
        if scene.hit_hidden(bran, None) {
            return true;
        }
        let Some(segments) = scene.tubes.get(&bran) else {
            return false;
        };
        let Some((root, tail)) = self.key.split_once(':') else {
            return false;
        };
        let Some((ends, ordinal)) = tail.rsplit_once(':') else {
            return false;
        };
        let Some((from, to)) = ends.split_once('~') else {
            return false;
        };
        let Ok(ordinal) = ordinal.parse() else {
            return false;
        };
        parse_id(root) == Some(bran)
            && segments.get(&TubeSegment {
                ordinal,
                from: from.into(),
                to: to.into(),
            }) == Some(&false)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Page {
    #[serde(default)]
    pub model_snapshot: Option<String>,
    #[serde(default)]
    pub scope: Option<Scope>,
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
    pub scope: Scope,
    pub source: RefU64,
    pub radius: f32,
    pub angle: f32,
    pub snapshot: Option<String>,
    pub offset: usize,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Current(usize),
    Focus(Mark),
    Run(Job),
    Clear,
    Stop,
    Configure(Box<Library>),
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
    pub library: Library,
    pub config_error: Option<String>,
    pub risk_version: String,
    pub risks: std::collections::BTreeMap<(usize, String, String), String>,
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
            library: Library::default(),
            config_error: None,
            risk_version: String::new(),
            risks: Default::default(),
            hover: None,
        }
    }
}
impl Along {
    pub fn clear(&mut self) {
        self.risk_version.clear();
        self.risks.clear();
        self.reset_results();
    }
    pub fn reset_results(&mut self) {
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
        if p.scope.as_ref().map_or_else(
            || j.scope != Settings::default().scope(),
            |scope| *scope != j.scope,
        ) {
            return Err("模型服务未应用测量范围，请升级服务后重算".into());
        }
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
            || !p.segments.iter().all(|s| {
                !s.key.is_empty()
                    && s.readings.iter().all(|r| r.valid(preview))
                    && s.references.iter().all(|r| {
                        parse_id(&r.target).is_some()
                            && matches!(r.spec, 0 | 5 | 6)
                            && r.pending == (r.spec == 0 || r.kind == "unclassified")
                            && KINDS.iter().any(|k| k.0 == r.kind)
                    })
            })
        {
            return Err("沿线测量数据无效".into());
        }
        let next = p.next;
        if preview {
            if p.phase != "preview" || p.total != end || next != Some(0) {
                return Err("预览结果不完整".into());
            }
            let version = format!(
                "{}|{}",
                p.branch,
                p.model_snapshot.as_deref().unwrap_or(&p.snapshot)
            );
            if self.risk_version != version {
                self.risks.clear();
                self.risk_version = version;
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
            for (local, segment) in p.segments.iter().enumerate() {
                for r in segment.readings.iter().filter(|r| r.intersects) {
                    self.risks.insert(
                        (local + j.offset, r.target.clone(), r.kind.clone()),
                        r.label(),
                    );
                }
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
        let cfg = &self.library.current;
        cfg.rule(&r.kind, r.pending, r.spec)
            .is_some_and(|rule| rule.measure)
            && (!cfg.intersections || r.intersects)
    }

    pub fn annotated(&self, r: &Reading) -> bool {
        self.visible(r)
            && self
                .library
                .current
                .rule(&r.kind, r.pending, r.spec)
                .is_some_and(|rule| rule.label)
    }

    pub fn scene_models(&self) -> std::collections::HashMap<RefU64, &str> {
        let mut result = std::collections::HashMap::new();
        let cfg = &self.library.current;
        if let Some(p) = &self.report {
            for (i, s) in p.segments.iter().enumerate() {
                if self.mode == Mode::Current && self.current != i {
                    continue;
                }
                for r in &s.readings {
                    if self.visible(r)
                        && cfg
                            .rule(&r.kind, r.pending, r.spec)
                            .is_some_and(|rule| rule.model)
                        && let Some(id) = parse_id(&r.target)
                    {
                        result.insert(id, r.kind.as_str());
                    }
                }
                if !cfg.intersections {
                    for r in &s.references {
                        if cfg
                            .rule(&r.kind, r.pending, r.spec)
                            .is_some_and(|rule| rule.model && !rule.measure)
                            && let Some(id) = parse_id(&r.target)
                        {
                            result.insert(id, r.kind.as_str());
                        }
                    }
                }
            }
        }
        result
    }

    pub fn scene_targets(&self) -> std::collections::HashSet<RefU64> {
        self.scene_models().into_keys().collect()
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
        self.collect_marks(None)
    }

    /// 模型装载仍按原报告计算。只过滤绘制，避免隐藏目标触发再次自动装载。
    pub fn visible_marks(&self, scene: &Scene) -> Vec<(usize, usize, &Reading)> {
        self.collect_marks(Some(scene))
    }

    fn collect_marks(&self, scene: Option<&Scene>) -> Vec<(usize, usize, &Reading)> {
        let branch = self.report.as_ref().and_then(|p| parse_id(&p.branch));
        let segment_hidden = |s: &Segment| scene.is_some_and(|v| s.hidden(v, branch));
        let show = |r: &Reading| {
            self.annotated(r)
                && !scene
                    .is_some_and(|v| parse_id(&r.target).is_some_and(|id| v.hit_hidden(id, None)))
        };
        let mut result: Vec<(usize, usize, &Reading)> = vec![];
        let mut last = std::collections::HashMap::new();
        let range = self.library.current.label_range;
        if let Some(p) = &self.report {
            for (i, s) in p.segments.iter().enumerate() {
                if (self.mode == Mode::Current && i != self.current) || segment_hidden(s) {
                    continue;
                }
                for (j, r) in s.readings.iter().enumerate() {
                    if !show(r) {
                        continue;
                    }
                    if range != LabelRange::All {
                        let tier = |idx: usize, reading: &Reading| {
                            (
                                reading.pending,
                                idx >= self.done
                                    || p.truncated
                                    || !p.segments[idx].warnings.is_empty(),
                            )
                        };
                        if let Some(prev) = result
                            .iter_mut()
                            .find(|(_, _, old)| range == LabelRange::Nearest || old.kind == r.kind)
                        {
                            let order = tier(i, r)
                                .cmp(&tier(prev.0, prev.2))
                                .then_with(|| r.distance_mm.total_cmp(&prev.2.distance_mm))
                                .then_with(|| i.cmp(&prev.0))
                                .then_with(|| r.target.cmp(&prev.2.target));
                            if order.is_lt() {
                                *prev = (i, j, r);
                            }
                        } else {
                            result.push((i, j, r));
                        }
                        continue;
                    }
                    let key = (&r.target, &r.kind, r.pending, i < self.done, r.intersects);
                    if self.mode == Mode::Smart
                        && self.library.current.merge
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
        if range == LabelRange::All
            && let Some((i, j)) = self.hover.or(self.focus.map(|m| (m.0, m.1)))
            && (self.mode != Mode::Current || i == self.current)
            && let Some(r) = self
                .report
                .as_ref()
                .and_then(|p| p.segments.get(i))
                .filter(|s| !segment_hidden(s))
                .and_then(|s| s.readings.get(j))
            && show(r)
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
    /// 使用模型服务的真实分页回包验证桌面端，不依赖窗口焦点。
    #[test]
    #[ignore = "需要 AMS_ROUTE_FIXTURE_DIR，内含 all、wall、model、civil、long 等分页响应"]
    fn replay_measured_route_settings() {
        let dir = std::path::PathBuf::from(std::env::var_os("AMS_ROUTE_FIXTURE_DIR").unwrap());
        let mut state = Along::default();
        let load =
            |name: &str, state: &mut Along| {
                let pages: Vec<Page> = serde_json::from_slice(
                    &std::fs::read(dir.join(format!("{name}.json"))).unwrap(),
                )
                .unwrap();
                let first = &pages[0];
                let scope = first.scope.clone().unwrap();
                state.reset_results();
                state.library.current = Settings::default();
                for (rule, (key, _)) in state.library.current.rules.iter_mut().zip(KINDS) {
                    rule.change(0, scope.measure_kinds.iter().any(|k| k == key));
                }
                for (enabled, key) in state.library.current.disciplines.iter_mut().zip([
                    "civil",
                    "structure",
                    "pending",
                ]) {
                    *enabled = scope.disciplines.iter().any(|g| g == key);
                }
                state.job = Some(Job {
                    scope,
                    source: parse_id(&first.branch).unwrap(),
                    radius: 5000.,
                    angle: 5.,
                    snapshot: None,
                    offset: 0,
                });
                for page in pages {
                    state.accept(page).unwrap();
                }
                assert!(state.job.is_none());
                assert_eq!(state.report.as_ref().unwrap().total, state.done);
            };
        load("all", &mut state);
        assert_eq!(state.marks().len(), 1);
        let (i, _, nearest) = state.marks()[0];
        assert_eq!((i, nearest.target.as_str()), (2, "17496_105912"));
        assert!((nearest.distance_mm - 128.44).abs() < 0.01);
        assert_eq!(state.risks.len(), 4);
        let original = state.scene_targets();
        assert_eq!(original.len(), 19);
        state.library.current.label_range = LabelRange::PerKind;
        assert_eq!(state.marks().len(), 6);
        assert_eq!(state.scene_targets(), original);
        state.library.current.label_range = LabelRange::All;
        state.mode = Mode::All;
        assert_eq!(state.marks().len(), 63);
        state.mode = Mode::Current;
        state.current = 3;
        state.library.current.label_range = LabelRange::Nearest;
        assert_eq!(state.marks()[0].0, 3);
        assert!((state.marks()[0].2.distance_mm - 137.46).abs() < 0.01);
        state.mode = Mode::Smart;
        load("wall", &mut state);
        assert!(
            state
                .scene_targets()
                .contains(&parse_id("17496_72729").unwrap())
        );
        assert!(state.marks().iter().all(|(_, _, r)| r.kind == "wall"));
        state.library.current.rules[0].change(2, false);
        assert!(state.marks().is_empty());
        assert_eq!(state.risks.len(), 4);
        load("civil", &mut state);
        assert!(state.marks().iter().all(|(_, _, r)| r.spec == 5));
        assert_eq!(state.risks.len(), 4);
        load("model", &mut state);
        assert!(state.marks().is_empty());
        assert!(!state.scene_targets().is_empty());
        load("long", &mut state);
        assert_eq!(state.done, 81);
        assert_eq!(state.marks().len(), 1);
        state.library.current.label_range = LabelRange::All;
        state.mode = Mode::All;
        assert_eq!(state.marks().len(), 117);
        state.clear();
        assert!(state.risks.is_empty() && state.scene_targets().is_empty());
    }

    #[test]
    fn visibility_filters_before_merging_and_attention_cannot_restore_hidden_marks() {
        let reading = |distance| {
            serde_json::json!({
                "kind": "wall", "target": "4_1", "spec": 5, "pending": false,
                "distance_mm": distance, "from": [0.,0.,0.], "to": [distance,0.,0.],
                "intersects": false, "witness": "closest-points"
            })
        };
        let page: Page = serde_json::from_value(serde_json::json!({
            "unit":"mm","phase":"exact","branch":"1_2","snapshot":"v1","total":3,
            "offset":0,"warnings":[],"truncated":false,"segments":[
                {"key":"1_2:1_2~1_3:0","noun":"TUBI","order":0,"readings":[reading(31)],"warnings":[]},
                {"key":"1_3","noun":"BEND","order":1,"readings":[reading(10)],"warnings":[]},
                {"key":"1_2:1_3~1_4:0","noun":"TUBI","order":2,"readings":[reading(22)],"warnings":[]}
            ]
        })).unwrap();
        let mut a = Along {
            report: Some(page),
            done: 3,
            ..Default::default()
        };
        let mut scene = Scene::default();
        let branch = parse_id("1_2").unwrap();
        let elbow = parse_id("1_3").unwrap();
        let wall = parse_id("4_1").unwrap();
        let ids = |a: &Along, scene: &Scene| {
            a.visible_marks(scene)
                .into_iter()
                .map(|(i, _, _)| i)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&a, &scene), [1]);
        scene.models.insert(elbow, false);
        a.hover = Some((1, 0));
        assert_eq!(ids(&a, &scene), [2]);
        a.library.current.label_range = LabelRange::All;
        assert_eq!(ids(&a, &scene), [0, 2]);
        a.hover = None;
        a.focus = Some(Mark(1, 0));
        scene.tubes.entry(branch).or_default().insert(
            TubeSegment {
                ordinal: 0,
                from: "1_3".into(),
                to: "1_4".into(),
            },
            false,
        );
        assert_eq!(ids(&a, &scene), [0]);
        scene.models.insert(wall, false);
        for mode in [Mode::All, Mode::Smart, Mode::Current] {
            a.mode = mode;
            assert!(ids(&a, &scene).is_empty());
            assert!(a.scene_targets().contains(&wall));
        }
        a.mode = Mode::All;
        scene.models.insert(wall, true);
        assert_eq!(ids(&a, &scene), [0]);
        scene.models.insert(branch, false);
        assert!(ids(&a, &scene).is_empty());
        assert_eq!(ids(&a, &Scene::default()), [0, 1, 2]);
    }

    #[test]
    fn preserve_rows_but_merge_adjacent_dimensions_and_keep_attention_flags() {
        let row = |key: &str, dist: f32, target: &str| Segment {
            references: vec![],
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
            model_snapshot: None,
            scope: None,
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
        assert_eq!(a.library.current.label_range, LabelRange::Nearest);
        assert_eq!(a.marks().len(), 1);
        assert_eq!(a.marks()[0].0, 3);
        a.library.current.label_range = LabelRange::PerKind;
        assert_eq!(a.marks().len(), 1);
        a.library.current.label_range = LabelRange::All;
        assert_eq!(
            a.marks().iter().map(|(i, _, _)| *i).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        let target = |n| RefU64::from_two_nums(4, n);
        assert_eq!(
            a.scene_targets(),
            std::collections::HashSet::from([target(1), target(2)])
        );
        a.library.current.rules[0].label = false;
        assert_eq!(a.scene_targets().len(), 2);
        assert!(a.marks().is_empty());
        a.library.current.rules[0].label = true;
        a.mode = Mode::Current;
        a.current = 2;
        assert_eq!(
            a.scene_targets(),
            std::collections::HashSet::from([target(2)])
        );
        a.current = 1;
        assert_eq!(
            a.scene_targets(),
            std::collections::HashSet::from([target(1)])
        );
        assert_eq!(a.marks().len(), 1);
        a.mode = Mode::All;
        assert_eq!(a.marks().len(), 4);
        a.mode = Mode::Smart;
        a.library.current.merge = false;
        assert_eq!(a.marks().len(), 4);
        a.library.current.rules[0].measure = false;
        assert!(a.marks().is_empty());
        assert!(a.scene_targets().is_empty());
        a.library.current.rules[0].measure = true;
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
            scope: Settings::default().scope(),
            source: RefU64::from_two_nums(1, 2),
            radius: 5000.,
            angle: 5.,
            offset: 0,
            snapshot: None,
        });
        let mut p = Page {
            model_snapshot: None,
            scope: None,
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
                references: vec![],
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
