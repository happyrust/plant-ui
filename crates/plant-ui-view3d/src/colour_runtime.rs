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
    expected: std::collections::HashMap<RefU64, (u32, u32)>,
    nouns: std::collections::HashMap<RefU64, Arc<str>>,
    pinned: std::collections::BTreeMap<u32, u32>,
    conflicts: HashSet<RefU64>,
    unverified: HashSet<RefU64>,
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
        self.colours.expected.clear();
        self.colours.nouns.clear();
        self.colours.pinned.clear();
        self.colours.conflicts.clear();
        self.colours.unverified.clear();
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
        cr.conflicts.clear();
        cr.unverified.clear();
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
        let mut ids = Vec::new();
        let mut batch_session = None;
        while ids.len() < max.min(512) {
            let Some(&id) = cr.queue.front() else { break };
            // A conflicting design library must not invalidate unrelated rows.
            let session = cr.expected.get(&id).copied();
            if !ids.is_empty() && batch_session != session {
                break;
            }
            batch_session = session;
            ids.push(id);
            cr.queue.pop_front();
        }
        (!ids.is_empty()).then_some((cr.fetch_epoch, ids))
    }
    pub fn expected_colour_sessions(&self, ids: &[RefU64]) -> std::collections::BTreeMap<u32, u32> {
        let cr = &self.colours;
        ids.iter()
            .filter_map(|id| cr.expected.get(id).copied())
            .collect()
    }

    pub fn accept_colour_reply(&mut self, epoch: u64, ids: &[RefU64], reply: Reply) -> bool {
        let cr = &mut self.colours;
        if epoch != cr.fetch_epoch {
            return false;
        }
        let mut pending: HashSet<_> = ids
            .iter()
            .copied()
            .filter(|id| cr.requested.contains(id))
            .collect();
        let changed = reply
            .sessions
            .iter()
            .any(|(db, version)| cr.pinned.get(db).is_some_and(|old| old != version));
        let mut ok = true;
        let mut accepted = Vec::new();
        for (id, noun, db, mut facts) in reply.items {
            if !pending.remove(&id) {
                ok = false;
                continue;
            }
            let Some((expected_db, expected)) = cr.expected.get(&id).copied() else {
                cr.unverified.insert(id);
                cr.received.insert(id);
                ok = false;
                continue;
            };
            if cr.nouns.get(&id).is_some_and(|n| {
                !noun.eq_ignore_ascii_case(n) && !(n.as_ref() == "TUBI" && noun == "BRAN")
            }) || db.is_some_and(|actual| actual != expected_db)
                || changed
                || reply
                    .sessions
                    .get(&expected_db)
                    .is_some_and(|actual| *actual != expected)
            {
                cr.conflicts.insert(id);
                cr.received.insert(id);
                ok = false;
                continue;
            }
            if !reply.sessions.contains_key(&expected_db) {
                cr.unverified.insert(id);
                cr.received.insert(id);
                ok = false;
                continue;
            }
            facts.model_session = Some((expected_db, expected));
            facts.branch_record = noun == "BRAN";
            accepted.push((id, noun, facts));
        }
        for key in pending {
            ok = false;
            if changed
                || cr
                    .expected
                    .get(&key)
                    .is_some_and(|(db, v)| reply.sessions.get(db).is_some_and(|x| x != v))
            {
                cr.conflicts.insert(key);
            } else {
                cr.unverified.insert(key);
            }
            cr.received.insert(key);
        }
        if !accepted.is_empty() {
            cr.pinned.extend(reply.sessions);
        }
        self.accept_colour_facts(epoch, accepted);
        ok
    }

    fn accept_colour_facts(&mut self, epoch: u64, rows: Vec<(RefU64, String, Facts)>) {
        let cr = &mut self.colours;
        if epoch != cr.fetch_epoch {
            return;
        }
        for (key, noun, facts) in rows {
            if cr.requested.contains(&key) {
                let facts = match cr.fetched.get(&key) {
                    Some((old, prev))
                        if old.eq_ignore_ascii_case(&noun)
                            && prev.model_session == facts.model_session =>
                    {
                        prev.supplemented(&facts)
                    }
                    _ => facts,
                };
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
        let inline = input.facts.as_deref().unwrap_or(&blank);
        let cached = cr.fetched.get(&mesh.refno);
        let reply = cached.filter(|(n, f)| {
            (n.eq_ignore_ascii_case(&input.noun) || (input.noun.as_ref() == "TUBI" && n == "BRAN"))
                && f.model_session == inline.model_session
        });
        let merged;
        let facts = match reply {
            Some((_, extra))
                if input.facts.is_none()
                    || (inline.attributes.is_empty()
                        && inline.room_shell.is_none()
                        && inline.explicit_rgb.is_none()
                        && inline.inherited_type.is_none()
                        && inline.inheritance.unknown()
                        && !inline.conflict) =>
            {
                extra
            }
            Some((_, extra)) => {
                merged = inline.supplemented(extra);
                &merged
            }
            None => inline,
        };
        let dirty = born
            || trans
            || cr.received.contains(&mesh.refno)
            || all
                && types.as_ref().is_none_or(|names| {
                    names.contains(input.noun.as_ref())
                        || facts.parent_noun().is_some_and(|t| names.contains(t))
                        || (names.contains("BRAN")
                            && (input.noun.as_ref() == "TUBI"
                                || facts
                                    .attributes
                                    .get("owner_type")
                                    .is_some_and(|n| n == "BRAN")))
                });
        if !dirty && !hit && stats.is_none() {
            return;
        }
        let apply = matches!(
            look.colour_scheme,
            ColourScheme::E3dDesign | ColourScheme::Engineering
        );
        let mut paint = if apply {
            palette.resolve(&input.noun, facts, input.original)
        } else {
            Paint {
                rgba: input.original,
                edges: true,
                source: Source::Fallback,
            }
        };
        if apply && paint.source.needs_lookup() {
            if cr.conflicts.contains(&mesh.refno) || (cached.is_some() && reply.is_none()) {
                paint.source = Source::Conflict;
            } else if let Some(stamp) = inline.model_session {
                if cr.requested.insert(mesh.refno) {
                    cr.expected.insert(mesh.refno, stamp);
                    cr.nouns.insert(mesh.refno, input.noun.clone());
                    cr.queue.push_back(mesh.refno);
                }
            }
        }
        let unverified = paint.source.needs_lookup()
            && (inline.model_session.is_none() || cr.unverified.contains(&mesh.refno));
        if let Some(stats) = stats.as_mut() {
            stats.total += 1;
            stats.unverified += usize::from(unverified);
            match paint.source {
                Source::Rule(i) | Source::Inherited(i) => {
                    if matches!(paint.source, Source::Rule(_)) {
                        stats.direct += 1
                    } else {
                        stats.inherited += 1
                    }
                    if let Some(rule) = palette.row(i) {
                        *stats.rules.entry(rule.id.clone()).or_default() += 1;
                    }
                }
                Source::Missing(i) | Source::ParentMissing(i) => {
                    stats.missing += 1;
                    if let Some(rule) = palette.row(i) {
                        stats.pending.insert(rule.id.clone());
                    }
                }
                Source::Fallback => stats.fallback += 1,
                Source::Explicit => stats.explicit += 1,
                Source::ParentUnknown => stats.parent_unknown += 1,
                Source::Conflict => stats.conflicts += 1,
            }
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
                Source::ParentMissing(i) => (Some(i), "父项缺少条件，暂用回退色"),
                Source::ParentUnknown => (None, "可绘制父项待确认，暂用回退色"),
                Source::Conflict => (None, "配色依据或保存版本冲突，暂用回退色"),
                Source::Inherited(i) => (Some(i), "继承"),
                Source::Explicit => (None, "显式颜色"),
                Source::Fallback if look.colour_scheme == ColourScheme::ByType => (None, "按类型"),
                Source::Fallback => (None, "未命中 / 兼容色"),
            };
            let rule = idx.and_then(|i| palette.row(i));
            let [r, g, b, _] = if look.colour_scheme == ColourScheme::E3dFactory {
                [189; 4]
            } else {
                paint.rgba
            };
            let info = rule.map(|r| r.name.as_str()).unwrap_or("");
            let missing = match (paint.source, rule) {
                (Source::Missing(_), Some(r)) => {
                    format!(" [{}]", r.missing_fields(facts).join("、"))
                }
                (Source::ParentMissing(_), Some(r)) => format!(
                    " [{}]",
                    r.missing_terms(facts.parent_attributes()).join("、")
                ),
                _ => String::new(),
            };
            let parent = match &facts.inheritance {
                _ if matches!(paint.source, Source::Inherited(_))
                    && rule.is_some_and(|r| r.types.iter().any(|t| t == "BRAN"))
                    && facts.parent_noun() != Some("BRAN") =>
                {
                    " · BRAN 分支条件".to_owned()
                }
                Inheritance::Confirmed { refno, noun, .. }
                    if matches!(
                        paint.source,
                        Source::Inherited(_) | Source::ParentMissing(_)
                    ) =>
                {
                    format!(" · {noun} {refno}")
                }
                _ => String::new(),
            };
            let version = if unverified {
                " · 版本未核实"
            } else {
                ""
            };
            cr.hint = Some(Hint {
                noun: input.noun.to_string(),
                rule_id: rule.map(|r| r.id.clone()),
                description: format!(
                    "{label} {info}{parent}{missing}{version} · 本色 #{r:02X}{g:02X}{b:02X}（选中时叠加高亮）"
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

    fn with_session() -> Facts {
        Facts {
            model_session: Some((7, 40)),
            ..Default::default()
        }
    }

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
                        Input::new(noun, colour, EngineeringRole::Inherit, Some(with_session())),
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
        assert_eq!(counts.parent_unknown, 1);
        let (epoch, batch) = view.take_colour_requests(512).unwrap();
        assert_eq!(batch.len(), 3);
        let mut f = with_session();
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
                Input::new("PANE", rgba, EngineeringRole::Inherit, Some(with_session())),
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
            ..with_session()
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
            ..with_session()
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
            ..with_session()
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

#[cfg(test)]
mod version_tests {
    use super::*;
    #[test]
    fn batch_limits_and_retries_are_version_scoped() {
        let mut view = crate::blank_view();
        for n in 0..515 {
            let key = RefU64::from_two_nums(7, n);
            let db = if n < 513 { 7 } else { 8 };
            view.colours.queue.push_back(key);
            view.colours.requested.insert(key);
            view.colours.expected.insert(key, (db, 40));
        }
        assert!(view.take_colour_requests(0).is_none());
        let (_, first) = view.take_colour_requests(900).unwrap();
        assert_eq!(first.len(), 512);
        let (_, second) = view.take_colour_requests(900).unwrap();
        assert_eq!(second.len(), 1);
        let (_, third) = view.take_colour_requests(900).unwrap();
        assert_eq!(third.len(), 2);
        assert_eq!(
            view.expected_colour_sessions(&first),
            std::collections::BTreeMap::from([(7u32, 40u32)])
        );
        assert_eq!(
            view.expected_colour_sessions(&third),
            std::collections::BTreeMap::from([(8u32, 40u32)])
        );
        assert!(!view.has_pending_colours());
    }

    #[test]
    fn lookup_is_pinned_by_geometry_and_dependency_database() {
        let mut view = crate::blank_view();
        let stamp = (55, 40);
        let k = RefU64::from_two_nums(7, 1);
        let second = RefU64::from_two_nums(7, 2);
        let third = RefU64::from_two_nums(7, 3);
        for id in [k, second, third] {
            view.colours.requested.insert(id);
            view.colours.expected.insert(id, stamp);
        }
        let batch = |id, session, catalogue| Reply {
            items: vec![(
                id,
                "BOX".into(),
                Some(55),
                Facts {
                    inherited_type: Some("EQUI".into()),
                    ..Default::default()
                },
            )],
            sessions: [(55, session), (90, catalogue)].into(),
        };
        assert!(view.accept_colour_reply(0, &[k], batch(k, 40, 15)));
        assert!(!view.accept_colour_reply(0, &[second], batch(second, 41, 15)));
        assert!(!view.accept_colour_reply(0, &[third], batch(third, 40, 16)));
        assert_eq!(view.colours.fetched.len(), 1);
        assert!(
            view.colours.conflicts.contains(&second) && view.colours.conflicts.contains(&third)
        );
        view.retry_colour_requests();
        assert!(!view.accept_colour_reply(0, &[k], batch(k, 40, 15)));
        assert_eq!(view.colours.fetched.len(), 1);
    }
}

#[cfg(test)]
mod lookup_tests {
    use super::*;
    #[test]
    fn design_lookup_uses_versioned_facts_and_keeps_other_meshes_unchanged() {
        let mut app = App::new();
        let mut view = crate::blank_view();
        view.look.colour_scheme = ColourScheme::E3dDesign;
        view.set_colour_profile(ColourScheme::E3dDesign, None);
        view.colour_counts(true);
        app.insert_resource(view).add_systems(Update, paint);
        let ids = [1, 2, 3, 4, 5].map(|i| RefU64::from_two_nums(7, i));
        let mut entities = vec![];
        for (index, noun) in ["TUBI", "BOX", "BOX", "BOX", "BOX"].iter().enumerate() {
            let key = ids[index];
            let facts = Facts {
                model_session: (index != 2).then_some((7, 40)),
                explicit_rgb: (index == 3).then_some([12, 23, 34]),
                inheritance: if index == 4 {
                    Inheritance::None
                } else {
                    Inheritance::Unknown
                },
                ..Default::default()
            };
            entities.push(
                app.world_mut()
                    .spawn((
                        Input::new(noun, [255; 4], EngineeringRole::Inherit, Some(facts)),
                        ModelMesh {
                            refno: key,
                            owner: ids[0],
                            engineering: EngineeringRole::Inherit,
                            edges: true,
                            colour: [255; 4],
                            line: false,
                            room_shell: false,
                        },
                    ))
                    .id(),
            );
        }
        app.update();
        let mut view = app.world_mut().resource_mut::<View3d>();
        let (epoch, mut requested) = view.take_colour_requests(512).unwrap();
        requested.sort();
        assert_eq!(requested, ids[..2]);
        let facts = |noun: &str| Facts {
            inheritance: Inheritance::Confirmed {
                refno: "7/88".into(),
                noun: noun.into(),
                attributes: Default::default(),
            },
            attributes: [("zone_purp".to_string(), "PROC".to_string())].into(),
            ..Default::default()
        };
        assert!(view.accept_colour_reply(
            epoch,
            &requested,
            Reply {
                sessions: [(7, 40)].into(),
                items: vec![
                    (ids[1], "BOX".into(), Some(7), facts("EQUI")),
                    (ids[0], "BRAN".into(), Some(7), facts("PIPE")),
                ]
            }
        ));
        app.update();
        let colours: Vec<_> = entities
            .iter()
            .map(|&e| app.world().get::<ModelMesh>(e).unwrap().colour)
            .collect();
        assert_eq!(
            colours,
            vec![
                [0, 188, 0, 255],
                [255, 190, 0, 255],
                [189, 189, 189, 255],
                [12, 23, 34, 255],
                [189, 189, 189, 255]
            ]
        );
        let mut view = app.world_mut().resource_mut::<View3d>();
        let stats = view.colour_counts(true).unwrap();
        assert_eq!(
            (
                stats.total,
                stats.inherited,
                stats.explicit,
                stats.fallback,
                stats.parent_unknown,
                stats.unverified
            ),
            (5, 2, 1, 1, 1, 1)
        );
        assert!(!view.has_pending_colours());
        view.retry_colour_requests();
        app.update();
        assert!(!app.world().resource::<View3d>().has_pending_colours());
    }

    #[test]
    fn wrong_noun_and_missing_session_cannot_contaminate_the_cache() {
        let mut view = crate::blank_view();
        let id = RefU64(11);
        view.colours.requested.insert(id);
        view.colours.nouns.insert(id, Arc::from("BOX"));
        view.colours.expected.insert(id, (7, 40));
        for (noun, sessions) in [("PIPE", [(7, 40)].into()), ("BOX", Default::default())] {
            let reply = Reply {
                sessions,
                items: vec![(id, noun.to_string(), Some(7), Facts::default())],
            };
            assert!(!view.accept_colour_reply(0, &[id], reply));
            assert!(view.colours.fetched.is_empty());
        }
    }
}
