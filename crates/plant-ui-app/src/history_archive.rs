//! Read-only, independently bootstrappable archive catalog. No live-tree lookup for archived refs.
use crate::{
    data::{Bridge, Req},
    history_api::{ArchivePin, Client},
    history_host::History,
};
use anyhow::{Context, Result, ensure};
use plant_ui::history::{Id, Position, Scope};
use serde::Deserialize;
use std::{
    collections::{BTreeSet, HashMap},
    time::Duration,
};

#[derive(Debug, Deserialize)]
pub struct Catalog {
    #[serde(default)]
    pub legacy_unverified: bool,
    #[serde(default)]
    pub on_demand: bool,
    pub offline: bool,
    pub project: String,
    pub mdb: String,
    pub namespace: String,
    pub generations: Vec<Generation>,
}
#[derive(Debug, Deserialize)]
pub struct Generation {
    pub dbnum: u32,
    pub generation: String,
    pub current: bool,
    pub first_sesno: u32,
    pub last_sesno: u32,
    pub sessions: usize,
    pub sites: Vec<Site>,
    pub revision: String,
}
#[derive(Debug, Deserialize)]
pub struct Site {
    pub refno: Id,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub noun: String,
}

impl Generation {
    fn label(&self) -> String {
        if self.generation.starts_with("demand-") {
            return format!("工程源 · #{} – #{}", self.first_sesno, self.last_sesno);
        }
        let current = if self.current {
            "当前世代"
        } else {
            "旧世代"
        };
        format!(
            "{} · {} · #{} – #{}",
            current,
            self.generation.chars().take(14).collect::<String>(),
            self.first_sesno,
            self.last_sesno
        )
    }
    fn pin(&self, on_demand: bool) -> ArchivePin {
        ArchivePin {
            on_demand,
            dbnum: self.dbnum,
            generation: self.generation.clone(),
            revision: self.revision.clone(),
        }
    }
}
impl Catalog {
    fn label(&self) -> &'static str {
        if self.legacy_unverified {
            return "旧版只读 · 来源未验证";
        }
        if self.on_demand {
            "按需生成"
        } else if self.offline {
            "离线只读"
        } else {
            "归档只读"
        }
    }
    fn validate(&mut self) -> Result<()> {
        ensure!(
            !(self.on_demand && self.offline),
            "历史来源不能同时为离线和按需模式"
        );
        ensure!(
            !self.project.trim().is_empty()
                && !self.mdb.trim().is_empty()
                && !self.namespace.trim().is_empty(),
            "归档目录缺少项目身份"
        );
        let mut unique = BTreeSet::new();
        let mut current = BTreeSet::new();
        for g in &self.generations {
            ensure!(
                g.dbnum != 0
                    && !g.generation.trim().is_empty()
                    && !g.revision.trim().is_empty()
                    && g.sessions > 0
                    && g.first_sesno > 0
                    && g.first_sesno <= g.last_sesno,
                "归档目录包含无效的世代信息"
            );
            ensure!(
                unique.insert((g.dbnum, g.generation.as_str())),
                "归档目录包含重复世代"
            );
            ensure!(
                !g.current || current.insert(g.dbnum),
                "同一个库有多个当前世代"
            );
        }
        self.generations
            .sort_by_key(|g| (g.dbnum, !g.current, std::cmp::Reverse(g.last_sesno)));
        for g in &mut self.generations {
            g.sites
                .sort_by(|a, b| a.name.cmp(&b.name).then(a.refno.cmp(&b.refno)));
        }
        Ok(())
    }
    fn resolve(
        &self,
        db: Option<u32>,
        generation: Option<&str>,
        root: Option<Id>,
    ) -> Result<usize> {
        let mut matching = self
            .generations
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                db.is_none_or(|n| g.dbnum == n)
                    && generation.map_or(g.current, |id| g.generation == id)
            })
            .collect::<Vec<_>>();
        if matching.len() > 1
            && let Some(root) = root
        {
            matching.retain(|(_, g)| g.sites.iter().any(|s| s.refno == root));
        }
        ensure!(
            matching.len() == 1,
            "链接指定的归档世代不可用或范围不明确，请重新选择库和世代"
        );
        Ok(matching[0].0)
    }
    fn client(&self, base: &str, index: usize) -> Client {
        Client {
            base: base.to_owned(),
            project: self.project.clone(),
            mdb: self.mdb.clone(),
            namespace: self.namespace.clone(),
            archive: Some(self.generations[index].pin(self.on_demand)),
        }
    }
}
pub async fn fetch(base: &str) -> Result<Catalog> {
    let mut catalog: Catalog = crate::model_update_api::get_with_timeout(
        base,
        "/api/v1/history-archive/catalog",
        Duration::from_secs(30),
    )
    .await
    .context("无法打开历史归档，请检查服务版本和归档设置")?;
    catalog.validate()?;
    Ok(catalog)
}

#[cfg(target_arch = "wasm32")]
static OFFLINE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
#[cfg(target_arch = "wasm32")]
pub fn set_offline() {
    let _ = OFFLINE.set(true);
}
pub fn offline() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        OFFLINE.get().copied().unwrap_or(false)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::env::args().any(|a| {
            a == "--history-offline" || a.strip_prefix("--model-history=").is_some_and(requested)
        })
    }
}
pub fn requested(search: &str) -> bool {
    url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
        .any(|(k, v)| k == "history_source" && v == "archive")
}
fn deep_link(search: &str) -> Result<Option<(Option<u32>, Option<String>, Position)>> {
    let fields: HashMap<_, _> =
        url::form_urlencoded::parse(search.trim_start_matches('?').as_bytes())
            .into_owned()
            .collect();
    if !fields.contains_key("unit_refno") {
        return Ok(None);
    }
    let pos = crate::history_host::parse_position(search)
        .context("无效的历史链接，请选择归档后重新打开")?;
    let db = fields
        .get("dbnum")
        .map(|v| v.parse::<u32>())
        .transpose()
        .context("历史链接库号无效")?;
    let generation = fields.get("generation").cloned();
    ensure!(
        !requested(search) || generation.as_ref().is_some_and(|g| !g.trim().is_empty()),
        "归档链接没有指定世代，请重新选择"
    );
    Ok(Some((db, generation, pos)))
}

#[derive(Default)]
pub struct Browser {
    pub open: bool,
    pub standalone: bool,
    request: u64,
    loading: bool,
    initial: Option<String>,
    catalog: Option<Catalog>,
    selected: usize,
    filter: String,
    error: Option<String>,
}
impl Browser {
    pub fn initial() -> Self {
        if !offline() {
            return Self::default();
        }
        #[cfg(target_arch = "wasm32")]
        let initial = Some(crate::location_search());
        #[cfg(not(target_arch = "wasm32"))]
        let initial =
            std::env::args().find_map(|s| s.strip_prefix("--model-history=").map(str::to_owned));
        Self {
            standalone: true,
            initial,
            ..Default::default()
        }
    }
    pub fn load(&mut self, bridge: &Bridge, base: &str) {
        self.open = true;
        self.request = self.request.wrapping_add(1);
        self.error = None;
        self.loading = bridge
            .req
            .send(Req::HistoryCatalog(self.request, base.to_owned()))
            .is_ok();
        if !self.loading {
            self.error = Some("归档读取服务未启动".into())
        }
    }
    pub fn receive(
        &mut self,
        token: u64,
        result: Result<Catalog>,
        base: &str,
        vm: &mut plant_ui::vm::WorkbenchVm,
        history: &mut History,
        bridge: &Bridge,
    ) {
        if !self.open || !self.loading || self.request != token {
            return;
        }
        self.loading = false;
        let catalog = match result {
            Ok(c) => c,
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                self.catalog = None;
                return;
            }
        };
        if self.standalone {
            vm.project = catalog.project.clone();
            vm.data_source_ok = true;
            vm.access_point.database = catalog.project.clone();
            vm.access_point.mdb = catalog.mdb.clone();
            vm.access_point.namespace = catalog.namespace.clone();
        }
        let old = self
            .catalog
            .as_ref()
            .and_then(|c| c.generations.get(self.selected));
        self.selected = old
            .and_then(|g| {
                catalog
                    .resolve(Some(g.dbnum), Some(&g.generation), None)
                    .ok()
            })
            .unwrap_or(0);
        if let Some(old) = old
            && !catalog
                .generations
                .get(self.selected)
                .is_some_and(|g| g.dbnum == old.dbnum && g.generation == old.generation)
        {
            self.error = Some("此前选择的归档已不可用，请重新选择库和世代。".into());
            self.filter.clear();
        }
        if let Some(search) = self.initial.take() {
            match deep_link(&search).and_then(|req| {
                if let Some((db, generation, pos)) = req {
                    let i =
                        catalog.resolve(db, generation.as_deref(), Id::parse(&pos.root).ok())?;
                    self.selected = i;
                    history.open_archive(catalog.client(base, i), pos, bridge);
                }
                Ok(())
            }) {
                Ok(()) => {}
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
        self.catalog = Some(catalog)
    }
    pub fn close(&mut self) {
        let request = self.request.wrapping_add(1);
        *self = Self {
            request,
            ..Default::default()
        };
    }
    pub fn banner(&self, ui: &mut egui::Ui) -> bool {
        let Some(c) = &self.catalog else { return false };
        let Some(generation) = c.generations.get(self.selected) else {
            return false;
        };
        let mut change = false;
        egui::Panel::top("archive-source")
            .exact_size(34.)
            .frame(egui::Frame::NONE.fill(ui.visuals().faint_bg_color))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(9.);
                    let action = ui.add(
                        egui::Button::new(if c.on_demand {
                            "选择范围"
                        } else {
                            "切换归档"
                        })
                        .min_size(egui::vec2(92., 26.)),
                    );
                    change = action.clicked();
                    ui.strong(c.label());
                    let source = if c.on_demand {
                        format!(
                            "库 {}  ·  源库 {} 次保存  ·  查看时生成，重复查看复用缓存",
                            generation.dbnum, generation.sessions
                        )
                    } else {
                        format!(
                            "库 {}  ·  {}  ·  {} 次保存",
                            generation.dbnum,
                            generation.label(),
                            generation.sessions
                        )
                    };
                    ui.add(egui::Label::new(source).truncate())
                        .on_hover_text(&generation.generation);
                });
            });
        change
    }
    pub fn show(&mut self, ui: &mut egui::Ui, bridge: &Bridge, base: &str, history: &mut History) {
        let mut retry = false;
        let mut close = false;
        let dark = ui.visuals().dark_mode;
        let theme = plant_ui::style::tokens::Tokens::of(dark).history();
        let frame = egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(
                if ui.available_width() < 580. { 12 } else { 28 },
                18,
            ))
            .fill(theme.bg_panel);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8., 8.);
            ui.horizontal_wrapped(|ui| {
                let demand = self.catalog.as_ref().is_some_and(|c| c.on_demand);
                ui.heading(if demand {
                    "模型历史"
                } else {
                    "历史归档"
                });
                if let Some(c) = &self.catalog {
                    ui.colored_label(theme.accent, c.label());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.standalone {
                        close = ui.button("返回工作台").clicked();
                    }
                    retry = ui
                        .add_enabled(!self.loading, egui::Button::new("刷新目录"))
                        .clicked();
                });
            });
            ui.separator();
            if self.loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在读取历史目录…");
                });
                return;
            }
            if let Some(message) = &self.error {
                ui.colored_label(theme.danger, message);
            }
            let Some(c) = &self.catalog else { return };
            ui.horizontal_wrapped(|ui| {
                ui.strong(&c.project);
                ui.weak(format!("MDB {}   ·   命名空间 {}", c.mdb, c.namespace));
            });
            let Some(active) = c.generations.get(self.selected) else {
                ui.label("还没有已发布的历史，请在部署面板完成归档。");
                return;
            };
            let mut db = active.dbnum;
            let compact = ui.available_width() < 560.;
            ui.horizontal_wrapped(|ui| {
                ui.label("数据库");
                egui::ComboBox::from_id_salt("archive-db")
                    .width(106.)
                    .selected_text(db.to_string())
                    .show_ui(ui, |ui| {
                        for n in c
                            .generations
                            .iter()
                            .map(|g| g.dbnum)
                            .collect::<BTreeSet<_>>()
                        {
                            ui.selectable_value(&mut db, n, n.to_string());
                        }
                    });
                if db != active.dbnum {
                    self.selected = c
                        .generations
                        .iter()
                        .position(|g| g.dbnum == db)
                        .unwrap_or(0);
                    self.filter.clear();
                }
                if compact {
                    ui.end_row();
                }
                ui.label("世代");
                let dropdown = egui::ComboBox::from_id_salt("archive-generation")
                    .width(ui.available_width().clamp(170., 350.))
                    .selected_text(c.generations[self.selected].label())
                    .show_ui(ui, |ui| {
                        for (i, g) in c
                            .generations
                            .iter()
                            .enumerate()
                            .filter(|(_, g)| g.dbnum == db)
                        {
                            if ui
                                .selectable_value(&mut self.selected, i, g.label())
                                .on_hover_text(&g.generation)
                                .changed()
                            {
                                self.filter.clear();
                            }
                        }
                    });
                dropdown
                    .response
                    .on_hover_text(&c.generations[self.selected].generation);
            });
            let g = &c.generations[self.selected];
            if c.on_demand {
                ui.weak("打开回放或版本对比时生成所需数据，结果保存在本机。");
            }
            ui.weak(format!(
                "{} 个 SITE   ·   {} 次保存   ·   覆盖 #{} 至 #{}",
                g.sites.len(),
                g.sessions,
                g.first_sesno,
                g.last_sesno
            ));
            let mut root = None;
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 115.).clamp(100., 500.);
                let edit = ui.add_sized(
                    egui::vec2(w, 32.),
                    egui::TextEdit::singleline(&mut self.filter)
                        .align(egui::Align2::LEFT_CENTER)
                        .margin(egui::Margin::symmetric(8, 2))
                        .hint_text("搜索 SITE 名称或输入构件参考号"),
                );
                let id = Id::parse(&self.filter).ok();
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui
                    .add_enabled(
                        id.is_some(),
                        egui::Button::new("按参考号打开").min_size(egui::vec2(103., 32.)),
                    )
                    .clicked()
                    || enter
                {
                    root = id;
                }
            });
            ui.separator();
            let filter = self
                .filter
                .trim()
                .trim_start_matches('=')
                .to_lowercase()
                .replace('/', "_");
            let sites: Vec<_> = g
                .sites
                .iter()
                .filter(|s| {
                    filter.is_empty()
                        || s.refno.to_string().contains(&filter)
                        || s.name
                            .as_deref()
                            .unwrap_or("")
                            .to_lowercase()
                            .replace('/', "_")
                            .contains(&filter)
                })
                .collect();
            if sites.is_empty() {
                ui.weak("没有匹配的 SITE。输入构件参考号，可以在此世代中直接查看。");
            }
            let narrow = ui.available_width() < 510.;
            egui::ScrollArea::vertical()
                .id_salt(("archive-roots", self.selected))
                .auto_shrink([false, false])
                .show_rows(
                    ui,
                    if narrow { 64. } else { 43. },
                    sites.len(),
                    |ui, rows| {
                        for i in rows {
                            let site = sites[i];
                            let h = if narrow { 64. } else { 43. };
                            let (rect, hit) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), h),
                                egui::Sense::click(),
                            );
                            let hover = hit.hovered();
                            if hover {
                                ui.painter().rect_filled(rect, 5., theme.accent_bg);
                            }
                            let name = site
                                .name
                                .as_deref()
                                .filter(|v| !v.trim().is_empty())
                                .unwrap_or("未命名 SITE");
                            let id = site.refno.to_string().replace('_', "/");
                            let noun = if site.noun.is_empty() {
                                "SITE"
                            } else {
                                &site.noun
                            };
                            let font = egui::TextStyle::Body.resolve(ui.style());
                            let line = |body: String, y: f32, secondary: bool| {
                                let mut job = egui::text::LayoutJob::simple_singleline(
                                    body,
                                    font.clone(),
                                    if secondary {
                                        theme.text_secondary
                                    } else {
                                        theme.text_primary
                                    },
                                );
                                job.wrap.max_width = (rect.width() - 102.).max(20.);
                                job.wrap.max_rows = 1;
                                job.wrap.break_anywhere = true;
                                let galley = ui.painter().layout_job(job);
                                ui.painter().galley(
                                    egui::pos2(rect.left() + 9., y - galley.size().y * 0.5),
                                    galley,
                                    theme.text_primary,
                                );
                            };
                            if narrow {
                                line(name.to_string(), rect.center().y - 10., false);
                                line(format!("{noun}  {id}"), rect.center().y + 10., true);
                            } else {
                                line(format!("{noun}   {id}      {name}"), rect.center().y, false);
                            }
                            ui.painter().text(
                                egui::pos2(rect.right() - 12., rect.center().y),
                                egui::Align2::RIGHT_CENTER,
                                "查看历史  ›",
                                font,
                                theme.accent,
                            );
                            if hit
                                .on_hover_text(format!("{name}  ={}", site.refno))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                root = Some(site.refno)
                            }
                            ui.painter().hline(
                                rect.x_range(),
                                rect.bottom(),
                                egui::Stroke::new(1., theme.border),
                            );
                        }
                    },
                );
            if let Some(id) = root {
                self.error = None;
                history.open_archive(
                    c.client(base, self.selected),
                    Position {
                        root: id.to_string(),
                        scope: Some(Scope::Subtree),
                        replay: true,
                        zoom: 1.,
                        ..Default::default()
                    },
                    bridge,
                );
            }
        });
        if retry {
            self.load(bridge, base)
        }
        if close {
            self.close()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Req;
    use crate::history_api::{Job, Query, Reply};
    use plant_ui::history::Timeline;
    use std::sync::mpsc;
    #[test]
    fn demand_catalog_has_explicit_mode_and_keeps_revision() {
        let mut c = catalog();
        assert!(!c.on_demand);
        c.on_demand = true;
        assert!(c.validate().is_err());
        c.offline = false;
        c.validate().unwrap();
        assert_eq!(c.label(), "按需生成");
        let pin = c.client("", 0).archive.unwrap();
        assert!(pin.on_demand);
        assert_eq!(pin.revision, c.generations[0].revision);
    }

    fn catalog() -> Catalog {
        let mut c:Catalog=serde_json::from_value(serde_json::json!({
            "offline":true, "project":"AMS","mdb":"/ALL","namespace":"1516",
            "generations":[
                {"dbnum":8000,"generation":"old","current":false,"first_sesno":5,"last_sesno":731,"sessions":727,"sites":[{"refno":"24384_22399","noun":"SITE","name":"/1RX03-EQUI"}],"revision":"v1"},
                {"dbnum":8000,"generation":"current","current":true,"first_sesno":5,"last_sesno":727,"sessions":723,"sites":[{"refno":"24384/22399","noun":"SITE","name":null}],"revision":"v2"}
            ]
        })).unwrap();
        c.validate().unwrap();
        c
    }
    fn channels() -> (Bridge, mpsc::Receiver<Req>) {
        let (req, rx) = mpsc::channel();
        let (evt_tx, evt) = mpsc::channel();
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
    fn next(rx: &mpsc::Receiver<Req>) -> Box<Job> {
        let Req::History(job) = rx.try_recv().unwrap() else {
            panic!("expected history query")
        };
        job
    }
    #[test]
    fn archive_cursor_and_generation_survive_selection() {
        let c = catalog();
        assert!(c.generations[0].current);
        assert_eq!(c.resolve(Some(8000), None, None).unwrap(), 0);
        let query = "?history_source=archive&generation=old&dbnum=8000&unit_refno=24384_22399&scope=subtree&playback=1&cursor=727";
        assert!(requested(query));
        let (db, generation, pos) = deep_link(query).unwrap().unwrap();
        let i = c.resolve(db, generation.as_deref(), None).unwrap();
        assert_eq!(i, 1);
        let (b, rx) = channels();
        let mut history = History::default();
        history.open_archive(c.client("local", i), pos, &b);
        let job = next(&rx);
        let Query::Timeline(root, Some(8000), Some(Scope::Subtree)) = job.query else {
            panic!("wrong scope")
        };
        assert_eq!(
            job.client.archive.as_ref().unwrap(),
            &c.generations[1].pin(false)
        );
        history.receive(
            job.token,
            Ok(Box::new(Reply::Timeline(Timeline {
                root,
                db: 8000,
                noun: "SITE".into(),
                unit: None,
                scope: Scope::Subtree,
                saves: vec![
                    plant_ui::history::Save {
                        sesno: 724,
                        ..Default::default()
                    },
                    plant_ui::history::Save {
                        sesno: 727,
                        ..Default::default()
                    },
                ]
                .into(),
                warnings: vec![],
            }))),
            &b,
        );
        let frame = next(&rx);
        assert!(matches!(frame.query,Query::Frame(ref load) if load.sesno==727));
        assert_eq!(frame.client.archive.unwrap().generation, "old");
        history.open_archive(
            c.client("local", 0),
            Position {
                root: root.to_string(),
                replay: true,
                ..Default::default()
            },
            &b,
        );
        let active = next(&rx);
        assert_eq!(active.client.archive.unwrap().generation, "current");
        history.receive(frame.token, Err(anyhow::anyhow!("late response")), &b);
        assert!(history.studio.unwrap().error.is_none());
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn archive_link_never_silently_changes_source() {
        let mut c = catalog();
        assert!(deep_link("?history_source=archive&unit_refno=24384_22399&playback=1").is_err());
        assert!(deep_link("?history_source=archive&unit_refno=24384_22399&generation=old&dbnum=0x80&cursor=727").is_err());
        assert!(c.resolve(Some(8000), Some("absent"), None).is_err());
        assert!(c.resolve(Some(7998), Some("old"), None).is_err());
        c.generations[1].current = true;
        assert!(c.validate().is_err());
        c.generations[1].current = false;
        c.generations[1].generation = "current".into();
        assert!(c.validate().is_err());
    }
    #[test]
    fn archive_catalog_does_not_start_live_traffic_or_accept_a_cancelled_request() {
        let mut browser = Browser {
            standalone: true,
            ..Default::default()
        };
        let (b, rx) = channels();
        let mut history = History::default();
        let mut vm = Default::default();
        browser.load(&b, "sample");
        let Req::HistoryCatalog(token, base) = rx.try_recv().unwrap() else {
            panic!("wrong request")
        };
        assert_eq!(base, "sample");
        browser.load(&b, "sample");
        let Req::HistoryCatalog(latest, _) = rx.try_recv().unwrap() else {
            panic!("wrong request")
        };
        browser.receive(token, Ok(catalog()), "sample", &mut vm, &mut history, &b);
        assert!(browser.catalog.is_none());
        browser.receive(latest, Ok(catalog()), "sample", &mut vm, &mut history, &b);
        assert_eq!(vm.project, "AMS");
        assert!(browser.catalog.is_some());
        assert!(history.studio.is_none());
        assert!(rx.try_recv().is_err());
    }
}
