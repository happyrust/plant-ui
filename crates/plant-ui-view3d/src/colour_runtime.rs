//! Only change the display material. Geometry, picking and source records stay intact.
use super::{EngineeringRole, ModelMesh, View3d};
use bevy::prelude::*;
use plant_ui::{ColourScheme, RefU64, colours::*};
use std::{collections::HashSet, sync::Arc};

#[derive(Component, Clone, Debug)]
pub(super) struct Input {
    noun: Arc<str>,
    original: [u8; 4],
    engineering: EngineeringRole,
    facts: Option<Arc<Facts>>,
}
impl Input {
    pub(super) fn new(
        noun: &str,
        original: [u8; 4],
        engineering: EngineeringRole,
        facts: Option<Facts>,
    ) -> Self {
        Self {
            noun: Arc::from(noun.trim().to_ascii_uppercase()),
            original,
            engineering,
            facts: facts.map(Arc::new),
        }
    }
}
#[derive(Default, Debug)]
pub(super) struct Runtime {
    pub(super) revision: u64,
    fetch_epoch: u64,
    requested: HashSet<RefU64>,
    received: HashSet<RefU64>,
    fetched: std::collections::HashMap<RefU64, (String, Facts)>,
    queue: std::collections::VecDeque<RefU64>,
    compiled: Option<Arc<Palette>>,
    dirty: bool,
    types: Option<HashSet<String>>,
    scheme: Option<ColourScheme>,
    current: Option<RefU64>,
    hint: Option<Hint>,
    collect_counts: bool,
    counts: Option<Arc<Counts>>,
    refresh_counts: bool,
}
impl Runtime {
    pub(super) fn states(&self) -> [Option<u32>; 3] {
        self.compiled.as_ref().map_or([None; 3], |p| p.states)
    }
}
impl View3d {
    pub fn reset_colour_requests(&mut self) {
        self.colours.fetch_epoch = self.colours.fetch_epoch.wrapping_add(1);
        self.colours.requested.clear();
        self.colours.received.clear();
        self.colours.queue.clear();
        self.colours.fetched.clear();
        self.colours.dirty = true;
        self.colours.types = None;
    }
    /// Retry unresolved facts without dropping previously resolved materials or
    /// allowing a delayed response from the previous attempt to replace them.
    pub fn retry_colour_requests(&mut self) {
        let cr = &mut self.colours;
        cr.fetch_epoch = cr.fetch_epoch.wrapping_add(1);
        cr.queue.clear();
        cr.requested.clear();
        cr.dirty = true;
        cr.types = None;
    }
    pub fn take_colour_requests(&mut self, max: usize) -> Option<(u64, Vec<RefU64>)> {
        if max == 0 {
            return None;
        }
        let cr = &mut self.colours;
        if cr.queue.is_empty() {
            return None;
        }
        Some((
            cr.fetch_epoch,
            cr.queue.drain(..max.min(cr.queue.len())).collect(),
        ))
    }
    pub fn accept_colour_facts(&mut self, epoch: u64, rows: Vec<(RefU64, String, Facts)>) {
        let cr = &mut self.colours;
        if epoch != cr.fetch_epoch {
            return;
        }
        for (key, noun, facts) in rows {
            if cr.requested.contains(&key) {
                cr.fetched.insert(key, (noun, facts));
                cr.received.insert(key);
            }
        }
        if !cr.received.is_empty() {
            cr.revision = cr.revision.wrapping_add(1);
        }
    }

    pub fn set_colour_profile(&mut self, base: ColourScheme, personal: Option<&Profile>) {
        let cr = &mut self.colours;
        let old = cr.compiled.as_deref();
        if old.is_some_and(|p| {
            p.profile.base == base && personal.map_or(p.profile.id == 0, |q| q == &p.profile)
        }) {
            return;
        }
        if personal.is_some_and(|q| q.validate().is_err()) {
            return;
        }
        let next = Palette::compile(personal.cloned().unwrap_or_else(|| Profile::builtin(base)));
        let mut changed = HashSet::new();
        let local = if let Some(prev) = old
            && prev.profile.base == base
            && prev.profile.order == next.profile.order
            && prev
                .profile
                .changes
                .iter()
                .filter(|r| r.id.starts_with("user."))
                .map(|r| &r.id)
                .eq(next
                    .profile
                    .changes
                    .iter()
                    .filter(|r| r.id.starts_with("user."))
                    .map(|r| &r.id))
            && prev.states == next.states
            && !cr.dirty
        {
            for (a, b) in [
                (&prev.profile, &next.profile),
                (&next.profile, &prev.profile),
            ] {
                for r in &a.changes {
                    if !b.changes.contains(r) {
                        changed.extend(r.types.iter().cloned());
                        if let Some(orig) = defaults(base).iter().find(|d| d.id == r.id) {
                            changed.extend(orig.types.iter().cloned())
                        }
                    }
                }
            }
            true
        } else {
            false
        };
        if !local || !changed.is_empty() {
            if old.is_none_or(|p| p.profile.base != base) {
                cr.queue.clear();
                cr.requested.retain(|id| cr.fetched.contains_key(id));
                cr.fetch_epoch = cr.fetch_epoch.wrapping_add(1);
            }
            cr.types = local.then_some(changed);
            cr.revision = cr.revision.wrapping_add(1);
            cr.dirty = true;
            self.material_dirty |= !local;
        }
        cr.compiled = Some(Arc::new(next));
    }
    pub fn has_pending_colours(&self) -> bool {
        !self.colours.queue.is_empty()
    }
    pub fn colour_request_epoch(&self) -> u64 {
        self.colours.fetch_epoch
    }
    pub fn colour_counts(&mut self, collect: bool) -> Option<Arc<Counts>> {
        if self.colours.collect_counts != collect {
            self.colours.collect_counts = collect;
            self.colours.refresh_counts = collect;
            if !collect {
                self.colours.counts = None;
            }
        }
        self.colours.counts.clone()
    }
    pub fn colour_hint(&self) -> Option<&Hint> {
        self.colours.hint.as_ref()
    }
}
pub(super) fn paint(
    mut view: ResMut<View3d>,
    // Navigation disables originals while drawing batches. They still belong
    // to the loaded model. Count and resolve them without re-enabling them;
    // proxy draws do not carry Input and are never included.
    added: Query<
        Entity,
        (
            Added<Input>,
            bevy::ecs::query::Allow<bevy::ecs::entity_disabling::Disabled>,
        ),
    >,
    mut originals: Query<
        (&Input, &mut ModelMesh),
        bevy::ecs::query::Allow<bevy::ecs::entity_disabling::Disabled>,
    >,
    mut retired: RemovedComponents<Input>,
) {
    let look = view.look;
    let primary = view.primary;
    let mut relevant = HashSet::new();
    if let Some(primary) = primary
        && view.colours.current != Some(primary)
        && let Some(es) = view.load_tracker.material_index.by_ref.get(&primary)
    {
        relevant.extend(es.iter().copied());
    }
    for id in &view.colours.received {
        if let Some(es) = view.load_tracker.material_index.by_ref.get(id) {
            relevant.extend(es.iter().copied());
        }
    }
    let cr = &mut view.colours;
    let scheme = look.colour_scheme;
    let trans = cr.scheme != Some(scheme);
    let selection = cr.current != primary;
    let removed = retired.read().count() > 0;
    let new = !added.is_empty();
    if !trans
        && !selection
        && !removed
        && !new
        && !cr.dirty
        && cr.received.is_empty()
        && !cr.refresh_counts
    {
        return;
    }
    if cr
        .compiled
        .as_ref()
        .is_none_or(|p| p.profile.base != look.colour_scheme)
    {
        cr.compiled = Some(Arc::new(Palette::compile(Profile::builtin(
            look.colour_scheme,
        ))));
    }
    let palette = cr.compiled.as_ref().unwrap();
    let all = trans || cr.dirty;
    let mut stats = (cr.collect_counts
        && (cr.refresh_counts || all || removed || new || !cr.received.is_empty()))
    .then(Counts::default);
    cr.refresh_counts = false;
    let explain = selection || removed || all || !cr.received.is_empty() || stats.is_some();
    if explain && (selection || all || removed || stats.is_some()) {
        cr.hint = None
    }
    cr.scheme = Some(scheme);
    cr.current = primary;
    let types = cr.types.take();
    cr.dirty = false;
    let recount = stats.is_some()
        || (removed && primary.is_some())
        || (!cr.received.is_empty() && relevant.is_empty())
        || (selection && primary.is_some() && relevant.is_empty());
    let blank = Facts::default();
    let mut update = |input: &Input, mut mesh: Mut<ModelMesh>, born: bool| {
        let hit = primary.is_some_and(|id| mesh.refno == id || mesh.owner == id);
        let reply = cr
            .fetched
            .get(&mesh.refno)
            .filter(|(n, _)| {
                n.eq_ignore_ascii_case(&input.noun)
                    || (input.noun.as_ref() == "TUBI" && n == "BRAN")
            })
            .map(|(_, facts)| facts);
        // Inline facts describe this drawable, including empty strings and
        // explicit overrides; the service can only supply omitted keys.
        let merged;
        let facts = match (input.facts.as_deref(), reply) {
            (None, None) => &blank,
            (Some(f), None) | (None, Some(f)) => f,
            (Some(inline), Some(extra)) => {
                let mut combined = extra.clone();
                combined.attributes.extend(inline.attributes.clone());
                combined.explicit_rgb = inline.explicit_rgb.or(combined.explicit_rgb);
                combined.room_shell = inline.room_shell.or(combined.room_shell);
                combined.inherited_type = inline.inherited_type.clone().or(combined.inherited_type);
                merged = combined;
                &merged
            }
        };
        let dirty = born
            || trans
            || cr.received.contains(&mesh.refno)
            || all
                && types.as_ref().is_none_or(|names| {
                    names.contains(input.noun.as_ref())
                        || facts
                            .inherited_type
                            .as_ref()
                            .is_some_and(|t| names.contains(t))
                });
        if !dirty && !hit && stats.is_none() {
            return;
        }
        let apply = matches!(
            look.colour_scheme,
            ColourScheme::E3dDesign | ColourScheme::Engineering
        );
        let paint = if apply {
            palette.resolve(&input.noun, facts, input.original)
        } else {
            Paint {
                rgba: input.original,
                edges: true,
                source: Source::Fallback,
            }
        };
        if let Some(stats) = stats.as_mut() {
            stats.total += 1;
            match paint.source {
                Source::Rule(i) | Source::Inherited(i) => {
                    if let Some(rule) = palette.row(i) {
                        *stats.rules.entry(rule.id.clone()).or_default() += 1;
                    }
                }
                Source::Missing(i) => {
                    stats.missing += 1;
                    if let Some(rule) = palette.row(i) {
                        stats.pending.insert(rule.id.clone());
                    }
                }
                Source::Fallback => stats.fallback += 1,
                Source::Explicit => {}
            }
        }
        if apply && matches!(paint.source, Source::Missing(_)) && cr.requested.insert(mesh.refno) {
            cr.queue.push_back(mesh.refno);
        }
        let shell = facts
            .room_shell
            .unwrap_or_else(|| super::is_room_shell(&input.noun));
        if mesh.room_shell != shell {
            mesh.room_shell = shell;
        }
        let role = if apply {
            EngineeringRole::Inherit
        } else {
            input.engineering
        };
        if dirty
            && (mesh.colour != paint.rgba || mesh.engineering != role || mesh.edges != paint.edges)
        {
            mesh.colour = paint.rgba;
            mesh.engineering = role;
            mesh.edges = paint.edges;
        }
        if hit && (cr.hint.is_none() || primary == Some(mesh.refno)) {
            let (idx, label) = match paint.source {
                Source::Rule(i) => (Some(i), "命中"),
                Source::Missing(i) => (Some(i), "缺少属性，暂用回退色"),
                Source::Inherited(i) => (Some(i), "继承"),
                Source::Explicit => (None, "显式颜色"),
                Source::Fallback if look.colour_scheme == ColourScheme::ByType => (None, "按类型"),
                Source::Fallback => (None, "未命中 / 兼容色"),
            };
            let rule = idx.and_then(|i| palette.row(i));
            let [r, g, b, _] =
                if look.colour_scheme == ColourScheme::E3dFactory {
                    [189; 4]
                } else {
                    paint.rgba
                };
            let info = rule.map(|r| r.name.as_str()).unwrap_or("");
            let missing = if matches!(paint.source, Source::Missing(_)) {
                rule.map(|r| format!(" [{}]", r.missing_fields(facts).join("、")))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            cr.hint = Some(Hint {
                noun: input.noun.to_string(),
                rule_id: rule.map(|r| r.id.clone()),
                description: format!(
                    "{label} {info}{missing} · 本色 #{r:02X}{g:02X}{b:02X}（选中时叠加高亮）"
                ),
            });
        }
    };
    if all || recount {
        for (input, mesh) in &mut originals {
            let born = mesh.is_added();
            update(input, mesh, born);
        }
    } else {
        for entity in &added {
            if let Ok((input, mesh)) = originals.get_mut(entity) {
                update(input, mesh, true)
            }
        }
        for entity in relevant {
            if let Ok((input, mesh)) = originals.get_mut(entity) {
                update(input, mesh, false)
            }
        }
    }
    if let Some(stats) = stats {
        cr.counts = Some(Arc::new(stats));
    }
    cr.received.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopening_counts_includes_originals_parked_by_navigation() {
        use bevy::ecs::entity_disabling::Disabled;
        let mut app = App::new();
        let mut view = crate::blank_view();
        view.look.colour_scheme = ColourScheme::Engineering;
        view.set_colour_profile(ColourScheme::Engineering, None);
        app.insert_resource(view).add_systems(Update, paint);
        let mut ids = Vec::new();
        for (i, noun) in ["TUBI", "PCLA", "PANE", "GENSEC"].into_iter().enumerate() {
            let key = RefU64((i + 1) as u64);
            let colour = [213, 191, 169, 255];
            ids.push(
                app.world_mut()
                    .spawn((
                        Input::new(noun, colour, EngineeringRole::Inherit, None),
                        ModelMesh {
                            refno: key,
                            owner: key,
                            engineering: EngineeringRole::Inherit,
                            edges: true,
                            colour,
                            line: false,
                            room_shell: false,
                        },
                    ))
                    .id(),
            );
        }
        app.update();
        for &entity in &ids {
            app.world_mut().entity_mut(entity).insert(Disabled);
        }
        for visible in [0, 1, 4] {
            for &entity in ids.iter().take(visible) {
                app.world_mut().entity_mut(entity).remove::<Disabled>();
            }
            app.world_mut().resource_mut::<View3d>().colour_counts(true);
            app.update();
            let mut view = app.world_mut().resource_mut::<View3d>();
            let counts = view.colour_counts(true).expect("active counts");
            assert_eq!(counts.total, 4);
            assert_eq!(counts.rules.get("eng.pipe"), Some(&1));
            assert_eq!(counts.rules.get("eng.support"), Some(&2));
            view.colour_counts(false);
        }
        for &entity in &ids {
            app.world_mut().entity_mut(entity).insert(Disabled);
        }
        {
            let mut view = app.world_mut().resource_mut::<View3d>();
            view.look.colour_scheme = ColourScheme::E3dDesign;
            view.set_colour_profile(ColourScheme::E3dDesign, None);
            view.colour_counts(true);
        }
        app.update();
        let mut view = app.world_mut().resource_mut::<View3d>();
        let counts = view.colour_counts(true).unwrap();
        assert_eq!(counts.total, 4);
        assert_eq!(counts.missing, 2);
        let (epoch, batch) = view.take_colour_requests(512).unwrap();
        assert_eq!(batch.len(), 2);
        let mut f = Facts::default();
        f.attributes.insert("owner_type".into(), "FRMW".into());
        view.accept_colour_facts(epoch, vec![(RefU64(3), "PANE".into(), f)]);
        app.update();
        let counts = app
            .world_mut()
            .resource_mut::<View3d>()
            .colour_counts(true)
            .unwrap();
        assert_eq!((counts.total, counts.missing), (4, 1));
        assert_eq!(
            app.world().get::<ModelMesh>(ids[2]).unwrap().colour,
            [255, 211, 170, 191]
        );
        assert!(app.world().get::<Disabled>(ids[2]).is_some());
    }

    #[test]
    fn pending_colour_fact_batches_are_deduplicated_and_epoch_bound() {
        let mut view = crate::blank_view();
        view.look = plant_ui::ViewportLook::default();
        view.look.colour_scheme = ColourScheme::E3dDesign;
        view.set_colour_profile(ColourScheme::E3dDesign, None);
        let mut app = App::new();
        app.insert_resource(view).add_systems(Update, paint);
        for id in [1, 1, 2] {
            let rgba = [170, 211, 255, 255];
            app.world_mut().spawn((
                Input::new("PANE", rgba, EngineeringRole::Inherit, None),
                ModelMesh {
                    refno: RefU64(id),
                    owner: RefU64(id),
                    engineering: EngineeringRole::Inherit,
                    edges: true,
                    colour: rgba,
                    line: false,
                    room_shell: true,
                },
            ));
        }
        app.update();
        let mut view = app.world_mut().resource_mut::<View3d>();
        let (epoch, batch) = view.take_colour_requests(512).unwrap();
        assert_eq!(batch.len(), 2);
        let mut facts = Facts {
            room_shell: Some(false),
            ..Default::default()
        };
        facts.attributes.insert("owner_type".into(), "FRMW".into());
        view.accept_colour_facts(epoch, vec![(RefU64(1), "PANE".into(), facts.clone())]);
        app.update();
        let mut q = app.world_mut().query::<&ModelMesh>();
        assert_eq!(
            q.iter(app.world())
                .filter(|m| m.colour == [255, 211, 170, 191] && !m.room_shell)
                .count(),
            2
        );
        let mut view = app.world_mut().resource_mut::<View3d>();
        view.reset_colour_requests();
        view.accept_colour_facts(epoch, vec![(RefU64(2), "PANE".into(), facts)]);
        assert!(view.colours.fetched.is_empty());
    }
    #[test]
    fn partial_inline_facts_are_supplemented_without_overwriting_known_fields() {
        let mut view = crate::blank_view();
        view.look = plant_ui::ViewportLook::default();
        view.look.colour_scheme = ColourScheme::E3dDesign;
        view.set_colour_profile(ColourScheme::E3dDesign, None);
        let mut app = App::new();
        app.insert_resource(view).add_systems(Update, paint);
        let rgba = [50, 50, 50, 255];
        let key = RefU64(123);
        let mut inline = Facts {
            room_shell: Some(false),
            ..Default::default()
        };
        inline
            .attributes
            .insert("bran_owner_type".into(), "HVAC".into());
        let entity = app
            .world_mut()
            .spawn((
                Input::new("DAMP", rgba, EngineeringRole::Inherit, Some(inline)),
                ModelMesh {
                    refno: key,
                    owner: key,
                    engineering: EngineeringRole::Inherit,
                    edges: true,
                    colour: rgba,
                    line: false,
                    room_shell: false,
                },
            ))
            .id();
        app.update();
        let mut view = app.world_mut().resource_mut::<View3d>();
        let (old, batch) = view.take_colour_requests(512).unwrap();
        assert_eq!(batch, vec![key]);
        view.retry_colour_requests();
        app.update();
        let mut view = app.world_mut().resource_mut::<View3d>();
        let (epoch, batch) = view.take_colour_requests(512).unwrap();
        assert_ne!(old, epoch);
        assert_eq!(batch, vec![key]);
        let mut reply = Facts {
            room_shell: Some(true),
            ..Default::default()
        };
        reply
            .attributes
            .insert("bran_owner_type".into(), "OTHER".into());
        reply.attributes.insert("prop_subt".into(), "FIRE".into());
        view.accept_colour_facts(epoch, vec![(key, "DAMP".into(), reply)]);
        app.update();
        let mesh = app.world().get::<ModelMesh>(entity).unwrap();
        let palette = app
            .world()
            .resource::<View3d>()
            .colours
            .compiled
            .as_ref()
            .unwrap();
        let expected = parse_colour(&palette.row(128).unwrap().colour)
            .unwrap()
            .to_be_bytes();
        assert_eq!(mesh.colour[..3], expected[1..]);
        assert!(!mesh.room_shell);
        assert!(!app.world().resource::<View3d>().has_pending_colours());
    }
    #[test]
    fn applying_edit_changes_only_one_role_and_cancel_restores_colour() {
        let mut app = App::new();
        let mut view = crate::blank_view();
        view.look.colour_scheme = ColourScheme::Engineering;
        view.set_colour_profile(ColourScheme::Engineering, None);
        app.insert_resource(view).add_systems(Update, paint);
        let mut spawn = |id, kind: &str| {
            let (colour, engineering) = crate::model_colours(kind);
            let rgba = bevy::color::ColorToPacked::to_u8_array(colour.to_srgba());
            app.world_mut()
                .spawn((
                    Input::new(kind, rgba, engineering, None),
                    ModelMesh {
                        refno: RefU64(id),
                        owner: RefU64(id),
                        engineering,
                        edges: true,
                        colour: rgba,
                        line: false,
                        room_shell: false,
                    },
                ))
                .id()
        };
        let pipe = spawn(1, "PIPE");
        let tray = spawn(2, "TRAY");
        app.update();
        assert_eq!(
            app.world().get::<ModelMesh>(pipe).unwrap().colour,
            [189, 189, 189, 255]
        );
        let mut p = Profile::builtin(ColourScheme::Engineering);
        p.id = 5;
        let mut r = p.rules()[0].clone();
        r.colour = "#012345".into();
        r.translucency = 25;
        r.edges = false;
        p.put(r);
        app.world_mut()
            .resource_mut::<View3d>()
            .set_colour_profile(p.base, Some(&p));
        app.update();
        let mesh = app.world().get::<ModelMesh>(pipe).unwrap();
        assert_eq!(mesh.colour, [1, 35, 69, 191]);
        assert!(!mesh.edges);
        assert_eq!(
            app.world().get::<ModelMesh>(tray).unwrap().colour,
            [0, 188, 0, 255]
        );
        let revision = app.world().resource::<View3d>().colours.revision;
        app.world_mut()
            .resource_mut::<View3d>()
            .set_colour_profile(p.base, Some(&p));
        assert_eq!(app.world().resource::<View3d>().colours.revision, revision);
        app.world_mut()
            .resource_mut::<View3d>()
            .set_colour_profile(p.base, None);
        app.update();
        let restored = app.world().get::<ModelMesh>(pipe).unwrap();
        assert_eq!(restored.colour, [189, 189, 189, 255]);
        assert!(restored.edges);
        let mut v = app.world_mut().resource_mut::<View3d>();
        v.look.colour_scheme = ColourScheme::E3dDesign;
        v.set_colour_profile(ColourScheme::E3dDesign, None);
        app.update();
        assert_eq!(
            app.world().get::<ModelMesh>(pipe).unwrap().colour,
            [0, 188, 0, 255]
        );
    }
}
