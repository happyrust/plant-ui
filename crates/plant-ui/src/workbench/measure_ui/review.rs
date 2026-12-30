use super::*;
use exchange::Command as C;
#[derive(Default, Clone)]
pub(super) struct Fields {
    task: String,
    issue: String,
    import: String,
    unscoped: bool,
    name: String,
    confirm: Option<(String, u64, Option<String>)>,
}
pub(super) fn panel(
    ui: &mut Ui,
    vm: &WorkbenchVm,
    f: &mut Fields,
    t: &Tokens,
    d: Density,
    cmds: &mut Vec<Cmd>,
) {
    let s = &vm.measurement;
    let x = &s.exchange;
    fn emit(cmds: &mut Vec<Cmd>, c: C) {
        send(cmds, Action::Exchange(c))
    }
    if x.pending.is_some() {
        ui.spinner();
        return;
    }
    controls::section(ui, t, d, "Web 文件 · V7");
    ui.horizontal_wrapped(|ui| {
        if primary(ui, t, d, "导出 JSON", true).clicked() {
            emit(cmds, C::Export)
        }
        if ui.button("备份本机").clicked() {
            emit(cmds, C::Backup)
        }
    });
    ui.collapsing("导入 Web 测量与批注", |ui| {
        ui.label("粘贴 Plant UI 快照或 Web V1 至 V7 工具 JSON。读数按历史值导入。");
        if ui
            .add(
                egui::TextEdit::multiline(&mut f.import)
                    .desired_rows(3)
                    .desired_width(ui.available_width()),
            )
            .changed()
        {
            f.unscoped = false;
        }
        ui.checkbox(
            &mut f.unscoped,
            format!("已核对无范围 Web 文件属于 {}，只导入历史", vm.project),
        );
        if primary(ui, t, d, "导入为历史", !f.import.trim().is_empty()).clicked() {
            let raw = f.import.clone();
            emit(
                cmds,
                if f.unscoped {
                    C::ImportHistory(raw)
                } else {
                    C::Import(raw)
                },
            );
            f.unscoped = false;
        }
        if let Some(v) = &x.imported {
            if ui.button("复制原文").clicked() {
                copy(ui, v.to_string())
            }
            if v.get("plantScope").is_some()
                && v.get("dimensionDocument").is_some()
                && ui.button("备份并恢复导入尺寸").clicked()
            {
                emit(cmds, C::RestoreImport)
            }
        }
    });
    if !x.message.is_empty() {
        controls::message(ui, t, d, &x.message, x.conflict);
    }
    controls::section(ui, t, d, "校审任务");
    if !vm.user_profile.authenticated {
        ui.label("登录后可核对任务与个人收藏。");
        return;
    }
    ui.add(egui::TextEdit::singleline(&mut f.task).hint_text("校审任务编号"));
    if ui.button("读取校审任务").clicked() {
        f.confirm = None;
        emit(cmds, C::Load(f.task.clone()))
    }
    if let Some(snapshot) = &x.snapshot {
        ui.label(&x.summary);
        let count = |k: &str| snapshot[k].as_array().map_or(0, Vec::len);
        ui.label(format!(
            "本节点个人批注 {} · 测量 {} · 单据尺寸 {}",
            [
                "annotations",
                "cloudAnnotations",
                "rectAnnotations",
                "obbAnnotations"
            ]
            .iter()
            .map(|k| count(k))
            .sum::<usize>(),
            count("measurements"),
            x.remote.as_ref().map_or(0, |d| d.records.len())
        ));
        if ui.button("复制个人快照").clicked() {
            copy(ui, snapshot.to_string())
        }
        if x.remote.is_some() && ui.button("备份本机后恢复云端").clicked() {
            f.confirm = None;
            emit(cmds, C::Restore)
        }
        if let Some(rows) = snapshot["measurements"].as_array() {
            for item in rows {
                if let Some(id) = item["sourceAnnotationId"].as_str()
                    && let Ok(values) = exchange::records(&serde_json::json!([item]))
                    && let Some(r) = values.first()
                {
                    let text = snapshot["annotations"]
                        .as_array()
                        .and_then(|a| a.iter().find(|v| v["id"] == id))
                        .and_then(|v| v["text"].as_str())
                        .unwrap_or(id);
                    if ui.link(format!("返回测点 · {text}")).clicked() {
                        focus(r, cmds)
                    }
                }
            }
        }
        if x.can_save && !x.conflict && f.task.trim() == x.task {
            if let Some(id) = s.selected {
                ui.label(format!("关联测量 #{id}"));
                ui.add(egui::TextEdit::singleline(&mut f.issue).hint_text("问题说明"));
                if ui.button("加入问题草稿").clicked() {
                    f.confirm = None;
                    emit(cmds, C::Issue(id, f.issue.clone()))
                }
            }
            let stamp = (x.task.clone(), x.version, x.revision.clone());
            if f.confirm.as_ref() == Some(&stamp) {
                ui.label(format!(
                    "将当前有效读数与 {} 条本机尺寸合并至单据 {}。确认后写入服务器。",
                    s.dimensions.local.document.records.len(),
                    x.form
                ));
                ui.horizontal_wrapped(|ui| {
                    if ui.button("确认写入校审").clicked() {
                        f.confirm = None;
                        emit(cmds, C::Confirm)
                    }
                    if ui.button("取消写入").clicked() {
                        f.confirm = None
                    }
                });
            } else if ui.button("核对并保存…").clicked() {
                f.confirm = Some(stamp)
            }
        }
    }
    ui.separator();
    controls::section(ui, t, d, "工程净空 · 个人收藏");
    if ui.button("读取个人收藏").clicked() {
        emit(cmds, C::Favorites)
    }
    if x.favorite_version.is_some() {
        ui.add(egui::TextEdit::singleline(&mut f.name).hint_text("收藏名称"));
        if ui.button("收藏当前参数和视角").clicked() {
            emit(cmds, C::AddFavorite(f.name.clone()))
        }
        for (i, v) in x
            .favorites
            .iter()
            .enumerate()
            .filter(|(_, v)| v["kind"] == "plant-ui-engineering")
        {
            if ui.link(v["name"].as_str().unwrap_or("未命名")).clicked() {
                emit(cmds, C::UseFavorite(i))
            }
        }
    }
}
