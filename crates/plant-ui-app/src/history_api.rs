//! Read-only /api/v1 history adapter. No model generation or live record fallback.
use crate::model_update_api::urlencode;
use anyhow::{Context, Result, bail, ensure};
use futures::{StreamExt, TryStreamExt, stream};
use plant_ui::history::*;
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use web_time::Instant;

pub const HISTORY_MAX: usize = 200_000;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivePin {
    pub on_demand: bool,
    pub dbnum: u32,
    pub generation: String,
    pub revision: String,
}

#[derive(Debug, Clone)]
pub struct Client {
    pub archive: Option<ArchivePin>,
    pub base: String,
    pub project: String,
    pub mdb: String,
    pub namespace: String,
}
#[derive(Debug, Clone)]
pub struct Target {
    pub anchors: Arc<BTreeMap<u32, u32>>,
    pub root: Id,
    pub db: u32,
    pub scope: Scope,
}
impl From<&Timeline> for Target {
    fn from(t: &Timeline) -> Self {
        Self {
            anchors: Arc::new(t.saves.iter().filter_map(|r|
                r.archive_sesno.map(|at| (r.sesno, at))).collect()),
            root: t.root,
            db: t.db,
            scope: t.scope,
        }
    }
}
impl Target {
    fn anchor(&self, at: u32) -> Option<u32> {
        self.anchors.get(&at).copied()
    }
    fn append_anchors(&self, path: &mut String, params: &[(&str, u32)]) {
        for (name, session) in params {
            if let Some(at) = self.anchor(*session) {
                path.push_str(&format!("&{name}={at}"));
            }
        }
    }
}
/// A fresh counter per frame request, shared only with that request's host lane.
/// Late completions cannot advance a newer request's progress.
#[derive(Debug, Default)]
pub struct ReadProgress {
    total: AtomicUsize,
    ready: AtomicUsize,
}
impl ReadProgress {
    pub fn snapshot(&self) -> (usize, usize) {
        let ready = self.ready.load(Ordering::Acquire);
        let total = self.total.load(Ordering::Acquire);
        (ready.min(total), total)
    }
    fn publish(&self, ready: usize, total: usize) {
        self.total.store(total, Ordering::Release);
        self.ready.store(ready, Ordering::Release);
    }
}
#[derive(Clone, Debug)]
pub struct Load {
    pub progress: Arc<ReadProgress>,
    pub target: Target,
    pub sesno: u32,
    pub base: Option<Arc<Frame>>,
    pub selected: Option<Vec<Id>>,
    pub revision: Option<String>,
    pub approved: bool,
    pub prefetch: bool,
    pub prepared: Option<Arc<Manifest>>,
}
#[derive(Clone, Debug)]
pub enum Query {
    Timeline(Id, Option<u32>, Option<Scope>),
    Frame(Load),
    Summary(Target, u32, u32),
    Properties(Id, Pin),
    Diff(Id, Pin, u32, Option<u32>),
    Time(Target, String),
    Tree(Arc<Manifest>, Option<Id>),
}
#[derive(Debug)]
pub enum Reply {
    Timeline(Timeline),
    Frame(Frame),
    Summary(Summary),
    Properties(Properties),
    Diff(Id, Delta),
    Time(u32),
    Tree(Tree, Option<Id>),
    Confirm(Arc<Manifest>, usize),
}
pub struct Job {
    pub token: u64,
    pub client: Client,
    pub query: Query,
    pub cancel: futures::future::AbortRegistration,
}
#[derive(Deserialize)]
struct VersionPage {
    dbnum: u32,
    refno: Id,
    noun: String,
    unit_root: Option<Id>,
    scope: Option<String>,
    file_latest_sesno: u32,
    truncated: bool,
    #[serde(default, alias = "entries")]
    versions: Vec<Save>,
    #[serde(default)]
    warnings: Vec<String>,
}
#[derive(Deserialize)]
struct ManifestPage {
    scope: Option<String>,
    dbnum: u32,
    refno: Id,
    sesno: u32,
    base_sesno: Option<u32>,
    revision: String,
    #[serde(default)]
    sources: Sources,
    exists: bool,
    complete: bool,
    total: usize,
    next_offset: Option<usize>,
    units: Vec<Member>,
    confirm_threshold: usize,
}
#[derive(Deserialize)]
struct HistoricalPanel {
    panel: Id,
    room: Id,
}

#[derive(Deserialize)]
struct TreePage {
    // Optional, version-scoped extension. Older servers omit this completely.
    #[serde(default)]
    room_panels: Vec<HistoricalPanel>,
    scope: Option<String>,
    dbnum: u32,
    refno: Id,
    sesno: u32,
    previous: Option<u32>,
    archive_previous: Option<u32>,
    revision: String,
    nodes: Vec<Node>,
    changes: Vec<Change>,
    offset: Option<usize>,
    total: Option<usize>,
    total_changes: Option<usize>,
    next_offset: Option<usize>,
    parent_refno: Option<Id>,
    #[serde(default)]
    sources: Sources,
    #[serde(default)]
    previous_sources: Sources,
}
#[derive(Deserialize)]
struct Geometry {
    dbnum: u32,
    sesno: u32,
    unit_refno: Id,
    #[serde(rename = "geometryKey")]
    key: String,
    instances: Vec<Row>,
    tubes: Vec<Row>,
    #[serde(default)]
    stats: serde_json::Value,
}
#[derive(Deserialize)]
struct Row {
    source_refno: Option<Id>,
    container_refno: Option<Id>,
    mesh_id: String,
    world_transform: Transform,
    local_transform: Option<Transform>,
    world_bounds: Option<Bounds>,
    #[serde(default)]
    anc: Vec<u64>,
    #[serde(default)]
    booled: bool,
    #[serde(default)]
    invalid: bool,
}
#[derive(Deserialize)]
struct Bounds {
    mins: [f32; 3],
    maxs: [f32; 3],
}
#[derive(Deserialize)]
struct Transform {
    translation: [f32; 3],
    rotation: [f32; 4],
    scale: [f32; 3],
}
impl Transform {
    fn matrix(&self) -> Result<[f32; 16]> {
        let rotation = glam::Quat::from_array(self.rotation);
        ensure!(
            rotation.is_finite() && rotation.length_squared() > 0.0001,
            "历史几何旋转无效"
        );
        let matrix = glam::Mat4::from_scale_rotation_translation(
            self.scale.into(),
            rotation.normalize(),
            self.translation.into(),
        );
        ensure!(matrix.is_finite(), "历史几何变换无效");
        Ok(matrix.to_cols_array())
    }
}
impl Geometry {
    fn decode(self, pin: &Pin, unit: Id) -> Result<Unit> {
        ensure!(
            self.dbnum == pin.dbnum
                && self.sesno == pin.sesno
                && self.unit_refno == unit
                && !self.key.is_empty(),
            "历史几何身份不匹配"
        );
        ensure!(
            self.stats
                .get("failed")
                .and_then(|n| n.as_u64())
                .unwrap_or_default()
                == 0,
            "历史单元 {unit} 有几何生成失败"
        );
        let mut primitives = Vec::new();
        for (tube, rows) in [(false, self.instances), (true, self.tubes)] {
            for row in rows {
                let id = if tube {
                    row.container_refno.or(row.source_refno)
                } else {
                    row.source_refno
                }
                .context("历史实例缺少参考号")?;
                let mesh = row.mesh_id.trim();
                ensure!(
                    (!mesh.is_empty() || tube && row.invalid)
                        && mesh
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
                    "历史网格标识无效 {id}"
                );
                let local = if tube || row.booled {
                    None
                } else {
                    row.local_transform
                };
                let bounds = if let Some(b) = row.world_bounds {
                    [b.mins, b.maxs]
                } else {
                    [row.world_transform.translation; 2]
                };
                ensure!(
                    (0..3).all(|i| bounds[0][i].is_finite()
                        && bounds[1][i].is_finite()
                        && bounds[0][i] <= bounds[1][i]),
                    "历史包围盒无效"
                );
                primitives.push(Primitive {
                    id,
                    unit,
                    mesh: mesh.into(),
                    world: row.world_transform.matrix()?,
                    local: local
                        .map(|tr| tr.matrix())
                        .transpose()?
                        .unwrap_or(glam::Mat4::IDENTITY.to_cols_array()),
                    bounds,
                    invalid_tube: tube && row.invalid,
                    ancestors: row.anc.into_iter().map(Id).collect(),
                });
            }
        }
        Ok(Unit {
            key: self.key,
            primitives,
        })
    }
}
fn check_sources(sources: &Sources) -> Result<()> {
    ensure!(
        sources
            .iter()
            .all(|(&db, v)| v.dbnum == db && db > 0 && v.sesno > 0 && !v.revision.is_empty()),
        "跨库会话映射无效"
    );
    Ok(())
}
fn scope_matches(received: Option<&str>, expected: Scope) -> Result<()> {
    ensure!(
        received.is_none_or(|value| value == expected.as_str()),
        "历史响应的查看范围不一致"
    );
    Ok(())
}

// Older readers omit scope and return a subtree. Use only the pinned
// root's unit, never the first descendant or a live-tree owner.
fn own_tree(tree: &mut Tree, root: Id) {
    tree.nodes.retain(|id, _| *id == root);
    tree.children.clear();
    if let Some(n) = tree.nodes.get_mut(&root) {
        n.has_children = false;
    }
    tree.total = tree.nodes.len();
    tree.partial = false;
    tree.changes.retain(|c| c.refno == root);
}

fn own_units(manifest: &Manifest, tree: &Tree) -> Result<Vec<Member>> {
    let Some(id) = tree.nodes.get(&manifest.root).and_then(|n| n.unit) else {
        return Ok(Vec::new());
    };
    let unit = manifest
        .units
        .iter()
        .find(|u| u.unit_refno == id)
        .context("所选保存点缺少构件所属的交付单元")?;
    Ok(vec![unit.clone()])
}

fn verify_page(
    page: &TreePage,
    manifest: &Manifest,
    parent: Option<Id>,
    offset: usize,
) -> Result<(usize, usize)> {
    let pin = &manifest.pin;
    ensure!(
        page.dbnum == pin.dbnum
            && page.refno == manifest.root
            && page.sesno == pin.sesno
            && page.revision == pin.revision,
        "历史树和清单来源不一致"
    );
    let paged = page.offset.is_some()
        || page.total.is_some()
        || page.total_changes.is_some()
        || page.next_offset.is_some();
    ensure!(
        !paged || (page.offset.is_some() && page.total.is_some() && page.total_changes.is_some()),
        "历史树缺少分页信息"
    );
    let total = page.total.unwrap_or(page.nodes.len());
    let changes = page.total_changes.unwrap_or(page.changes.len());
    ensure!(
        page.offset.unwrap_or(0) == offset
            && page.parent_refno == parent
            && total <= HISTORY_MAX
            && changes <= 2 * HISTORY_MAX
            && (parent.is_none() || changes == 0),
        "历史树分页范围不正确"
    );
    let end = page.next_offset.unwrap_or(total.max(changes));
    ensure!(
        page.next_offset
            .is_none_or(|v| v > offset && v < total.max(changes))
            && page.nodes.len() == end.min(total).saturating_sub(offset)
            && page.changes.len() == end.min(changes).saturating_sub(offset),
        "历史树分页不完整"
    );
    check_sources(&page.sources)?;
    check_sources(&page.previous_sources)?;
    for (&db, pin) in &page.sources {
        if let Some(m) = manifest.sources.get(&db) {
            ensure!(pin == m, "跨库历史树会话不一致")
        }
    }
    Ok((total, changes))
}
fn ms(start: Instant) -> u64 {
    start.elapsed().as_millis() as u64
}
impl Client {
    fn request_url(&self, path: &str) -> String {
        let mut url = format!("{}/api/v1/{path}", self.base.trim_end_matches('/'));
        for (key, value) in [
            ("project", &self.project),
            ("mdb", &self.mdb),
            ("namespace", &self.namespace),
        ] {
            if !value.is_empty() {
                url.push(if url.contains('?') { '&' } else { '?' });
                url.push_str(&format!("{key}={}", urlencode(value)))
            }
        }
        if let Some(pin) = &self.archive {
            let separator = if url.contains('?') { '&' } else { '?' };
            url.push_str(&format!(
                "{separator}history_source=archive&generation={}&archive_dbnum={}&archive_revision={}",
                urlencode(&pin.generation), pin.dbnum, urlencode(&pin.revision)
            ));
        }
        url
    }
    async fn response(&self, path: &str, etag: Option<&str>) -> Result<ehttp::Response> {
        let url = self.request_url(path);
        for attempt in 0..=3 {
            let mut req = ehttp::Request::get(&url);
            req.timeout = Some(Duration::from_secs(120));
            if let Some(key) = etag {
                req.headers.insert("If-None-Match", format!("\"{key}\""));
            }
            let raw = crate::http::fetch(req).await.map_err(|error| {
                anyhow::anyhow!("无法连接模型历史服务，请检查网络后重试。{error}")
            })?;
            if raw.status == 200 || raw.status == 304 && etag.is_some() {
                return Ok(raw);
            }
            let msg = serde_json::from_slice::<serde_json::Value>(&raw.bytes).unwrap_or_default();
            let err = msg.get("error").filter(|v| v.is_object()).unwrap_or(&msg);
            let code = err.get("code").and_then(|v| v.as_str()).unwrap_or("");
            let message = err
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("读取历史数据失败");
            match code {
                "SOURCE_CHANGED" if self.archive.as_ref().is_some_and(|pin|pin.on_demand) => bail!("工程源已变化，请刷新历史目录后重新打开（SOURCE_CHANGED）"),
                "SOURCE_CHANGED" if self.archive.is_some() => bail!("归档已更新，请切换归档并刷新目录后重试（SOURCE_CHANGED）"),
                "SOURCE_CHANGED" => bail!("项目历史已更新，请重新查询（SOURCE_CHANGED）"),
                "HISTORY_RESOURCE_EXHAUSTED" => bail!("历史服务资源不足，请稍后手动重试（HISTORY_RESOURCE_EXHAUSTED）"),
                "HISTORY_INCOMPLETE" => bail!("历史数据不完整，{message}"),
                "HISTORY_BUSY" if attempt < 3 => {
                    let secs = raw
                        .headers
                        .get("Retry-After")
                        .and_then(|v| v.parse::<u64>().ok())
                        .unwrap_or(1)
                        .clamp(1, 5);
                    wait_retry(secs).await;
                }
                "" if raw.status == 404 => bail!(
                    "当前模型服务缺少 {} 接口，请升级模型服务",
                    path.split('?').next().unwrap_or("历史")
                ),
                _ => bail!("{}  {code}  {message}", raw.status),
            }
        }
        bail!("历史服务繁忙，请稍后重试")
    }
    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let r = self.response(path, None).await?;
        serde_json::from_slice(&r.bytes).with_context(|| {
            format!(
                "历史响应格式错误（{}）",
                path.split('?').next().unwrap_or("")
            )
        })
    }
    async fn dbnum(&self, id: Id, known: Option<u32>) -> Result<u32> {
        if let Some(db) = known.filter(|n| *n != 0) {
            return Ok(db);
        }
        if let Some(pin) = &self.archive {
            return Ok(pin.dbnum);
        }
        #[derive(Deserialize)]
        struct Report {
            dbnums: Vec<Db>,
        }
        #[derive(Deserialize)]
        struct Db {
            dbnum: u32,
            #[serde(default)]
            ref0s: Vec<serde_json::Value>,
        }
        // The unscoped /dbnums response includes the live tree's ref0 index.
        // Supplying a project here selects a report without that index.
        let report: Report = crate::model_update_api::get_with_timeout(
            &self.base,
            "/api/v1/dbnums",
            Duration::from_secs(90),
        )
        .await?;
        let prefix = (id.0 >> 32).to_string();
        let mut hit = report.dbnums.into_iter().filter(|db| {
            db.ref0s
                .iter()
                .any(|v| v.as_str() == Some(prefix.as_str()) || v.as_u64() == Some(id.0 >> 32))
        });
        let db = hit
            .next()
            .context("未查到参考号所属的数据库，请从模型树选择节点")?
            .dbnum;
        ensure!(hit.next().is_none(), "参考号对应多个数据库");
        Ok(db)
    }
    async fn versions(
        &self,
        db: u32,
        root: Id,
        path: &str,
        scope: Option<Scope>,
    ) -> Result<VersionPage> {
        let mut since = 0;
        let mut all: Option<VersionPage> = None;
        loop {
            let mut route = format!("{path}?dbnum={db}&refno={}&limit=1000", root.wire());
            if let Some(s) = scope {
                route.push_str(&format!("&scope={}&include_attributes=true", s.as_str()))
            }
            if since > 0 {
                route.push_str(&format!("&since_sesno={since}"))
            }
            let page: VersionPage = self.get(&route).await?;
            ensure!(
                page.dbnum == db
                    && page.refno == root
                    && scope.is_none_or(|s| page.scope.as_deref() == Some(s.as_str())),
                "版本表身份或范围不一致"
            );
            let more = page.truncated;
            ensure!(!more || !page.versions.is_empty(), "版本表缺少续页");
            for row in &page.versions {
                ensure!(
                    row.sesno > since && (!row.attribute_only || row.impact == "noop"),
                    "历史会话顺序或变更类型不一致"
                );
                since = row.sesno;
            }
            if let Some(old) = all.as_mut() {
                ensure!(
                    old.file_latest_sesno == page.file_latest_sesno
                        && old.unit_root == page.unit_root,
                    "翻页时历史来源发生变化"
                );
                old.versions.extend(page.versions);
                old.warnings.extend(page.warnings);
            } else {
                all = Some(page)
            }
            if !more {
                return all.context("版本表为空");
            }
        }
    }
    async fn timeline(
        &self,
        root: Id,
        known: Option<u32>,
        scope: Option<Scope>,
    ) -> Result<Timeline> {
        let db = self.dbnum(root, known).await?;
        let (element, history) = futures::join!(
            self.versions(db, root, "element/versions", None),
            self.versions(db, root, "element/attribute-history", None)
        );
        let mut warnings = vec![];
        let info = element.as_ref().ok().or_else(|| history.as_ref().ok());
        let unit = info.and_then(|r| r.unit_root);
        let own = info.map(|r| r.noun.clone()).unwrap_or_default();
        let scope = scope.unwrap_or(if unit.is_some() {
            Scope::Subtree
        } else {
            Scope::Own
        });
        let nodes = self.versions(db, root, "node/versions", Some(scope)).await;
        let mut saves = BTreeMap::new();
        let mut noun = own;
        let mut latest = None;
        if let Ok(page) = &element {
            latest = Some(page.file_latest_sesno)
        }
        match nodes {
            Ok(page) => {
                ensure!(
                    latest.is_none_or(|n| n == page.file_latest_sesno),
                    "历史版本表已变化，请重新查询"
                );
                latest = Some(page.file_latest_sesno);
                noun = page.noun;
                warnings.extend(page.warnings);
                for row in page.versions {
                    saves.insert(row.sesno, row);
                }
            }
            Err(err)
                if scope == Scope::Own
                    && history.is_ok()
                    && err.to_string().contains("缺少 node/versions 接口") =>
            {
                warnings.push(format!("仅显示自身属性记录。{err:#}"))
            }
            Err(err) => return Err(err),
        }
        if let Ok(page) = element {
            for row in page
                .versions
                .into_iter()
                .filter(|v| v.element_impact.is_some())
            {
                saves.entry(row.sesno).or_insert(row);
            }
        }
        match history {
            Ok(page) => {
                ensure!(
                    latest.is_none_or(|n| n == page.file_latest_sesno),
                    "属性与模型版本来自不同保存链"
                );
                for row in page.versions {
                    let save = saves.entry(row.sesno).or_insert_with(|| Save {
                        sesno: row.sesno,
                        attribute_only: true,
                        ..Default::default()
                    });
                    if let (Some(a),Some(b)) = (save.archive_sesno,row.archive_sesno) {
                        ensure!(a == b, "属性与模型版本来自不同归档主链帧");
                    }
                    save.archive_sesno = save.archive_sesno.or(row.archive_sesno);
                    save.delta = row.delta;
                    save.user = row.user;
                    save.comment = row.comment;
                    if save.session_time.is_none() {
                        save.session_time = row.session_time
                    }
                }
            }
            Err(err) => warnings.push(format!("未取得自身属性历史。{err:#}")),
        }
        Ok(Timeline {
            root,
            db,
            noun,
            unit,
            scope,
            saves: saves.into_values().collect(),
            warnings,
        })
    }
    async fn manifest(&self, load: &Load) -> Result<Arc<Manifest>> {
        let Target { root, db, .. } = load.target;
        let at = load.sesno;
        let anchor = load.target.anchor(at);
        if let Some(m) = &load.prepared {
            ensure!(
                m.pin.sesno == at && m.pin.dbnum == db && m.root == root && m.pin.archive_sesno == anchor,
                "失效的历史清单"
            );
            return Ok(m.clone());
        }
        let base = load
            .base
            .as_ref()
            .filter(|v| v.scope == load.target.scope)
            .map(|v| v.sesno());
        let mut revision = load
            .revision
            .clone()
            .or_else(|| load.base.as_ref().map(|v| v.manifest.pin.revision.clone()))
            .or_else(|| self.archive.as_ref().map(|p| p.revision.clone()));
        let mut units = Vec::new();
        let mut seen = HashSet::new();
        let mut expected = None;
        loop {
            let mut url = format!(
                "node/history-manifest?dbnum={db}&refno={}&sesno={at}&scope={}&offset={}&limit=1000",
                root.wire(),
                load.target.scope.as_str(),
                units.len()
            );
            load.target.append_anchors(&mut url, &[("archive_sesno", at)]);
            if let Some(v) = base {
                load.target.append_anchors(&mut url, &[("archive_base_sesno", v)]);
                url.push_str(&format!("&base_sesno={v}"))
            }
            if let Some(r) = &revision {
                url.push_str(&format!("&revision={}", urlencode(r)))
            }
            let page: ManifestPage = self.get(&url).await?;
            scope_matches(page.scope.as_deref(), load.target.scope)?;
            ensure!(
                page.dbnum == db
                    && page.refno == root
                    && page.sesno == at
                    && page.base_sesno == base
                    && page.complete
                    && !page.revision.is_empty()
                    && revision.as_ref().is_none_or(|v| *v == page.revision)
                    && page.total <= HISTORY_MAX
                    && (page.exists || page.total == 0),
                "历史单元清单不完整或来源已改变"
            );
            check_sources(&page.sources)?;
            ensure!(page.sources.values().all(|pin| pin.archive_sesno.is_none_or(|n| n == anchor.unwrap_or(at))),
                "历史清单外库主链锚点不一致");
            let identity = (
                page.total,
                page.scope.clone(),
                page.sources.clone(),
                page.exists,
                page.confirm_threshold,
            );
            ensure!(
                expected.get_or_insert(identity.clone()) == &identity,
                "历史清单跨页来源已改变"
            );
            revision = Some(page.revision.clone());
            let before = units.len();
            for item in page.units {
                ensure!(
                    seen.insert(item.unit_refno)
                        && item
                            .source_dbnum
                            .is_none_or(|d| page.sources.contains_key(&d)),
                    "历史清单重复或跨库映射缺失"
                );
                units.push(item);
            }
            if let Some(next) = page.next_offset {
                ensure!(
                    next == units.len() && next > before && next < page.total,
                    "历史单元清单分页游标无效"
                );
                continue;
            }
            ensure!(units.len() == page.total, "历史单元清单末页缺失");
            return Ok(Arc::new(Manifest {
                root,
                pin: Pin {
                    archive_sesno: anchor,
                    dbnum: db,
                    sesno: at,
                    revision: page.revision,
                },
                sources: page.sources,
                exists: page.exists,
                units,
                threshold: page.confirm_threshold.min(20),
            }));
        }
    }
    async fn tree(&self, m: &Manifest, parent: Option<Id>, lazy: bool) -> Result<Tree> {
        self.scoped_tree(m, parent, lazy, Scope::Subtree).await
    }
    async fn scoped_tree(
        &self,
        m: &Manifest,
        parent: Option<Id>,
        lazy: bool,
        scope: Scope,
    ) -> Result<Tree> {
        let mut tree = Tree::default();
        let mut offset = 0;
        let mut expected = None;
        let mut changed = HashSet::new();
        loop {
            let mut url = format!(
                "node/history-tree?dbnum={}&refno={}&sesno={}&revision={}&scope={}&limit=4096&offset={offset}",
                m.pin.dbnum,
                m.root.wire(),
                m.pin.sesno,
                urlencode(&m.pin.revision),
                scope.as_str()
            );
            if let Some(id) = parent {
                url.push_str(&format!("&parent_refno={}", id.wire()))
            }
            url.push_str(&Self::archive_anchor(&m.pin));
            let page: TreePage = self.get(&url).await?;
            scope_matches(page.scope.as_deref(), scope)?;
            let (total, count) = verify_page(&page, m, parent, offset)?;
            ensure!(page.sources.values().all(|v| v.archive_sesno.is_none_or(|n| n == m.pin.archive_sesno.unwrap_or(m.pin.sesno)))
                && page.previous_sources.values().all(|v| v.archive_sesno.is_none_or(|n| Some(n) == page.archive_previous.or(page.previous))),
                "历史树外库主链锚点不一致");
            ensure!(
                *expected.get_or_insert((total, count, page.scope.clone()))
                    == (total, count, page.scope.clone()),
                "历史树分页总量改变"
            );
            if offset == 0 {
                tree.previous = page.previous;
                tree.total = total;
                tree.sources = page.sources;
                tree.previous_sources = page.previous_sources;
            } else {
                ensure!(
                    tree.previous == page.previous
                        && tree.sources == page.sources
                        && tree.previous_sources == page.previous_sources,
                    "历史树跨页保存不一致"
                )
            }
            // Only consume attachments after the session, revision and source pins match.
            for edge in page.room_panels {
                if edge.panel.0 != 0 && edge.room.0 != 0 {
                    let owners = tree.room_panels.entry(edge.panel).or_default();
                    if !owners.contains(&edge.room) {
                        owners.push(edge.room);
                    }
                }
            }
            for node in page.nodes {
                ensure!(
                    !tree.nodes.contains_key(&node.refno)
                        && parent.is_none_or(|p| node.parent == Some(p))
                        && node
                            .source_dbnum
                            .is_none_or(|d| tree.sources.contains_key(&d)),
                    "历史树包含重复节点或无效归属"
                );
                tree.add(node).map_err(anyhow::Error::msg)?;
            }
            for c in page.changes {
                ensure!(changed.insert(c.refno), "同一次保存重复记录了节点变化");
                tree.changes.push(c)
            }
            let Some(next) = page.next_offset else { break };
            if lazy && parent.is_none() && next >= count && total > next {
                tree.partial = true;
                break;
            }
            offset = next;
        }
        if parent.is_none() {
            ensure!(
                tree.nodes.contains_key(&m.root) == m.exists,
                "历史树与清单存在性不一致"
            );
            if !tree.partial && m.exists {
                let mut seen = HashSet::new();
                let mut stack = vec![m.root];
                while let Some(id) = stack.pop() {
                    ensure!(seen.insert(id), "历史树存在循环归属");
                    if let Some(c) = tree.children.get(&id) {
                        stack.extend(c)
                    }
                }
                ensure!(seen.len() == tree.nodes.len(), "历史树有孤立节点");
            }
        }
        if scope == Scope::Own {
            own_tree(&mut tree, m.root);
        }
        Ok(tree)
    }
    fn archive_anchor(pin: &Pin) -> String {
        pin.archive_sesno.map(|at| format!("&archive_sesno={at}")).unwrap_or_default()
    }
    async fn geometry(
        &self,
        pin: &Pin,
        id: Id,
        previous: Option<&Arc<Unit>>,
    ) -> Result<(Arc<Unit>, bool)> {
        let path = format!(
            "model/history/geometry?dbnum={}&unit_refno={}&sesno={}&manifest_revision={}{}",
            pin.dbnum,
            id.wire(),
            pin.sesno,
            urlencode(&pin.revision),
            Self::archive_anchor(pin)
        );
        let r = self
            .response(&path, previous.map(|p| p.key.as_str()))
            .await?;
        let etag = r
            .headers
            .get("ETag")
            .map(|s| s.trim_start_matches("W/").trim_matches('"'));
        if r.status == 304 {
            let prev = previous.context("缺少 304 对应的几何缓存")?;
            ensure!(
                etag == Some(prev.key.as_str())
                    && r.headers.get("X-Sesno").and_then(|s| s.parse().ok()) == Some(pin.sesno),
                "历史几何缓存版本不一致"
            );
            return Ok((prev.clone(), true));
        }
        let geometry: Geometry = serde_json::from_slice(&r.bytes)
            .with_context(|| format!("无法读取单元 {id} 的历史几何"))?;
        ensure!(etag.is_none_or(|v| v == geometry.key), "历史几何摘要不一致");
        Ok((Arc::new(geometry.decode(pin, id)?), false))
    }
    async fn verify_membership(&self, side: &Frame, other: &Frame) -> Result<()> {
        if !side.needs_membership_from(other) {
            return Ok(());
        }
        let full = self
            .scoped_tree(&side.manifest, None, false, side.scope)
            .await?;
        ensure!(
            full.previous == side.tree.previous
                && full.total == side.tree.total
                && full.sources == side.tree.sources
                && full.previous_sources == side.tree.previous_sources
                && side
                    .tree
                    .nodes
                    .iter()
                    .all(|(id, node)| full.nodes.get(id) == Some(node)),
            "分页补读与原历史树不一致"
        );
        let checked = full.nodes.into_keys().collect::<HashSet<_>>();
        if let Err(checked) = side.tree.membership.set(checked) {
            ensure!(side.tree.membership.get() == Some(&checked), "历史节点存在性发生变化");
        }
        Ok(())
    }
    async fn frame(&self, load: Load) -> Result<Reply> {
        let started = Instant::now();
        let mut m = self.manifest(&load).await?;
        // Determine the requested element's owner before confirmation or
        // geometry scheduling. A SITE has no unit of its own.
        let own = if load.target.scope == Scope::Own {
            let tree = self.scoped_tree(&m, None, false, Scope::Own).await?;
            let units = own_units(&m, &tree)?;
            Arc::make_mut(&mut m).units = units;
            Some(tree)
        } else {
            None
        };
        let mut metrics = Metrics {
            manifest_ms: ms(started),
            ..Default::default()
        };
        let selected = load
            .selected
            .as_ref()
            .map(|v| v.iter().copied().collect::<HashSet<_>>());
        let mut units = BTreeMap::new();
        let mut pending = Vec::new();
        let base = load
            .base
            .as_deref()
            .filter(|b| b.scope == load.target.scope);
        if let Some(b) = base {
            ensure!(
                b.manifest.root == m.root
                    && b.manifest.pin.dbnum == m.pin.dbnum
                    && b.manifest.pin.revision == m.pin.revision,
                "不能跨历史来源复用几何"
            )
        }
        let previous: BTreeMap<_, _> = base
            .into_iter()
            .flat_map(|b| b.manifest.units.iter())
            .map(|v| (v.unit_refno, v))
            .collect();
        for member in &m.units {
            let id = member.unit_refno;
            if selected.as_ref().is_some_and(|s| !s.contains(&id)) {
                continue;
            }
            let prior = previous.get(&id);
            let old = base.and_then(|b| b.units.get(&id)).filter(|_| {
                member.source_dbnum.is_none() && prior.is_some_and(|p| p.source_dbnum.is_none())
            });
            if member.reuse_base
                && let Some(u) = old
                && prior.is_some_and(|v| v.owner == member.owner && v.noun == member.noun)
            {
                units.insert(id, u.clone());
                metrics.reused += 1;
            } else {
                pending.push((
                    id,
                    m.source(member.source_dbnum)
                        .context("跨库会话不可用")?
                        .clone(),
                    old.cloned(),
                ))
            }
        }
        if (load.prefetch && pending.len() > 5) || (!load.approved && pending.len() > m.threshold) {
            return Ok(Reply::Confirm(m, pending.len()));
        }
        let total = units.len() + pending.len();
        load.progress.publish(units.len(), total);
        let work = Instant::now();
        let lazy = load.target.scope == Scope::Subtree
            && !m.units.iter().any(|v| v.unit_refno == m.root)
            && m.units.len() != 1;
        let tree = async {
            let t = match own {
                Some(tree) => tree,
                None => self.tree(&m, None, lazy).await?,
            };
            Ok::<_, anyhow::Error>((t, ms(work)))
        };
        let shapes = async {
            let mut jobs = stream::iter(pending)
                .map(|(id, pin, prev)| async move {
                    let (unit, hit) = self.geometry(&pin, id, prev.as_ref()).await?;
                    Ok::<_, anyhow::Error>((id, unit, hit))
                })
                .buffer_unordered(2);
            while let Some((id, u, hit)) = jobs.try_next().await? {
                metrics.requests += 1;
                metrics.cached += usize::from(hit);
                units.insert(id, u);
                load.progress.publish(units.len(), total);
            }
            Ok::<_, anyhow::Error>(ms(work))
        };
        let ((tree, time), geometry_ms) = futures::try_join!(tree, shapes)?;
        let members: BTreeMap<_, _> = m
            .units
            .iter()
            .map(|u| (u.unit_refno, u.source_dbnum))
            .collect();
        for node in tree.nodes.values() {
            if let Some(unit) = node.unit {
                if let Some(db) = members.get(&unit) {
                    ensure!(*db == node.source_dbnum, "历史树和清单的单元来源不一致");
                } else {
                    ensure!(node.source_dbnum.is_none(), "历史树缺少对应的跨库交付单元")
                }
            }
        }
        metrics.tree_ms = time;
        metrics.geometry_ms = geometry_ms;
        let frame = Frame {
            manifest: m,
            tree: Arc::new(tree),
            units,
            scope: load.target.scope,
            metrics,
        };
        if let Some(before) = base {
            // Resolve only ambiguous one-sided geometry before publishing
            // the scene. A failed page leaves the last committed frame intact.
            futures::try_join!(
                self.verify_membership(before, &frame),
                self.verify_membership(&frame, before)
            )?;
        }
        Ok(Reply::Frame(frame))
    }
    pub async fn run(&self, query: Query) -> Result<Reply> {
        Ok(match query {
            Query::Timeline(root, db, scope) => {
                Reply::Timeline(self.timeline(root, db, scope).await?)
            }
            Query::Frame(load) => return self.frame(load).await,
            Query::Summary(t, a, b) => {
                ensure!(a < b, "请选择两个不同的会话");
                let mut path = format!("node/diff-summary?dbnum={}&refno={}&scope={}&a={a}&b={b}&include_attributes=true",
                    t.db, t.root.wire(), t.scope.as_str());
                t.append_anchors(&mut path, &[("archive_a",a),("archive_b",b)]);
                let r: Summary = self.get(&path).await?;
                ensure!(
                    r.dbnum == t.db
                        && r.refno == t.root
                        && r.a == a
                        && r.b == b
                        && r.scope == t.scope.as_str(),
                    "差异摘要与所选版本不匹配"
                );
                let candidates = r.changed_units();
                ensure!(r.units.changed <= r.units.total && candidates.len() == r.units.changed
                    && candidates.iter().collect::<HashSet<_>>().len() == candidates.len(),
                    "历史摘要单元计数或候选清单不一致");
                Reply::Summary(r)
            }
            Query::Diff(id, pin, a, archive_a) => {
                #[derive(Deserialize)]
                struct Report {
                    refno: Id,
                    dbnum: u32,
                    a: u32,
                    b: u32,
                    #[serde(flatten)]
                    delta: Delta,
                }
                let mut path = format!(
                    "element/attribute-diff?dbnum={}&refno={}&a={a}&b={}",
                    pin.dbnum,
                    id.wire(),
                    pin.sesno
                );
                if !pin.revision.is_empty() {
                    path.push_str(&format!("&manifest_revision={}", urlencode(&pin.revision)))
                }
                if let Some(b) = pin.archive_sesno {
                    let a = archive_a.context("缺少前次归档主链保存号")?;
                    ensure!(a < b, "两侧主库保存号顺序无效");
                    path.push_str(&format!("&archive_a={a}&archive_b={b}"));
                }
                let r: Report = self.get(&path).await?;
                ensure!(
                    r.refno == id && r.dbnum == pin.dbnum && r.a == a && r.b == pin.sesno,
                    "属性差异与版本不匹配"
                );
                Reply::Diff(id, r.delta)
            }
            Query::Properties(id, pin) => {
                let r: Properties = self
                    .get(&format!(
                        "element/attributes-at?dbnum={}&refno={}&sesno={}&manifest_revision={}{}",
                        pin.dbnum,
                        id.wire(),
                        pin.sesno,
                        urlencode(&pin.revision),
                        Self::archive_anchor(&pin)
                    ))
                    .await?;
                ensure!(
                    r.refno == id && r.dbnum == pin.dbnum && r.sesno == pin.sesno,
                    "历史属性与选中会话不一致"
                );
                Reply::Properties(r)
            }
            Query::Time(t, at) => {
                #[derive(Deserialize)]
                struct Resolved {
                    sesno: u32,
                }
                let r: Resolved = self
                    .get(&format!(
                        "node/versions/resolve?dbnum={}&refno={}&scope={}&at={}",
                        t.db,
                        t.root.wire(),
                        t.scope.as_str(),
                        urlencode(&at)
                    ))
                    .await?;
                Reply::Time(r.sesno)
            }
            Query::Tree(m, parent) => Reply::Tree(self.tree(&m, parent, false).await?, parent),
        })
    }
}
#[cfg(not(target_arch = "wasm32"))]
async fn wait_retry(secs: u64) {
    tokio::time::sleep(Duration::from_secs(secs)).await
}
#[cfg(target_arch = "wasm32")]
async fn wait_retry(secs: u64) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        if web_sys::window().is_none_or(|w| {
            w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, (secs * 1000) as i32)
                .is_err()
        }) {
            let _ = resolve.call0(&wasm_bindgen::JsValue::NULL);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// Standalone acceptance must use the catalog pin, not a live ref0 index.
/// The default live-service checks retain their original discovery path.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn test_archive_pin() -> Option<ArchivePin> {
    std::env::var_os("PLANT_HISTORY_TEST_ARCHIVE").map(|_| ArchivePin {
        generation: std::env::var("PLANT_HISTORY_TEST_GENERATION").expect("catalog generation"),
        revision: std::env::var("PLANT_HISTORY_TEST_REVISION").expect("catalog revision"),
        dbnum: 8000,
        on_demand: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
#[test]
    fn foreign_archive_pin_carries_the_primary_save_only_when_provided() {
        let mut pin: Pin = serde_json::from_value(serde_json::json!({
            "dbnum":7998,"sesno":25,"revision":"generation:2:726","archive_sesno":724
        })).unwrap();
        assert_eq!(Client::archive_anchor(&pin), "&archive_sesno=724");
        pin.archive_sesno = None;
        assert_eq!(Client::archive_anchor(&pin), "");
    }

    #[test]
    fn drilled_timeline_binds_both_ends_of_a_foreign_pair() {
        let mut t = Target {
            root: Id(1), db: 7998, scope: Scope::Subtree, anchors: Default::default()
        };
        let mut path = String::new();
        t.append_anchors(&mut path, &[("archive_sesno", 25)]);
        assert!(path.is_empty());
        t.anchors = Arc::new(BTreeMap::from([(25,724),(26,726)]));
        t.append_anchors(&mut path, &[("archive_a",25),("archive_b",26)]);
        assert_eq!(path, "&archive_a=724&archive_b=726");
    }

    #[test]
    fn own_scope_uses_pinned_owner_and_never_selects_a_descendant() {
        let mut m = manifest();
        let child = Id(42);
        m.units.push(Member {
            unit_refno: child,
            noun: "BRAN".into(),
            owner: Some(m.root),
            reuse_base: false,
            source_dbnum: None,
        });
        let mut tree = Tree::default();
        for (id, unit, parent) in [(m.root, None, None), (child, Some(child), Some(m.root))] {
            tree.add(Node {
                refno: id,
                name: None,
                noun: "SITE".into(),
                parent,
                unit,
                source_dbnum: None,
                has_children: true,
            })
            .unwrap();
        }
        assert!(own_units(&m, &tree).unwrap().is_empty());
        own_tree(&mut tree, m.root);
        assert_eq!(tree.total, 1);
        assert!(!tree.nodes[&m.root].has_children);
        assert!(tree.children.is_empty());
        tree.nodes.get_mut(&m.root).unwrap().unit = Some(child);
        assert_eq!(own_units(&m, &tree).unwrap()[0].unit_refno, child);
        tree.nodes.get_mut(&m.root).unwrap().unit = Some(Id(76));
        assert!(own_units(&m, &tree).is_err());
        assert!(scope_matches(Some("subtree"), Scope::Own).is_err());
        assert!(scope_matches(None, Scope::Own).is_ok());
        assert!(scope_matches(Some("self"), Scope::Own).is_ok());
    }

    fn manifest() -> Manifest {
        Manifest {
            root: Id::parse("24384_22399").unwrap(),
            pin: Pin {
                archive_sesno: None,
                dbnum: 8000,
                sesno: 15,
                revision: "rev".into(),
            },
            sources: Default::default(),
            exists: true,
            units: vec![],
            threshold: 20,
        }
    }
    #[test]
    fn tree_pages_reject_changed_sources_invalid_offsets_and_missing_rows() {
        let m = manifest();
        let row = json!({"refno":"24384_22399","noun":"SITE","parent":null,"unit":null});
        let mut p:TreePage=serde_json::from_value(json!({"dbnum":8000,"refno":"24384/22399","sesno":15,"previous":14,"revision":"rev","nodes":[row],"changes":[],"total":2,"total_changes":0,"offset":0,"next_offset":1})).unwrap();
        assert_eq!(verify_page(&p, &m, None, 0).unwrap(), (2, 0));
        p.next_offset = Some(0);
        assert!(verify_page(&p, &m, None, 0).is_err());
        p.next_offset = None;
        assert!(verify_page(&p, &m, None, 0).is_err());
        p.offset = Some(1);
        assert!(verify_page(&p, &m, None, 1).is_ok());
        p.revision = "foreign".into();
        assert!(verify_page(&p, &m, None, 1).is_err());
    }
    #[test]
    fn foreign_database_needs_an_explicit_pinned_session() {
        let mut m = manifest();
        assert!(m.source(Some(7998)).is_none());
        m.sources.insert(
            7998,
            Pin {
                archive_sesno: None,
                dbnum: 7998,
                sesno: 645,
                revision: "other".into(),
            },
        );
        assert_eq!(m.source(Some(7998)).unwrap().sesno, 645);
        assert!(check_sources(&m.sources).is_ok());
        m.sources.get_mut(&7998).unwrap().revision.clear();
        assert!(check_sources(&m.sources).is_err());
    }
    #[test]
    fn baked_local_transform_is_not_applied_twice_and_mesh_key_is_checked() {
        let world =
            json!({"translation":[10.,20.,30.],"rotation":[0.,0.,0.,1.],"scale":[1.,1.,1.]});
        let mut data = json!({"dbnum":8000,"sesno":15,"unit_refno":"24384_22402","geometryKey":"verified","tubes":[],
            "instances":[{"source_refno":"24384_24776","mesh_id":"12296242654610097853","booled":true,"local_transform":world,"world_transform":world,"world_bounds":null}]});
        let unit = Id::parse("24384_22402").unwrap();
        let decoded = serde_json::from_value::<Geometry>(data.clone())
            .unwrap()
            .decode(&manifest().pin, unit)
            .unwrap();
        assert_eq!(
            decoded.primitives[0].local,
            glam::Mat4::IDENTITY.to_cols_array()
        );
        data["instances"][0]["mesh_id"] = json!("../bad");
        assert!(
            serde_json::from_value::<Geometry>(data)
                .unwrap()
                .decode(&manifest().pin, unit)
                .is_err()
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "requires an isolated AMS service with branch moves"]
    fn ams_two_sided_history_live() {
        let base = std::env::var("PLANT_HISTORY_TEST_URL").unwrap();
        assert!(base.starts_with("http://127.0.0.1:"));
        let api = Client {
            archive: crate::history_api::test_archive_pin(),
            base,
            project: "AvevaMarineSample".into(),
            mdb: "/ALL".into(),
            namespace: "0".into(),
        };
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let first = Id::parse("24384_22402").unwrap();
            let second = Id::parse("24384_22404").unwrap();
            let child = Id::parse("24384_22403").unwrap();
            let pipe = Id::parse("24384_22401").unwrap();
            for (root, kind) in [(first, "left"), (second, "entered"), (pipe, "reparented")] {
                let t = Target { anchors: Default::default(),
                    root,
                    db: 8000,
                    scope: Scope::Subtree,
                };
                let mut last = None;
                for sesno in [221, 222, 221] {
                    let load = Load {
                        progress: Default::default(),
                        target: t.clone(),
                        sesno,
                        base: last.clone(),
                        selected: Some(vec![first, second]),
                        revision: None,
                        approved: true,
                        prefetch: false,
                        prepared: None,
                    };
                    let Reply::Frame(f) = api.frame(load).await.unwrap() else {
                        panic!("unexpected confirmation")
                    };
                    let change = f.tree.changes.iter().find(|v| v.refno == child).unwrap();
                    assert_eq!(
                        change.kind,
                        if sesno == 221 {
                            kind
                        } else {
                            match kind {
                                "left" => "entered",
                                "entered" => "left",
                                _ => "reparented",
                            }
                        }
                    );
                    let present = root == pipe || (root == first) == (sesno == 222);
                    assert_eq!(f.tree.nodes.contains_key(&child), present);
                    assert_eq!(f.objects().any(|p| p.id == child), present);
                    if let Some(a) = &last
                        && root == pipe
                    {
                        let d = differences(a, &f);
                        assert_eq!(d[&child], Difference::Modified);
                        assert_ne!(d.get(&first), Some(&Difference::Deleted));
                        assert_ne!(d.get(&second), Some(&Difference::Added));
                    }
                    println!(
                        "tree {root} session {sesno} child {child} {} present={present}",
                        change.kind
                    );
                    last = Some(Arc::new(f));
                }
            }
            let root = Id::parse("24384_22399").unwrap();
            let deleted = Id::parse("24384_26496").unwrap();
            let t = Target { anchors: Default::default(),
                root,
                db: 8000,
                scope: Scope::Subtree,
            };
            for sesno in [644, 645] {
                let load = Load {
                    progress: Default::default(),
                    target: t.clone(),
                    sesno,
                    base: None,
                    selected: Some(vec![deleted]),
                    revision: None,
                    approved: true,
                    prefetch: false,
                    prepared: None,
                };
                let Reply::Frame(f) = api.frame(load).await.unwrap() else {
                    panic!()
                };
                assert_eq!(f.tree.nodes.contains_key(&deleted), sesno == 644);
                assert_eq!(f.units.contains_key(&deleted), sesno == 644);
                if sesno == 645 {
                    assert_eq!(f.tree.previous, Some(644));
                }
            }
            let invalid = api
                .run(Query::Properties(
                    child,
                    Pin {
                        archive_sesno: None,
                        dbnum: 8000,
                        sesno: 222,
                        revision: "stale".into(),
                    },
                ))
                .await
                .unwrap_err();
            assert!(format!("{invalid:#}").contains("SOURCE_CHANGED"));
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "requires the two-database export from ams_transfer_history"]
    fn cross_db_captured_replay() {
        let dir = std::path::PathBuf::from(std::env::var_os("AMS_TRANSFER_CAPTURE").unwrap());
        let mut data = vec![];
        for (db, root, unit, leaf, at) in [
            (8000, "24384_26720", "24384_26722", "24384_26723", 1157),
            (7998, "24382_1883", "24382_1885", "24382_1886", 647),
        ] {
            let geo: Geometry = serde_json::from_slice(
                &std::fs::read(dir.join(format!("geometry-{db}.json"))).unwrap(),
            )
            .unwrap();
            let id = Id::parse(leaf).unwrap();
            for sesno in [at - 1, at, at + 1, at, at - 1] {
                let page: TreePage = serde_json::from_slice(
                    &std::fs::read(dir.join(format!("tree-{db}-{sesno}.json"))).unwrap(),
                )
                .unwrap();
                assert_eq!(
                    (page.dbnum, page.refno, page.sesno),
                    (db, Id::parse(root).unwrap(), sesno)
                );
                assert_eq!(page.nodes.iter().any(|n| n.refno == id), sesno == at);
                if sesno == at + 1 {
                    assert!(page.changes.iter().any(|c| c.refno == id
                        && c.kind == "deleted"
                        && c.before_owner == Some(Id::parse(unit).unwrap())))
                }
            }
            let pin = Pin {
                archive_sesno: None,
                dbnum: db,
                sesno: at,
                revision: "fixture".into(),
            };
            let decoded = geo.decode(&pin, Id::parse(unit).unwrap()).unwrap();
            assert_eq!(decoded.primitives[0].id, id);
            data.push(decoded.primitives[0].clone());
        }
        assert_ne!(data[0].id, data[1].id);
        assert_eq!(
            (&data[0].mesh, data[0].bounds, data[0].world, data[0].local),
            (&data[1].mesh, data[1].bounds, data[1].world, data[1].local)
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "requires the isolated AMS scale fixture"]
    fn ams_large_tree_live() {
        let base = std::env::var("PLANT_HISTORY_TEST_URL").unwrap();
        assert!(base.starts_with("http://127.0.0.1:"));
        let api = Client {
            archive: None,
            base,
            project: "AvevaMarineSample".into(),
            mdb: "/ALL".into(),
            namespace: "0".into(),
        };
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for (db, id, sesno, n, units) in [
                (7333, "23717_2", 1732, 99546, 12433),
                (7997, "24381_101405", 447, 75969, 1526),
                (1112, "9304_2", 748, 30938, 0),
            ] {
                let root = Id::parse(id).unwrap();
                let load = Load {
                    progress: Default::default(),
                    target: Target { anchors: Default::default(),
                        db,
                        root,
                        scope: Scope::Subtree,
                    },
                    sesno,
                    base: None,
                    selected: None,
                    revision: None,
                    approved: false,
                    prefetch: false,
                    prepared: None,
                };
                let manifest = api.manifest(&load).await.unwrap();
                assert_eq!(manifest.units.len(), units);
                let first = api.tree(&manifest, None, true).await.unwrap();
                assert_eq!(first.total, n);
                assert!(first.partial || first.changes.len() >= n);
                let children = api.tree(&manifest, Some(root), false).await.unwrap();
                let all = api.tree(&manifest, None, false).await.unwrap();
                assert_eq!(all.nodes.len(), n);
                assert_eq!(children.children.get(&root), all.children.get(&root));
                assert!(all.nodes.keys().all(
                    |id| *id == root || all.nodes.contains_key(&all.nodes[id].parent.unwrap())
                ));
                let target = *all
                    .nodes
                    .keys()
                    .find(|id| !first.nodes.contains_key(id))
                    .unwrap();
                let matches = all.rows(root, &HashSet::new(), &target.to_string());
                assert!(matches.iter().any(|(r, _)| *r == target));
                println!(
                    "large {root} total={n} units={units} first={} children={} found={target}",
                    first.nodes.len(),
                    children.nodes.len()
                );
            }
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    #[ignore = "requires an isolated AMS RocksDB service and a verified capture"]
    fn ams_history_live() {
        let base = std::env::var("PLANT_HISTORY_TEST_URL").expect("PLANT_HISTORY_TEST_URL");
        assert!(base.starts_with("http://127.0.0.1:"));
        let api = Client {
            archive: crate::history_api::test_archive_pin(),
            base,
            project: "AvevaMarineSample".into(),
            mdb: "/ALL".into(),
            namespace: "0".into(),
        };
        tokio::runtime::Runtime::new().unwrap().block_on(async{
            let site=Id::parse("24384_22399").unwrap();
            let timeline=api.timeline(site,None,Some(Scope::Subtree)).await.unwrap();
            println!("SITE {} saves, {}..{} {:?}",timeline.saves.len(),timeline.saves[0].sesno,timeline.saves.last().unwrap().sesno,timeline.warnings);
            assert_eq!(timeline.db,8000);
            let expected:Vec<u32>=if let Ok(file)=std::env::var("PLANT_HISTORY_EXPECTED"){
                let data:serde_json::Value=serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
                data["versions"].as_array().unwrap().iter().map(|v|v["sesno"].as_u64().unwrap() as u32).collect()
            }else{vec![]};
            if !expected.is_empty(){assert_eq!(timeline.saves.iter().map(|v|v.sesno).collect::<Vec<_>>(),expected)}
            else{assert_eq!(timeline.saves.len(),499);}
            assert!(!timeline.saves.is_empty() && timeline.warnings.is_empty());
            for (at,count) in [(10,8),(15,4)]{
                let row=timeline.saves.iter().find(|v|v.sesno==at).unwrap();
                assert!(row.attribute_only);assert_eq!(row.changed_nodes,count);
            }
            let mut previous:Option<Arc<Frame>>=None;
            let mut total=0;let mut requests=0;let mut reused=0;let mut at_643=0;
            let full=std::env::var_os("PLANT_HISTORY_FULL").is_some();
            for v in timeline.saves.iter().filter(|s|full||[5,7,10,15,221,222,626,630,643,645,1214].contains(&s.sesno)){
                let at=v.sesno;
                let q=Load{progress:Default::default(),target:(&timeline).into(),sesno:at,base:previous.clone(),selected:None,revision:None,approved:true,prefetch:false,prepared:None};
                let Reply::Frame(frame)=api.frame(q).await.unwrap_or_else(|e|panic!("session {at} {e:#}"))else{panic!("unexpected confirmation")};
                let n=frame.objects().count();total+=frame.units.len();requests+=frame.metrics.requests;reused+=frame.metrics.reused;
                println!("frame {at} units={} objects={n} tree={} changes={} reads={} reused={} geometry_ms={}",frame.units.len(),frame.tree.total,frame.tree.changes.len(),frame.metrics.requests,frame.metrics.reused,frame.metrics.geometry_ms);
                assert_eq!(frame.manifest.units.len(),frame.units.len());
                assert_eq!(frame.sesno(),at);
                if [10,15].contains(&at){assert_eq!(frame.metrics.reused,521)}
                if at==15{
                    let id=Id::parse("24384_24776").unwrap();
                    let pin=frame.pin_for(id).unwrap().clone();
                    let Reply::Diff(_,delta)=api.run(Query::Diff(id,pin.clone(),frame.tree.previous.unwrap(),None)).await.unwrap()else{panic!()};
                    assert!(delta.changes.iter().any(|v|v.after.as_deref()==Some("JS")));
                    let Reply::Properties(props)=api.run(Query::Properties(id,pin)).await.unwrap()else{panic!()};
                    assert!(props.exists);
                }
                if [221,222].contains(&at){assert_eq!(frame.tree.changes.iter().filter(|c|c.refno.to_string()=="24384_22403"&&c.kind=="reparented").count(),1)}
                if at==643{at_643=n}
                if at==645{assert_eq!(frame.tree.previous,Some(644));assert!(n<at_643);assert!(!frame.tree.nodes.contains_key(&Id::parse("24384_26496").unwrap()));}
                previous=Some(Arc::new(frame));
            }
            println!("total={total} requests={requests} reused={reused}");
            if full&&timeline.saves.len()==499{assert_eq!(total,261799);}
            let summary=api.run(Query::Summary(Target { anchors: Default::default(),db:8000,root:Id::parse("24384_22401").unwrap(),scope:Scope::Subtree},221,222)).await.unwrap();
            assert!(matches!(summary,Reply::Summary(r) if r.changed_units().len()>=2));
        });
    }
}

#[cfg(test)]
mod archive_tests {
    use super::*;
    #[test]
    fn unpinned_live_requests_remain_unchanged_and_archive_queries_carry_their_generation() {
        let mut c = Client {
            base: "/local".into(),
            project: "AMS".into(),
            mdb: "/ALL".into(),
            namespace: "1516".into(),
            archive: None,
        };
        assert!(!c.request_url("node/versions?dbnum=8000").contains("generation="));
        c.archive = Some(ArchivePin {
            on_demand: false,
            generation: "old+1&other".into(),
            dbnum: 8000,
            revision: "view 3".into(),
        });
        for endpoint in [
            "node/versions", "node/versions/resolve", "node/history-tree", "node/history-manifest",
            "element/attribute-history", "element/attributes-at", "element/attribute-diff",
            "node/diff-summary", "model/history/geometry",
        ] {
            let url=c.request_url(&format!("{endpoint}?dbnum=7998&sesno=127"));
            let q = url::form_urlencoded::parse(url.split_once('?').unwrap().1.as_bytes()).collect::<BTreeMap<_,_>>();
            assert_eq!(q["archive_dbnum"],"8000");
            assert_eq!(q["archive_revision"],"view 3");
            assert_eq!(q["dbnum"],"7998");
            assert_eq!(q["generation"],"old+1&other");
            assert_eq!(q["history_source"],"archive");
            assert_eq!(q["mdb"],"/ALL");
        }
    }
}
