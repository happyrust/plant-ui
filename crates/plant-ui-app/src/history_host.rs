//! Owns one read-only history workspace. Every read and every scene swap has a generation.
mod movie;
mod scene_transfer;
use scene_transfer::SceneTransfer;
use crate::{
    data::{Bridge, Req},
    history_api::{Client, Job, Load, Query, Reply, Target},
};
use futures::future::AbortHandle;
use plant_ui::history::*;
use std::{collections::HashMap, sync::Arc, time::Duration};
use web_time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Lane {
    Main,
    Details,
    Branch,
    Previous,
    Prefetch,
}
#[derive(Debug)]
struct Pending {
    token: u64,
    abort: AbortHandle,
    query: Query,
}
#[derive(Default)]
struct Pair {
    first: Option<Arc<Frame>>,
    second: u32,
    units: Option<Vec<Id>>,
}
struct ReplayReturn {
    scene: Arc<Scene>,
    position: Position,
    selection: Option<Id>,
    movie: bool,
    tab: Tab,
}

impl ReplayReturn {
    fn capture(s: &Studio) -> Option<Self> {
        let scene = s.scene.as_ref()?.clone();
        if scene.a.is_some() {
            return None;
        }
        Some(Self {
            scene,
            position: s.pos.clone(),
            selection: s.view.selected,
            movie: s.presentation.enabled,
            tab: s.tab,
        })
    }
}

#[derive(Default)]
pub struct History {
    pub studio: Option<Studio>,
    initial: Option<Position>,
    serial: u64,
    client: Option<Client>,
    archive_client: Option<Client>,
    pending: HashMap<Lane, Pending>,
    retry: Option<Query>,
    approval: Option<Load>,
    approved: bool,
    pair: Option<Pair>,
    returning: Option<ReplayReturn>,
    stack: Vec<Position>,
    prefetched: Option<Arc<Frame>>,
    adjacent: Option<Arc<Frame>>,
    restoring_movie: bool,
    deferred: Option<Load>,
    pending_selection: Option<Id>,
    initial_cursor: Option<u32>,
    direction: i32,
    transfer: SceneTransfer,

    reset_environment: bool,
}
pub(crate) fn parse_position(search: &str) -> Option<Position> {
    let fields: HashMap<_, _> =
        url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
            .into_owned()
            .collect();
    let root = Id::parse(fields.get("unit_refno")?).ok()?;
    let num = |k: &str| {
        fields
            .get(k)
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|v| *v > 0)
    };
    let flag = |k: &str| {
        fields
            .get(k)
            .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "yes"))
    };
    let cursor = num("cursor");
    if cursor.is_none() && !flag("compare_autorun") && !flag("playback") && !flag("growth") {
        return None;
    }
    let scope = match fields.get("scope").map(String::as_str) {
        Some("self") => Some(Scope::Own),
        Some("subtree") => Some(Scope::Subtree),
        None => None,
        _ => return None,
    };
    let range = if fields.contains_key("from_save") || fields.contains_key("to_save") {
        let (a, b) = (num("from_save")?, num("to_save")?);
        if a > b {
            return None;
        }
        Some((a, b))
    } else {
        None
    };
    Some(Position {
        range,
        root: root.to_string(),
        scope,
        cursor: if flag("growth") { None } else { cursor },
        growth: flag("growth"),
        speed: match fields.get("speed").map(String::as_str) {
            Some("2") => 1,
            Some("4") => 2,
            Some("0.5") => 3,
            Some("8") => 4,
            _ => 0,
        },
        a: num("compare_a"),
        b: num("compare_b"),
        replay: flag("growth") || flag("playback") || cursor.is_some(),
        zoom: 1.,
        ..Default::default()
    })
}
#[cfg(test)]
fn share(pos: &Position, compare: bool) -> String {
    share_link(pos, compare, None)
}
fn share_link(pos: &Position, compare: bool, archive: Option<&crate::history_api::ArchivePin>) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("unit_refno", &pos.root);
    if let Some(pin) = archive {
        query.append_pair("history_source","archive")
            .append_pair("generation",&pin.generation)
            .append_pair("dbnum",&pin.dbnum.to_string());
    }
    if let Some(scope) = pos.scope {
        query.append_pair("scope", scope.as_str());
    }
    for (key, value) in [("compare_a", pos.a), ("compare_b", pos.b)] {
        if let Some(v) = value {
            query.append_pair(key, &v.to_string());
        }
    }
    if let Some((a, b)) = pos.range {
        query
            .append_pair("from_save", &a.to_string())
            .append_pair("to_save", &b.to_string());
    }
    if pos.growth && !compare {
        query
            .append_pair("growth", "1")
            .append_pair("speed", &speed(pos.speed).to_string());
    } else if compare {
        query.append_pair("compare_autorun", "1");
    } else if let Some(cursor) = pos.cursor {
        query
            .append_pair("cursor", &cursor.to_string())
            .append_pair("playback", "1");
    }
    let query = query.finish();
    #[cfg(target_arch = "wasm32")]
    if let Some(window) = web_sys::window() {
        let loc = window.location();
        if let (Ok(origin), Ok(path)) = (loc.origin(), loc.pathname()) {
            return format!("{origin}{path}?{query}");
        }
    }
    format!("--model-history=\"{query}\"")
}
impl History {
    pub fn new() -> Self {
        #[cfg(target_arch = "wasm32")]
        let initial = parse_position(&super::location_search());
        #[cfg(not(target_arch = "wasm32"))]
        let initial = std::env::args()
            .find_map(|s| s.strip_prefix("--model-history=").and_then(parse_position));
        Self {
            initial,
            ..Default::default()
        }
    }
    pub fn connected(&mut self, client: Client, active: bool, bridge: &Bridge) {
        if self.studio.is_some() {
            self.close()
        }
        self.client = active.then_some(client);
        if active && let Some(pos) = self.initial.take() {
            self.open(pos, None, bridge)
        }
    }
    pub fn open_archive(&mut self, client: Client, pos: Position, bridge: &Bridge) {
        let db = client.archive.as_ref().map(|p| p.dbnum);
        self.close();
        self.initial = None;
        self.archive_client = Some(client);
        self.open(pos,db,bridge);
    }
    pub fn launch(&mut self, root: Id, db: Option<u32>, replay: bool, bridge: &Bridge) {
        self.stack.clear();
        self.open(
            Position {
                root: root.to_string(),
                replay,
                scope: replay.then_some(Scope::Subtree),
                zoom: 1.,
                ..Default::default()
            },
            db,
            bridge,
        );
    }
    fn next_id(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }
    fn cancel(&mut self, lane: Lane) {
        if let Some(old) = self.pending.remove(&lane) {
            old.abort.abort();
            if let Some(s) = self.studio.as_mut() {
                s.canceled += 1;
            }
        }
    }
    fn cancel_all(&mut self) {
        for lane in [
            Lane::Main,
            Lane::Details,
            Lane::Branch,
            Lane::Prefetch,
            Lane::Previous,
        ] {
            self.cancel(lane)
        }
        self.transfer = SceneTransfer::Idle;
        self.deferred = None;
        self.prefetched = None;
        self.adjacent = None;
        self.restoring_movie = false;
        self.approval = None;
        self.pair = None;
        self.pending_selection = None;
        self.retry = None;
    }
    pub fn disconnect(&mut self) {
        self.client = None;
        self.close();
    }
    pub fn close(&mut self) {
        clear_status();
        self.cancel_all();
        self.studio = None;
        self.archive_client = None;
        self.stack.clear();
        self.returning = None;
        self.initial_cursor = None;
        self.approved = false;
    }
    fn open(&mut self, pos: Position, db: Option<u32>, bridge: &Bridge) {
        let root = match Id::parse(&pos.root) {
            Ok(v) => v,
            Err(e) => {
                self.fail(e);
                return;
            }
        };
        self.cancel_all();
        self.returning = None;
        self.approved = false;
        self.direction = 1;
        let scope = if pos.growth {
            Some(Scope::Subtree)
        } else {
            pos.scope
        };
        let mut pos = pos;
        let requested = pos.cursor.take();
        self.initial_cursor = requested;
        self.studio = Some(Studio {
            tab: if pos.replay { Tab::Changes } else { Tab::Saves },
            input: root.to_string(),
            tree_input: pos.search.clone(),
            pos: Position {
                root: root.to_string(),
                ..pos
            },
            can_back: !self.stack.is_empty(),
            ..Default::default()
        });
        if let Some(s) = self.studio.as_mut()
            && s.pos.growth
        {
            s.presentation.enabled = true;
            s.playback.start(true);
            s.tab = Tab::Changes;
        }
        self.send(Lane::Main, Query::Timeline(root, db, scope), bridge)
    }
    fn fail(&mut self, msg: String) {
        if let Some(s) = &mut self.studio {
            s.playback.interrupt();
            s.error = Some(msg);
        }
    }
    fn send(&mut self, lane: Lane, query: Query, bridge: &Bridge) {
        self.cancel(lane);
        let Some(client) = self.archive_client.as_ref().or(self.client.as_ref()).cloned() else {
            self.fail("版本功能仅支持已连接的服务供数工程".into());
            return;
        };
        let token = self.next_id();
        let (abort, cancel) = AbortHandle::new_pair();
        if let Some(s) = &mut self.studio {
            if lane == Lane::Main {
                let target = match &query {
                    Query::Frame(load) => Some(load.sesno),
                    _ => None,
                };
                s.playback.read(target);
                s.error = None;
                s.confirm = None;
                s.submitted_at = Some(Instant::now());
                self.retry = Some(query.clone());
            } else if lane == Lane::Previous {
                s.view.outline = OutlineState::Loading;
            } else if lane != Lane::Prefetch {
                s.busy_detail = true;
                s.detail_error = None;
            }
        }
        let job = Job {
            client,
            token,
            query: query.clone(),
            cancel,
        };
        if bridge.req.send(Req::History(Box::new(job))).is_err() {
            self.fail("数据服务已断开，请重新连接".into());
            return;
        }
        self.pending.insert(
            lane,
            Pending {
                abort,
                token,
                query,
            },
        );
    }
    fn load(&self, at: u32) -> Option<Load> {
        let s = self.studio.as_ref()?;
        let t = s.timeline.as_deref()?;
        let base = s
            .scene
            .as_ref()
            .filter(|sc| sc.a.is_none())
            .map(|sc| sc.b.clone());
        let revision = s
            .scene
            .as_ref()
            .map(|sc| sc.b.manifest.pin.revision.clone());
        Some(Load {
            progress: Default::default(),
            target: t.into(),
            sesno: at,
            base,
            selected: None,
            revision,
            approved: self.approved,
            prefetch: false,
            prepared: None,
        })
    }
    fn seek(&mut self, at: u32, auto: bool, bridge: &Bridge) {
        let Some(mut load) = self.load(at) else {
            return;
        };
        self.cancel(Lane::Main);
        self.cancel(Lane::Details);
        self.cancel(Lane::Branch);
        self.cancel(Lane::Previous);
        self.pending_selection = None;
        self.pair = None;
        self.restoring_movie = false;
        self.transfer = SceneTransfer::Idle;
        self.returning = None;
        self.approval = None;
        let s = self.studio.as_mut().unwrap();
        s.pos.replay = true;
        s.summary = None;
        s.confirm_pair = false;
        s.view.outline = OutlineState::None;
        s.playback.seek(at, auto);
        if !auto {
            s.preview = None;
            s.presentation.group = 0;
        }
        if let Some(current) = s.pos.cursor {
            self.direction = if current > at { -1 } else { 1 }
        }
        s.read_progress = (0, 0);
        s.submitted_at = Some(Instant::now());
        s.error = None;
        s.confirm = None;
        s.can_return = false;
        s.busy_detail = false;
        if self
            .pending
            .get(&Lane::Prefetch)
            .is_some_and(|r| matches!(&r.query,Query::Frame(l) if l.sesno==at))
        {
            let mut job = self.pending.remove(&Lane::Prefetch).unwrap();
            if let Query::Frame(in_flight) = &job.query {
                load.progress = in_flight.progress.clone();
            }
            load.prefetch = false;
            self.retry = Some(Query::Frame(load.clone()));
            job.query = Query::Frame(load);
            self.pending.insert(Lane::Main, job);
            return;
        }
        self.cancel(Lane::Prefetch);
        if let Some(frame) = self.prefetched.take().filter(|v| v.sesno() == at) {
            self.retry = Some(Query::Frame(load));
            self.stage(None, frame);
            return;
        }
        // The previous real save complements the directional prefetch. Never
        // reuse a partial comparison, a different scope or a different revision.
        if let Some(adjacent) = self.adjacent.as_ref().filter(|f| {
            f.sesno() == at
                && f.manifest.root == load.target.root
                && f.scope == load.target.scope
                && f.manifest.pin.dbnum == load.target.db
                && Some(&f.manifest.pin.revision) == load.revision.as_ref()
                && f.units.len() == f.manifest.units.len()
        }) {
            let mut frame = (**adjacent).clone();
            frame.metrics = Metrics {
                reused: frame.units.len(),
                ..Default::default()
            };
            self.stage(None, Arc::new(frame));
            return;
        }
        if let Some(old) = self.deferred.take().filter(|v| v.sesno == at) {
            load.prepared = old.prepared;
        }
        self.send(Lane::Main, Query::Frame(load), bridge);
    }
    fn stage(&mut self, a: Option<Arc<Frame>>, b: Arc<Frame>) {
        let scene = Arc::new(Scene::new(self.next_id(), a, b));
        if let Some(s) = self.studio.as_mut() {
            if s.presentation.enabled && s.playback.intro() {
                s.preview = Some(scene.b.clone());
            }
            self.transfer.begin(scene, &mut s.playback);
            s.view.progress = (0, 0);
        }
    }
    fn start_pair(&mut self, units: Option<Vec<Id>>, from_replay: bool, bridge: &Bridge) {
        let Some((a, b)) = self.studio.as_ref().and_then(Studio::pair) else {
            return;
        };
        let Some(mut load) = self.load(a) else { return };
        self.cancel_all();
        let s = self.studio.as_mut().unwrap();
        s.playback.pause();
        if from_replay && self.returning.is_none() {
            self.returning = ReplayReturn::capture(s);
        }
        if s.presentation.enabled {
            s.presentation.enabled = false;
            s.pos.growth = false;
            s.view.motion = MovieInput::default();
            s.view.status = MovieOutput::default();
        }
        s.confirm = None;
        s.busy_detail = false;
        load.selected = units.clone();
        load.approved = units.is_some() || self.approved;
        self.pair = Some(Pair {
            second: b,
            units,
            ..Default::default()
        });
        self.send(Lane::Main, Query::Frame(load), bridge);
    }
    fn prefetch(&mut self, bridge: &Bridge) {
        let Some(s) = &self.studio else { return };
        if !s.playback.playing() || s.confirm.is_some() || s.error.is_some() {
            return;
        }
        if s.scene.as_ref().is_none_or(|s| s.a.is_some()) || s.playback.loading() || !s.pos.replay {
            return;
        }
        let Some(at) = s.pos.cursor else { return };
        let Some(t) = &s.timeline else { return };
        let saves = t.window(s.pos.range);
        let Ok(i) = saves.binary_search_by_key(&at, |v| v.sesno) else {
            return;
        };
        let Some(next) = i
            .checked_add_signed(self.direction as isize)
            .and_then(|i| saves.get(i))
        else {
            return;
        };
        if s.presentation.enabled
            && self
                .adjacent
                .as_ref()
                .is_some_and(|f| f.sesno() == next.sesno)
        {
            return;
        }
        if let Some(mut load) = self.load(next.sesno) {
            load.prefetch = true;
            self.send(Lane::Prefetch, Query::Frame(load), bridge)
        }
    }
    fn properties(&mut self, side: Side, id: Id, bridge: &Bridge) {
        if self.studio.as_ref().is_some_and(|s| s.view.side != side) {
            self.cancel(Lane::Branch);
            self.cancel(Lane::Details);
        }
        let Some(s) = self.studio.as_mut() else {
            return;
        };
        s.select_side(side);
        s.view.selected = Some(id);
        s.props = None;
        s.delta = None;
        let Some(scene) = &s.scene else { return };
        let frame = scene.frame(side);
        let Some(pin) = frame.pin_for(id).cloned() else {
            s.detail_error = Some("该节点缺少跨库保存映射".into());
            return;
        };
        let mut parent = frame.tree.nodes.get(&id).and_then(|n| n.parent);
        for _ in 0..frame.tree.nodes.len() {
            let Some(p) = parent else { break };
            s.pos.expanded.insert(p);
            parent = frame.tree.nodes.get(&p).and_then(|n| n.parent);
        }
        s.update_tree();
        self.send(Lane::Details, Query::Properties(id, pin), bridge)
    }
    fn inspect(&mut self, id: Id, bridge: &Bridge) {
        let Some(s) = &mut self.studio else { return };
        s.delta = None;
        s.props = None;
        s.detail_error = None;
        let single = s.tab == Tab::Changes;
        if !single {
            s.tab = Tab::Attributes;
        }
        let Some(t) = s.timeline.as_ref() else { return };
        let mut from = s.pair().map(|v| v.0);
        let anchor = |sesno| t.saves.iter().find(|r| r.sesno == sesno).and_then(|r| r.archive_sesno);
        let mut archive_a = from.and_then(anchor).or(from);
        let mut to = s.pair().map(|v| Pin {
            archive_sesno: anchor(v.1),
            dbnum: t.db,
            sesno: v.1,
            revision: String::new(),
        });
        if let Some(sc) = &s.scene {
            let frame = sc.frame(s.view.side);
            if single {
                archive_a = frame.tree.previous_sources.get(&t.db)
                    .and_then(|p| p.archive_sesno).or(frame.tree.previous);
                to = frame.pin_for(id).cloned();
                from = to.as_ref().and_then(|p| {
                    if p.dbnum == t.db {
                        frame.tree.previous
                    } else {
                        frame.tree.previous_sources.get(&p.dbnum).map(|p| p.sesno)
                    }
                });
            } else if let Some(a) = &sc.a
                && s.pair() == Some((a.sesno(), sc.b.sesno()))
            {
                let first = a.pin_for(id);
                to = sc.b.pin_for(id).cloned();
                if let (Some(p), Some(q)) = (first, &to)
                    && (p.dbnum != q.dbnum || p.revision != q.revision)
                {
                    s.detail_error = Some("两侧属性来源不一致，请分别查看两侧属性。".into());
                    return;
                }
                archive_a = first.and_then(|pin| pin.archive_sesno).or(archive_a);
                from = first.map(|p| p.sesno);
            }
        }
        match (from, to) {
            (Some(a), Some(b)) if a < b.sesno => {
                self.send(Lane::Details, Query::Diff(id, b, a, archive_a), bridge)
            }
            _ => {
                s.detail_error = Some("没有可用的前次保存，显示该会话属性".into());
                let side = s.view.side;
                self.properties(side, id, bridge)
            }
        }
    }
    pub fn receive(&mut self, token: u64, result: anyhow::Result<Box<Reply>>, bridge: &Bridge) {
        let Some(lane) = self
            .pending
            .iter()
            .find_map(|(&k, v)| (v.token == token).then_some(k))
        else {
            return;
        };
        let job = self.pending.remove(&lane).unwrap();
        let Some(s) = &mut self.studio else { return };
        if lane == Lane::Previous {
            let (Some(scene), Some(id)) = (&s.scene, s.view.selected) else {
                return;
            };
            s.view.outline = match result.map(|r| *r) {
                Ok(Reply::Frame(f)) => OutlineState::resolve(scene, id, Arc::new(f)),
                Ok(Reply::Confirm(..)) => OutlineState::NeedsConfirmation,
                _ => OutlineState::Unavailable,
            };
            return;
        }
        if lane == Lane::Prefetch {
            if !s.playback.playing() { return; }
            match result.map(|r| *r) {
                Ok(Reply::Frame(f)) => self.prefetched = Some(Arc::new(f)),
                Ok(Reply::Confirm(m, _)) => {
                    if let Query::Frame(mut load) = job.query {
                        load.prepared = Some(m);
                        self.deferred = Some(load)
                    }
                }
                _ => {}
            }
            return;
        }
        if lane == Lane::Main {
            s.playback.received();
        } else {
            s.busy_detail = self.pending.contains_key(&Lane::Details)
                || self.pending.contains_key(&Lane::Branch);
        }
        let reply = match result {
            Err(e) => {
                if lane == Lane::Main {
                    self.fail(format!("{e:#}"))
                } else {
                    s.detail_error = Some(format!("{e:#}"))
                }
                return;
            }
            Ok(v) => *v,
        };
        match reply {
            Reply::Timeline(t) => {
                let root = t.root;
                let saves = t.window(s.pos.range);
                let empty = saves.is_empty();
                let requested = self
                    .initial_cursor
                    .take()
                    .filter(|at| s.pos.range.is_none_or(|(a, b)| *at >= a && *at <= b));
                if s.presentation.enabled
                    && s.playback.intro()
                    && saves.first().map(|v| v.sesno) != t.saves.first().map(|v| v.sesno)
                {
                    s.playback.omit_intro();
                }
                let autoplay_compare = !s.pos.replay && s.pos.a.is_some() && s.pos.b.is_some();
                s.pos.scope = Some(t.scope);
                s.pos.expanded.insert(root);
                if s.pos.a.is_none() {
                    s.pos.a = saves.iter().rev().nth(1).map(|v| v.sesno);
                }
                if s.pos.b.is_none() {
                    s.pos.b = saves.last().map(|v| v.sesno);
                }
                sync_pins(s);
                let start = requested.or_else(|| {
                    if s.pos.replay {
                        saves.first()
                    } else {
                        saves.last()
                    }
                    .map(|v| v.sesno)
                });
                s.timeline = Some(Arc::new(t));
                if empty && (requested.is_none() || s.pos.range.is_some()) {
                    s.playback.finish();
                    s.notice = if s.pos.range.is_some() {
                        "此时间范围没有保存记录，请选择全部时间。".into()
                    } else {
                        "该范围没有历史保存记录".into()
                    };
                    return;
                }
                if autoplay_compare {
                    self.action(Action::Compare, bridge)
                } else if let Some(at) = start {
                    if s.pos.replay {
                        let auto = s.presentation.enabled && !s.playback.exact();
                        self.seek(at, auto, bridge)
                    } else {
                        s.notice = "选择保存浏览历史，或选定 A、B 查看差异摘要。".into();
                    }
                }
            }
            Reply::Time(at) => {
                if s.pos.range.is_some_and(|(a, b)| at < a || at > b) {
                    s.notice = "定位结果超出所选时间范围，请调整范围。".into();
                } else {
                    self.action(Action::Seek(at), bridge)
                }
            }
            Reply::Properties(props) => s.props = Some(props),
            Reply::Diff(id, d) => {
                // The first paint with real values must receive a full dwell interval.
                // On slow WebGL frames the I/O wait can exceed the entire 8x hold.
                if s.presentation.enabled
                    && !s.playback.loading()
                    && s.view
                        .status
                        .groups
                        .get(s.presentation.group)
                        .is_some_and(|spot| spot.focus == id)
                {
                    s.playback.values_arrived();
                }
                s.delta = Some((id, d));
            }
            Reply::Summary(summary) => {
                if s.pair() != Some((summary.a, summary.b)) {
                    return;
                }
                s.tab = Tab::Model;
                // A direct comparison only needs the changed units. Retain the
                // existing confirmation flow for large or uncertain summaries.
                let render = self.archive_client.as_ref().and_then(|c| c.archive.as_ref())
                    .is_some_and(|pin| pin.on_demand)
                    .then(|| summary.changed_units())
                    .filter(|units| !units.is_empty());
                s.summary = Some(summary);
                s.notice.clear();
                s.scene = None;
                s.pos.cursor = None;
                s.view = View::default();
                s.tree_rows.clear();
                if let Some(units) = render {
                    self.action(Action::Render(units), bridge);
                    return;
                }
                if let Some(t) = &s.timeline {
                    let id = t.root;
                    self.inspect(id, bridge);
                    if let Some(s) = &mut self.studio {
                        s.tab = Tab::Model;
                    }
                }
            }
            Reply::Confirm(m, count) => {
                if let Query::Frame(mut load) = job.query {
                    load.prepared = Some(m);
                    load.prefetch = false;
                    if self.approved || count <= load.prepared.as_ref().unwrap().threshold {
                        load.approved = true;
                        self.send(Lane::Main, Query::Frame(load), bridge);
                    } else {
                        s.playback.interrupt();
                        s.confirm = Some(count);
                        s.confirm_pair = false;
                        self.approval = Some(load);
                    }
                }
            }
            Reply::Frame(f) => {
                let frame = Arc::new(f);
                if let Some(pair) = self.pair.as_mut() {
                    if let Some(first) = pair.first.take() {
                        self.pair = None;
                        self.stage(Some(first), frame)
                    } else {
                        let second = pair.second;
                        let units = pair.units.clone();
                        pair.first = Some(frame.clone());
                        let mut load = self.load(second).unwrap();
                        load.base = Some(frame.clone());
                        load.revision = Some(frame.manifest.pin.revision.clone());
                        load.selected = units;
                        load.approved = self.approved || load.selected.is_some();
                        self.send(Lane::Main, Query::Frame(load), bridge);
                    }
                } else {
                    self.stage(None, frame)
                }
            }
            Reply::Tree(extra, parent) => {
                let Some(scene) = s.scene.as_mut() else {
                    return;
                };
                let Query::Tree(m, requested_parent) = &job.query else {
                    return;
                };
                let displayed = scene.frame(s.view.side);
                if *requested_parent != parent
                    || displayed.manifest.pin != m.pin
                    || displayed.manifest.root != m.root
                {
                    return;
                }
                let scene = Arc::make_mut(scene);
                let frame = if s.view.side == Side::A {
                    scene.a.as_mut().unwrap_or(&mut scene.b)
                } else {
                    &mut scene.b
                };
                let tree = Arc::make_mut(&mut Arc::make_mut(frame).tree);
                if let Some(id) = parent {
                    if tree.sources != extra.sources || tree.previous != extra.previous {
                        s.detail_error = Some("子级来源已变化".into());
                        return;
                    }
                    for child in extra.children.get(&id).into_iter().flatten() {
                        if let Err(e) = tree.add(extra.nodes[child].clone()) {
                            s.detail_error = Some(e);
                            return;
                        }
                    }
                    tree.loaded.insert(id);
                } else {
                    *tree = extra;
                }
                s.update_tree();
            }
        }
    }
    fn action(&mut self, action: Action, bridge: &Bridge) {
        let Some(s) = &mut self.studio else { return };
        match action {
            Action::Records => {
                let shown = s
                    .scene
                    .as_ref()
                    .filter(|scene| scene.a.is_none())
                    .map(|scene| scene.b.clone());
                s.pos.growth = false;
                s.pos.replay = true;
                s.playback = PlaybackState::default();
                s.presentation = Presentation::default();
                s.range_picker = None;
                s.preview = None;
                s.view = View::default();
                s.tab = Tab::Saves;
                s.side_tab = if s.timeline.is_some() { 2 } else { 0 };
                s.props = None;
                s.delta = None;
                s.busy_detail = false;
                s.error = None;
                s.detail_error = None;
                s.confirm = None;
                s.confirm_pair = false;
                s.notice.clear();
                s.can_return = false;
                self.cancel_all();
                self.returning = None;
                if let Some(frame) = shown {
                    // A new scene retires the movie's close-up and any deletion ghosts.
                    // Returning to the list needs no additional geometry request.
                    let mut restored = (*frame).clone();
                    restored.metrics = Metrics {
                        reused: restored.units.len(),
                        ..Default::default()
                    };
                    self.stage(None, Arc::new(restored));
                }
            }
            Action::ApplyRange(range) => {
                let Some(t) = s.timeline.as_ref() else { return };
                let saves = t.window(range);
                let Some(first) = saves.first().map(|v| v.sesno) else {
                    s.notice = "该区间没有可用保存，请重新选择。".into();
                    return;
                };
                let last = saves.last().unwrap().sesno;
                s.pos.range =
                    range.and_then(|_| (saves.len() != t.saves.len()).then_some((first, last)));
                s.range_picker = None;
                s.pos.kind.clear();
                s.pos.filter.clear();
                s.pos.zoom = 1.;
                s.pos.a = (first != last).then_some(first);
                s.pos.b = Some(last);
                sync_pins(s);
                s.playback.cancel();
                s.notice.clear();
                s.error = None;
                s.confirm = None;
                s.confirm_pair = false;
                s.busy_detail = false;
                s.summary = None;
                s.can_return = false;
                s.tab = Tab::Saves;
                let movie = s.presentation.enabled;
                let load = s.pos.replay || s.scene.is_some();
                self.cancel_all();
                self.returning = None;
                if movie {
                    self.restart_movie(bridge)
                } else if load {
                    self.seek(first, false, bridge)
                }
            }
            Action::FromStart => self.restart_movie(bridge),
            Action::SkipIntro => {
                s.playback.skip_intro();
            }
            Action::Spot(n) => self.select_spot(n, bridge),
            Action::ToggleFull => s.presentation.full = !s.presentation.full,
            Action::Close => self.close(),
            Action::Open(root, scope, replay) => {
                let keep = Id::parse(&root).ok() == Id::parse(&s.pos.root).ok();
                let mut pos = Position {
                    range: if keep { s.pos.range } else { None },
                    growth: replay && keep && s.presentation.enabled && scope != Some(Scope::Own),
                    speed: s.pos.speed,
                    root,
                    scope,
                    replay,
                    zoom: 1.,
                    ..Default::default()
                };
                if keep && scope.is_some() {
                    if replay && !pos.growth && scope != s.pos.scope {
                        pos.cursor = s.active_frame().map(Frame::sesno);
                    }
                    pos.a = s.pos.a;
                    pos.b = s.pos.b;
                }
                let db = if keep {
                    s.timeline.as_ref().map(|t| t.db)
                } else {
                    None
                };
                self.open(pos, db, bridge)
            }
            Action::Seek(at) => {
                if s.pos.range.is_some_and(|(a, b)| at < a || at > b) {
                    return;
                }
                if s.playback.loading()
                    && s.playback.target() == Some(at)
                    && !s.playback.intro()
                    && s.confirm.is_none()
                    && self.pair.is_none()
                    && self.returning.is_none()
                {
                    s.playback.stop_at_target();
                    s.presentation.group = 0;
                } else {
                    self.seek(at, false, bridge)
                }
            }
            Action::Stop => {
                s.playback.pause();
                self.cancel(Lane::Prefetch);
            }
            Action::Play if s.presentation.enabled => {
                if s.playback.ended()
                    || (!s.playback.loading()
                        && s.pos.cursor.is_some()
                        && next_save(s, false).is_none())
                {
                    self.restart_movie(bridge)
                } else if s.confirm.is_none() && s.error.is_none() {
                    s.playback.resume(Instant::now())
                }
            }
            Action::Play
                if s.timeline
                    .as_ref()
                    .is_some_and(|t| t.scope == Scope::Subtree)
                    && !s.playback.loading()
                    && s.confirm.is_none()
                    && s.scene.as_ref().is_none_or(|sc| sc.a.is_none()) =>
            {
                let first = s.saves().first().map(|v| v.sesno);
                if s.pos.cursor.is_none() || s.pos.cursor == first || next_save(s, false).is_none()
                {
                    self.restart_movie(bridge);
                } else {
                    s.pos.replay = true;
                    s.pos.growth = true;
                    s.presentation.enabled = true;
                    s.presentation.reset_focus();
                    s.playback.start(false);
                    s.playback.hold(Instant::now());
                    s.view.selected = None;
                    s.props = None;
                    s.delta = None;
                    s.notice.clear();
                    self.cancel(Lane::Details);
                }
            }
            Action::Play => {
                if s.playback.loading()
                    || s.confirm.is_some()
                    || s.scene.as_ref().is_some_and(|sc| sc.a.is_some())
                {
                    return;
                }
                s.playback.resume(Instant::now());
                s.pos.replay = true;
                let next = next_save(s, true);
                if let Some(at) = next {
                    self.seek(at, true, bridge)
                } else {
                    s.playback.pause()
                }
            }
            Action::Pin(side, at) => {
                if side == Side::A {
                    s.pos.a = Some(at)
                } else {
                    s.pos.b = Some(at)
                }
                sync_pins(s);
                self.action(Action::ResetPair, bridge);
            }
            Action::ResetPair => {
                s.playback.pause();
                s.summary = None;
                s.delta = None;
                s.confirm = None;
                s.confirm_pair = false;
                s.busy_detail = false;
                s.error = None;
                s.detail_error = None;
                let comparing = s.scene.as_ref().is_some_and(|scene| scene.a.is_some());
                let restore = self.returning.take();
                if comparing {
                    s.scene = None;
                    s.view = View::default();
                    s.pos.cursor = None;
                    s.props = None;
                    s.tree_rows.clear();
                    s.can_return = false;
                }
                self.cancel_all();
                if let Some(s) = self.studio.as_mut() {
                    s.playback.cancel();
                }
                if let Some(sc) = restore {
                    self.stage(None, sc.scene.b.clone());
                }
            }
            Action::Compare => {
                s.playback.pause();
                let Some((a, b)) = s.pair() else { return };
                s.pos.a = Some(a);
                s.pos.b = Some(b);
                sync_pins(s);
                if s.pos.replay && s.scene.is_some() {
                    self.start_pair(None, true, bridge);
                } else if let Some(t) = &s.timeline {
                    let target = Target::from(t.as_ref());
                    s.summary = None;
                    s.delta = None;
                    self.cancel_all();
                    self.send(Lane::Main, Query::Summary(target, a, b), bridge)
                }
            }
            Action::Render(units) => {
                let confirm = s
                    .summary
                    .as_ref()
                    .is_some_and(|v| v.needs_confirm && units.len() > 1);
                if units.len() > 20 || confirm {
                    s.confirm = Some(units.len());
                    s.confirm_pair = true;
                    s.playback.pause();
                } else {
                    let units = if units.is_empty() {
                        s.timeline.as_ref().and_then(|t| t.unit).map(|u| vec![u])
                    } else {
                        Some(units)
                    };
                    if units.is_none() {
                        s.notice = "摘要没有列出待核对的交付单元。".into();
                        return;
                    }
                    let units = if s
                        .timeline
                        .as_ref()
                        .is_some_and(|t| t.unit.is_some() && t.unit != Some(t.root))
                    {
                        None
                    } else {
                        units
                    };
                    self.start_pair(units, false, bridge)
                }
            }
            Action::Confirm(top) => {
                s.confirm = None;
                if s.confirm_pair {
                    let mut units = s
                        .summary
                        .as_ref()
                        .map(Summary::changed_units)
                        .unwrap_or_default();
                    if top {
                        units.truncate(20)
                    }
                    s.confirm_pair = false;
                    self.start_pair(Some(units), false, bridge)
                } else if let Some(mut load) = self.approval.take() {
                    self.approved = true;
                    if s.presentation.enabled {
                        s.playback.retry();
                    }
                    load.approved = true;
                    self.send(Lane::Main, Query::Frame(load), bridge);
                }
            }
            Action::Cancel => {
                s.playback.cancel();
                if s.presentation.enabled && s.scene.is_none() {
                    s.playback.finish();
                }
                s.preview = None;
                s.confirm = None;
                s.confirm_pair = false;
                s.busy_detail = false;
                s.view.outline = OutlineState::None;
                self.cancel_all();
            }
            Action::Retry => {
                if let Some(Query::Frame(load)) = &mut self.retry {
                    load.progress = Default::default();
                }
                if s.presentation.enabled {
                    s.playback.retry();
                }
                if let Some(sc) = self.transfer.retry() {
                    s.error = None;
                    self.stage(sc.a.clone(), sc.b.clone())
                } else if let Some(q) = self.retry.clone() {
                    self.send(Lane::Main, q, bridge)
                }
            }
            Action::Resolve(at) => {
                s.playback.pause();
                if let Some(t) = &s.timeline {
                    let target = Target::from(t.as_ref());
                    s.confirm = None;
                    s.confirm_pair = false;
                    s.busy_detail = false;
                    self.cancel_all();
                    self.send(Lane::Main, Query::Time(target, at), bridge);
                }
            }
            Action::Select(side, id) => {
                let Some(sc) = s.scene.clone() else {
                    return;
                };
                if s.playback.loading() {
                    // Rows refer to the last committed frame, even while a new one is loading.
                    self.action(Action::Cancel, bridge);
                }
                self.cancel(Lane::Previous);
                self.cancel(Lane::Details);
                let s = self.studio.as_mut().unwrap();
                s.playback.pause();
                s.view.outline = OutlineState::None;
                s.view.selected = Some(id);
                s.detail_error = None;
                s.inline.scroll_change = Some(id);
                s.busy_detail = self.pending.contains_key(&Lane::Branch);
                if sc.a.is_some() {
                    s.tab = Tab::Attributes;
                    self.properties(side, id, bridge);
                    return;
                }
                s.select_side(Side::B);
                s.tab = Tab::Changes;
                let frame = &sc.b;
                let Some(change) = frame.tree.changes.iter().find(|c| c.refno == id) else {
                    self.properties(Side::B, id, bridge);
                    if let Some(s) = &mut self.studio {
                        s.follow_change(id);
                    }
                    return;
                };
                if let Some(i) = s
                    .view
                    .status
                    .groups
                    .iter()
                    .position(|g| g.focus == id || g.nodes.contains(&id))
                {
                    s.presentation.group = i;
                }
                let removed = change.removed();
                let focus = if removed {
                    change.before_owner.unwrap_or(id)
                } else {
                    id
                };
                s.follow_change(focus);
                self.inspect(id, bridge);
                if removed
                    && let Some(at) = frame.tree.previous
                    && let Some(load) = self.load(at)
                {
                    if let Some(prior) = self
                        .adjacent
                        .as_ref()
                        .filter(|f| f.immediately_precedes(frame))
                    {
                        self.studio.as_mut().unwrap().view.outline =
                            OutlineState::resolve(&sc, id, prior.clone());
                    } else {
                        self.send(Lane::Previous, Query::Frame(load), bridge);
                    }
                }
            }
            Action::Deselect => {
                let cancel_branch = self.pending.get(&Lane::Branch).is_some_and(|job| {
                    matches!(&job.query, Query::Tree(m, _) if s.active_frame()
                        .is_none_or(|f| f.manifest.pin != m.pin || f.manifest.root != m.root))
                });
                s.view.selected = None;
                s.view.outline = OutlineState::None;
                s.props = None;
                s.delta = None;
                s.detail_error = None;
                s.busy_detail = !cancel_branch && self.pending.contains_key(&Lane::Branch);
                if cancel_branch {
                    self.cancel(Lane::Branch);
                }
                self.cancel(Lane::Details);
                self.cancel(Lane::Previous);
            }
            Action::Inspect(id) => {
                s.playback.pause();
                self.inspect(id, bridge)
            }
            Action::Previous(id) => {
                if let Some(sc) = &s.scene
                    && let Some(at) = sc.frame(s.view.side).tree.previous
                {
                    if self.returning.is_none() {
                        self.returning = ReplayReturn::capture(s);
                    }
                    s.pos.a = Some(at);
                    s.pos.b = Some(sc.frame(s.view.side).sesno());
                    sync_pins(s);
                    self.start_pair(None, true, bridge);
                    self.pending_selection = Some(id);
                }
            }
            Action::Drill(id) => {
                if s.timeline.as_ref().is_some_and(|t| t.root == id) {
                    s.notice = "当前已是该节点的历史。".into();
                    return;
                }
                let db = s
                    .scene
                    .as_ref()
                    .and_then(|sc| sc.frame(s.view.side).pin_for(id))
                    .map(|p| p.dbnum);
                self.stack.push(s.pos.clone());
                self.open(
                    Position {
                        root: id.to_string(),
                        scope: Some(Scope::Subtree),
                        replay: true,
                        zoom: 1.,
                        ..Default::default()
                    },
                    db,
                    bridge,
                );
            }
            Action::Return => {
                if let Some(restore) = self.returning.take() {
                    let mut pos = restore.position;
                    // Only a displayed scene may advance the timeline cursor.
                    pos.cursor = s.pos.cursor;
                    s.pos = pos;
                    sync_pins(s);
                    s.view.selected = restore.selection;
                    s.view.diff_only = false;
                    s.tab = restore.tab;
                    s.playback.cancel();
                    self.cancel_all();
                    self.restoring_movie = restore.movie;
                    self.stage(None, restore.scene.b.clone());
                }
            }
            Action::Back => {
                if let Some(pos) = self.stack.pop() {
                    let restore = pos.growth && pos.cursor.is_some();
                    self.open(pos, None, bridge);
                    if restore && let Some(s) = self.studio.as_mut() {
                        s.playback.stop_at_target();
                    }
                }
            }
            Action::Expand(id) => {
                s.pos.expanded.extend(s.presentation.revealed.drain());
                if !s.pos.expanded.remove(&id) {
                    s.pos.expanded.insert(id);
                    if let Some(sc) = &s.scene {
                        let f = sc.frame(s.view.side);
                        if f.tree.partial && !f.tree.loaded.contains(&id) {
                            let m = f.manifest.clone();
                            self.send(Lane::Branch, Query::Tree(m, Some(id)), bridge);
                            return;
                        }
                    }
                }
                s.update_tree();
            }
            Action::SearchTree(text) => {
                s.presentation.revealed.clear();
                s.pos.search = text;
                if let Some(sc) = &s.scene
                    && sc.frame(s.view.side).tree.partial
                    && !s.pos.search.is_empty()
                {
                    let m = sc.frame(s.view.side).manifest.clone();
                    self.send(Lane::Branch, Query::Tree(m, None), bridge)
                } else {
                    s.update_tree()
                }
            }
            Action::Share => {
                s.link = share_link(
                    &s.pos,
                    !s.presentation.enabled
                        && (s.scene.as_ref().is_some_and(|sc| sc.a.is_some())
                            || s.pos.cursor.is_none()),
                    self.archive_client.as_ref().and_then(|c| c.archive.as_ref()),
                )
            }
            Action::RefreshEnvironment => self.reset_environment = true,
        }
    }
    #[cfg(test)]
    fn ui(&mut self, ui: &mut egui::Ui, bridge: &Bridge) {
        self.tick(ui, bridge);
        if let Some(s) = &mut self.studio {
            let actions = plant_ui::history::show(ui, s);
            self.handle_actions(ui, bridge, actions);
        }
    }
    pub fn tick(&mut self, ui: &mut egui::Ui, bridge: &Bridge) {
        let Some(s) = &mut self.studio else { return };
        if s.presentation.enabled {
            s.read_progress = match self.pending.get(&Lane::Main).map(|j| &j.query) {
                Some(Query::Frame(load)) => load.progress.snapshot(),
                _ => (0, 0),
            };
            self.tick_movie(ui, bridge)
        } else if s.playback.playing() && !s.playback.loading() {
            let now = Instant::now();
            if let Some(next) = s.next.filter(|n| *n > now) {
                ui.ctx().request_repaint_after(next - now);
            } else if let Some(at) = next_save(s, false) {
                self.seek(at, true, bridge)
            } else {
                s.playback.pause()
            }
        }
        let s = self.studio.as_mut().unwrap();
        if s.playback.loading() || s.busy_detail {
            ui.ctx().request_repaint_after(Duration::from_millis(32));
        }
    }
    pub fn handle_actions(&mut self, ui: &mut egui::Ui, bridge: &Bridge, actions: Vec<Action>) {
        if let Some(s) = &self.studio {
            publish_status(s);
        }
        for a in actions {
            self.action(a, bridge)
        }
        if let Some(s) = self.studio.as_mut()
            && !s.link.is_empty()
        {
            ui.ctx().copy_text(std::mem::take(&mut s.link));
            s.notice = if cfg!(target_arch = "wasm32") {
                "已复制历史链接"
            } else {
                "已复制历史启动参数"
            }
            .into();
        }
    }
    pub fn sync(
        &mut self,
        render: &mut plant_ui_view3d::history::Renderer,
        bridge: &Bridge,
        ctx: &egui::Context,
    ) {
        let Some(s) = self.studio.as_mut() else {
            render.close();
            return;
        };
        if let Some((id, err)) = render.failed.take()
            && self.transfer.fail(id)
        {
            self.fail(err);
            if let Some(studio) = self.studio.as_mut() {
                render.submit(studio.scene.clone(), &mut studio.view, false);
            }
            return;
        }
        if let Some((id, side, hit)) = render.picked.take()
            && s.scene.as_ref().is_some_and(|v| v.id == id)
            && !s.playback.loading()
        {
            self.action(Action::Select(side, hit), bridge);
        }
        if let Some(s) = &mut self.studio
            && let Some((scene, start)) = self.transfer.acknowledge(&mut s.playback, render.displayed)
        {
            s.view.status = render.movie_status().clone();
            s.view.progress = (0, 0);
            s.error = None;
            s.notice.clear();
            s.view.split = scene.a.is_some();
            if s.view.split {
                s.tab = Tab::Model;
            } else {
                s.summary = None;
                s.view.diff_only = false;
                if matches!(s.tab, Tab::Model | Tab::Attributes) {
                    s.tab = Tab::Changes;
                }
            }
            if !s.view.split && s.playback.playing() {
                s.view.selected = None;
            }
            s.can_return = self.returning.is_some();
            s.view.side = if self.pending_selection.is_some() {
                Side::A
            } else {
                Side::B
            };
            let restoring = std::mem::take(&mut self.restoring_movie) && scene.a.is_none();
            if restoring {
                s.presentation.enabled = true;
                s.pos.growth = true;
                if let Some(a) = s.scene.as_ref().and_then(|p| p.a.clone())
                    && a.immediately_precedes(&scene.b)
                {
                    s.scene = Some(Arc::new(Scene::new(0, None, a)));
                }
            }
            self.adjacent = s
                .scene
                .as_ref()
                .filter(|v| s.presentation.enabled && v.a.is_none() && scene.a.is_none())
                .map(|v| v.b.clone());
            s.pos.cursor = Some(scene.b.sesno());
            s.view.selected = self.pending_selection.take().or(s.view.selected);
            let frame = scene.frame(s.view.side);
            s.view.selected = s.view.selected.filter(|v| {
                frame.tree.changes.iter().any(|c| c.refno == *v)
                    || frame.tree.nodes.contains_key(v)
                    || frame.tree.partial && frame.objects().any(|o| o.id == *v)
            });
            s.props = None;
            s.delta = None;
            s.detail_error = None;
            s.displayed += 1;
            s.viewport_ms = ms_since(start);
            self.retry = None;
            for f in scene.a.iter().chain(std::iter::once(&scene.b)) {
                s.queries += f.metrics.requests;
                s.reuse += f.metrics.reused + f.metrics.cached;
            }
            let partial = frame.tree.partial;
            let root = frame.manifest.root;
            let manifest = frame.manifest.clone();
            let search = !s.pos.search.is_empty();
            s.set_scene(scene);
            if s.presentation.enabled {
                s.presentation.reset_focus();
            } else if s.playback.playing() {
                s.next = Some(Instant::now() + Duration::from_secs_f32(0.75 / speed(s.pos.speed)));
            }
            let selection = s.view.selected;
            if let Some(id) = selection {
                let side = s.view.side;
                if s.view.split {
                    s.tab = Tab::Attributes;
                    self.properties(side, id, bridge);
                } else {
                    self.action(Action::Select(side, id), bridge);
                }
            }
            if partial {
                self.send(
                    Lane::Branch,
                    Query::Tree(manifest, if search { None } else { Some(root) }),
                    bridge,
                );
            }
            if selection.is_none() {
                self.update_spot(bridge);
            }
            self.prefetch(bridge);
            ctx.request_repaint();
        }
        let s = self.studio.as_mut().unwrap();
        let scene = self.transfer.pending().cloned().or_else(|| s.scene.clone());
        let cine = &s.presentation;
        s.view.motion = s.playback.motion(
            cine.enabled || self.restoring_movie,
            s.pos.speed,
            cine.group,
        );
        if cine.enabled && (s.playback.playing() || s.playback.loading()) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        render.submit(
            scene,
            &mut s.view,
            std::mem::take(&mut self.reset_environment),
        );
    }
}
#[cfg(target_arch = "wasm32")]
fn status_canvas() -> Option<web_sys::Element> {
    let doc = web_sys::window()?.document()?;
    doc.get_element_by_id("rs-plant")
        .or_else(|| doc.query_selector("canvas").ok().flatten())
}
#[cfg(target_arch = "wasm32")]
fn clear_status() {
    if let Some(canvas) = status_canvas() {
        let _ = canvas.remove_attribute("data-history");
    }
}
#[cfg(not(target_arch = "wasm32"))]
fn clear_status() {}
#[cfg(not(target_arch = "wasm32"))]
fn publish_status(_: &Studio) {}
#[cfg(target_arch = "wasm32")]
fn publish_status(s: &Studio) {
    let Some(canvas) = status_canvas() else {
        return;
    };
    if canvas.has_attribute("data-history-targets") {
        let _ = canvas.remove_attribute("data-history-targets");
    }
    let sc = s.scene.as_deref();
    let active = s.active_frame();
    let mut state = serde_json::json!({
        "displayed":s.pos.cursor,"target":s.playback.target(),"frames":s.displayed,"saves":s.timeline.as_ref().map(|v|v.saves.len()),
        "a":sc.and_then(|v|v.a.as_ref().map(|f|f.sesno())),"b":sc.map(|v|v.b.sesno()),
        "tree":active.map(|f|f.sesno()),"side":s.view.side.label(),
        "selection":s.view.selected.map(|v|v.to_string()),"properties":s.props.as_ref().map(|p|p.sesno),
        "confirm":s.confirm,"summary":s.summary.is_some(),"loading":s.playback.loading(),"playing":s.playback.playing(),
        "error":s.error.is_some(),"cancelled":s.canceled,"reads":s.queries,"reused":s.reuse,
        "split":s.view.split,"layerCount":sc.map_or(0,|v|if v.a.is_some(){2}else{1}),
    });
    let movie = serde_json::json!({
        "units":active.map(|f|f.units.len()),"nodes":active.map(|f|f.tree.total),
        "readProgress":s.read_progress,"previous":active.and_then(|f|f.tree.previous),
        "focusPosition":s.view.status.position,"focusStart":s.view.status.start,
        "meshCount":s.view.progress.1,"staged":s.playback.preparing(),
        "owner":s.view.status.groups.get(s.presentation.group).and_then(|g|g.owner).map(|(a,b)|[a.to_string(),b.to_string()]),
        "range":s.pos.range,"windowCount":s.saves().len(),"rangePicker":s.range_picker.is_some(),
        "root":s.pos.root,"records":s.tab == Tab::Saves,
        "growth":s.presentation.enabled,"phase":s.phase().key(),"phaseProgress":s.view.status.progress,
        "visibleParts":s.view.status.visible,"totalParts":s.view.status.total,"spots":s.view.status.groups.len(),
        "retained":s.view.status.retained,"moved":s.view.status.moved,"faded":s.view.status.faded,
        "spot":s.view.status.groups.get(s.presentation.group).map(|g|g.focus.to_string()),"changeKind":s.view.status.groups.get(s.presentation.group).map(|g|g.kind.as_str()),
        "marker":s.view.status.center,"seed":s.view.status.seed.map(|id|id.to_string()),"deltaReady":s.delta.is_some(),
        "speed":speed(s.pos.speed),"loop":s.presentation.looped,"detail":s.view.status.detail,"full":s.presentation.full
    });
    if let (Some(state), serde_json::Value::Object(movie)) = (state.as_object_mut(), movie) {
        state.extend(movie);
    }
    state["inline"] = serde_json::json!({
        "active":true,"bounds":s.inline.bounds,"matched":s.inline.matched,"changes":active.map(|f|f.tree.changes.len()),
        "save":active.map(|f|f.sesno()),"follow":!s.inline.detached,
        "ghost":s.view.ghost_count,"previousGeometry":s.view.outline.ready().map(|o|o.key().2),
        "ghostFailed":matches!(s.view.outline,OutlineState::MissingGeometry|OutlineState::NeedsConfirmation|OutlineState::Unavailable),"projection":s.view.orthographic,"camera":s.view.camera_rot,
        "highlight":!s.view.hide_changes,"detail":s.delta.as_ref().map(|(id,_)|id.to_string()),
        "buttons":s.tab==Tab::Changes,"detailFailed":s.detail_error.is_some()
    });
    let state = state.to_string();
    if canvas.get_attribute("data-history").as_deref() != Some(state.as_str()) {
        let _ = canvas.set_attribute("data-history", &state);
    }
}
fn next_save(s: &Studio, wrap: bool) -> Option<u32> {
    let saves = s.saves();
    saves
        .iter()
        .find(|v| s.pos.cursor.is_none_or(|n| v.sesno > n))
        .or_else(|| if wrap { saves.first() } else { None })
        .map(|v| v.sesno)
}
fn sync_pins(s: &mut Studio) {
    s.manual = [s.pos.a, s.pos.b].map(|v| v.map(|n| n.to_string()).unwrap_or_default());
}
fn ms_since(t: Instant) -> u64 {
    t.elapsed().as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bridge() -> (Bridge, std::sync::mpsc::Receiver<Req>) {
        let (req, rx) = std::sync::mpsc::channel();
        let (evt_tx, evt) = std::sync::mpsc::channel();
        (
            Bridge {
                req,
                evt,
                evt_tx,
                scene_stop: Default::default(),
            },
            rx,
        )
    }
    fn request(rx: &std::sync::mpsc::Receiver<Req>) -> Box<Job> {
        let Req::History(job) = rx.try_recv().unwrap() else {
            panic!("unexpected request")
        };
        job
    }
    fn timeline(id: Id) -> Timeline {
        Timeline {
            root: id,
            db: 8000,
            noun: "SITE".into(),
            unit: None,
            scope: Scope::Subtree,
            saves: [10, 15, 221, 222]
                .map(|sesno| Save {
                    sesno,
                    ..Default::default()
                })
                .into(),
            warnings: vec![],
        }
    }
    fn setup() -> (History, Bridge, std::sync::mpsc::Receiver<Req>) {
        let (bridge, rx) = bridge();
        let mut host = History::default();
        host.connected(
            Client {
                archive: None,
                base: "http://127.0.0.1".into(),
                project: "site".into(),
                mdb: "/ALL".into(),
                namespace: "0".into(),
            },
            true,
            &bridge,
        );
        (host, bridge, rx)
    }
    #[test]
    fn failed_scene_can_only_be_retried_once_and_stale_receipts_never_commit() {
        let frame = frame_with_save(Id(1), 645, 1);
        let mut transfer = SceneTransfer::default();
        let mut playback = PlaybackState::default();
        transfer.begin(Arc::new(Scene::new(10, None, frame.clone())), &mut playback);
        assert!(!transfer.fail(9));
        assert!(transfer.acknowledge(&mut playback, Some(9)).is_none());
        assert!(transfer.fail(10));
        assert!(transfer.acknowledge(&mut playback, Some(10)).is_none());
        assert_eq!(transfer.retry().unwrap().b.sesno(), 645);
        assert!(transfer.retry().is_none());
        transfer.begin(Arc::new(Scene::new(11, None, frame)), &mut playback);
        assert!(transfer.acknowledge(&mut playback, Some(10)).is_none());
        assert_eq!(transfer.acknowledge(&mut playback, Some(11)).unwrap().0.id, 11);
        assert!(transfer.acknowledge(&mut playback, Some(11)).is_none());
    }

    #[test]
    fn out_of_order_reads_do_not_overwrite_the_new_selection_or_reopen_a_closed_tool() {
        let (mut h, b, rx) = setup();
        let first = Id::parse("24384_22399").unwrap();
        let other = Id::parse("24384_22401").unwrap();
        h.launch(first, None, true, &b);
        let old = request(&rx);
        h.launch(other, None, true, &b);
        let current = request(&rx);
        h.receive(
            old.token,
            Ok(Box::new(Reply::Timeline(timeline(first)))),
            &b,
        );
        assert!(h.studio.as_ref().unwrap().timeline.is_none());
        h.receive(
            current.token,
            Ok(Box::new(Reply::Timeline(timeline(other)))),
            &b,
        );
        let seek = request(&rx);
        h.seek(222, false, &b);
        let new = request(&rx);
        h.receive(seek.token, Err(anyhow::anyhow!("obsolete")), &b);
        assert_eq!(h.studio.as_ref().unwrap().playback.target(), Some(222));
        assert!(h.studio.as_ref().unwrap().error.is_none());
        h.close();
        h.receive(new.token, Err(anyhow::anyhow!("obsolete")), &b);
        assert!(h.studio.is_none() && h.transfer.pending().is_none() && h.pending.is_empty());
    }

    #[test]
    fn failed_frame_keeps_committed_view_and_retry_targets_the_requested_save() {
        let (mut h, b, rx) = setup();
        let root = Id::parse("24384_22399").unwrap();
        h.launch(root, None, true, &b);
        let t = request(&rx);
        h.receive(t.token, Ok(Box::new(Reply::Timeline(timeline(root)))), &b);
        let _ = request(&rx);
        let s = h.studio.as_mut().unwrap();
        let frame = Arc::new(Frame {
            manifest: Arc::new(Manifest {
                root,
                pin: Pin {
                    archive_sesno: None,
                    dbnum: 8000,
                    sesno: 10,
                    revision: "r".into(),
                },
                threshold: 20,
                exists: true,
                sources: Default::default(),
                units: vec![],
            }),
            tree: Arc::new(Tree::default()),
            units: Default::default(),
            scope: Scope::Subtree,
            metrics: Default::default(),
        });
        s.set_scene(Arc::new(Scene::new(91, None, frame)));
        s.pos.cursor = Some(10);
        h.seek(15, true, &b);
        let job = request(&rx);
        h.receive(job.token, Err(anyhow::anyhow!("断网")), &b);
        let s = h.studio.as_ref().unwrap();
        assert_eq!(s.pos.cursor, Some(10));
        assert_eq!(s.scene.as_ref().unwrap().id, 91);
        assert!(s.error.as_ref().unwrap().contains("断网"));
        assert!(!s.playback.playing());
        h.action(Action::Retry, &b);
        assert!(matches!(
            request(&rx).query,
            Query::Frame(Load { sesno: 15, .. })
        ));
    }

    #[test]
    fn drill_and_return_restore_the_parent_scope_speed_filter_and_selected_pair() {
        let (mut h, b, rx) = setup();
        let root = Id::parse("24384_22399").unwrap();
        h.launch(root, None, true, &b);
        let t = request(&rx);
        h.receive(t.token, Ok(Box::new(Reply::Timeline(timeline(root)))), &b);
        let _ = request(&rx);
        let s = h.studio.as_mut().unwrap();
        s.pos.cursor = Some(15);
        s.pos.speed = 2;
        s.pos.kind = "metadata".into();
        s.pos.filter = "AREA".into();
        s.pos.a = Some(10);
        s.pos.b = Some(15);
        h.action(Action::Drill(Id::parse("24384_24776").unwrap()), &b);
        let _ = request(&rx);
        h.action(Action::Back, &b);
        let parent = request(&rx);
        h.receive(
            parent.token,
            Ok(Box::new(Reply::Timeline(timeline(root)))),
            &b,
        );
        assert!(matches!(
            request(&rx).query,
            Query::Frame(Load { sesno: 15, .. })
        ));
        let s = h.studio.as_ref().unwrap();
        assert_eq!(s.pos.scope, Some(Scope::Subtree));
        assert_eq!(s.pos.speed, 2);
        assert_eq!(s.pos.kind, "metadata");
        assert_eq!(s.pos.filter, "AREA");
        assert_eq!(s.pair(), Some((10, 15)));
    }

    #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires local AMS RocksDB and its mesh folder"]
    fn windows_egui_bevy_history_live() {
        use bevy::prelude::{AssetApp, AssetPlugin, Image, Mesh, MinimalPlugins, StandardMaterial};
        use bevy_egui::EguiUserTextures;
        use plant_ui_view3d::history::Renderer;
        let base = std::env::var("PLANT_HISTORY_TEST_URL").unwrap();
        assert!(base.starts_with("http://127.0.0.1:"));
        let meshes = std::path::PathBuf::from(std::env::var_os("PLANT_MESH_DIR").unwrap());
        assert!(meshes.is_absolute() && meshes.is_dir());
        plant_ui_view3d::mesh_source::set_mesh_dir(&meshes);
        let mut native = bevy::prelude::App::new();
        native.add_plugins(MinimalPlugins);
        native.register_asset_source(
            plant_ui_view3d::mesh_source::SOURCE_NAME,
            plant_ui_view3d::mesh_source::source_builder(),
        );
        native.add_plugins(AssetPlugin::default());
        native
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_resource::<EguiUserTextures>();
        plant_ui_view3d::history::install_test_renderer(&mut native);
        let ctx = egui::Context::default();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut host = History::default();
        let (b, rx) = bridge();
        host.connected(
            Client {
                archive: crate::history_api::test_archive_pin(),
                base,
                project: "AvevaMarineSample".into(),
                mdb: "/ALL".into(),
                namespace: "0".into(),
            },
            true,
            &b,
        );
        let root = Id::parse("24384_22402").unwrap();
        host.open(
            Position {
                root: root.to_string(),
                scope: Some(Scope::Subtree),
                cursor: Some(222),
                a: Some(221),
                b: Some(222),
                replay: true,
                zoom: 1.,
                ..Default::default()
            },
            None,
            &b,
        );
        let mut step = |h: &mut History, until: fn(&Studio) -> bool| {
            let start = Instant::now();
            loop {
                if let Ok(Req::History(job)) = rx.try_recv() {
                    let result = rt.block_on(job.client.run(job.query)).map(Box::new);
                    h.receive(job.token, result, &b);
                }
                native.update();
                h.sync(&mut native.world_mut().resource_mut::<Renderer>(), &b, &ctx);
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1360., 840.),
                        )),
                        ..Default::default()
                    },
                    |ui| h.ui(ui, &b),
                );
                output.textures_delta.clear();
                let s = h.studio.as_ref().unwrap();
                assert!(
                    s.error.is_none() && s.detail_error.is_none(),
                    "{:?} {:?}",
                    s.error,
                    s.detail_error
                );
                if until(s) {
                    break;
                }
                assert!(start.elapsed().as_secs() < 180, "history did not finish");
                std::thread::sleep(Duration::from_millis(12));
            }
        };
        step(&mut host, |s| {
            s.pos.cursor == Some(222) && !s.playback.loading()
        });
        assert!(
            host.studio
                .as_ref()
                .unwrap()
                .view
                .textures
                .iter()
                .all(Option::is_some)
        );
        host.action(Action::Compare, &b);
        step(&mut host, |s| s.view.split && !s.playback.loading());
        for (side, id, at) in [
            (Side::A, root, 221),
            (Side::B, Id::parse("24384_22403").unwrap(), 222),
        ] {
            host.action(Action::Select(side, id), &b);
            step(&mut host, |s| s.props.is_some());
            let value = host.studio.as_ref().unwrap().props.as_ref().unwrap();
            assert_eq!((value.sesno, value.refno), (at, id));
            println!(
                "egui + Bevy {side:?}: {id} session {at}, attributes {}",
                value.attributes.len()
            );
        }
        host.action(Action::Return, &b);
        step(&mut host, |s| {
            s.pos.cursor == Some(222) && !s.playback.loading() && !s.view.split
        });
        host.close();
        host.sync(&mut native.world_mut().resource_mut::<Renderer>(), &b, &ctx);
        native.update();
        assert!(native.world().resource::<Renderer>().displayed.is_none());
    }

    #[test]
    fn a_late_child_page_cannot_be_merged_into_the_other_side() {
        let (mut h, b, rx) = setup();
        let root = Id::parse("24384_22399").unwrap();
        h.launch(root, None, true, &b);
        let t = request(&rx);
        h.receive(t.token, Ok(Box::new(Reply::Timeline(timeline(root)))), &b);
        let _ = request(&rx);
        let frame = |sesno| {
            Arc::new(Frame {
                manifest: Arc::new(Manifest {
                    root,
                    pin: Pin {
                        archive_sesno: None,
                        dbnum: 8000,
                        sesno,
                        revision: "rev".into(),
                    },
                    threshold: 20,
                    exists: true,
                    sources: Default::default(),
                    units: vec![],
                }),
                tree: Arc::new(Tree {
                    partial: true,
                    ..Tree::default()
                }),
                units: Default::default(),
                scope: Scope::Subtree,
                metrics: Default::default(),
            })
        };
        let a = frame(10);
        let later = frame(15);
        h.studio
            .as_mut()
            .unwrap()
            .set_scene(Arc::new(Scene::new(12, Some(a.clone()), later)));
        h.send(
            Lane::Branch,
            Query::Tree(a.manifest.clone(), Some(root)),
            &b,
        );
        let branch = request(&rx);
        let mut extra = Tree::default();
        let child = Id::parse("24384_22401").unwrap();
        extra
            .add(Node {
                refno: child,
                parent: Some(root),
                name: None,
                noun: "PIPE".into(),
                unit: None,
                source_dbnum: None,
                has_children: true,
            })
            .unwrap();
        h.receive(
            branch.token,
            Ok(Box::new(Reply::Tree(extra, Some(root)))),
            &b,
        );
        assert!(
            !h.studio
                .unwrap()
                .scene
                .unwrap()
                .b
                .tree
                .nodes
                .contains_key(&child)
        );
    }

    #[test]
    fn store_mode_has_no_history_io() {
        let (mut h, b, rx) = setup();
        let client = h.client.take().unwrap();
        h.connected(client, false, &b);
        h.launch(Id::parse("24384_22399").unwrap(), None, true, &b);
        assert!(rx.try_recv().is_err());
        assert!(h.studio.unwrap().error.unwrap().contains("服务供数"));
    }
    #[test]
    fn large_confirmation_holds_the_manifest_and_does_not_start_geometry_early() {
        let (mut h, b, rx) = setup();
        let root = Id::parse("24384_22399").unwrap();
        h.launch(root, None, true, &b);
        let t = request(&rx);
        h.receive(t.token, Ok(Box::new(Reply::Timeline(timeline(root)))), &b);
        let first = request(&rx);
        let m = Arc::new(Manifest {
            root,
            pin: Pin {
                archive_sesno: None,
                dbnum: 8000,
                sesno: 10,
                revision: "r".into(),
            },
            threshold: 20,
            exists: true,
            sources: Default::default(),
            units: vec![],
        });
        h.receive(
            first.token,
            Ok(Box::new(Reply::Confirm(m.clone(), 521))),
            &b,
        );
        assert_eq!(h.studio.as_ref().unwrap().confirm, Some(521));
        assert!(rx.try_recv().is_err());
        h.action(Action::Confirm(false), &b);
        let Query::Frame(l) = request(&rx).query else {
            panic!()
        };
        assert!(l.approved && Arc::ptr_eq(&l.prepared.unwrap(), &m));
    }

    #[test]
    fn on_demand_comparison_requests_only_changed_units_after_summary() {
        let (mut h, bridge, rx) = setup();
        let root = Id::parse("24384_46").unwrap();
        let id = Id::parse("24384_2506").unwrap();
        let mut client = h.client.clone().unwrap();
        client.archive = Some(crate::history_api::ArchivePin {
            on_demand: true,
            dbnum: 8000,
            generation: "demand-test".into(),
            revision: "rev".into(),
        });
        let pos = parse_position("unit_refno=24384_46&scope=subtree&compare_autorun=1&compare_a=221&compare_b=222").unwrap();
        h.open_archive(client, pos, &bridge);
        let job = request(&rx);
        h.receive(job.token, Ok(Box::new(Reply::Timeline(timeline(root)))), &bridge);
        let summary = request(&rx);
        assert!(matches!(summary.query, Query::Summary(_, 221, 222)));
        assert!(rx.try_recv().is_err());
        let delta = serde_json::from_value(serde_json::json!({
            "dbnum":8000,"refno":"24384/46","scope":"subtree","a":221,"b":222,
            "needs_confirm":false,"units":{"changed":1,"total":110,"complete":true},
            "groups":[{"unit_root":"24384/2506","geometry_changed":true,"rows":[],
                "rows_truncated":0,"counts":{"modified":10}},
                {"unit_root":"24384/2507","geometry_changed":false,"rows":[],
                "rows_truncated":0,"counts":{}}]
        })).unwrap();
        h.receive(summary.token, Ok(Box::new(Reply::Summary(delta))), &bridge);
        let Query::Frame(load) = request(&rx).query else { panic!("expected comparison A") };
        assert_eq!(load.sesno, 221);
        assert_eq!(load.selected, Some(vec![id]));
        assert!(rx.try_recv().is_err());
    }

    fn frame_with_save(root: Id, at: u32, total: usize) -> Arc<Frame> {
        Arc::new(Frame {
            manifest: Arc::new(Manifest {
                root,
                pin: Pin {
                    archive_sesno: None,
                    dbnum: 8000,
                    sesno: at,
                    revision: "r".into(),
                },
                exists: true,
                sources: Default::default(),
                threshold: 20,
                units: vec![],
            }),
            tree: Arc::new(Tree {
                total,
                previous: Some(at - 1),
                ..Default::default()
            }),
            units: Default::default(),
            metrics: Default::default(),
            scope: Scope::Subtree,
        })
    }

    #[test]
    fn changing_the_comparison_side_uses_only_its_tree_and_properties() {
        let (mut host, bridge, rx) = setup();
        let root = Id::parse("24384_22399").unwrap();
        let a = frame_with_save(root, 644, 2585);
        let mut b = frame_with_save(root, 645, 2575);
        let tree = Arc::make_mut(&mut Arc::make_mut(&mut b).tree);
        tree.changes.push(
            serde_json::from_value(serde_json::json!({
                "refno":"24384_22399", "noun":"SITE", "kind":"metadata",
                "name":null, "attributes":["NAME"]
            }))
            .unwrap(),
        );
        let mut s = Studio::default();
        s.set_scene(Arc::new(Scene::new(1, Some(a), b)));
        assert_eq!(s.inline.change_index.get(&root).unwrap(), "metadata");
        host.studio = Some(s);
        host.action(Action::Select(Side::B, root), &bridge);
        let stale = request(&rx);
        host.action(Action::Select(Side::A, root), &bridge);
        let a = request(&rx);
        let Query::Properties(id, pin) = a.query else {
            panic!("missing A properties")
        };
        assert_eq!((id, pin.sesno), (root, 644));
        host.receive(stale.token, Err(anyhow::anyhow!("late B")), &bridge);
        let s = host.studio.as_ref().unwrap();
        let active = s.active_frame().unwrap();
        assert_eq!(
            (active.sesno(), active.tree.total, active.tree.previous),
            (644, 2585, Some(643))
        );
        assert!(s.inline.change_index.is_empty() && s.detail_error.is_none());
        host.action(Action::Select(Side::B, root), &bridge);
        let s = host.studio.as_ref().unwrap();
        let active = s.active_frame().unwrap();
        assert_eq!(
            (active.sesno(), active.tree.total, active.tree.previous),
            (645, 2575, Some(644))
        );
        assert_eq!(s.inline.change_index.get(&root).unwrap(), "metadata");
    }

    #[test]
    fn time_navigation_and_row_click_clear_the_same_comparison() {
        let root = Id::parse("24384_46").unwrap();
        for by_time in [false, true] {
            let (mut host, bridge, rx) = setup();
            let mut s = Studio::default();
            s.timeline = Some(Arc::new(timeline(root)));
            s.pos.a = Some(221);
            s.pos.b = Some(222);
            s.pos.cursor = Some(222);
            s.view.split = true;
            s.summary = Some(serde_json::from_value(serde_json::json!({
                "dbnum":8000, "refno":"24384_46","a":221,"b":222,"scope":"subtree",
                "groups":[],"needs_confirm":false,"units":{"total":1,"changed":0,"complete":true}
            })).unwrap());
            s.set_scene(Arc::new(Scene::new(
                2,
                Some(frame_with_save(root, 221, 2)),
                frame_with_save(root, 222, 3),
            )));
            host.studio = Some(s);
            if by_time {
                host.action(Action::Resolve("2026-08-01T00:00:00Z".into()), &bridge);
                let time = request(&rx);
                host.receive(time.token, Ok(Box::new(Reply::Time(15))), &bridge);
            } else {
                host.action(Action::Seek(15), &bridge);
            }
            let frame = request(&rx);
            assert!(matches!(frame.query, Query::Frame(Load { sesno: 15, .. })));
            let s = host.studio.as_ref().unwrap();
            assert_eq!(s.pair(), Some((221, 222)));
            assert!(s.pos.replay && s.summary.is_none());
            host.receive(frame.token, Err(anyhow::anyhow!("retry")), &bridge);
            let s = host.studio.as_ref().unwrap();
            assert_eq!(s.pos.cursor, Some(222));
            assert_eq!(s.scene.as_ref().unwrap().id, 2);
            host.action(Action::Retry, &bridge);
            assert!(matches!(
                request(&rx).query,
                Query::Frame(Load { sesno: 15, .. })
            ));
        }
    }

    #[test]
    fn subtree_from_only_self_keeps_the_same_save() {
        let (mut host, bridge, rx) = setup();
        let root = Id::parse("24384_46").unwrap();
        let mut s = Studio::default();
        s.pos.root = root.to_string();
        s.pos.scope = Some(Scope::Own);
        s.pos.replay = true;
        s.pos.cursor = Some(221);
        s.timeline = Some(Arc::new(timeline(root)));
        s.set_scene(Arc::new(Scene::new(1, None, frame_with_save(root, 221, 1))));
        host.studio = Some(s);
        host.action(
            Action::Open(root.to_string(), Some(Scope::Subtree), true),
            &bridge,
        );
        let job = request(&rx);
        assert!(matches!(
            job.query,
            Query::Timeline(_, Some(8000), Some(Scope::Subtree))
        ));
        host.receive(
            job.token,
            Ok(Box::new(Reply::Timeline(timeline(root)))),
            &bridge,
        );
        assert!(matches!(
            request(&rx).query,
            Query::Frame(Load { sesno: 221, .. })
        ));
    }

    #[test]
    fn archive_links_retain_the_selected_generation_and_never_include_service_details() {
        let p = parse_position("unit_refno=24384_22399&scope=subtree&cursor=727&playback=1").unwrap();
        let pin = crate::history_api::ArchivePin {
            on_demand: false,
            dbnum: 8000, generation: "previous/branch +1".into(), revision: "internal".into()
        };
        let saved = share_link(&p,false,Some(&pin));
        assert!(saved.contains("history_source=archive"));
        assert!(saved.contains("generation=previous%2Fbranch+%2B1"));
        assert!(saved.contains("dbnum=8000"));
        assert!(!saved.contains("internal"));
        assert!(!share_link(&p,false,None).contains("archive"));
    }

    #[test]
    fn links_restore_only_history_fields_and_keep_live_service_private() {
        let p=parse_position("?unit_refno=24384%2F22402&scope=subtree&cursor=221&compare_a=221&compare_b=222&playback=1&gm_backend=foreign&token=private").unwrap();
        assert_eq!(p.cursor, Some(221));
        assert_eq!(p.root, "24384_22402");
        let shared = share(&p, false);
        assert!(!shared.contains("foreign"));
        assert!(!shared.contains("private"));
        assert!(shared.contains("scope=subtree"));
        assert!(shared.contains("playback=1"));
        assert!(!share(&p, true).contains("cursor"));
        assert!(parse_position("unit_refno=24384_22402&scope=oops&cursor=12").is_none());
    }
    #[test]
    fn missing_removal_geometry_has_identical_feedback_on_cache_hit_and_read() {
        let root = Id::parse("24384_22399").unwrap();
        let id = Id::parse("24384_26496").unwrap();
        let make = |at: u32| {
            let mut tree = Tree::default();
            if at == 645 {
                tree.previous = Some(644);
                tree.changes.push(Change {
                    refno: id,
                    name: None,
                    noun: "BRAN".into(),
                    kind: "deleted".into(),
                    before_owner: Some(root),
                    after_owner: None,
                    source_dbnum: None,
                    attributes: vec![],
                });
            }
            Frame {
                scope: Scope::Subtree,
                units: Default::default(),
                tree: Arc::new(tree),
                metrics: Default::default(),
                manifest: Arc::new(Manifest {
                    root,
                    pin: Pin {
                        archive_sesno: None,
                        dbnum: 8000,
                        sesno: at,
                        revision: "sample".into(),
                    },
                    exists: true,
                    units: vec![],
                    sources: Default::default(),
                    threshold: 20,
                }),
            }
        };
        for cached in [false, true] {
            let (mut host, bridge, rx) = setup();
            let mut studio = Studio::default();
            studio.pos.cursor = Some(645);
            studio.timeline = Some(Arc::new(timeline(root)));
            studio.set_scene(Arc::new(Scene::new(42, None, Arc::new(make(645)))));
            host.studio = Some(studio);
            if cached {
                host.adjacent = Some(Arc::new(make(644)));
            }
            host.action(Action::Select(Side::B, id), &bridge);
            let mut previous_reads = 0;
            while let Ok(Req::History(job)) = rx.try_recv() {
                if let Query::Frame(load) = job.query {
                    previous_reads += 1;
                    assert_eq!(load.sesno, 644);
                    host.receive(job.token, Ok(Box::new(Reply::Frame(make(644)))), &bridge);
                }
            }
            let s = host.studio.as_ref().unwrap();
            assert_eq!(previous_reads, usize::from(!cached));
            assert!(
                matches!(s.view.outline, OutlineState::MissingGeometry),
                "missing no-geometry feedback, cached={cached}"
            );
            assert!(s.view.outline.ready().is_none());
            assert_eq!(s.pos.cursor, Some(645));
        }
    }

    #[test]
    fn stepping_does_not_replace_the_database_previous_save_with_a_visible_tick() {
        let mut s = Studio::default();
        s.timeline = Some(Arc::new(Timeline {
            root: Id(1),
            noun: "SITE".into(),
            scope: Scope::Subtree,
            db: 8000,
            unit: None,
            warnings: vec![],
            saves: [643, 645]
                .map(|sesno| Save {
                    sesno,
                    ..Default::default()
                })
                .into(),
        }));
        s.pos.cursor = Some(643);
        assert_eq!(next_save(&s, false), Some(645));
        s.pos.cursor = Some(645);
        assert_eq!(next_save(&s, false), None);
        assert_eq!(next_save(&s, true), Some(643));
    }

    #[test]
    fn arriving_movie_delta_gets_a_visible_hold_even_when_one_ui_tick_exceeds_the_interval() {
        let (mut h, bridge, rx) = setup();
        let id = Id::parse("24384_24776").unwrap();
        let mut s = Studio::default();
        s.presentation.enabled = true;
        s.playback.hold(Instant::now() - Duration::from_secs(2));
        s.view.status.groups = vec![Spot {
            unit: id,
            focus: id,
            title: "EQUI".into(),
            kind: "metadata".into(),
            changes: 1,
            nodes: vec![id],
            owner: None,
        }]
        .into();
        s.playback.resume(Instant::now());
        s.pos.cursor = Some(15);
        s.pos.speed = 4;
        h.studio = Some(s);
        h.send(
            Lane::Details,
            Query::Diff(
                id,
                Pin {
                    archive_sesno: None,
                    dbnum: 8000,
                    sesno: 15,
                    revision: "r".into(),
                },
                14,
                None,
            ),
            &bridge,
        );
        let job = request(&rx);
        h.receive(
            job.token,
            Ok(Box::new(Reply::Diff(id, Delta::default()))),
            &bridge,
        );
        let s = h.studio.as_mut().unwrap();
        assert!(s.delta.is_some() && !s.busy_detail);
        let now = Instant::now() + Duration::from_secs(2);
        assert!(!s.playback.tick(now, s.pos.speed, true));
        assert!(
            !s.playback
                .tick(now + Duration::from_millis(120), s.pos.speed, true)
        );
        assert!(
            s.playback
                .tick(now + Duration::from_millis(126), s.pos.speed, true)
        );
    }

    #[test]
    fn dragging_to_a_paused_in_flight_target_promotes_the_read_without_another_fetch() {
        let (mut h, bridge, rx) = setup();
        let id = Id::parse("24384_22399").unwrap();
        h.start_movie(id, Some(8000), &bridge);
        let query = request(&rx);
        h.receive(
            query.token,
            Ok(Box::new(Reply::Timeline(timeline(id)))),
            &bridge,
        );
        let _initial = request(&rx);
        h.studio.as_mut().unwrap().playback.omit_intro();
        h.seek(15, true, &bridge);
        let pending = request(&rx);
        h.action(Action::Stop, &bridge);
        h.action(Action::Seek(15), &bridge);
        assert_eq!(h.pending[&Lane::Main].token, pending.token);
        assert!(rx.try_recv().is_err());
        let s = h.studio.as_ref().unwrap();
        assert!(!s.playback.playing() && s.playback.loading() && s.playback.exact());
        assert_eq!(s.playback.target(), Some(15));
    }

    #[test]
    fn returning_to_records_keeps_the_window_and_cancels_uncommitted_reads() {
        let (mut h, b, rx) = setup();
        let root = Id::parse("24384_22399").unwrap();
        h.open(
            Position {
                root: root.to_string(),
                scope: Some(Scope::Subtree),
                growth: true,
                replay: true,
                range: Some((15, 221)),
                ..Default::default()
            },
            Some(8000),
            &b,
        );
        let job = request(&rx);
        h.receive(job.token, Ok(Box::new(Reply::Timeline(timeline(root)))), &b);
        let abandoned = request(&rx);
        h.action(Action::Records, &b);
        h.receive(abandoned.token, Err(anyhow::anyhow!("old read")), &b);
        let s = h.studio.as_ref().unwrap();
        assert!(
            !s.playback.loading()
                && !s.playback.playing()
                && s.error.is_none()
                && !s.presentation.enabled
        );
        assert_eq!(s.tab, Tab::Saves);
        assert_eq!(s.matched().len(), 2);
        assert_eq!(s.pos.range, Some((15, 221)));
        assert!(h.pending.is_empty());
    }

    #[test]
    fn version_range_pins_first_and_last_without_changing_the_source_history() {
        let (mut h, b, rx) = setup();
        let id = Id::parse("24384_22399").unwrap();
        h.start_movie(id, Some(8000), &b);
        let t = request(&rx);
        h.receive(t.token, Ok(Box::new(Reply::Timeline(timeline(id)))), &b);
        let initial = request(&rx);
        h.action(Action::ApplyRange(Some((15, 221))), &b);
        let first = request(&rx);
        assert!(matches!(first.query, Query::Frame(Load { sesno: 15, .. })));
        let s = h.studio.as_mut().unwrap();
        assert_eq!(
            s.saves().iter().map(|r| r.sesno).collect::<Vec<_>>(),
            [15, 221]
        );
        assert_eq!(s.timeline.as_ref().unwrap().saves.len(), 4);
        assert!(!s.playback.intro() && s.playback.playing());
        assert_eq!(s.pair(), Some((15, 221)));
        s.pos.cursor = Some(15);
        assert_eq!(next_save(s, false), Some(221));
        s.pos.cursor = Some(221);
        assert_eq!(next_save(s, false), None);
        assert_eq!(next_save(s, true), Some(15));
        h.receive(initial.token, Err(anyhow::anyhow!("stale")), &b);
        assert!(h.studio.as_ref().unwrap().error.is_none());
        h.action(Action::ApplyRange(None), &b);
        assert!(matches!(
            request(&rx).query,
            Query::Frame(Load { sesno: 10, .. })
        ));
        let s = h.studio.as_ref().unwrap();
        assert!(s.playback.intro() && s.pos.range.is_none());
        assert_eq!(s.saves().len(), 4);
    }

    #[test]
    fn sharing_and_resuming_single_save_windows_respects_both_endpoints() {
        let pos = parse_position(
            "?unit_refno=24384_22399&scope=subtree&growth=1&from_save=15&to_save=15&speed=2",
        )
        .unwrap();
        assert_eq!(pos.range, Some((15, 15)));
        assert!(share(&pos, false).contains("from_save=15&to_save=15"));
        assert!(parse_position("?unit_refno=24384_22399&growth=1&from_save=10").is_none());
        assert!(
            parse_position("?unit_refno=24384_22399&growth=1&from_save=20&to_save=10").is_none()
        );
        let (mut h, b, rx) = setup();
        h.open(pos, Some(8000), &b);
        let t = request(&rx);
        h.receive(
            t.token,
            Ok(Box::new(Reply::Timeline(timeline(
                Id::parse("24384_22399").unwrap(),
            )))),
            &b,
        );
        assert!(matches!(
            request(&rx).query,
            Query::Frame(Load { sesno: 15, .. })
        ));
        let s = h.studio.as_ref().unwrap();
        assert_eq!(s.saves().len(), 1);
        assert!(!s.playback.intro());
        assert_eq!(s.pair(), None);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn empty_saved_range_never_loads_an_unrequested_snapshot() {
        let (mut h, b, rx) = setup();
        let id = Id::parse("24384_22399").unwrap();
        h.open(
            Position {
                root: id.to_string(),
                range: Some((16, 20)),
                scope: Some(Scope::Subtree),
                growth: true,
                replay: true,
                ..Default::default()
            },
            Some(8000),
            &b,
        );
        let t = request(&rx);
        h.receive(t.token, Ok(Box::new(Reply::Timeline(timeline(id)))), &b);
        let s = h.studio.as_ref().unwrap();
        assert!(s.saves().is_empty() && !s.playback.playing() && !s.playback.loading());
        assert!(rx.try_recv().is_err());
        h.action(Action::ApplyRange(None), &b);
        assert!(matches!(
            request(&rx).query,
            Query::Frame(Load { sesno: 10, .. })
        ));
    }

    #[test]
    fn growth_link_and_replay_start_do_not_count_the_preview_as_a_save() {
        let pos =
            parse_position("?growth=1&unit_refno=24384_22399&scope=subtree&cursor=15&speed=8")
                .unwrap();
        assert!(pos.growth && pos.replay);
        assert_eq!(pos.speed, 4);
        assert_eq!(pos.cursor, None);
        let (mut h, b, rx) = setup();
        let root = Id::parse("24384_22399").unwrap();
        h.open(pos, Some(8000), &b);
        let query = request(&rx);
        h.receive(
            query.token,
            Ok(Box::new(Reply::Timeline(timeline(root)))),
            &b,
        );
        let req = request(&rx);
        assert!(matches!(req.query, Query::Frame(Load { sesno: 10, .. })));
        let s = h.studio.as_mut().unwrap();
        s.pos.filter = "unknown".into();
        s.pos.kind = "deleted".into();
        assert!(s.playback.playing() && s.playback.intro());
        assert_eq!(next_save(s, false), Some(10));
        assert_eq!(s.displayed, 0);
        assert_eq!(s.pos.cursor, None);
        h.action(Action::Stop, &b);
        assert!(!h.studio.as_ref().unwrap().playback.playing());
        h.action(Action::Play, &b);
        assert!(h.studio.as_ref().unwrap().playback.playing());
        h.action(Action::Seek(221), &b);
        let next = request(&rx);
        assert!(matches!(next.query, Query::Frame(Load { sesno: 221, .. })));
        let s = h.studio.as_ref().unwrap();
        assert!(!s.playback.intro() && !s.playback.playing());
        h.receive(req.token, Err(anyhow::anyhow!("stale")), &b);
        assert!(h.studio.as_ref().unwrap().error.is_none());
        h.close();
        assert!(h.pending.is_empty());
    }

    #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires the isolated AMS design database, history service and local meshes"]
    fn windows_growth_live() {
        verify_windows_growth(false);
    }

    #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
    #[test]
    #[ignore = "requires the isolated AMS database and history meshes"]
    fn windows_growth_range_live() {
        verify_windows_growth(true);
    }

    #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
    fn verify_windows_growth(ranged: bool) {
        use bevy::prelude::{AssetApp, AssetPlugin, Image, Mesh, MinimalPlugins, StandardMaterial};
        use bevy_egui::EguiUserTextures;
        use plant_ui_view3d::history::Renderer;
        let base = std::env::var("PLANT_HISTORY_TEST_URL").unwrap();
        assert!(base.starts_with("http://127.0.0.1:"));
        let path = std::path::PathBuf::from(std::env::var_os("PLANT_MESH_DIR").unwrap());
        assert!(path.is_absolute() && path.is_dir());
        plant_ui_view3d::mesh_source::set_mesh_dir(&path);
        let mut native = bevy::prelude::App::new();
        native.add_plugins(MinimalPlugins);
        native.register_asset_source(
            plant_ui_view3d::mesh_source::SOURCE_NAME,
            plant_ui_view3d::mesh_source::source_builder(),
        );
        native
            .add_plugins(AssetPlugin::default())
            .init_asset::<Mesh>()
            .init_asset::<Image>()
            .init_asset::<StandardMaterial>()
            .init_resource::<EguiUserTextures>();
        plant_ui_view3d::history::install_test_renderer(&mut native);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = egui::Context::default();
        let mut host = History::default();
        let (bridge, rx) = bridge();
        host.connected(
            Client {
                archive: crate::history_api::test_archive_pin(),
                base,
                project: "AvevaMarineSample".into(),
                mdb: "/ALL".into(),
                namespace: "0".into(),
            },
            true,
            &bridge,
        );
        let full = std::env::var_os("PLANT_HISTORY_FULL").is_some();
        let root = Id::parse(if full || ranged {
            "24384_22399"
        } else {
            "24384_22402"
        })
        .unwrap();
        if ranged {
            host.open(
                Position {
                    root: root.to_string(),
                    scope: Some(Scope::Subtree),
                    replay: true,
                    growth: true,
                    range: Some((626, 630)),
                    zoom: 1.,
                    ..Default::default()
                },
                Some(8000),
                &bridge,
            );
        } else {
            host.start_movie(root, Some(8000), &bridge);
        }
        host.studio.as_mut().unwrap().pos.speed = 4;
        let mut actual = vec![];
        let mut empty = false;
        let mut partial = false;
        let mut paused = false;
        let mut resumed = false;
        let mut last = Instant::now();
        let mut details = 0;
        let mut memberships = 0;
        let mut moved = 0;
        let mut n = 0;
        let mut transport = false;
        loop {
            if let Ok(Req::History(job)) = rx.try_recv() {
                let answer = rt.block_on(job.client.run(job.query)).map(Box::new);
                host.receive(job.token, answer, &bridge);
            }
            native.update();
            host.sync(
                &mut native.world_mut().resource_mut::<Renderer>(),
                &bridge,
                &ctx,
            );
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1360., 840.),
                    )),
                    ..Default::default()
                },
                |ui| host.ui(ui, &bridge),
            );
            output.textures_delta.clear();
            let s = host.studio.as_ref().unwrap();
            assert!(s.error.is_none(), "{:?}", s.error);
            if s.confirm.is_some() {
                host.action(Action::Confirm(false), &bridge);
                continue;
            }
            let status = &s.view.status;
            if s.phase() == Phase::Empty {
                assert_eq!(s.displayed, 0);
                assert_eq!(status.visible, 0);
                empty = true
            }
            if s.phase() == Phase::Reveal {
                assert_eq!(s.displayed, 0);
                assert!(s.pos.cursor.is_none());
                partial |= status.visible > 0 && status.visible < status.total;
                if !paused && status.progress > 0.2 {
                    host.action(Action::Stop, &bridge);
                    paused = true;
                    continue;
                }
                if paused && !resumed {
                    n += 1;
                    if n == 2 {
                        transport = !s.playback.playing();
                    }
                    if n > 5 {
                        host.action(Action::Play, &bridge);
                        resumed = true;
                        continue;
                    }
                }
            }
            if s.displayed > actual.len() {
                assert_eq!(s.displayed, actual.len() + 1);
                let at = s.pos.cursor.unwrap();
                let frame = &s.scene.as_ref().unwrap().b;
                assert_eq!(frame.sesno(), at);
                assert_eq!(status.visible, frame.objects().count());
                assert_eq!(frame.manifest.units.len(), frame.units.len());
                memberships += frame.units.len();
                println!(
                    "saved,{},{},{},{},{},{},{},{},{},{}",
                    actual.len() + 1,
                    at,
                    frame.units.len(),
                    status.visible,
                    frame.tree.total,
                    frame.metrics.requests,
                    status.retained,
                    status.moved,
                    status.faded,
                    status.detail
                );
                assert_eq!(s.saves()[actual.len()].sesno, at);
                assert_eq!(
                    native.world().resource::<Renderer>().displayed,
                    Some(s.scene.as_ref().unwrap().id)
                );
                if status.detail {
                    details += 1;
                }
                moved += status.moved;
                actual.push(at);
                last = Instant::now();
                if actual.len() % 25 == 0 || actual.len() < 6 {
                    println!(
                        "frame {} save {at} objects {} retained {} detail {}",
                        actual.len(),
                        status.visible,
                        status.retained,
                        status.detail
                    )
                }
            }
            assert!(
                last.elapsed().as_secs() < 180,
                "playback stalled at {:?}",
                s.pos.cursor
            );
            if s.playback.ended() {
                assert_eq!(actual.len(), s.saves().len());
                if ranged {
                    assert_eq!(actual, [626, 628, 630]);
                    assert_eq!(s.timeline.as_ref().unwrap().saves.len(), 499);
                    assert!(!empty && !partial);
                    assert!(!host.pending.contains_key(&Lane::Prefetch));
                } else if full {
                    assert_eq!(actual.len(), 499);
                    assert!(partial);
                    assert_eq!(s.queries, 1985);
                    assert_eq!(memberships, 261799);
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(13));
        }
        println!(
            "finished {} saves, {} details, {} interpolated, pause={transport}",
            actual.len(),
            details,
            moved
        );
        if ranged {
            assert!(details > 0 && moved > 0);
            let old = host.studio.as_ref().unwrap().queries;
            host.action(Action::Records, &bridge);
            assert_eq!(host.studio.as_ref().unwrap().pos.cursor, Some(630));
            assert_eq!(host.studio.as_ref().unwrap().queries, old);
            assert_eq!(host.studio.as_ref().unwrap().matched().len(), 3);
        } else {
            assert!(empty && paused && resumed && transport && details > 0);
        }
        host.close();
        host.sync(
            &mut native.world_mut().resource_mut::<Renderer>(),
            &bridge,
            &ctx,
        );
        native.update();
        assert!(native.world().resource::<Renderer>().displayed.is_none());
    }
}
