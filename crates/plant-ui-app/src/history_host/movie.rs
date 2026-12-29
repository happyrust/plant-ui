//! A presentation can have many render steps, but a save is committed only once.
use super::*;
impl History {
    pub fn start_movie(&mut self, root: Id, db: Option<u32>, bridge: &Bridge) {
        self.stack.clear();
        self.open(
            Position {
                growth: true,
                root: root.to_string(),
                scope: Some(Scope::Subtree),
                replay: true,
                zoom: 1.,
                ..Default::default()
            },
            db,
            bridge,
        );
    }
    pub(super) fn restart_movie(&mut self, bridge: &Bridge) {
        let Some(s) = self.studio.as_ref() else {
            return;
        };
        let Some(t) = s.timeline.as_ref() else { return };
        if t.scope != Scope::Subtree {
            let pos = Position {
                root: t.root.to_string(),
                growth: true,
                range: s.pos.range,
                scope: Some(Scope::Subtree),
                replay: true,
                speed: s.pos.speed,
                zoom: 1.,
                ..Default::default()
            };
            self.open(pos, Some(t.db), bridge);
            return;
        }
        let Some(at) = s.saves().first().map(|v| v.sesno) else {
            return;
        };
        let from_origin = t.saves.first().is_some_and(|v| v.sesno == at);
        let ready = s
            .scene
            .as_ref()
            .filter(|v| {
                v.a.is_none() && v.b.sesno() == at && v.b.units.len() == v.b.manifest.units.len()
            })
            .map(|v| v.b.clone());
        let approved = self.approved;
        self.cancel_all();
        self.returning = None;
        self.approved = approved;
        self.direction = 1;
        let s = self.studio.as_mut().unwrap();
        s.pos.growth = true;
        s.pos.replay = true;
        s.pos.cursor = None;
        s.pos.kind.clear();
        s.pos.filter.clear();
        s.pos.search.clear();
        s.tree_input.clear();
        s.pos.zoom = 1.;
        s.presentation.enabled = true;
        s.presentation.reset_focus();
        s.playback.start(from_origin);
        s.range_picker = None;
        s.detail_error = None;
        s.confirm_pair = false;
        s.read_progress = (0, 0);
        s.scene = None;
        s.preview = None;
        s.summary = None;
        s.view = View {
            hide_changes: s.view.hide_changes,
            camera_seed: s.view.camera_seed,
            ..View::default()
        };
        s.displayed = 0;
        s.reuse = 0;
        s.queries = 0;
        s.playback.read(Some(at));
        s.busy_detail = false;
        s.error = None;
        s.notice.clear();
        s.props = None;
        s.delta = None;
        s.confirm = None;
        s.can_return = false;
        s.tree_rows.clear();
        s.tab = Tab::Changes;
        s.side_tab = 0;
        if let Some(f) = ready {
            self.stage(None, f)
        } else {
            self.seek(at, true, bridge)
        }
    }
    pub(super) fn tick_movie(&mut self, ui: &mut egui::Ui, bridge: &Bridge) {
        let s = self.studio.as_mut().unwrap();
        let now = Instant::now();
        // Attribute-only saves must remain visible until the corresponding values arrive.
        let waiting_fields = self.pending.contains_key(&Lane::Details)
            && (s
                .view
                .status
                .groups
                .get(s.presentation.group)
                .is_some_and(|spot| spot.kind == "metadata")
                || s.pos.cursor.is_some_and(|at| {
                    s.timeline
                        .as_ref()
                        .is_some_and(|t| t.saves.iter().any(|v| v.sesno == at && v.attribute_only))
                }));
        let running = !waiting_fields && s.confirm.is_none() && s.error.is_none();
        if s.playback.playing() || s.playback.loading() {
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        if !s.playback.tick(now, s.pos.speed, running) {
            return;
        }
        let Some(at) = s.pos.cursor else { return };
        let next = s.saves().iter().find(|v| v.sesno > at).map(|v| v.sesno);
        if let Some(next) = next {
            self.seek(next, true, bridge);
        } else if s.presentation.looped {
            self.restart_movie(bridge)
        } else {
            s.playback.finish();
        }
    }
    pub(super) fn select_spot(&mut self, index: usize, bridge: &Bridge) {
        let Some(s) = &mut self.studio else { return };
        if s.playback.loading() || s.scene.is_none() {
            return;
        }
        let Some(g) = s.view.status.groups.get(index) else {
            return;
        };
        s.presentation.group = index;
        let id = g.focus;
        s.follow_change(id);
        s.playback.pause();
        s.tab = Tab::Changes;
        self.inspect(id, bridge);
    }
    pub(super) fn update_spot(&mut self, bridge: &Bridge) {
        let Some(s) = &mut self.studio else { return };
        if !s.presentation.enabled || s.view.status.groups.is_empty() {
            return;
        }
        let Some(frame) = s.scene.as_ref().map(|v| v.b.clone()) else {
            return;
        };
        let Some(entry) = s
            .timeline
            .as_ref()
            .and_then(|t| t.saves.iter().find(|v| v.sesno == frame.sesno()))
        else {
            return;
        };
        let spot = &s.view.status.groups[0];
        let id = spot.focus;
        let fields = entry.attribute_only || spot.kind == "metadata";
        let tree_focus = if frame.tree.nodes.contains_key(&id) {
            id
        } else {
            frame
                .tree
                .changes
                .iter()
                .find(|c| c.refno == id)
                .and_then(|c| c.before_owner)
                .filter(|p| frame.tree.nodes.contains_key(p))
                .unwrap_or(spot.unit)
        };
        s.inline.scroll_change = Some(id);
        if !s.inline.detached {
            s.follow_change(tree_focus);
        }
        if fields {
            if let Some(pin) = frame.pin_for(id).cloned() {
                let previous = if pin.dbnum == frame.manifest.pin.dbnum {
                    frame.tree.previous
                } else {
                    frame.tree.previous_sources.get(&pin.dbnum).map(|p| p.sesno)
                };
                if let Some(a) = previous.filter(|a| *a < pin.sesno) {
                    let anchor = frame.tree.previous_sources.get(&pin.dbnum)
                        .and_then(|p| p.archive_sesno).or(frame.tree.previous);
                    self.send(Lane::Details, Query::Diff(id, pin, a, anchor), bridge);
                }
            }
        }
    }
}
