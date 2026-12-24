//! 可访问的网页工作台只发送当前页可见树行及允许公开的属性。
//! 按钮对应的命令只由当前视图模型解析；浏览器不提供任意构件编号。
use plant_ui::{
    Cmd, ModelAction,
    vm::{PropsVm, TreeVm, WorkbenchVm},
    workbench::Pane,
};
use serde_json::{Value, json};

const PAGE: usize = 60;

fn snapshot(vm: &WorkbenchVm, offset: usize, blocked: bool) -> Value {
    if blocked {
        return json!({"blocked":true,"status":"请先关闭工作台中的弹窗"});
    }
    let rows = match &vm.tree {
        TreeVm::Ready(rows) => rows.as_slice(),
        _ => &[],
    };
    let start = offset.min(rows.len().saturating_sub(1) / PAGE * PAGE);
    let tree = rows.iter().skip(start).take(PAGE).map(|row| json!({
        "id":row.path_id.to_string(),
        "name":format!("{} {} {}",row.noun,row.name,row.refno.to_e3d_id()),
        "level":usize::from(row.depth)+1,
        "expanded":row.expandable,
        "selected":vm.selection.contains(row.refno),
        "loading":row.loading,
        "state":vm.display_issues.get(&row.refno).map(|e|e.message()).unwrap_or(match row.visibility {
            plant_ui::vm::RowVisibility::Shown=>"已显示",
            plant_ui::vm::RowVisibility::Hidden=>"已隐藏",
            plant_ui::vm::RowVisibility::Partial=>"部分可见",
            plant_ui::vm::RowVisibility::Unloaded=>"未加载"
        })
    })).collect::<Vec<_>>();
    let id = vm.selection.primary();
    let mut props = Vec::new();
    let attr_status = match &vm.props {
        PropsVm::Ready(data) if id == Some(data.refno) => {
            for field in data
                .common
                .iter()
                .chain(&data.attrs)
                .chain(&data.udas)
                .filter(|r| !r.restricted())
            {
                props.push(json!([field.key, field.value]));
            }
            if props.is_empty() {
                "暂无可读属性"
            } else {
                "主项属性"
            }
        }
        _ if id.is_none() => "选择构件后可读属性",
        PropsVm::Failed(_) => "属性读取失败",
        PropsVm::Verdict(_) => "暂无可读属性",
        _ => "属性加载中",
    };
    let status = if !vm.data_source_ok {
        "模型服务未连接".to_owned()
    } else if let Some(id) = id {
        format!(
            "已选 {} 项，主项 {} {}，{}，{attr_status}",
            vm.selection.len(),
            vm.selected_name(),
            id.to_e3d_id(),
            vm.selection_status()
        )
    } else {
        vm.selection_status()
    };
    let ready = vm.data_source_ok && vm.view3d.as_ref().is_some_and(|v| v.live);
    json!({"blocked":false,"start":start,"total":rows.len(),"pageSize":PAGE,"rows":tree,"props":props,
        "status":status,"attrStatus":attr_status,"project":vm.project,
        "canAct":ready && id.is_some() && vm.display.pending==0,
        "canExpand":vm.tree_filter.trim().is_empty() && vm.tree_scope==plant_ui::workbench::tree::TreeScope::All,
        "retry":ready && vm.display.pending==0 && vm.selected_issue().is_some(),
        "busy":vm.display.pending>0,
        "hasPrimary":id.is_some(),"connected":vm.data_source_ok})
}

fn command(vm: &WorkbenchVm, offset: usize, action: &str, blocked: bool) -> Option<Cmd> {
    if blocked || vm.shortcuts_blocked || vm.hole_picking {
        return None;
    }
    if action == "logs" {
        return Some(Cmd::FocusPane(Pane::Logs));
    }
    if !vm.data_source_ok {
        return None;
    }
    if let Some((op, key)) = action.split_once(':') {
        let TreeVm::Ready(rows) = &vm.tree else {
            return None;
        };
        let path_id = key.parse::<u64>().ok()?;
        let row = rows
            .iter()
            .skip(offset)
            .take(PAGE)
            .find(|row| row.path_id == path_id)?;
        return match op {
            "expand"
                if row.expandable.is_some()
                    && !row.loading
                    && vm.tree_filter.trim().is_empty()
                    && vm.tree_scope == plant_ui::workbench::tree::TreeScope::All =>
            {
                Some(Cmd::ToggleExpand(row.refno))
            }
            "select" => Some(Cmd::SelectElement(row.refno)),
            "toggle" => {
                let mut selection = vm.selection.clone();
                selection.toggle(row.refno);
                Some(Cmd::SetSelection(selection))
            }
            _ => None,
        };
    }
    let id = vm.selection.primary()?;
    if action == "props" {
        return Some(Cmd::FocusPane(Pane::Properties));
    }
    if !vm.view3d.as_ref().is_some_and(|v| v.live) || vm.display.pending > 0 {
        return None;
    }
    match action {
        "show" | "hide" => Some(Cmd::Model(ModelAction::SetVisible {
            refnos: vm.selection.to_vec(),
            visible: action == "show",
        })),
        "focus" => Some(Cmd::FocusTreeScope(id)),
        "retry" => vm.retry_selection(),
        _ => None,
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use super::*;
    use std::cell::RefCell;
    use web_time::{Duration, Instant};

    #[wasm_bindgen::prelude::wasm_bindgen(inline_js = r#"
export function plantAccessIntent() {
    const host = document.getElementById('wb-access');
    if (!host || !host.dataset.intent) return '';
    const value = host.dataset.intent;
    delete host.dataset.intent;
    return value;
}
export function plantAccessPublish(snapshot) {
    const host = document.getElementById('wb-access');
    if (host) host.dispatchEvent(new CustomEvent('workbench-update', {detail: snapshot}));
}
"#)]
    extern "C" {
        #[wasm_bindgen::prelude::wasm_bindgen(js_name=plantAccessIntent)]
        fn intent() -> String;
        #[wasm_bindgen::prelude::wasm_bindgen(js_name=plantAccessPublish)]
        fn publish(snapshot: &str);
    }

    #[derive(Default)]
    struct Mirror {
        previous: Option<Value>,
        selection: Vec<plant_ui::RefU64>,
        project: Option<(String, String, String, String)>,
        offset: usize,
        version: u32,
        last: Option<Instant>,
        dark: Option<bool>,
    }
    thread_local! {static STATE: RefCell<Mirror> = RefCell::new(Mirror::default());}

    pub(crate) fn update(ui: &egui::Ui, vm: &WorkbenchVm, dark: bool, cmds: &mut Vec<Cmd>) {
        let blocked = vm.shortcuts_blocked
            || !ui.is_enabled()
            || ui.memory(|m| m.top_modal_layer().is_some())
            || egui::Popup::is_any_open(ui.ctx())
            || vm.hole_picking;
        STATE.with_borrow_mut(|state| {
            let input = intent();
            let now = Instant::now();
            let interval = Duration::from_millis(150);
            if input.is_empty()
                && state.dark == Some(dark)
                && state
                    .previous
                    .as_ref()
                    .is_some_and(|last| last["blocked"] == blocked)
                && let Some(last) = state.last
                && now.duration_since(last) < interval
            {
                ui.ctx()
                    .request_repaint_after(interval.saturating_sub(now.duration_since(last)));
                return;
            }
            state.last = Some(now);
            let project = (
                vm.user.clone(),
                vm.project.clone(),
                vm.project_code.clone(),
                vm.access_point.mdb.clone(),
            );
            let changed = state.project.as_ref() != Some(&project);
            if changed {
                state.offset = 0;
                state.project = Some(project);
            }
            let selection_changed = !state.selection.iter().copied().eq(vm.selection.iter());
            if selection_changed {
                state.selection = vm.selection.to_vec();
            }
            let mut value = snapshot(vm, state.offset, blocked);
            let mut redraw =
                changed || selection_changed || state.previous.as_ref() != Some(&value);
            if !blocked
                && !redraw
                && let Some((version, action)) = input.split_once('|')
                && version.parse::<u32>().ok() == Some(state.version)
            {
                if matches!(action, "next" | "prev") {
                    state.offset = if action == "next" {
                        state.offset.saturating_add(PAGE)
                    } else {
                        state.offset.saturating_sub(PAGE)
                    };
                    value = snapshot(vm, state.offset, blocked);
                    redraw = true;
                } else if let Some(cmd) = command(vm, state.offset, action, blocked) {
                    cmds.push(cmd);
                    ui.ctx().request_repaint();
                }
            }
            if redraw || state.dark != Some(dark) {
                state.dark = Some(dark);
                state.version = state.version.wrapping_add(1);
                if !blocked {
                    state.offset = value["start"].as_u64().unwrap_or(0) as usize;
                }
                publish(
                    &json!({"version":state.version,"data":value,"dark":dark,"reset":changed})
                        .to_string(),
                );
                state.previous = Some(value);
            }
        });
    }
}
#[cfg(target_arch = "wasm32")]
pub(crate) use browser::update;

#[cfg(test)]
mod tests {
    use super::*;
    use plant_ui::{
        RefU64,
        vm::{PropKind, PropRowVm, PropsDataVm, Selection},
    };
    #[test]
    fn accessible_tree_preserves_full_path_ids_and_restricts_commands_to_current_page() {
        let rows = (0..=PAGE)
            .map(|i| plant_ui::vm::TreeRowVm {
                path_id: u64::MAX - i as u64,
                refno: RefU64(i as u64 + 1),
                depth: 1,
                name: format!("管道 {i}"),
                full_name: String::new(),
                noun: "PIPE".into(),
                expandable: Some(false),
                loading: false,
                visibility: plant_ui::vm::RowVisibility::Unloaded,
                next_visible: true,
                load_failed: false,
                visibility_unknown: false,
                dimension_branch: None,
                parent: None,
                group: None,
                unresolved: 0,
                group_view_unsupported: false,
            })
            .collect();
        let mut vm = WorkbenchVm {
            data_source_ok: true,
            tree: TreeVm::Ready(rows),
            ..Default::default()
        };
        let page = snapshot(&vm, 0, false);
        assert_eq!(page["rows"][0]["id"], u64::MAX.to_string());
        assert_eq!(page["rows"].as_array().unwrap().len(), PAGE);
        assert_eq!(
            snapshot(&vm, usize::MAX, false)["rows"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let key = format!("expand:{}", u64::MAX);
        assert!(matches!(
            command(&vm, 0, &key, false),
            Some(Cmd::ToggleExpand(RefU64(1)))
        ));
        assert!(command(&vm, PAGE, &key, false).is_none());
        vm.tree_filter = "PIPE".into();
        assert!(command(&vm, 0, &key, false).is_none());
        vm.selection = Selection::single(RefU64(2));
        assert!(
            matches!(command(&vm,0,&format!("toggle:{}",u64::MAX),false),Some(Cmd::SetSelection(next)) if next.len()==2)
        );
    }

    #[test]
    fn accessible_properties_follow_identity_and_exclude_restricted_fields() {
        let mut vm = WorkbenchVm::default();
        vm.selection = Selection::single(RefU64(1));
        let row = |key: &str, value: &str| PropRowVm {
            key: key.into(),
            attr: key.into(),
            value: value.into(),
            kind: PropKind::ReadOnly,
            muted: false,
        };
        vm.props = PropsVm::Ready(PropsDataVm {
            refno: RefU64(1),
            attrs: vec![row("BORE", "150 mm"), row(":SECRET", "private-value")],
            ..Default::default()
        });
        let value = snapshot(&vm, 0, false);
        assert!(value.to_string().contains("150 mm"));
        assert!(!value.to_string().contains("private-value"));
        assert!(!snapshot(&vm, 0, true).to_string().contains("150 mm"));
        vm.selection = Selection::single(RefU64(2));
        assert!(!snapshot(&vm, 0, false).to_string().contains("150 mm"));
        assert!(command(&vm, 0, "select:99", false).is_none());
        assert!(command(&vm, 0, "logs", true).is_none());
        assert!(command(&vm, 0, "show", false).is_none());
    }
}
#[cfg(target_arch = "wasm32")]
pub(super) fn begin_history_controls(ctx: &egui::Context) -> Option<web_sys::Element> {
    let canvas = web_sys::window()?
        .document()?
        .get_element_by_id("rs-plant")?;
    if !canvas.has_attribute("data-history-probe") {
        return None;
    }
    plant_ui::history::targets::begin(ctx);
    Some(canvas)
}

#[cfg(target_arch = "wasm32")]
pub(super) fn publish_history_controls(ctx: &egui::Context, canvas: &web_sys::Element) {
    let visible = plant_ui::history::targets::take(ctx);
    if let Ok(json) = serde_json::to_string(&visible)
        && canvas.get_attribute("data-history-targets").as_deref() != Some(json.as_str())
    {
        let _ = canvas.set_attribute("data-history-targets", &json);
    }
}
