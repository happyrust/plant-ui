//! Read-only model history. References and sessions are deliberately independent of live selection.
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt,
    sync::Arc,
};
use web_time::Instant;

mod cinema;
mod range;
pub use range::{RangePicker, SaveRange};
mod panel;
mod playback;
mod previous;
pub mod targets;
pub use cinema::{
    MovieInput, MovieOutput, Phase, Presentation, SPEED_NAMES, Spot, change_label, reveal_order,
    speed, spots, timeline_position,
};
pub use panel::{entry, show, version_menu};
pub use playback::PlaybackState;
pub use previous::{OutlineState, PreviousOutline};

pub(crate) use panel::{footer, ribbon};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct Id(pub u64);

impl Id {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        let (a, b) = raw
            .strip_prefix('=')
            .unwrap_or(raw)
            .split_once(['_', '/'])
            .ok_or("请输入参考号，如 24384_22399")?;
        let a = a.parse::<u32>().map_err(|_| "无效参考号")?;
        let b = b.parse::<u32>().map_err(|_| "无效参考号")?;
        if a == 0 {
            return Err("无效参考号".into());
        }
        Ok(Self((u64::from(a) << 32) | u64::from(b)))
    }
    pub fn reference(self) -> aios_core::RefU64 {
        aios_core::RefU64::from_two_nums((self.0 >> 32) as u32, self.0 as u32)
    }
    pub fn wire(self) -> String {
        format!("{}%2F{}", self.0 >> 32, self.0 as u32)
    }
}
impl TryFrom<String> for Id {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        Self::parse(&s)
    }
}
impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}_{}", self.0 >> 32, self.0 as u32)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Own,
    Subtree,
}
impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Own => "self",
            Self::Subtree => "subtree",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Pin {
    /// Primary archive frame for a repeated foreign source session.
    #[serde(default)]
    pub archive_sesno: Option<u32>,
    pub dbnum: u32,
    pub sesno: u32,
    pub revision: String,
}
pub type Sources = BTreeMap<u32, Pin>;
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Delta {
    pub changes: Vec<Field>,
    pub owner: Option<[Id; 2]>,
    pub members: Option<Members>,
    pub attributes_unavailable: Option<String>,
    pub complete: Option<bool>,
    pub kind: String,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Field {
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
    #[serde(default)]
    pub stamp: bool,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Members {
    pub added: Vec<Id>,
    pub removed: Vec<Id>,
    pub reordered: bool,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Change {
    pub refno: Id,
    pub name: Option<String>,
    #[serde(default)]
    pub noun: String,
    pub kind: String,
    pub before_owner: Option<Id>,
    pub after_owner: Option<Id>,
    pub source_dbnum: Option<u32>,
    #[serde(default)]
    pub attributes: Vec<String>,
}
impl Change {
    pub fn matches(&self, kind: &str, q: &str) -> bool {
        (kind.is_empty()
            || kind == self.kind
            || (kind == "reparented" && matches!(self.kind.as_str(), "left" | "entered")))
            && (q.is_empty()
                || self.refno.to_string().contains(q)
                || self.noun.to_lowercase().contains(q)
                || self
                    .name
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(q))
                || self.attributes.iter().any(|s| s.to_lowercase().contains(q)))
    }
}
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Save {
    pub sesno: u32,
    /// The containing primary save is needed when drilling into a foreign DB.
    #[serde(default)]
    pub archive_sesno: Option<u32>,
    pub session_time: Option<String>,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default, alias = "impact_kind")]
    pub impact: String,
    pub element_impact: Option<String>,
    pub unit_impact: Option<String>,
    #[serde(default)]
    pub changed_nodes: usize,
    #[serde(default)]
    pub attribute_only: bool,
    #[serde(default)]
    pub change_keys: Vec<Change>,
    #[serde(flatten)]
    pub delta: Delta,
}
#[derive(Debug, Clone)]
pub struct Timeline {
    pub root: Id,
    pub db: u32,
    pub noun: String,
    pub unit: Option<Id>,
    pub scope: Scope,
    pub saves: Vec<Save>,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Summary {
    pub dbnum: u32,
    pub refno: Id,
    pub a: u32,
    pub b: u32,
    pub scope: String,
    pub groups: Vec<Group>,
    pub needs_confirm: bool,
    pub units: UnitCount,
    #[serde(default)]
    pub stats: SummaryCoverage,
    #[serde(default)]
    pub warnings: Vec<String>,
}
#[derive(Default, Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SummaryCoverage {
    pub partial_attributes: usize,
    pub unknown_inputs: usize,
    pub attribute_only_units: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UnitCount {
    pub total: usize,
    pub changed: usize,
    pub complete: bool,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Group {
    pub unit_root: Option<Id>,
    pub unit_name: Option<String>,
    pub unit_noun: Option<String>,
    pub geometry_changed: bool,
    pub rows: Vec<SummaryRow>,
    pub rows_truncated: usize,
    pub counts: Counts,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Counts {
    pub added: usize,
    pub modified: usize,
    pub deleted: usize,
    pub noop: usize,
}
#[derive(Debug, Clone, Deserialize)]
pub struct SummaryRow {
    pub refno: Id,
    pub noun: Option<String>,
    pub status: String,
}
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GeometryReview {
    pub checked: usize,
    pub changed: usize,
    pub remaining: usize,
}

impl Summary {
    /// Never present a partial pair, a stale scene or unverified membership
    /// as a negative result. Each object affects its old and new units once.
    pub fn review(&self, scene: &Scene) -> Option<GeometryReview> {
        let a = scene.a.as_ref()?;
        let b = &scene.b;
        if (a.sesno(), b.sesno()) != (self.a, self.b)
            || a.manifest.pin.revision != b.manifest.pin.revision
            || [a, b].iter().any(|frame| frame.manifest.root != self.refno
                || frame.manifest.pin.dbnum != self.dbnum || frame.scope.as_str() != self.scope)
        {
            return None;
        }
        let mut checked: BTreeSet<_> = self.changed_units().into_iter().collect();
        let mut loaded = BTreeSet::new();
        let mut changed = BTreeSet::new();
        for frame in [a, b] {
            for m in &frame.manifest.units {
                if frame.units.contains_key(&m.unit_refno) {
                    loaded.insert(m.unit_refno);
                } else {
                    checked.remove(&m.unit_refno);
                }
            }
            for p in frame.objects() {
                match scene.diff.get(&p.id) {
                    Some(Difference::Same) => {}
                    Some(_) => { changed.insert(p.unit); }
                    None => { checked.remove(&p.unit); }
                }
            }
        }
        checked.retain(|id| loaded.contains(id));
        Some(GeometryReview {
            checked: checked.len(),
            changed: checked.intersection(&changed).count(),
            remaining: self.units.changed.saturating_sub(checked.len()),
        })
    }
    pub fn changed_units(&self) -> Vec<Id> {
        let mut groups: Vec<_> = self.groups.iter().filter(|g| g.geometry_changed).collect();
        groups.sort_by_key(|g| {
            std::cmp::Reverse(g.counts.added + g.counts.deleted + g.counts.modified)
        });
        groups.into_iter().filter_map(|g| g.unit_root).collect()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Node {
    pub refno: Id,
    pub name: Option<String>,
    pub noun: String,
    pub parent: Option<Id>,
    pub unit: Option<Id>,
    #[serde(default)]
    pub has_children: bool,
    pub source_dbnum: Option<u32>,
}
#[derive(Debug, Clone, Default)]
pub struct Tree {
    /// Only explicit panel → room evidence carried by this pinned tree. Never use live membership.
    pub room_panels: HashMap<Id, Vec<Id>>,
    pub nodes: HashMap<Id, Node>,
    pub children: HashMap<Id, Vec<Id>>,
    pub loaded: HashSet<Id>,
    pub changes: Vec<Change>,
    pub total: usize,
    pub previous: Option<u32>,
    pub sources: Sources,
    pub previous_sources: Sources,
    pub partial: bool,
    /// A pinned, complete membership check can be shared with the displayed
    /// frame without expanding its visible rows or changing the user's selection.
    pub membership: Arc<std::sync::OnceLock<HashSet<Id>>>,
}
impl Tree {
    pub fn add(&mut self, node: Node) -> Result<(), String> {
        if let Some(old) = self.nodes.get(&node.refno) {
            if old != &node {
                return Err("历史节点的归属或版本发生变化".into());
            }
            return Ok(());
        }
        if let Some(parent) = node.parent {
            self.children.entry(parent).or_default().push(node.refno);
        }
        self.nodes.insert(node.refno, node);
        Ok(())
    }
    pub fn rows(&self, root: Id, expanded: &HashSet<Id>, query: &str) -> Vec<(Id, usize)> {
        let q = query.trim().to_lowercase();
        let mut keep = HashSet::new();
        if !q.is_empty() {
            for n in self.nodes.values() {
                if n.refno.to_string().contains(&q)
                    || n.noun.to_lowercase().contains(&q)
                    || n.name
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(&q))
                {
                    let mut cur = Some(n.refno);
                    while let Some(id) = cur {
                        if !keep.insert(id) {
                            break;
                        }
                        cur = self.nodes.get(&id).and_then(|n| n.parent);
                    }
                }
            }
        }
        let mut rows = vec![];
        let mut stack = vec![(root, 0)];
        let mut seen = HashSet::new();
        while let Some((id, depth)) = stack.pop() {
            if !seen.insert(id)
                || !self.nodes.contains_key(&id)
                || (!q.is_empty() && !keep.contains(&id))
            {
                continue;
            }
            rows.push((id, depth));
            if (expanded.contains(&id) || !q.is_empty())
                && let Some(children) = self.children.get(&id)
            {
                stack.extend(children.iter().rev().map(|&c| (c, depth + 1)));
            }
        }
        rows
    }
}
#[derive(Debug, Clone, Deserialize)]
pub struct Member {
    pub unit_refno: Id,
    pub noun: String,
    pub owner: Option<Id>,
    pub reuse_base: bool,
    pub source_dbnum: Option<u32>,
}
#[derive(Debug, Clone)]
pub struct Manifest {
    pub root: Id,
    pub pin: Pin,
    pub sources: Sources,
    pub exists: bool,
    pub units: Vec<Member>,
    pub threshold: usize,
}
impl Manifest {
    pub fn source(&self, db: Option<u32>) -> Option<&Pin> {
        match db {
            Some(d) if d != self.pin.dbnum => self.sources.get(&d),
            _ => Some(&self.pin),
        }
    }
}
#[derive(Debug, Clone, Deserialize)]
pub struct Attribute {
    pub name: String,
    pub display: String,
    #[serde(default)]
    pub is_unset: bool,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Properties {
    pub dbnum: u32,
    pub sesno: u32,
    pub refno: Id,
    pub exists: bool,
    pub complete: Option<bool>,
    pub attributes: Vec<Attribute>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Side {
    A,
    #[default]
    B,
}
impl Side {
    pub fn label(self) -> &'static str {
        if self == Self::A { "A" } else { "B" }
    }
    pub fn index(self) -> usize {
        if self == Self::A { 0 } else { 1 }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Difference {
    Added,
    Deleted,
    Modified,
    #[default]
    Same,
}
impl Difference {
    pub fn text(self) -> &'static str {
        match self {
            Self::Added => "新增",
            Self::Deleted => "删除",
            Self::Modified => "修改",
            Self::Same => "未变化",
        }
    }
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Added => [16, 185, 129],
            Self::Deleted => [244, 63, 94],
            Self::Modified => [245, 158, 11],
            Self::Same => [161, 182, 201],
        }
    }
}
/// One renderable primitive. Transforms stay in millimetres until the Bevy scene root.
#[derive(Debug, Clone)]
pub struct Primitive {
    pub id: Id,
    pub unit: Id,
    pub mesh: String,
    pub world: [f32; 16],
    pub local: [f32; 16],
    pub bounds: [[f32; 3]; 2],
    pub invalid_tube: bool,
    pub ancestors: Vec<Id>,
}
#[derive(Debug, Clone)]
pub struct Unit {
    pub key: String,
    pub primitives: Vec<Primitive>,
}
#[derive(Debug, Clone, Default)]
pub struct Metrics {
    pub manifest_ms: u64,
    pub tree_ms: u64,
    pub geometry_ms: u64,
    pub requests: usize,
    pub reused: usize,
    pub cached: usize,
}
#[derive(Debug, Clone)]
pub struct Frame {
    pub manifest: Arc<Manifest>,
    pub tree: Arc<Tree>,
    pub units: BTreeMap<Id, Arc<Unit>>,
    pub scope: Scope,
    pub metrics: Metrics,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodePresence {
    Present,
    Absent,
    Unread,
}

impl Frame {
    pub fn node_presence(&self, id: Id) -> NodePresence {
        if self.tree.nodes.contains_key(&id) {
            return NodePresence::Present;
        }
        if !self.tree.partial || !self.manifest.exists {
            return NodePresence::Absent;
        }
        if self.units.contains_key(&id) || self.manifest.units.iter().any(|m| m.unit_refno == id) {
            return NodePresence::Present;
        }
        if let Some(index) = self.tree.membership.get() {
            return if index.contains(&id) {
                NodePresence::Present
            } else {
                NodePresence::Absent
            };
        }
        NodePresence::Unread
    }

    /// Only an object with geometry on one side needs the other side's
    /// membership. The manifest already proves that a delivery root exists.
    pub fn needs_membership_from(&self, other: &Self) -> bool {
        if !self.tree.partial || !self.manifest.exists || self.tree.membership.get().is_some() {
            return false;
        }
        let present: HashSet<_> = self
            .objects()
            .map(|p| p.id)
            .chain(self.manifest.units.iter().map(|m| m.unit_refno))
            .collect();
        other
            .objects()
            .any(|p| !present.contains(&p.id) && !self.tree.nodes.contains_key(&p.id))
    }

    pub fn sesno(&self) -> u32 {
        self.manifest.pin.sesno
    }
    pub fn objects(&self) -> impl Iterator<Item = &Primitive> {
        self.units
            .values()
            .flat_map(|u| u.primitives.iter())
            .filter(|p| {
                let root = self.manifest.root;
                if self.scope == Scope::Own {
                    return p.id == root;
                }
                p.id == root
                    || p.unit == root
                    || self.tree.nodes.contains_key(&p.id)
                    || p.ancestors.contains(&root)
                    || (self.tree.partial
                        && self.tree.nodes.get(&root).is_some_and(|n| n.unit.is_none()))
            })
    }
    pub fn pin_for(&self, id: Id) -> Option<&Pin> {
        let db = self
            .tree
            .nodes
            .get(&id)
            .and_then(|n| n.source_dbnum)
            .or_else(|| {
                self.tree
                    .changes
                    .iter()
                    .find(|c| c.refno == id)
                    .and_then(|c| c.source_dbnum)
            })
            .or_else(|| {
                self.units
                    .iter()
                    .find(|(_, unit)| unit.primitives.iter().any(|p| p.id == id))
                    .and_then(|(u, _)| self.manifest.units.iter().find(|m| m.unit_refno == *u))
                    .and_then(|m| m.source_dbnum)
            });
        db.and_then(|n| self.tree.sources.get(&n))
            .or_else(|| self.manifest.source(db))
    }
}
#[derive(Debug, Clone)]
pub struct Scene {
    pub id: u64,
    pub a: Option<Arc<Frame>>,
    pub b: Arc<Frame>,
    pub diff: BTreeMap<Id, Difference>,
}
impl Scene {
    pub fn frame(&self, side: Side) -> &Arc<Frame> {
        if side == Side::A {
            self.a.as_ref().unwrap_or(&self.b)
        } else {
            &self.b
        }
    }
    pub fn new(id: u64, a: Option<Arc<Frame>>, b: Arc<Frame>) -> Self {
        let diff = if let Some(first) = &a {
            differences(first, &b)
        } else {
            BTreeMap::new()
        };
        Self { id, a, b, diff }
    }
}
// A branch can lose its final implicit tube and still exist.
// Never infer a deletion from a page that hasn't arrived yet.
fn one_sided(frame: &Frame, id: Id, missing: Difference) -> Option<Difference> {
    match frame.node_presence(id) {
        NodePresence::Present => Some(Difference::Modified),
        NodePresence::Absent => Some(missing),
        NodePresence::Unread => None,
    }
}

/// A reparented object has one identity across both unit lists. Multiple primitives are a multiset.
pub fn differences(a: &Frame, b: &Frame) -> BTreeMap<Id, Difference> {
    fn signatures(frame: &Frame) -> BTreeMap<Id, Vec<(Id, &str, [u32; 16], [u32; 16], bool)>> {
        let mut map: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for p in frame.objects() {
            map.entry(p.id).or_default().push((
                p.unit,
                p.mesh.as_str(),
                p.world.map(f32::to_bits),
                p.local.map(f32::to_bits),
                p.invalid_tube,
            ));
        }
        for values in map.values_mut() {
            values.sort_unstable()
        }
        map
    }
    let (x, y) = (signatures(a), signatures(b));
    x.keys()
        .chain(y.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|id| {
            let d = match (x.get(&id), y.get(&id)) {
                (None, Some(_)) => one_sided(a, id, Difference::Added)?,
                (Some(_), None) => one_sided(b, id, Difference::Deleted)?,
                (Some(l), Some(r)) if l != r => Difference::Modified,
                _ => Difference::Same,
            };
            Some((id, d))
        })
        .collect()
}
#[derive(Debug, Default, Clone, Copy)]
pub struct Controls {
    pub drag: [f32; 2],
    pub pan: [f32; 2],
    pub zoom: f32,
    pub pick: Option<(Side, [f32; 2])>,
    pub focus: Option<Id>,
    pub fit: bool,
    pub size: [u32; 2],
    /// Visible aspect of the narrower pane when both cameras share a full-width target.
    pub fit_aspect: Option<f32>,
    /// Standard directions are expressed in the same scene coordinates as the main camera.
    pub direction: Option<[f32; 2]>,
    pub toggle_projection: bool,
}
#[derive(Debug, Default, Clone)]
pub struct View {
    pub motion: MovieInput,
    pub status: MovieOutput,
    pub textures: [Option<egui::TextureId>; 2],
    pub split: bool,
    pub side: Side,
    pub diff_only: bool,
    pub hide_changes: bool,
    pub orthographic: bool,
    pub camera_rot: [[f32; 3]; 3],
    pub camera_seed: Option<crate::CameraPose>,
    /// A separate, non-pickable previous snapshot for the explicitly selected deletion.
    pub outline: OutlineState,
    pub ghost_count: usize,
    pub selected_uv: Option<[f32; 2]>,
    pub selected: Option<Id>,
    pub controls: Controls,
    pub progress: (usize, usize),
}
#[derive(Debug, Default, Clone)]
pub struct Position {
    pub range: Option<SaveRange>,
    pub growth: bool,
    pub root: String,
    pub scope: Option<Scope>,
    pub cursor: Option<u32>,
    pub a: Option<u32>,
    pub b: Option<u32>,
    pub speed: usize,
    pub filter: String,
    pub kind: String,
    pub search: String,
    pub zoom: f32,
    pub expanded: HashSet<Id>,
    pub replay: bool,
}
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub enum Tab {
    #[default]
    Saves,
    Changes,
    Attributes,
    Model,
}
#[derive(Debug, Clone)]
pub enum Action {
    ApplyRange(Option<SaveRange>),
    Records,
    FromStart,
    SkipIntro,
    Spot(usize),
    ToggleFull,
    Open(String, Option<Scope>, bool),
    Seek(u32),
    Select(Side, Id),
    Deselect,
    Inspect(Id),
    Pin(Side, u32),
    Resolve(String),
    Compare,
    Render(Vec<Id>),
    ResetPair,
    Confirm(bool),
    Retry,
    Back,
    Return,
    Close,
    Drill(Id),
    Previous(Id),
    Expand(Id),
    SearchTree(String),
    Share,
    Stop,
    Play,
    Cancel,
    RefreshEnvironment,
}
/// Transient layout and list state. Never serialized into the live workspace.
#[derive(Default)]
pub struct Inline {
    pub editing: bool,
    /// A frame swap can change surrounding egui widget IDs during the gesture.
    pub scrubbing: bool,
    pub split_fraction: Option<f32>,
    pub divider_grab: Option<f32>,
    pub tree_closed: bool,
    pub panel_closed: bool,
    pub drawer: Option<Side>,
    pub pan: bool,
    pub more: bool,
    pub detached: bool,
    pub change_filter: String,
    pub change_kind: String,
    pub change_index: HashMap<Id, String>,
    pub density: Option<crate::style::tokens::Density>,
    pub scroll_change: Option<Id>,
    pub scroll_save: bool,
    pub matched: usize,
    pub index_key: Option<(u64, String)>,
    pub rows: [Vec<usize>; 6],
    /// Logical egui coordinates for browser interaction tests, independent of DPI.
    pub bounds: BTreeMap<String, [f32; 4]>,
}
impl Inline {
    pub fn mark(&mut self, key: impl Into<String>, rect: egui::Rect) {
        if cfg!(target_arch = "wasm32") || cfg!(test) {
            self.bounds.insert(
                key.into(),
                [rect.left(), rect.top(), rect.width(), rect.height()],
            );
        }
    }
}
#[derive(Default)]
pub struct Studio {
    pub inline: Inline,
    pub range_picker: Option<RangePicker>,
    pub presentation: Presentation,
    pub preview: Option<Arc<Frame>>,
    pub read_progress: (usize, usize),
    pub pos: Position,
    pub tab: Tab,
    pub timeline: Option<Arc<Timeline>>,
    pub scene: Option<Arc<Scene>>,
    pub view: View,
    pub input: String,
    pub time_input: String,
    pub changes_since: Option<u32>,
    pub frame_changes: [usize; 3],
    pub manual: [String; 2],
    pub tree_input: String,
    pub playback: PlaybackState,
    pub next: Option<Instant>,
    pub error: Option<String>,
    pub notice: String,
    pub busy_detail: bool,
    pub detail_error: Option<String>,
    pub confirm: Option<usize>,
    pub confirm_pair: bool,
    pub can_back: bool,
    pub can_return: bool,
    pub props: Option<Properties>,
    pub delta: Option<(Id, Delta)>,
    pub summary: Option<Summary>,
    pub show_same: bool,
    pub tree_rows: Vec<(Id, usize)>,
    pub side_tab: usize,
    pub link: String,
    pub submitted_at: Option<Instant>,
    pub displayed: usize,
    pub queries: usize,
    pub reuse: usize,
    pub canceled: usize,
    pub viewport_ms: u64,
}
impl Studio {
    pub fn phase(&self) -> Phase {
        if !self.presentation.enabled {
            return Phase::Idle;
        }
        self.playback.phase(
            self.pos.cursor.is_some(),
            self.confirm.is_none(),
            self.error.is_some(),
            &self.view.status,
        )
    }
    pub fn pair(&self) -> Option<(u32, u32)> {
        let (a, b) = (self.pos.a?, self.pos.b?);
        (a > 0 && b > 0 && a != b).then(|| (a.min(b), a.max(b)))
    }
    pub fn active_frame(&self) -> Option<&Frame> {
        self.scene
            .as_ref()
            .map(|sc| sc.frame(self.view.side).as_ref())
    }

    fn index_changes(&mut self) {
        self.inline.index_key = None;
        self.inline.change_index.clear();
        if let Some(scene) = &self.scene {
            self.inline.change_index.extend(
                scene
                    .frame(self.view.side)
                    .tree
                    .changes
                    .iter()
                    .map(|change| (change.refno, change.kind.clone())),
            );
        }
    }

    pub fn select_side(&mut self, side: Side) {
        if self.view.side == side {
            return;
        }
        self.view.side = side;
        self.props = None;
        self.delta = None;
        self.detail_error = None;
        self.index_changes();
        self.update_tree();
    }

    pub fn update_tree(&mut self) {
        self.tree_rows = self
            .scene
            .as_ref()
            .map(|s| {
                let frame = s.frame(self.view.side);
                frame
                    .tree
                    .rows(frame.manifest.root, &self.pos.expanded, &self.pos.search)
            })
            .unwrap_or_default();
    }
    /// Reveal the active branch without accumulating the automatically expanded nodes
    /// in the user's own expansion set over a long playback.
    pub fn follow_change(&mut self, id: Id) {
        let Some(scene) = &self.scene else { return };
        let f = scene.frame(self.view.side);
        if !self.pos.search.is_empty() || !f.tree.nodes.contains_key(&id) {
            return;
        }
        let mut expanded = self.pos.expanded.clone();
        self.presentation.revealed.clear();
        let mut next = f.tree.nodes[&id].parent;
        for _ in 0..f.tree.nodes.len() {
            let Some(p) = next else { break };
            if expanded.insert(p) {
                self.presentation.revealed.insert(p);
            }
            next = f.tree.nodes.get(&p).and_then(|n| n.parent);
        }
        self.tree_rows = f.tree.rows(f.manifest.root, &expanded, "");
        self.presentation.scroll_to = Some(id);
    }
    pub fn set_scene(&mut self, scene: Arc<Scene>) {
        self.preview = None;
        self.changes_since = None;
        self.frame_changes = [0; 3];
        if scene.a.is_none()
            && let Some(old) = &self.scene
            && old.a.is_none()
            && old.b.manifest.root == scene.b.manifest.root
            && old.b.sesno() != scene.b.sesno()
            && self
                .pos
                .range
                .is_none_or(|(start, end)| (start..=end).contains(&old.b.sesno()))
        {
            self.changes_since = Some(old.b.sesno());
            for value in differences(&old.b, &scene.b).values() {
                match value {
                    Difference::Added => self.frame_changes[0] += 1,
                    Difference::Modified => self.frame_changes[1] += 1,
                    Difference::Deleted => self.frame_changes[2] += 1,
                    Difference::Same => {}
                }
            }
        }
        self.view.outline = OutlineState::None;
        self.inline.scroll_save = true;
        self.inline.scroll_change = self.view.selected;
        self.scene = Some(scene);
        self.index_changes();
        self.update_tree()
    }
    pub fn matched(&self) -> Vec<&Save> {
        let kind = &self.pos.kind;
        let q = self.pos.filter.trim().to_lowercase();
        self.saves()
            .iter()
            .filter(|s| {
                (kind.is_empty() && q.is_empty())
                    || s.change_keys.iter().any(|c| c.matches(kind, &q))
                    || ((kind.is_empty()
                        || kind == "metadata" && s.attribute_only
                        || *kind == s.delta.kind)
                        && (s.sesno.to_string().contains(&q)
                            || s.user.to_lowercase().contains(&q)
                            || s.comment.to_lowercase().contains(&q)
                            || s.delta
                                .changes
                                .iter()
                                .any(|f| f.name.to_lowercase().contains(&q))))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
