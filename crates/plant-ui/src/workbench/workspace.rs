//! Only deliberate user preferences are persisted. Transient narrow docks and selection stay local.
use super::{WorkbenchState, DockVisibility, Pane, DockSide, build_dock, tab_active, normal_splits};
use crate::vm::WorkbenchVm;
use crate::style::widgets::prop_ratio_id;
use serde::{Serialize, Deserialize};
use egui::{Ui, Id};
use egui_dock::{DockState, Node, NodeIndex, Surface, Tree};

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

fn account(vm: &WorkbenchVm) -> &str {
    if vm.user_profile.user_name.is_empty() {
        &vm.user
    } else {
        &vm.user_profile.user_name
    }
}
fn layout_key(vm: &WorkbenchVm, workspace: usize) -> String {
    let device = if cfg!(target_arch = "wasm32") {
        "web"
    } else {
        "desktop"
    };
    serde_json::to_string(&(account(vm), workspace, device, 1)).unwrap_or_default()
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
        || !expected.is_empty()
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
            version: 1,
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
        if saved.version != 1 || saved.order.len() > 16 || saved.active.len() > 16 {
            return;
        }
        self.vis = saved.visibility;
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

    pub(super) fn restore_workspace(&mut self, ui: &Ui, vm: &WorkbenchVm) {
        let key = layout_key(vm, self.ribbon.prefs.workspace);
        let project = project_key(vm);
        if self.profile.layout != key {
            let initial = self.profile.layout.is_empty();
            self.profile.layout = key.clone();
            let raw = self.ribbon.prefs.layouts.get(&key);
            self.profile.preserve_layout = newer(raw);
            let saved = raw.and_then(|s| serde_json::from_str::<Layout>(s).ok());
            if !initial {
                self.last_selection = None;
                self.reset_layout();
            }
            if let Some(layout) = saved {
                if self.dock_size == egui::Vec2::ZERO {
                    self.dock_size = ui.available_size().max(egui::vec2(900., 390.));
                }
                self.apply_layout(layout);
            } else if !initial {
                self.rebuild();
            }
            self.profile.last_layout = Some(self.snapshot());
        }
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
        if !self.profile.preserve_layout && !self.ribbon.focused() && self.transient.is_none() {
            let current = self.snapshot();
            if self.profile.last_layout.as_ref() != Some(&current)
                && let Ok(text) = serde_json::to_string(&current)
            {
                self.ribbon
                    .prefs
                    .layouts
                    .insert(self.profile.layout.clone(), text);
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
