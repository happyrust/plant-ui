//! 空间查询共用的请求、回包与结果。面板草稿与上一次成功提交的条件独立。
use crate::{RefU64, TubeSegment, room_tree::*};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    Point([f64; 3]),
    Selected(RefU64),
    Object(RefU64, bool),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Spec,
    Distance,
    Name,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub origin: Origin,
    pub nearby: bool,
    pub metres: f64,
    pub cube: bool,
    pub intersections: bool,
    pub rooms: Vec<RefU64>,
    pub specs: Vec<i64>,
    pub nouns: String,
    pub keyword: String,
    pub negative: bool,
    pub loaded: bool,
    pub visible: bool,
    pub list: bool,
    pub show_rooms: bool,
    pub sort: Sort,
    pub page: usize,
    pub size: usize,
}
impl Default for Query {
    fn default() -> Self {
        Self {
            origin: Origin::Point([0.; 3]),
            nearby: false,
            metres: 5.,
            cube: false,
            intersections: false,
            rooms: vec![],
            specs: vec![],
            nouns: String::new(),
            keyword: String::new(),
            negative: false,
            loaded: false,
            visible: false,
            list: false,
            show_rooms: false,
            sort: Sort::Spec,
            page: 1,
            size: 100,
        }
    }
}
impl Query {
    pub fn validate(&self) -> Result<(), String> {
        if !(0.001..=100.).contains(&self.metres) {
            return Err("距离须为 0.001 至 100 米".into());
        }
        if self.list && (!(1..=1000).contains(&self.size) || self.page == 0) {
            return Err("每页应为 1 至 1000 项".into());
        }
        match self.origin {
            Origin::Point(p) if !p.iter().all(|v| v.is_finite()) => {
                Err("请输入有效的毫米坐标".into())
            }
            Origin::Object(r, _) | Origin::Selected(r) if !r.is_valid() => {
                Err("请选择构件或输入有效编号".into())
            }
            _ => Ok(()),
        }
    }
    pub fn source(&self) -> Option<RefU64> {
        if let Origin::Object(r, _) = self.origin {
            Some(r)
        } else {
            None
        }
    }
}
pub fn parse_id(raw: &str) -> Option<RefU64> {
    let s = raw.trim().trim_start_matches('=');
    let (a, b) = s.split_once('_').or_else(|| s.split_once('/'))?;
    let r = RefU64::from_two_nums(a.parse().ok()?, b.parse().ok()?);
    r.is_valid().then_some(r)
}
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}
impl Point {
    pub fn mm(self) -> [f64; 3] {
        [self.x, self.y, self.z]
    }
}
#[derive(Debug, Clone, Deserialize)]
pub struct Item {
    pub refno: String,
    pub dbnum: u32,
    pub noun: String,
    pub name: Option<String>,
    pub distance: f64,
    pub aabb: Aabb,
    #[serde(default)]
    pub spec_value: i64,
}
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Page {
    pub match_revision: Option<String>,
    pub center: Option<Point>,
    pub coverage: Option<String>,
    pub total_count: usize,
    pub results: Vec<Item>,
    pub has_more: bool,
    #[serde(default)]
    pub truncated_candidates: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub filter_options: Facets,
}
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Facets {
    #[serde(default)]
    pub spec_values: Vec<Facet<i64>>,
    #[serde(default)]
    pub nouns: Vec<Facet<String>>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Facet<T> {
    pub value: T,
    pub count: usize,
}
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Ids {
    pub match_revision: Option<String>,
    pub total_count: usize,
    pub refnos: Vec<String>,
    #[serde(default)]
    pub truncated_results: bool,
    #[serde(default)]
    pub by_dbnum: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub by_spec_value: HashMap<String, Vec<String>>,
}
#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub models: HashMap<RefU64, bool>,
    pub tubes: HashMap<RefU64, HashMap<TubeSegment, bool>>,
    /// 只有整组已渲染成员都隐藏时才视为隐藏。缺少几何的容器也能据此判断。
    hidden_scopes: HashSet<RefU64>,
    tube_bounds: HashMap<RefU64, Vec<TubeBounds>>,
}

#[derive(Debug, Clone)]
struct TubeBounds {
    segment: TubeSegment,
    min: [f64; 3],
    max: [f64; 3],
}
impl Scene {
    /// 未装载的模型没有回执；只有已确认隐藏的几何才会暂时撤下标注。
    pub fn hit_hidden(&self, id: RefU64, segment: Option<&TubeSegment>) -> bool {
        self.models.get(&id) == Some(&false)
            || self.hidden_scopes.contains(&id)
            || segment.and_then(|key| self.tubes.get(&id)?.get(key)) == Some(&false)
    }

    pub fn sync_hidden_scopes(&mut self, scopes: &HashMap<RefU64, Vec<RefU64>>) {
        self.hidden_scopes.clear();
        for (&root, members) in scopes {
            if members.as_slice() == [root] {
                continue;
            }
            let mut rendered = members.iter().filter_map(|id| self.models.get(id));
            if rendered.next() == Some(&false) && rendered.all(|visible| !visible) {
                self.hidden_scopes.insert(root);
            }
        }
    }

    pub fn remember_tubes(&mut self, records: &[crate::ModelRecord]) {
        for record in records {
            let Some(segment) = &record.tube else {
                continue;
            };
            let bounds = &record.world_aabb;
            self.tube_bounds
                .entry(record.refno.refno())
                .or_default()
                .push(TubeBounds {
                    segment: segment.clone(),
                    min: std::array::from_fn(|axis| f64::from(bounds.mins[axis])),
                    max: std::array::from_fn(|axis| f64::from(bounds.maxs[axis])),
                });
        }
    }

    pub fn forget_models(&mut self, ids: &[RefU64]) {
        for id in ids {
            self.models.remove(id);
            self.tubes.remove(id);
            self.tube_bounds.remove(id);
            self.hidden_scopes.remove(id);
        }
    }

    fn endpoint_hidden(&self, root: &str, leaf: Option<&str>, point: Point) -> bool {
        let root = parse_id(root);
        let leaf = leaf.and_then(parse_id);
        if let Some(id) = leaf.or(root) {
            if let Some(&visible) = self.models.get(&id) {
                if !visible {
                    return true;
                }
                // 净距回包对直段只给 BRAN。落点同时在多个包围盒内时，
                // 只要还有一段可见或尚无回执，就不能断定该测点已隐藏。
                if let (Some(bounds), Some(states)) =
                    (self.tube_bounds.get(&id), self.tubes.get(&id))
                {
                    let xyz = point.mm();
                    let mut matched = false;
                    for tube in bounds {
                        if (0..3)
                            .all(|i| xyz[i] >= tube.min[i] - 0.1 && xyz[i] <= tube.max[i] + 0.1)
                        {
                            if states.get(&tube.segment) != Some(&false) {
                                return false;
                            }
                            matched = true;
                        }
                    }
                    return matched;
                }
                return false;
            }
            if self.hidden_scopes.contains(&id) {
                return true;
            }
        }
        root.is_some_and(|id| {
            self.hidden_scopes.contains(&id)
                || (!self.tubes.contains_key(&id) && self.hit_hidden(id, None))
        })
    }

    pub fn keep(&self, q: &Query, r: RefU64) -> bool {
        (!q.loaded && !q.visible) || self.models.get(&r).is_some_and(|v| !q.visible || *v)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Load,
    Show,
    Hide,
    Only,
    Isolate,
    Locate,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Targets {
    pub op: Op,
    pub ids: Vec<RefU64>,
    pub focus: Option<Aabb>,
}

/// 编号清单只含构件。用于绘制直管的分支根单独加入场景目标。
#[derive(Debug, Default, Clone)]
pub struct BulkScope {
    pub components: Vec<RefU64>,
    pub models: Vec<RefU64>,
    pub missing: bool,
}

impl BulkScope {
    pub fn filtered<'a>(nodes: impl IntoIterator<Item = &'a RoomTreeNode>) -> Self {
        let mut scope = Self::default();
        let mut seen = HashSet::new();
        let mut branches = Vec::new();
        for node in nodes {
            if !node.leaves_inline || !pending_leaf_nodes_under(node).is_empty() {
                scope.missing = true;
            }
            scope.components.extend(
                refnos_under(node)
                    .into_iter()
                    .filter(|id| id.is_valid() && seen.insert(*id)),
            );
            branches.extend(bran_units_under(node));
        }
        if scope.missing {
            // 仅有部分明细时没有可执行的操作集合。
            scope.components.clear();
        } else {
            scope.models.clone_from(&scope.components);
            scope.models.extend(
                branches
                    .into_iter()
                    .filter(|id| id.is_valid() && seen.insert(*id)),
            );
        }
        scope
    }
}

impl Targets {
    pub fn prepare(&mut self, query: Option<&Query>) -> bool {
        let mut seen = HashSet::new();
        self.ids.retain(|id| id.is_valid() && seen.insert(*id));
        if self.ids.is_empty() {
            return false;
        }
        if matches!(self.op, Op::Only | Op::Isolate)
            && let Some(Origin::Object(source, true)) = query.map(|q| &q.origin)
            && source.is_valid()
            && seen.insert(*source)
        {
            self.ids.push(*source);
        }
        true
    }
    pub fn needs_confirmation(&self) -> bool {
        self.ids.len() > LARGE_LOAD_CONFIRM_THRESHOLD
    }
}
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Complete,
    Along(crate::branch_structure::Event),
    Submit(Query),
    Change(Query),
    Expand(LeafSelector),
    Clear,
    Cancel,
    Pick(Option<bool>),
    Picked(RefU64, [f32; 3]),
    Scene(Targets),
    Confirm(bool),
    Restore,
    Room(RefU64),
    Tube(RefU64, TubeSegment, bool),
    Measure(RefU64, RefU64),
    Toggle(usize),
    Remove(usize),
    Save,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Version {
    pub hits: Option<String>,
    pub tree: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Search {
    pub query: Query,
    pub complete: bool,
    pub only: Option<LeafSelector>,
    pub previous: Version,
    pub scene: Scene,
}
#[derive(Debug, Clone, Default)]
pub struct Response {
    pub tree: Option<TreeResponse>,
    pub page: Page,
    pub ids: Ids,
    pub notes: Vec<String>,
    pub all: Vec<RefU64>,
    pub refreshed: bool,
    pub memberships: HashMap<RefU64, Vec<String>>,
    pub room_names: Vec<(RefU64, String, usize)>,
    pub resolved: Option<Origin>,
}
impl Response {
    pub fn version(&self) -> Version {
        Version {
            hits: self
                .tree
                .as_ref()
                .and_then(|t| t.match_revision.clone())
                .or_else(|| self.page.match_revision.clone()),
            tree: self.tree.as_ref().and_then(|t| t.tree_revision.clone()),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Measurement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_leaf_refno: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_leaf_refno: Option<String>,
    pub distance_mm: f64,
    pub source_point: Point,
    pub target_point: Point,
    pub intersects: bool,
}
impl Measurement {
    pub fn valid(&self) -> bool {
        self.distance_mm.is_finite()
            && self.distance_mm >= 0.
            && self
                .source_point
                .mm()
                .into_iter()
                .chain(self.target_point.mm())
                .all(|v| (v as f32).is_finite())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub source: String,
    pub target: String,
    pub value: Measurement,
    pub hidden: bool,
    #[serde(skip)]
    pub current: bool,
}
impl Record {
    pub fn follows_hidden_model(&self, scene: &Scene) -> bool {
        scene.endpoint_hidden(
            &self.source,
            self.value.source_leaf_refno.as_deref(),
            self.value.source_point,
        ) || scene.endpoint_hidden(
            &self.target,
            self.value.target_leaf_refno.as_deref(),
            self.value.target_point,
        )
    }

    pub fn drawable(&self, scene: &Scene) -> bool {
        !self.hidden && self.value.valid() && !self.follows_hidden_model(scene)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Results {
    pub revision: u64,
    pub completing: bool,
    pub along: crate::branch_structure::Along,
    pub prefill: Option<Query>,
    pub serial: u64,
    pub pending: Option<Query>,
    pub expanding: Option<LeafSelector>,
    pub detail_error: Option<(LeafSelector, String)>,
    pub query: Option<Query>,
    pub error: Option<String>,
    pub data: Response,
    pub nodes: Vec<RoomTreeNode>,
    pub summary: String,
    /// 去重的构件与 BRAN 根，树的工具栏直接使用，避免每帧展开整个结果。
    pub scene_ids: Vec<RefU64>,
    pub scene_note: Option<String>,
    pub catalog: Vec<RoomListItem>,
    pub scene: Scene,
    pub confirm: Option<Targets>,
    pub restore: bool,
    pub picking: Option<bool>,
    pub input: Option<(u64, Origin)>,
    pub generation: u64,
    pub records: Vec<Record>,
    pub measuring: Option<(RefU64, RefU64)>,
    pub storage_error: Option<String>,
    pub measurement_error: Option<String>,
    pub measure_epoch: u64,
}
impl Results {
    pub fn clear_if_changed(&mut self) {
        if self.pending.is_some() || self.query.is_some() {
            self.clear();
            self.error = Some("模型已刷新，请重新执行空间查询".into());
        }
    }
    pub fn reset(&mut self) {
        let serial = self.serial.wrapping_add(1);
        let generation = self.generation.wrapping_add(1);
        let measure_epoch = self.measure_epoch.wrapping_add(1);
        *self = Self {
            serial,
            generation,
            measure_epoch,
            ..Default::default()
        }
    }
    pub fn cancel(&mut self) {
        self.completing = false;
        self.serial = self.serial.wrapping_add(1);
        self.pending = None;
        self.expanding = None;
        self.detail_error = None;
        self.confirm = None;
        self.picking = None;
        self.error = None;
    }
    pub fn clear(&mut self) {
        self.cancel();
        self.query = None;
        self.data = Response::default();
        self.nodes.clear();
        self.summary.clear();
        self.scene_ids.clear();
        self.scene_note = None;
    }
    pub fn input(&mut self, origin: Origin) {
        let id = self.input.as_ref().map_or(1, |(n, _)| n.wrapping_add(1));
        self.input = Some((id, origin));
        self.picking = None;
    }
    pub fn receive(&mut self, serial: u64, response: Result<Response, String>) {
        if serial != self.serial {
            return;
        }
        let Some(query) = self.pending.take() else {
            return;
        };
        self.completing = false;
        let expanding = self.expanding.take();
        let mut data = match response {
            Err(e) => {
                if let Some(only) = expanding {
                    self.detail_error = Some((only, e));
                } else {
                    self.error = Some(e);
                }
                return;
            }
            Ok(data) => data,
        };
        if !data.refreshed
            && self.query.as_ref() == Some(&query)
            && let (Some(old), Some(part)) = (&self.data.tree, &data.tree)
            && part.inlined.is_some()
        {
            if old.tree_revision.is_none()
                || old.tree_revision != part.tree_revision
                || old.match_revision != part.match_revision
            {
                self.error = Some("模型已变化，请重新查询".into());
                return;
            }
            let merged = merge_tree_leaves(old, part);
            self.data.tree = Some(merged);
        } else {
            if data.refreshed {
                data.notes.push("模型版本变化，已按原条件重新查询".into());
            }
            self.data = data;
        }
        self.query = Some(query);
        self.error = None;
        self.rebuild();
    }
    pub fn rebuild(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.confirm = None;
        self.nodes.clear();
        self.scene_ids.clear();
        let data = &self.data;
        if self.query.as_ref().is_some_and(|q| q.list) {
            self.summary = format!(
                "共 {} 项 · 本页 {} 项",
                data.page.total_count,
                data.page.results.len()
            );
            return;
        }
        let Some(tree) = &data.tree else { return };
        let mut specs = HashSet::new();
        let mut units = HashSet::new();
        let mut rooms = 0;
        for entry in &tree.rooms {
            for spec in &entry.specs {
                if spec.spec_value != 0 {
                    specs.insert(spec.spec_value);
                }
                for group in &spec.unit_types {
                    for unit in &group.units {
                        units.insert(&unit.refno);
                    }
                }
            }
            let assigned = entry.refno != "unassigned";
            let id = if assigned {
                let Some(id) = parse_id(&entry.refno) else {
                    self.error = Some("存在无效房间编号".into());
                    continue;
                };
                rooms += 1;
                id
            } else {
                RefU64(0)
            };
            let mut node = flatten_entry(id, tree, None, entry);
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
        self.scene_ids.clone_from(&data.all);
        let mut seen: HashSet<_> = data.all.iter().copied().collect();
        self.scene_ids.extend(
            self.nodes
                .iter()
                .flat_map(bran_units_under)
                .filter(|v| seen.insert(*v)),
        );
        self.summary = format!(
            "{} 房间 · {} 专业 · {} 单元 · {} 构件",
            rooms,
            specs.len(),
            units.len(),
            tree.total_count
        );
        if let Some(n) = tree.total_tube_count {
            self.summary.push_str(&format!(" · {n} 段直管"));
        }
    }
}

/// 场景过滤只在明细完整后运行。管段身份独立于构件，跨房重复行只计一次。
pub fn filter_tree(tree: &mut TreeResponse, q: &Query, scene: &Scene) -> HashSet<RefU64> {
    let keep = |l: &TreeLeaf| parse_id(&l.refno).is_some_and(|id| scene.keep(q, id));
    let mut ids = HashSet::new();
    let mut tubes = HashSet::new();
    for room in &mut tree.rooms {
        for spec in &mut room.specs {
            for g in &mut spec.unit_types {
                for u in &mut g.units {
                    let items = u.elements.get_or_insert_with(Vec::new);
                    items.retain(keep);
                    ids.extend(items.iter().filter_map(|l| parse_id(&l.refno)));
                    u.count = items.len();
                    let segments = u.tubes.get_or_insert_with(Vec::new);
                    let bran = parse_id(&u.refno);
                    segments.retain(|t| {
                        let Some(b) = bran else { return false };
                        let key = TubeSegment {
                            ordinal: t.ordinal,
                            from: t.from.clone(),
                            to: t.to.clone(),
                        };
                        let yes = scene
                            .tubes
                            .get(&b)
                            .and_then(|s| s.get(&key))
                            .is_some_and(|shown| !q.visible || *shown);
                        if yes {
                            tubes.insert((b, key));
                        }
                        yes
                    });
                    u.tube_count = u.tube_count.map(|_| segments.len());
                    u.min_distance = items
                        .iter()
                        .map(|l| l.distance)
                        .chain(segments.iter().map(|t| t.distance))
                        .reduce(f64::min)
                        .unwrap_or_default();
                }
                g.units
                    .retain(|u| u.count > 0 || u.tube_count.unwrap_or(0) > 0);
                g.count = g.units.iter().map(|u| u.count).sum();
                g.tube_count = g
                    .tube_count
                    .map(|_| g.units.iter().filter_map(|u| u.tube_count).sum());
            }
            spec.unit_types.retain(|g| !g.units.is_empty());
            for g in &mut spec.others.by_noun {
                let items = g.elements.get_or_insert_with(Vec::new);
                items.retain(keep);
                ids.extend(items.iter().filter_map(|l| parse_id(&l.refno)));
                g.count = items.len();
                g.min_distance = items.first().map_or(0., |i| i.distance);
            }
            spec.others.by_noun.retain(|g| g.count > 0);
            spec.others.count = spec.others.by_noun.iter().map(|g| g.count).sum();
            spec.count = spec.others.count + spec.unit_types.iter().map(|g| g.count).sum::<usize>();
            spec.tube_count = spec
                .tube_count
                .map(|_| spec.unit_types.iter().filter_map(|g| g.tube_count).sum());
        }
        room.specs
            .retain(|s| s.count > 0 || s.tube_count.unwrap_or(0) > 0);
        room.count = room.specs.iter().map(|s| s.count).sum();
        room.tube_count = room
            .tube_count
            .map(|_| room.specs.iter().filter_map(|s| s.tube_count).sum());
    }
    tree.rooms.retain(|r| {
        !r.specs.is_empty() || (q.intersections && r.intersects_range && r.refno != "unassigned")
    });
    tree.total_count = ids.len();
    tree.total_tube_count = tree.total_tube_count.map(|_| tubes.len());
    tree.leaves_inline = true;
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn make_models(count: u32) -> Vec<RefU64> {
        (1..=count)
            .map(|n| RefU64::from_two_nums(24381, n))
            .collect()
    }

    #[test]
    fn scene_targets_are_stable_and_deduplicated() {
        let ids = make_models(2);
        let mut group = Targets {
            op: Op::Hide,
            ids: vec![ids[1], RefU64(0), ids[0], ids[1]],
            focus: None,
        };
        assert!(group.prepare(None));
        assert_eq!(group.ids, [ids[1], ids[0]]);
    }

    #[test]
    fn no_empty_mask_even_when_centreline_is_retained() {
        let query = Query {
            origin: Origin::Object(make_models(1)[0], true),
            ..Default::default()
        };
        let mut group = Targets {
            op: Op::Only,
            ids: vec![],
            focus: None,
        };
        assert!(!group.prepare(Some(&query)));
        assert!(group.ids.is_empty());
    }

    #[test]
    fn threshold_counts_the_extra_branch_once() {
        let query = Query {
            origin: Origin::Object(make_models(201)[200], true),
            ..Default::default()
        };
        for op in [Op::Load, Op::Show, Op::Hide, Op::Isolate, Op::Only] {
            let mut group = Targets {
                op,
                ids: make_models(200),
                focus: None,
            };
            assert!(group.prepare(Some(&query)));
            assert!(group.prepare(Some(&query)));
            let extra = matches!(op, Op::Only | Op::Isolate);
            assert_eq!(group.ids.len(), 200 + usize::from(extra));
            assert_eq!(group.needs_confirmation(), extra);
        }
    }

    #[test]
    fn updated_data_invalidates_confirmation() {
        let mut r = Results {
            confirm: Some(Targets {
                op: Op::Hide,
                ids: make_models(1),
                focus: None,
            }),
            ..Default::default()
        };
        r.rebuild();
        assert_eq!(r.revision, 1);
        assert!(r.confirm.is_none());
    }

    #[test]
    fn cancelled_completion_cannot_overwrite_new_result() {
        let mut r = Results {
            completing: true,
            pending: Some(Query::default()),
            ..Default::default()
        };
        r.cancel();
        r.receive(
            0,
            Ok(Response {
                all: make_models(3),
                ..Default::default()
            }),
        );
        assert!(!r.completing && r.data.all.is_empty());
    }

    #[test]
    fn boundaries() {
        let mut q = Query::default();
        for n in [0.001, 5., 100.] {
            q.metres = n;
            assert!(q.validate().is_ok())
        }
        for n in [0., 100.1, f64::NAN] {
            q.metres = n;
            assert!(q.validate().is_err())
        }
        q.metres = 5.;
        q.origin = Origin::Point([-100., 0., f64::INFINITY]);
        assert!(q.validate().is_err());
        assert_eq!(parse_id("=24381/145018"), parse_id("24381_145018"));
        assert!(parse_id("123").is_none());
    }
    #[test]
    fn empty_room_and_stale_reply() {
        let mut state = Results {
            pending: Some(Query::default()),
            ..Default::default()
        };
        state.receive(1, Err("迟到".into()));
        assert!(state.pending.is_some());
        let tree=serde_json::from_value(json!({"room_intersections":"complete","rooms":[{"refno":"7997_320","room_num":"R320","count":0,"intersects_range":true},{"refno":"unassigned","room_num":"","count":0}]})).unwrap();
        state.receive(
            0,
            Ok(Response {
                tree: Some(tree),
                ..Default::default()
            }),
        );
        assert_eq!(state.nodes[0].meta, "仅范围相交");
        assert!(state.nodes[0].children.is_empty() && state.nodes[1].refno.is_none());
        assert!(state.summary.starts_with("1 房间"));
        state.clear();
        state.receive(0, Err("迟到".into()));
        assert!(state.query.is_none() && state.error.is_none());
    }
    #[test]
    fn unloaded_and_partly_shown_containers_do_not_suppress_unrelated_measurements() {
        let root = parse_id("1_1").unwrap();
        let a = parse_id("1_2").unwrap();
        let b = parse_id("1_3").unwrap();
        let scopes = HashMap::from([(root, vec![a, b]), (a, vec![a])]);
        let mut scene = Scene::default();
        scene.sync_hidden_scopes(&scopes);
        assert!(!scene.hit_hidden(root, None));
        scene.models.extend([(a, false), (b, true)]);
        scene.sync_hidden_scopes(&scopes);
        assert!(!scene.hit_hidden(root, None));
        assert!(scene.hit_hidden(a, None));
        scene.models.insert(b, false);
        scene.sync_hidden_scopes(&scopes);
        assert!(scene.hit_hidden(root, None));
        scene.models.insert(a, true);
        scene.sync_hidden_scopes(&scopes);
        assert!(!scene.hit_hidden(root, None));
    }

    #[test]
    fn clearance_uses_the_segment_at_the_actual_source_point_and_handles_ambiguity() {
        let mut scene = Scene::default();
        let branch = parse_id("24381_146830").unwrap();
        let segment = TubeSegment {
            from: "24381_146833".into(),
            to: "24381_146836".into(),
            ordinal: 0,
        };
        let neighbour = TubeSegment {
            ordinal: 1,
            ..segment.clone()
        };
        let bounds = TubeBounds {
            segment: segment.clone(),
            min: [7831., 9196., 24217.],
            max: [7852., 12087., 24253.],
        };
        scene.models.insert(branch, true);
        scene.tube_bounds.insert(branch, vec![bounds.clone()]);
        scene.tubes.insert(
            branch,
            HashMap::from([(segment, false), (neighbour.clone(), true)]),
        );
        let hidden = |scene: &Scene| {
            scene.endpoint_hidden(
                "24381_146830",
                Some("24381/146830"),
                Point {
                    x: 7841.612,
                    y: 10980.268,
                    z: 24222.805,
                },
            )
        };
        assert!(hidden(&scene));
        scene
            .tube_bounds
            .get_mut(&branch)
            .unwrap()
            .push(TubeBounds {
                segment: neighbour,
                ..bounds
            });
        assert!(!hidden(&scene));
        scene.models.insert(branch, false);
        assert!(hidden(&scene));
        scene.forget_models(&[branch]);
        assert!(!hidden(&scene));
        scene.hidden_scopes.insert(branch);
        assert!(hidden(&scene));
    }

    #[test]
    fn visible_tubes_do_not_become_components() {
        let room = json!({"refno":"24381_100","room_num":"R1","count":1,"tube_count":1,"specs":[{"spec_value":1,"count":1,"tube_count":1,"unit_types":[{"noun":"BRAN","count":1,"tube_count":1,"units":[{"refno":"24381_10","noun":"BRAN","count":1,"tube_count":1,"min_distance":1,"elements":[{"refno":"24381_11","noun":"VALV","distance":1}],"tubes":[{"ordinal":0,"from":"24381_10","to":"24381_11","from_noun":"BRAN","to_noun":"VALV","distance":2,"length":40,"aabb":{"min":[1,2,3],"max":[2,3,4]}}]}]}]}]});
        let mut other = room.clone();
        other["refno"] = json!("24381_101");
        let mut tree: TreeResponse = serde_json::from_value(
            json!({"rooms":[room,other],"total_count":1,"total_tube_count":1}),
        )
        .unwrap();
        let mut scene = Scene::default();
        scene.models.insert(parse_id("24381_11").unwrap(), false);
        scene
            .tubes
            .entry(parse_id("24381_10").unwrap())
            .or_default()
            .insert(
                TubeSegment {
                    from: "24381_10".into(),
                    to: "24381_11".into(),
                    ordinal: 0,
                },
                true,
            );
        let mut q = Query {
            loaded: true,
            ..Default::default()
        };
        assert_eq!(filter_tree(&mut tree, &q, &scene).len(), 1);
        assert_eq!(tree.rooms.len(), 2);
        q.visible = true;
        assert!(filter_tree(&mut tree, &q, &scene).is_empty());
        assert_eq!(tree.total_tube_count, Some(1));
        assert_eq!(tree.rooms.len(), 2);
        scene.tubes.clear();
        filter_tree(&mut tree, &q, &scene);
        assert!(tree.rooms.is_empty());
    }
}
