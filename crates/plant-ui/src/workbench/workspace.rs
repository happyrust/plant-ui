//! Only deliberate user preferences are persisted. Transient narrow docks and selection stay local.
use super::placement::{Panels, Session};
use super::{
    DockSide, DockVisibility, Pane, WorkbenchState, build_dock, normal_splits, tab_active,
};
use crate::style::widgets::prop_ratio_id;
use crate::vm::WorkbenchVm;
use egui::{Id, Ui};
use egui_dock::{DockState, Node, NodeIndex, Surface, Tree};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Profile {
    layout: String,
    project: String,
    last_layout: Option<Layout>,
    last_inspector: Inspector,
    preserve_layout: bool,
    preserve_inspector: bool,
}

#[derive(Clone, Eq, PartialEq, Debug, Serialize, Deserialize)]
struct Layout {
    version: u8,
    visibility: DockVisibility,
    splits: [Option<u16>; 3],
    follow_queue: bool,
    command_split: bool,
    expanded: bool,
    active: Vec<Pane>,
    order: Vec<Pane>,
    #[serde(default)]
    surfaces: Vec<SavedSurface>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    panels: Option<Panels>,
}

#[derive(Clone, Eq, PartialEq, Debug, Serialize, Deserialize)]
struct Inspector {
    version: u8,
    ratio: u16,
    pins: Vec<String>,
}
impl Default for Inspector {
    fn default() -> Self {
        Self {
            version: 1,
            ratio: 400,
            pins: Vec::new(),
        }
    }
}

impl Profile {
    pub(super) fn initialized(&self) -> bool {
        !self.layout.is_empty()
    }
}

fn account(vm: &WorkbenchVm) -> &str {
    if vm.user_profile.user_name.is_empty() {
        &vm.user
    } else {
        &vm.user_profile.user_name
    }
}
fn layout_key(vm: &WorkbenchVm, workspace: usize) -> String {
    version_key(vm, workspace, 1)
}

fn version_key(vm: &WorkbenchVm, workspace: usize, version: u8) -> String {
    let device = if cfg!(target_arch = "wasm32") {
        "web"
    } else {
        "desktop"
    };
    serde_json::to_string(&(account(vm), workspace, device, version)).unwrap_or_default()
}
pub(super) fn project_key(vm: &WorkbenchVm) -> String {
    serde_json::to_string(&(
        account(vm),
        &vm.project_code,
        &vm.project,
        &vm.access_point.mdb,
    ))
    .unwrap_or_default()
}
pub(super) fn pins_id(vm: &WorkbenchVm) -> Id {
    Id::unique("props-pins").with(project_key(vm))
}

fn newer(raw: Option<&String>) -> bool {
    raw.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v.get("version").and_then(|n| n.as_u64()))
        .is_some_and(|v| v > 1)
}

// Store only the topology, never egui's frame-specific rects, focus ids or drag data.
// Rebuild with the public split API after checking the entire set of panes.
#[derive(Clone, Eq, PartialEq, Debug, Serialize, Deserialize)]
struct SavedSurface {
    root: Branch,
    window: Option<[i32; 4]>,
}

#[derive(Clone, Eq, PartialEq, Debug, Serialize, Deserialize)]
enum Branch {
    Tabs(Vec<Pane>),
    Split {
        horizontal: bool,
        fraction: u16,
        children: Box<[Branch; 2]>,
    },
}

impl Branch {
    fn capture(tree: &Tree<Pane>, at: NodeIndex, allowed: &[Pane]) -> Option<Self> {
        match &tree[at] {
            Node::Empty => None,
            Node::Leaf(leaf) => {
                let tabs: Vec<_> = leaf
                    .tabs
                    .iter()
                    .copied()
                    .filter(|p| allowed.contains(p))
                    .collect();
                (!tabs.is_empty()).then_some(Self::Tabs(tabs))
            }
            Node::Vertical(split) | Node::Horizontal(split) => {
                match (
                    Self::capture(tree, at.left(), allowed),
                    Self::capture(tree, at.right(), allowed),
                ) {
                    (Some(a), Some(b)) => Some(Self::Split {
                        horizontal: tree[at].is_horizontal(),
                        fraction: (split.fraction.clamp(0.08, 0.92) * 10000.).round() as u16,
                        children: Box::new([a, b]),
                    }),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    fn validate(&self, remaining: &mut Vec<Pane>, depth: usize) -> bool {
        if depth > 12 {
            return false;
        }
        match self {
            Self::Tabs(tabs) => {
                !tabs.is_empty()
                    && tabs.iter().all(|p| {
                        let Some(i) = remaining.iter().position(|old| old == p) else {
                            return false;
                        };
                        remaining.swap_remove(i);
                        true
                    })
            }
            Self::Split { children, .. } => children
                .iter()
                .all(|child| child.validate(remaining, depth + 1)),
        }
    }
    fn first(&self) -> Vec<Pane> {
        match self {
            Self::Tabs(tabs) => tabs.clone(),
            Self::Split { children, .. } => children[0].first(),
        }
    }
    fn populate(&self, tree: &mut Tree<Pane>, at: NodeIndex) {
        if let Self::Split {
            horizontal,
            fraction,
            children,
        } = self
        {
            let f = (*fraction as f32 / 10000.).clamp(0.08, 0.92);
            let [a, b] = if *horizontal {
                tree.split_right(at, f, children[1].first())
            } else {
                tree.split_below(at, f, children[1].first())
            };
            children[0].populate(tree, a);
            children[1].populate(tree, b);
        }
    }
}

fn detached_layout(
    surfaces: &[SavedSurface],
    standard: &DockState<Pane>,
    size: egui::Vec2,
) -> Option<DockState<Pane>> {
    let mut expected: Vec<_> = standard.iter_all_tabs().map(|(_, p)| *p).collect();
    let main = surfaces.first()?;
    if surfaces.len() > expected.len()
        || main.window.is_some()
        || !surfaces.iter().all(|s| s.root.validate(&mut expected, 0))
        || (!expected.is_empty() && expected.as_slice() != [Pane::History])
    {
        return None;
    }
    let mut dock = DockState::new(main.root.first());
    main.root
        .populate(dock.main_surface_mut(), NodeIndex::root());
    for surface in &surfaces[1..] {
        let [x, y, w, h] = surface.window?;
        let index = dock.add_window(surface.root.first());
        surface.root.populate(&mut dock[index], NodeIndex::root());
        let extent = egui::vec2(w as f32, h as f32)
            .max(egui::vec2(160., 96.))
            .min(size);
        let pos = egui::vec2(x as f32, y as f32)
            .min(size - extent)
            .max(egui::Vec2::ZERO);
        dock.get_window_state_mut(index)?
            .set_position(pos.to_pos2())
            .set_size(extent);
    }
    // Layouts saved before the history tab existed must retain their detached
    // windows. Insert only that missing tab alongside the increment records.
    if expected.as_slice() == [Pane::History] {
        let mut restored = false;
        for (_, node) in dock.iter_all_nodes_mut() {
            if let Some(tabs) = node.tabs_mut()
                && tabs.iter().any(|p| *p == Pane::IncrementRecords) {
                node.append_tab(Pane::History);
                restored = true;
                break;
            }
        }
        if !restored { return None; }
    }
    Some(dock)
}

impl WorkbenchState {
    fn standard_positions(&self) -> bool {
        let root = NodeIndex::root();
        let top = if self.vis.bottom { root.left() } else { root };
        let center = if self.vis.left { top.right() } else { top };
        let viewport = if self.vis.right {
            center.left()
        } else {
            center
        };
        self.dock.iter_all_tabs().all(|(path, p)| {
            path.node
                == match super::dock_side_of(*p) {
                    None => viewport,
                    Some(DockSide::Left) => top.left(),
                    Some(DockSide::Right) => center.right(),
                    Some(DockSide::Bottom) if !self.split_command => root.right(),
                    Some(DockSide::Bottom) if *p == Pane::CommandLine => root.right().left(),
                    Some(DockSide::Bottom) => root.right().right(),
                }
        })
    }

    fn snapshot(&self) -> Layout {
        let mut visibility = self.vis;
        if self.auto_properties {
            visibility.right = false;
        }
        if self.follow_queue {
            visibility.bottom = true;
        }
        let order: Vec<_> = self
            .dock
            .iter_all_tabs()
            .map(|(_, p)| *p)
            .filter(|p| !(self.auto_properties && super::dock_side_of(*p) == Some(DockSide::Right)))
            .filter(|p| !(self.follow_queue && super::dock_side_of(*p) == Some(DockSide::Bottom)))
            .collect();
        let active = order
            .iter()
            .copied()
            .filter(|p| tab_active(&self.dock, *p))
            .collect();
        // Standard layouts use the adaptive widths above. Keep custom splits and floating
        // windows only when the user has actually rearranged the standard groups.
        let mut surfaces = Vec::new();
        if !self.standard_positions()
            || self
                .dock
                .iter_surfaces()
                .any(|s| matches!(s, Surface::Window(..)))
        {
            for surface in self.dock.iter_surfaces() {
                let (tree, window) = match surface {
                    Surface::Empty => continue,
                    Surface::Main(tree) => (tree, None),
                    Surface::Window(tree, state) => {
                        let r = state.rect();
                        let bounds = if r.is_finite() {
                            [r.left(), r.top(), r.width(), r.height()].map(|n| n.round() as i32)
                        } else {
                            [80, 100, 360, 300]
                        };
                        (tree, Some(bounds))
                    }
                };
                if !tree.is_empty()
                    && let Some(root) = Branch::capture(tree, NodeIndex::root(), &order)
                {
                    surfaces.push(SavedSurface { root, window });
                }
            }
        }
        Layout {
            surfaces,
            version: if self.panels.is_some() { 2 } else { 1 },
            panels: self.panels.clone(),
            visibility,
            order,
            active,
            follow_queue: self.follow_queue,
            command_split: self.split_command,
            // 查询结果的临时高度不属于用户偏好。
            expanded: self.expanded_queue && !self.auto_expanded_records,
            splits: self
                .manual_splits
                .map(|s| s.map(|x| (x.clamp(0.08, 0.92) * 10000.).round() as u16)),
        }
    }

    fn apply_layout(&mut self, saved: Layout) {
        if !matches!(saved.version, 1 | 2) || saved.order.len() > 16 || saved.active.len() > 16 {
            return;
        }
        self.panels = saved.panels.and_then(Panels::checked);
        self.panel_session = Session::default();
        self.vis = saved.visibility;
        if self.panels.is_some() {
            self.vis.left = false;
            self.vis.right = false;
        }
        self.manual_splits = saved
            .splits
            .map(|s| s.map(|x| (x as f32 / 10000.).clamp(0.08, 0.92)));
        self.follow_queue = saved.follow_queue;
        self.split_command = saved.command_split;
        self.expanded_queue = saved.expanded;
        self.auto_expanded_records = false;
        self.auto_properties = false;
        self.last_selection = None;
        let mut dock = build_dock(
            self.vis,
            self.split_command,
            self.expanded_queue,
            self.dock_size.max(egui::vec2(900., 390.)),
        );
        normal_splits(&mut dock, self.vis, |i, f| {
            if let Some(v) = self.manual_splits[i] {
                *f = v;
            }
        });
        for (_, node) in dock.iter_all_nodes_mut() {
            if let Some(tabs) = node.tabs_mut() {
                tabs.sort_by_key(|p| {
                    saved
                        .order
                        .iter()
                        .position(|s| s == p)
                        .unwrap_or(usize::MAX)
                });
            }
        }
        if !saved.surfaces.is_empty() {
            let mut vis = self.vis;
            if self.follow_queue {
                vis.bottom = false;
            }
            let expected = build_dock(vis, self.split_command, self.expanded_queue, self.dock_size);
            if let Some(restored) = detached_layout(&saved.surfaces, &expected, self.dock_size) {
                dock = restored;
                self.vis = vis;
            }
        }
        for pane in saved.active {
            if let Some(path) = dock.find_tab(&pane) {
                let _ = dock.set_active_tab(path);
            }
        }
        self.dock = dock;
        self.transient = None;
    }

    pub(super) fn switch_mode(&mut self, ctx: &egui::Context) {
        let key = format!("mode:{}", self.profile.layout);
        self.classic = !self.classic;
        self.ribbon
            .prefs
            .layouts
            .insert(key, self.classic.to_string());
        self.ribbon.changed = true;
        self.profile.layout.clear();
        ctx.request_repaint();
    }

    pub(super) fn restore_layout(&mut self, vm: &WorkbenchVm, size: egui::Vec2) {
        let space = self.ribbon.prefs.workspace;
        let key = version_key(vm, space, 2);
        let mode_key = format!("mode:{key}");
        let classic = self
            .ribbon
            .prefs
            .layouts
            .get(&mode_key)
            .is_some_and(|v| v == "true");
        if self.profile.layout == key && self.classic == classic {
            return;
        }
        self.classic = classic;
        self.profile.layout = key.clone();
        let old = self.ribbon.prefs.layouts.get(&layout_key(vm, space));
        let legacy = old
            .and_then(|s| serde_json::from_str::<Layout>(s).ok())
            .filter(|l| {
                l.version == 1 && l.panels.is_none() && l.order.len() <= 16 && l.active.len() <= 16
            });
        let raw = self.ribbon.prefs.layouts.get(&key);
        self.profile.preserve_layout = if classic {
            newer(old)
        } else {
            raw.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                .and_then(|v| v.get("version").and_then(|v| v.as_u64()))
                .is_some_and(|v| v > 2)
        };
        let modern = raw
            .and_then(|s| serde_json::from_str::<Layout>(s).ok())
            .filter(|l| {
                l.version == 2
                    && l.order.len() <= 16
                    && l.active.len() <= 16
                    && l.panels.clone().is_none_or(|p| p.checked().is_some())
            });
        self.last_selection = None;
        self.panels = None;
        self.panel_session = Session::default();
        self.dock_size = size.max(egui::vec2(900., 390.));
        self.reset_layout();
        let mut migrate = false;
        if classic {
            if let Some(legacy) = legacy {
                self.apply_layout(legacy);
            }
        } else if let Some(saved) = modern {
            self.apply_layout(saved);
        } else {
            migrate = true;
            let standard = self.snapshot();
            if let Some(old) = legacy.filter(|old| {
                old.visibility != standard.visibility
                    || old.splits != standard.splits
                    || !old.follow_queue
                    || old.command_split
                    || old.expanded
                    || !old.surfaces.is_empty()
                    || old.order != standard.order
                    || old.active != standard.active
            }) {
                self.apply_layout(old);
            } else {
                self.use_preset(super::LayoutPreset::default(), true);
            }
        }
        self.profile.last_layout = (!migrate).then(|| self.snapshot());
    }

    pub(super) fn restore_workspace(&mut self, ui: &Ui, vm: &WorkbenchVm) {
        let project = project_key(vm);
        self.restore_layout(vm, ui.available_size());
        if self.profile.project != project {
            self.ribbon.user_changed();
            self.profile.project = project.clone();
            let raw = self.ribbon.prefs.inspectors.get(&project);
            self.profile.preserve_inspector = newer(raw);
            let mut saved = raw
                .and_then(|s| serde_json::from_str::<Inspector>(s).ok())
                .filter(|item| item.version == 1)
                .unwrap_or_default();
            saved.ratio = saved.ratio.clamp(100, 900);
            saved.pins.retain(|s| !s.is_empty() && s.len() <= 256);
            saved.pins.truncate(1024);
            ui.data_mut(|data| {
                data.insert_temp(prop_ratio_id(), saved.ratio as f32 / 1000.);
                data.insert_temp(pins_id(vm), saved.pins.clone());
            });
            self.profile.last_inspector = saved;
        }
    }

    pub(super) fn save_workspace(&mut self, ui: &Ui, vm: &WorkbenchVm) {
        if !ui.is_enabled() || ui.input(|i| i.pointer.any_down()) {
            return;
        }
        if !self.profile.preserve_layout
            && !self.ribbon.focused()
            && self.transient.is_none()
            && self.profile.layout == version_key(vm, self.ribbon.prefs.workspace, 2)
        {
            let mut current = self.snapshot();
            let key = if self.classic {
                layout_key(vm, self.ribbon.prefs.workspace)
            } else {
                current.version = 2;
                self.profile.layout.clone()
            };
            if self.profile.last_layout.as_ref() != Some(&current)
                && let Ok(text) = serde_json::to_string(&current)
            {
                self.ribbon.prefs.layouts.insert(key, text);
                self.profile.last_layout = Some(current);
                self.ribbon.changed = true;
            }
        }
        if !self.profile.preserve_inspector {
            let current = ui.data(|m| Inspector {
                version: 1,
                pins: m
                    .get_temp(pins_id(vm))
                    .unwrap_or_else(|| self.profile.last_inspector.pins.clone()),
                ratio: (m.get_temp::<f32>(prop_ratio_id()).unwrap_or(0.4) * 1000.).round() as u16,
            });
            if self.profile.last_inspector != current
                && let Ok(text) = serde_json::to_string(&current)
            {
                self.ribbon
                    .prefs
                    .inspectors
                    .insert(self.profile.project.clone(), text);
                self.profile.last_inspector = current;
                self.ribbon.changed = true;
            }
        }
    }
}

#[test]
fn layouts_round_trip_without_transient_selection_or_cross_user_leakage() {
    let mut state = WorkbenchState::default();
    state.dock_size = egui::vec2(1366., 720.);
    state.manual_splits = [Some(0.25), None, Some(0.63)];
    state.focus(Pane::Logs);
    let first = state.snapshot();
    state.sync_properties(Some(crate::RefU64(4)));
    assert_eq!(first, state.snapshot());
    state.reset_layout();
    state.apply_layout(serde_json::from_str(&serde_json::to_string(&first).unwrap()).unwrap());
    assert_eq!(first, state.snapshot());
    assert!(tab_active(&state.dock, Pane::Logs));
    let vm = WorkbenchVm::default();
    let other = WorkbenchVm {
        user: "other".into(),
        ..Default::default()
    };
    assert_ne!(layout_key(&vm, 0), layout_key(&other, 0));
    assert_ne!(layout_key(&vm, 0), layout_key(&vm, 1));
    assert_ne!(project_key(&vm), project_key(&other));
    assert!(newer(Some(&"{\"version\":3}".to_owned())));
    assert!(!newer(Some(&"broken".to_owned())));
}

#[test]
fn record_list_height_persists_only_after_a_manual_choice() {
    let mut state = WorkbenchState::default();
    state.resize_dock(egui::vec2(1366., 720.));
    state.focus(Pane::IncrementRecords);
    state.fit_record_list(true);
    assert!(state.expanded_queue);
    let compact = state.snapshot();
    assert!(!compact.expanded);
    state.apply_layout(compact);
    assert!(!state.expanded_queue && !state.auto_expanded_records);
    state.toggle_queue_height();
    assert!(state.snapshot().expanded);
}

#[test]
fn floating_panels_restore_safe_bounds_and_reject_duplicate_panes() {
    let mut state = WorkbenchState::default();
    state.dock_size = egui::vec2(1200., 700.);
    let path = state.dock.find_tab(&Pane::RoomTree).unwrap();
    state.dock.remove_tab(path);
    state.dock.add_window(vec![Pane::RoomTree]);
    let mut layout = state.snapshot();
    assert_eq!(layout.surfaces.len(), 2);
    layout.surfaces[1].window = Some([9999, -500, 5200, 2]);
    state.apply_layout(layout.clone());
    assert_eq!(state.dock.surfaces_count(), 2);
    assert!(state.dock.find_main_surface_tab(&Pane::RoomTree).is_none());
    layout.surfaces[1].root = Branch::Tabs(vec![Pane::ModelTree]);
    state.apply_layout(layout);
    assert_eq!(state.dock.surfaces_count(), 1);
    assert!(state.dock.find_main_surface_tab(&Pane::RoomTree).is_some());
}

#[test]
fn standard_layouts_upgrade_on_each_workspace_and_custom_splits_are_preserved() {
    let vm = WorkbenchVm::default();
    let size = egui::vec2(1440., 900.);
    for space in 0..3 {
        let mut state = WorkbenchState::default();
        state.ribbon.prefs.workspace = space;
        let key = layout_key(&vm, space);
        let mut old = state.snapshot();
        let original = serde_json::to_string(&old).unwrap();
        state
            .ribbon
            .prefs
            .layouts
            .insert(key.clone(), original.clone());
        state.restore_layout(&vm, size);
        assert!(state.panels.is_some());
        assert_eq!(state.ribbon.prefs.layouts[&key], original);
        old.splits[0] = Some(3150);
        old.active = vec![Pane::RoomTree, Pane::View3d];
        state
            .ribbon
            .prefs
            .layouts
            .insert(key, serde_json::to_string(&old).unwrap());
        state.profile = Profile::default();
        state.restore_layout(&vm, size);
        assert!(state.panels.is_none());
        assert!(state.is_pane_active(Pane::RoomTree));
        assert_eq!(state.snapshot().splits[0], Some(3150));
    }
}

#[test]
fn classic_and_modern_preferences_round_trip_without_mutating_unknown_versions() {
    let vm = WorkbenchVm::default();
    let size = egui::vec2(1440., 900.);
    let ctx = egui::Context::default();
    let mut state = WorkbenchState::default();
    let update = |state: &mut WorkbenchState| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            },
            |ui| {
                state.restore_workspace(ui, &vm);
                state.save_workspace(ui, &vm);
            },
        );
        output.textures_delta.clear();
    };
    update(&mut state);
    state.use_preset(super::LayoutPreset::Hybrid, false);
    state.focus(Pane::PbsTree);
    update(&mut state);
    let hybrid = state.panels.clone();
    state.switch_mode(&ctx);
    update(&mut state);
    assert!(state.classic && state.panels.is_none());
    state.focus(Pane::Logs);
    update(&mut state);
    state.switch_mode(&ctx);
    update(&mut state);
    assert!(!state.classic);
    assert_eq!(state.panels, hybrid);
    let mut loaded = WorkbenchState::with_tools(state.ribbon.prefs.clone());
    update(&mut loaded);
    assert_eq!(loaded.panels, hybrid);
    let key = version_key(&vm, 0, 2);
    let future = r#"{"version":72,"custom":"unrecognized"}"#;
    loaded
        .ribbon
        .prefs
        .layouts
        .insert(key.clone(), future.into());
    loaded.profile = Profile::default();
    update(&mut loaded);
    loaded.reset_layout();
    update(&mut loaded);
    assert_eq!(loaded.ribbon.prefs.layouts[&key], future);
}

#[test]
fn older_detached_workspace_gains_history_next_to_increment_records() {
    let mut state = WorkbenchState::default();
    state.dock_size = egui::vec2(1400., 800.);
    state.vis.bottom = true;
    state.follow_queue = false;
    state.dock = build_dock(state.vis, state.split_command, false, state.dock_size);
    let history = state.dock.find_tab(&Pane::History).unwrap();
    state.dock.remove_tab(history);
    let room = state.dock.find_tab(&Pane::RoomTree).unwrap();
    state.dock.remove_tab(room);
    state.dock.add_window(vec![Pane::RoomTree]);
    let layout=state.snapshot();
    state.apply_layout(layout);
    assert_eq!(state.dock.surfaces_count(),2);
    assert!(state.dock.find_main_surface_tab(&Pane::RoomTree).is_none());
    let (a,_)=state.dock.find_main_surface_tab(&Pane::History).unwrap();
    let (b,_)=state.dock.find_main_surface_tab(&Pane::IncrementRecords).unwrap();
    assert_eq!(a,b);
}
