//! 三维提资的只读增量预览和会话复核。两个提资窗口共用同一份逻辑。
use std::collections::HashSet;

use serde::Deserialize;

use super::{
    DeletionCandidate, Density, PreviewLayerChoice, PreviewStatus, PreviewTab, PublishPreviewData,
    PublishRequest, State, Status, Tokens, normalize_refno_literal, widgets,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct TargetSession {
    pub dbnum: u32,
    pub target_sesno: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct IncrementPreview {
    #[serde(default)]
    pub room_assignments:Option<AssignmentReport>,
    renamed: Vec<Rename>,
    name_keyed: Option<NameKeyed>,
}

#[derive(Debug,Clone,Default,PartialEq,Eq,Deserialize)]
pub struct AssignmentReport {
    pub revision:String,
    pub corrections:std::collections::BTreeMap<String,String>,
    pub values:std::collections::BTreeMap<String,AssignmentValue>,
}
#[derive(Debug,Clone,PartialEq,Eq,Deserialize)]
pub struct AssignmentValue {
    pub original:Option<String>,
    pub effective:Option<String>,
    pub source:String,
}
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Rename {
    refno: String,
    #[serde(rename = "type", default)]
    noun: String,
    old: String,
    new: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct Unit {
    refno: String,
    #[serde(rename = "type", alias = "noun")]
    noun: String,
    name: String,
    changes: Vec<String>,
    baseline_problem: Option<String>,
    superseded_refno: Option<String>,
    renamed_from: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct Legacy {
    skipped: Vec<Unit>,
    resent: Vec<Unit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Duplicate {
    dbnum: u32,
    side: String,
    name: String,
    refnos: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct Skipped {
    unnamed: usize,
    auto_named: usize,
    unnamed_units: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct NameKeyed {
    used: bool,
    reason: Option<String>,
    #[serde(default)]
    targets: Vec<TargetSession>,
    #[serde(default)]
    skipped: Vec<Unit>,
    #[serde(default)]
    resent: Vec<Unit>,
    #[serde(default)]
    first_publish: Vec<Unit>,
    #[serde(default)]
    deleted: Vec<Unit>,
    #[serde(default)]
    legacy: Legacy,
    #[serde(default)]
    duplicates: Vec<Duplicate>,
    #[serde(default)]
    skipped_elements: Skipped,
    #[serde(default)]
    dropped_deletes: Vec<String>,
    #[serde(default)]
    warnings: Vec<String>,
}

impl IncrementPreview {
    pub fn used(&self) -> bool {
        self.name_keyed.as_ref().is_some_and(|n| n.used)
    }

    pub fn has_name_details(&self) -> bool {
        self.name_keyed.is_some()
    }
}

#[derive(Debug)]
pub(super) struct PreviewGuard {
    request: PublishRequest,
    pub(super) targets: Vec<TargetSession>,
    suppressed: HashSet<String>,
    pub(super) stale: bool,
}

impl PreviewGuard {
    pub(super) fn matches(&self, request: &PublishRequest) -> bool {
        self.request.category == request.category
            && self.request.design_phase == request.design_phase
            && self.request.elements == request.elements
    }

    pub(super) fn suppresses(&self, id: &str) -> bool {
        normalize_refno_literal(id).is_some_and(|id| self.suppressed.contains(&id))
    }

    fn new(request: &PublishRequest, preview: &NameKeyed) -> Self {
        let mut dbs = HashSet::new();
        let valid = !preview.targets.is_empty()
            && preview
                .targets
                .iter()
                .all(|t| t.dbnum != 0 && t.target_sesno != 0 && dbs.insert(t.dbnum));
        let suppressed = preview
            .dropped_deletes
            .iter()
            .chain(
                preview
                    .skipped
                    .iter()
                    .chain(&preview.resent)
                    .filter_map(|u| u.superseded_refno.as_ref()),
            )
            .filter_map(|id| normalize_refno_literal(id))
            .collect();
        Self {
            request: request.clone(),
            targets: preview.targets.clone(),
            suppressed,
            stale: !valid,
        }
    }
}

impl State {
    pub fn adopt_preview(&mut self, epoch: u64, result: Result<PublishPreviewData, String>) {
        if epoch != self.preview_epoch
            || !self.preview_open
            || !matches!(self.preview_status, PreviewStatus::Loading)
        {
            return;
        }
        let Some(request) = self.preview_request.as_ref() else {
            return;
        };
        match result {
            Ok(mut data) => {
                self.preview_layer = PreviewLayerChoice::Datacenter;
                self.preview_selected_instance =
                    (!data.datacenter.instances.is_empty()).then_some(0);
                if let Some(view) = &data.increment {
                    if let Some(report) = view.name_keyed.as_ref().filter(|n| n.used) {
                        let guard = PreviewGuard::new(request, report);
                        if guard.stale {
                            data.warnings
                                .push("没有有效的目标会话，请重新预览后提交".into());
                        }
                        self.preview_guard = Some(guard);
                    }
                    if view.used()
                        || !view.renamed.is_empty()
                        || data.datacenter.instances.is_empty()
                    {
                        self.preview_tab = PreviewTab::Increment;
                    }
                }
                self.preview_status = PreviewStatus::Ready(data.into());
            }
            Err(reason) => self.preview_status = PreviewStatus::Failed(reason),
        }
    }

    pub fn set_candidates(&mut self, mut candidates: Vec<DeletionCandidate>) {
        if let Some(guard) = &self.preview_guard
            && self
                .pending_request
                .as_ref()
                .is_some_and(|r| guard.matches(r))
        {
            for candidate in &mut candidates {
                if guard.suppresses(&candidate.id) {
                    candidate.selected = false;
                }
            }
        }
        self.deletion_candidates = candidates;
    }

    pub fn mark_preview_stale(&mut self, request: &PublishRequest) {
        if let Some(guard) = &mut self.preview_guard
            && guard.matches(request)
            && request.preview_targets.as_ref() == Some(&guard.targets)
        {
            guard.stale = true;
            self.preview_status =
                PreviewStatus::Failed("目标会话已变化或无法复核，请重新预览后提交".into());
        }
    }

    pub(crate) fn preview_blocked(&self, request: &PublishRequest) -> Option<&'static str> {
        if self.preview_open && matches!(self.preview_status, PreviewStatus::Loading) {
            return Some("预览正在提取，请稍候");
        }
        self.preview_guard
            .as_ref()
            .filter(|g| g.stale && g.matches(request))
            .map(|_| "名称预览已失效，请重新预览后提交")
    }

    pub(crate) fn needs_new_preview(&self) -> bool {
        self.preview_guard
            .as_ref()
            .is_some_and(|g| g.stale && g.matches(&self.request))
    }

    pub(crate) fn preview_label(&self) -> &'static str {
        if self.needs_new_preview() {
            "重新预览"
        } else {
            "预览"
        }
    }

    pub fn endpoint_changed(&mut self) {
        self.clear_receipt();
        self.reset_preview();
        self.pending_request = None;
        self.delete_confirmation_open = false;
        self.deletion_candidates.clear();
    }

    pub fn reset_preview(&mut self) {
        self.preview_epoch = self.preview_epoch.wrapping_add(1);
        self.preview_request = None;
        self.preview_open = false;
        self.preview_guard = None;
        self.preview_status = PreviewStatus::Idle;
    }
}

pub(super) fn show(ui: &mut egui::Ui, t: &Tokens, d: Density, view: Option<&IncrementPreview>) {
    let Some(view) = view else {
        ui.colored_label(
            t.warn,
            "未取得增量预览，无法确认本次跳过、重发或删除的内容。",
        );
        return;
    };
    egui::ScrollArea::vertical()
        .id_salt("publish-increment")
        .show(ui, |ui| {
            if let Some(report)=&view.room_assignments {
                ui.strong(format!("生效房间归属 · {} 个人工指定",report.corrections.len()));
                for (id,code) in &report.corrections{
                    let original=report.values.get(id).and_then(|v|v.original.as_deref()).unwrap_or("未指定");
                    ui.label(format!("{id}    原值 {original} → 人工指定 {code}"));
                }
                ui.collapsing("查看专业默认取值",|ui|{
                    for (id,row) in &report.values{
                        if row.source!="manual"{ui.label(format!("{}   {}",id,row.effective.as_deref().unwrap_or("无房间码")));}
                    }
                });
                ui.separator();
            }
            let n = view.name_keyed.as_ref();
            if let Some(report) = n.filter(|r| r.used) {
                ui.horizontal_wrapped(|ui| {
                    ui.add(widgets::status_tag(t, d, "按名称提资", Status::Success));
                    for target in &report.targets {
                        ui.label(format!(
                            "DB {} · 目标会话 {}",
                            target.dbnum, target.target_sesno
                        ));
                    }
                });
                ui.label("提交前会复核目标会话。待删除项以确认窗口的勾选为准。");
                for warning in &report.warnings {
                    ui.colored_label(t.warn, warning);
                }
                for dup in &report.duplicates {
                    let side = if dup.side == "base" {
                        "基准侧"
                    } else {
                        "目标侧"
                    };
                    ui.colored_label(
                        t.warn,
                        format!(
                            "DB {} · {side}重名 {} · {}",
                            dup.dbnum,
                            dup.name,
                            dup.refnos.join("、")
                        ),
                    );
                }
                let s = &report.skipped_elements;
                if s.unnamed + s.auto_named + s.unnamed_units > 0 {
                    ui.label(format!(
                        "无名称构件 {} · 自动命名构件 {} · 无真实名称单元 {}",
                        s.unnamed, s.auto_named, s.unnamed_units
                    ));
                }
                if !report.dropped_deletes.is_empty() {
                    ui.label(format!(
                        "已接替或过期，不推送删除 · {}",
                        report.dropped_deletes.join("、")
                    ));
                }
                for (label, rows) in [
                    ("跳过", &report.skipped),
                    ("重发", &report.resent),
                    ("首次提资", &report.first_publish),
                    ("删除", &report.deleted),
                    ("沿用原判断 · 跳过", &report.legacy.skipped),
                    ("沿用原判断 · 发送", &report.legacy.resent),
                ] {
                    egui::CollapsingHeader::new(format!("{label} ({})", rows.len()))
                        .id_salt(label)
                        .default_open(!rows.is_empty() && rows.len() <= 20)
                        .show(ui, |ui| {
                            for row in rows {
                                ui.horizontal_wrapped(|ui| {
                                    ui.strong(&row.name);
                                    ui.label(format!("{}  {}", row.noun, row.refno));
                                    if let Some(old) = &row.superseded_refno {
                                        ui.colored_label(t.accent, format!("接替 {old}"));
                                    }
                                    if let Some(old) = &row.renamed_from {
                                        ui.label(format!("原名 {old}"));
                                    }
                                    if let Some(reason) = &row.baseline_problem {
                                        ui.colored_label(t.warn, format!("基准异常 · {reason}"));
                                    }
                                });
                                for change in &row.changes {
                                    ui.label(change);
                                }
                            }
                        });
                }
            } else {
                ui.colored_label(
                    t.warn,
                    n.and_then(|r| r.reason.as_deref())
                        .unwrap_or("当前服务仅返回改名影响，未提供按名称提资明细。"),
                );
            }
            ui.separator();
            ui.strong(format!("改名 ({})", view.renamed.len()));
            for row in &view.renamed {
                ui.label(format!(
                    "{}  {} · 删除旧编码 {} → 发送新编码 {}",
                    row.noun, row.refno, row.old, row.new
                ));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_publish::{DesignPhase, PublishCategory, PublishElement};
    use serde_json::json;

    fn state() -> State {
        let mut state = State::default();
        state.request.title = "测试".into();
        state.request.elements.push(PublishElement {
            refno: 12_u64.into(),
            name: "/A".into(),
        });
        state
    }

    fn publish_preview(sesno: u32) -> PublishPreviewData {
        let increment: IncrementPreview = serde_json::from_value(json!({
            "renamed": [{"refno": "1/11", "type":"EQUI", "old":"A", "new":"B"}],
            "name_keyed": {
                "used": true,
                "targets": [{"dbnum":8000,"target_sesno":sesno}],
                "skipped":[{"name":"/S","refno":"1/4","superseded_refno":"1/1"}],
                "resent":[{"name":"/T","refno":"1/5","changes":["成员尺寸变化"],"superseded_refno":"1/2"}],
                "first_publish":[{"name":"/F","refno":"1/6"}],
                "legacy":{"skipped":[{"refno":"1/7"}],"resent":[{"refno":"1/8"}]},
                "deleted":[{"name":"/D","refno":"1/9"}],
                "dropped_deletes":["1/3"],
                "duplicates":[{"dbnum":8000,"name":"D","side":"base","refnos":["1/2","1/3"]}]
            }
        })).unwrap();
        PublishPreviewData {
            increment: Some(increment),
            ..Default::default()
        }
    }

    fn refresh(s: &mut State, n: u32) {
        s.start_preview().unwrap();
        s.adopt_preview(s.preview_epoch, Ok(publish_preview(n)));
        assert_eq!(s.preview_tab, PreviewTab::Increment);
    }

    #[test]
    fn only_actual_selections_survive_and_every_reviewed_id_is_retained() {
        let mut s = state();
        refresh(&mut s, 10);
        let initial = s.request.clone();
        s.start_lookup();
        s.set_candidates(
            ["1_1", "1/2", "1/3", "1/9", "1/10"]
                .map(|id| DeletionCandidate {
                    id: id.to_owned(),
                    name: "".into(),
                    selected: true,
                })
                .to_vec(),
        );
        assert_eq!(
            s.deletion_candidates
                .iter()
                .map(|c| c.selected)
                .collect::<Vec<_>>(),
            [false, false, false, true, true]
        );
        s.deletion_candidates[0].selected = true;
        s.deletion_candidates[4].selected = false;
        let request = s.confirmed_request().unwrap();
        assert_eq!(request.delete_refnos, ["1/9"]);
        assert_eq!(
            request.reviewed_delete_refnos,
            ["1_1", "1/2", "1/3", "1/9", "1/10"]
        );
        assert_eq!(
            request.preview_targets.unwrap(),
            [TargetSession {
                dbnum: 8000,
                target_sesno: 10
            }]
        );
        assert_eq!(s.pending_request, Some(initial));
        assert!(s.start_preview().is_none());
    }

    #[test]
    fn stale_rejection_requires_a_new_valid_preview_even_after_retry_failure() {
        let mut s = state();
        refresh(&mut s, 10);
        s.pending_request = Some(s.request.clone());
        let request = s.confirmed_request().unwrap();
        s.mark_preview_stale(&request);
        assert!(s.confirmed_request().is_none());
        s.pending_request = None;
        assert_eq!(s.request.title, "测试");
        assert_eq!(s.preview_label(), "重新预览");
        s.start_preview().unwrap();
        s.adopt_preview(s.preview_epoch, Err("断开".into()));
        assert!(s.preview_blocked(&s.request).is_some());
        s.start_preview().unwrap();
        s.adopt_preview(s.preview_epoch, Ok(PublishPreviewData::default()));
        assert!(s.preview_blocked(&s.request).is_some());
        refresh(&mut s, 0);
        assert!(s.preview_blocked(&s.request).is_some());
        refresh(&mut s, 11);
        assert!(s.preview_blocked(&s.request).is_none());
        s.pending_request = Some(s.request.clone());
        assert_eq!(
            s.confirmed_request().unwrap().preview_targets.unwrap()[0].target_sesno,
            11
        );
    }

    #[test]
    fn old_responses_and_other_scopes_never_supply_targets() {
        let mut s = state();
        s.start_preview().unwrap();
        let first = s.preview_epoch;
        s.start_preview().unwrap();
        s.adopt_preview(first, Ok(publish_preview(10)));
        assert!(matches!(s.preview_status, PreviewStatus::Loading));
        s.adopt_preview(s.preview_epoch, Ok(publish_preview(14)));
        s.adopt_preview(s.preview_epoch, Ok(publish_preview(15)));
        assert_eq!(
            s.preview_guard.as_ref().unwrap().targets[0].target_sesno,
            14
        );
        let original = s.request.clone();
        for changed in [
            PublishRequest {
                category: PublishCategory::Ventilation,
                ..original.clone()
            },
            PublishRequest {
                design_phase: DesignPhase::Preliminary,
                ..original.clone()
            },
            PublishRequest {
                elements: vec![],
                ..original.clone()
            },
        ] {
            s.pending_request = Some(changed);
            assert!(s.confirmed_request().unwrap().preview_targets.is_none());
        }
        s.reset_preview();
        s.pending_request = Some(original);
        assert!(s.confirmed_request().unwrap().preview_targets.is_none());
    }
}
