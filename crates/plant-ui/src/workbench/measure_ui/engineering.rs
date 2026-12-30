use super::*;
use crate::measurement::engineering::{Command as C, Shape, Spec, Task};
fn emit(cmds: &mut Vec<Cmd>, c: C) {
    send(cmds, Action::Engineering(c))
}
fn vector(ui: &mut Ui, name: &str, v: &mut P) {
    ui.horizontal_wrapped(|ui| {
        ui.label(name);
        for (i, label) in ["X ", "Y ", "Z "].iter().enumerate() {
            ui.add(
                egui::DragValue::new(&mut v[i])
                    .prefix(*label)
                    .speed(1.)
                    .max_decimals(4),
            );
        }
    });
}
fn number(ui: &mut Ui, name: &str, v: &mut f64) {
    ui.horizontal_wrapped(|ui| {
        ui.label(name);
        ui.add(
            egui::DragValue::new(v)
                .range(0.0..=100000.)
                .speed(1.)
                .max_decimals(3),
        );
    });
}
fn refs(ui: &mut Ui, label: &str, data: &mut String, vm: &WorkbenchVm) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        if ui
            .add_enabled(!vm.selection.is_empty(), egui::Button::new("读取选中"))
            .clicked()
        {
            *data = vm
                .selection
                .iter()
                .map(|id| id.to_slash_string())
                .collect::<Vec<_>>()
                .join(", ");
        }
    });
    ui.add(
        egui::TextEdit::singleline(data)
            .hint_text("构件编号，多个用逗号分隔")
            .desired_width(f32::INFINITY),
    );
}
fn path(ui: &mut Ui, label: &str, s: &mut Spec) {
    ui.label(label);
    ui.add(
        egui::TextEdit::multiline(&mut s.path)
            .hint_text("每行 X, Y, Z，单位 mm")
            .desired_rows(3)
            .desired_width(f32::INFINITY),
    );
}
pub(super) fn panel(ui: &mut Ui, vm: &WorkbenchVm, t: &Tokens, d: Density, cmds: &mut Vec<Cmd>) {
    let session = &vm.measurement;
    let state = &session.engineering;
    let mut s = state.spec.clone();
    let task = s.task;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("clearance-task")
            .selected_text(
                RichText::new(task.title())
                    .font(Font::strong(d))
                    .color(t.accent_strong),
            )
            .width(d.px(166.).min(ui.available_width()))
            .height(d.px(296.))
            .show_ui(ui, |ui| {
                for k in Task::ALL {
                    if ui.selectable_label(task == k, k.title()).clicked() && k != task {
                        emit(cmds, C::Open(k))
                    }
                }
            });
        let scope = match task {
            Task::Rules => "规范",
            Task::Workbench if s.search == crate::measurement::engineering::Search::Archive => {
                "历史批次"
            }
            _ => "试算 · mm",
        };
        controls::badge(ui, t, d, scope, false);
    });
    ui.label(
        RichText::new(match task {
            Task::Rules => "快速检查不留档，正式批次需要确认",
            Task::Workbench if s.search == crate::measurement::engineering::Search::Archive => {
                "只读历史结果，不代表本次测量"
            }
            _ => "工程坐标 · 试算不会写回模型",
        })
        .font(Font::body(d))
        .color(t.text_muted),
    );
    controls::rule(ui, t);
    match task {
        Task::Support => {
            refs(ui, "管道", &mut s.source, vm);
            ui.checkbox(&mut s.read_design, "读取 BRAN 吊点、焊口及接口");
            if s.read_design {
                ui.collapsing("指定零件有限面", |ui| {
                    ui.weak("先在模型树选择支架零件，再读取当前可见实例。");
                    if ui.button("读取选中零件网格").clicked() {
                        emit(cmds, C::SceneParts)
                    }
                    let mut seen = std::collections::HashSet::new();
                    for anchor in state.meshes.iter().filter(|a| {
                        !a.mesh.is_empty() && a.segment.is_none() && !a.hidden(&vm.room_range.scene)
                    }) {
                        if let Some(id) = anchor.id()
                            && seen.insert((id, anchor.instance))
                            && ui
                                .button(format!(
                                    "采用 {} · 实例 {}",
                                    anchor.caption(),
                                    anchor.instance
                                ))
                                .clicked()
                        {
                            s.support_part = Some(anchor.clone());
                            s.target.clear();
                        }
                    }
                    if seen.is_empty() {
                        ui.weak("暂无可用网格。请确认零件可见。");
                    }
                });
                if let Some(part) = &s.support_part {
                    ui.label(format!("指定零件 {}", part.caption()));
                    if ui.button("取消指定零件").clicked() {
                        s.support_part = None;
                        s.target.clear();
                    }
                    refs(ui, "吊点 ATTA 编号", &mut s.target, vm);
                }
                ui.checkbox(&mut s.manual_plane, "按支承面标高试算管底余量");
                if s.manual_plane {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("支承面 Z");
                        ui.add(egui::DragValue::new(&mut s.origin[2]).max_decimals(3));
                    });
                }
                number(ui, "项目跨度上限，0 为不比较", &mut s.limit);
            } else {
                refs(ui, "支架或指定零件", &mut s.target, vm);

                ui.collapsing("支吊点间距试算", |ui| {
                    path(ui, "按同一段提供吊点", &mut s);
                    vector(ui, "轴向", &mut s.axis);
                    number(ui, "项目跨度上限", &mut s.limit);
                });
            }
            number(ui, "管壁外扩", &mut s.extra);
            button(ui, "支架定位、埋板、管夹与跨度", cmds, Action::OpenSupport);
        }
        Task::Opening => {
            ui.weak("手填试算。弧墙按竖直圆柱，法向朝外。圆孔按净内径。");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut s.shape, Shape::Wheel, "矩形孔");
                ui.selectable_value(&mut s.shape, Shape::Cylinder, "圆孔 / 套管");
            });
            path(ui, "管段起点与终点", &mut s);
            vector(ui, "孔中心", &mut s.origin);
            vector(ui, "墙法向", &mut s.axis);
            number(ui, "墙厚", &mut s.size[0]);
            number(ui, "弧墙中心半径，0 为直墙", &mut s.wall_radius);
            if s.shape == Shape::Cylinder {
                number(ui, "居中套管全长，0 为无套管", &mut s.sleeve);
            }
            number(ui, "净宽或内径", &mut s.size[1]);
            if s.shape != Shape::Cylinder {
                number(ui, "净高", &mut s.size[2])
            }
            number(ui, "管外径", &mut s.travel);
            number(ui, "保温厚度", &mut s.layers[0]);
            number(ui, "封堵厚度", &mut s.layers[1]);
            number(ui, "安装公差", &mut s.extra);
            ui.collapsing("共孔管段", |ui| {
                ui.label("另一管段两端坐标，每行 X, Y, Z，留空不检查");
                ui.add(
                    egui::TextEdit::multiline(&mut s.peer)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                number(ui, "另一管外径", &mut s.peer_od);
                number(ui, "另一管保温", &mut s.peer_layer);
            });
            if s.shape == Shape::Cylinder && s.sleeve > 0. && s.wall_radius == 0. {
                ui.checkbox(&mut s.read_design, "复核套管与支管整件网格（含附件）");
                if s.read_design {
                    refs(ui, "主支管；共孔时依次填两根 BRAN", &mut s.source, vm);
                    refs(ui, "套管零件 FITT / SBFI（单个编号）", &mut s.target, vm);
                    ui.weak(
                        "请核对编号和手填几何一致。整件最近点按墙法向分区，保温按各管手填值外扩。",
                    );
                }
            } else {
                s.read_design = false;
            }
        }
        Task::Valve | Task::Equipment | Task::Path => {
            refs(ui, "来源（可留空）", &mut s.source, vm);
            ui.checkbox(
                &mut s.read_design,
                match task {
                    Task::Valve => "从阀门读取 P3 和属性",
                    Task::Path => "从直立 BOX 读取路径",
                    _ => "从设备读取 P80 或构件基准",
                },
            );
            if task == Task::Path {
                ui.horizontal_wrapped(|ui| {
                    for n in ["普通通行", "检修通行", "疏散通道"] {
                        ui.selectable_value(&mut s.scope, n.into(), n);
                    }
                });
                path(ui, "地面折线 · 2 至 64 点", &mut s);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(if state.picking {
                            "结束绘制"
                        } else {
                            "在三维中绘制"
                        })
                        .clicked()
                    {
                        emit(cmds, C::PickPath(!state.picking))
                    }
                    if ui.button("撤回末点").clicked() {
                        s.path = s
                            .path
                            .trim_end_matches([';', '；', '\n', '\r', ' '])
                            .rsplit_once([';', '；', '\n'])
                            .map(|(head, _)| head.trim_end().to_owned())
                            .unwrap_or_default()
                    }
                    if ui.button("清空路径").clicked() {
                        s.path.clear()
                    }
                });
                number(ui, "净宽", &mut s.size[1]);
                number(ui, "净高", &mut s.size[2]);
            } else {
                let shapes: &[Shape] = if task == Task::Valve {
                    &[Shape::Wheel, Shape::Handle, Shape::Stem]
                } else {
                    &[
                        Shape::Extract,
                        Shape::Lift,
                        Shape::Cabinet,
                        Shape::Box,
                        Shape::Cylinder,
                    ]
                };
                ui.horizontal_wrapped(|ui| {
                    for &shape in shapes {
                        if ui
                            .selectable_value(&mut s.shape, shape, shape.name())
                            .changed()
                        {
                            s.axis = if matches!(
                                shape,
                                Shape::Lift
                                    | Shape::Cabinet
                                    | Shape::Wheel
                                    | Shape::Handle
                                    | Shape::Stem
                            ) {
                                [0., 0., 1.]
                            } else {
                                [1., 0., 0.]
                            }
                        }
                    }
                });
                if task == Task::Equipment {
                    ui.collapsing("检修模板", |ui| {
                        for (title, shape) in [
                            ("泵或电机抽出", Shape::Extract),
                            ("换热器抽芯", Shape::Extract),
                            ("滤芯上拆", Shape::Lift),
                            ("执行机构拆卸", Shape::Lift),
                            ("仪表柜开门", Shape::Cabinet),
                            ("正面操作区", Shape::Box),
                            ("圆柱抽出区", Shape::Cylinder),
                        ] {
                            if ui.button(title).clicked() {
                                s.shape = shape;
                                s.scope = title.into();
                                s.axis = if matches!(shape, Shape::Cabinet | Shape::Lift) {
                                    [0., 0., 1.]
                                } else {
                                    [1., 0., 0.]
                                }
                            }
                        }
                    });
                    if !s.scope.is_empty() {
                        ui.weak(format!("{} · 请核实尺寸与方向", s.scope));
                    }
                }
                vector(ui, "基准", &mut s.origin);
                vector(ui, "轴向", &mut s.axis);
                number(ui, "长度", &mut s.size[0]);
                number(ui, "宽度 / 直径", &mut s.size[1]);
                if !matches!(s.shape, Shape::Wheel | Shape::Stem | Shape::Cylinder) {
                    number(ui, "高度", &mut s.size[2])
                }
                if matches!(s.shape, Shape::Extract | Shape::Stem | Shape::Lift) {
                    number(ui, "行程", &mut s.travel)
                }
                if matches!(s.shape, Shape::Handle | Shape::Cabinet) {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("起始角 / 摆角");
                        ui.add(egui::DragValue::new(&mut s.start).suffix("°"));
                        ui.add(egui::DragValue::new(&mut s.sweep).suffix("°"));
                    });
                }
            }
            number(ui, "操作余量", &mut s.extra);
            number(ui, "周边搜索余量", &mut s.reach);
            refs(ui, "排除随动构件", &mut s.exclude, vm);
        }
        Task::Motion => {
            refs(ui, "移动组", &mut s.source, vm);
            refs(ui, "固定组", &mut s.target, vm);
            vector(ui, "终点位移", &mut s.delta);
            path(ui, "中间位移（可留空）", &mut s);
            number(ui, "移动组保温", &mut s.layers[0]);
            number(ui, "固定组保温", &mut s.layers[1]);
            ui.checkbox(&mut s.rotation, "同步旋转");
            if s.rotation {
                vector(ui, "旋转中心", &mut s.origin);
                vector(ui, "旋转轴", &mut s.axis);
                ui.label("途经点与终点累计角度（°）");
                ui.text_edit_singleline(&mut s.angles);
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button("读取移动组网格").clicked() {
                    emit(cmds, C::SceneParts)
                }
                if ui
                    .add_enabled(!state.undo.is_empty(), egui::Button::new("撤销"))
                    .clicked()
                {
                    emit(cmds, C::Undo)
                }
                if ui
                    .add_enabled(!state.redo.is_empty(), egui::Button::new("重做"))
                    .clicked()
                {
                    emit(cmds, C::Redo)
                }
            });
            let mut progress = state.progress;
            if ui
                .add(egui::Slider::new(&mut progress, 0.0..=1.0).text("沿途预览"))
                .changed()
            {
                emit(cmds, C::Scrub(progress))
            }
            ui.weak("拖动 XYZ 箭头，松开后检查。线框为预览，每段等时。");
            if state.meshes.iter().map(|m| m.mesh.len()).sum::<usize>() > 12000 {
                ui.weak("大模型线框抽样显示，实体试算不抽减。");
            }
            if ui.button("重置位移").clicked() {
                s.delta = [0.; 3];
                s.path.clear();
                s.rotation = false;
                s.angles.clear()
            }
        }
        Task::Rules => {
            ui.horizontal_wrapped(|ui| {
                for (code, name) in [
                    ("spatial", "空间"),
                    ("bran", "支管"),
                    ("rooms", "房间"),
                    ("attrs", "属性"),
                ] {
                    let selected = s.scope == code || s.scope.is_empty() && code == "spatial";
                    if ui.selectable_label(selected, name).clicked() && !selected {
                        s.scope = code.into();
                        s.rules.clear();
                        s.source.clear();
                    }
                }
            });
            if s.scope == "rooms" {
                ui.weak("房间仅查目录及已有批次，不能自动扩大为全项目。");
            } else {
                refs(
                    ui,
                    match s.scope.as_str() {
                        "bran" => "一根支管 BRAN",
                        "attrs" => "属性对象",
                        _ => "厂区或分区 SITE / ZONE",
                    },
                    &mut s.source,
                    vm,
                );
            }
            ui.label("规则编号，留空读取目录");
            ui.text_edit_singleline(&mut s.rules);
            ui.weak("快速检查不留档。未指定范围时不能执行。");
            ui.collapsing("正式批次 · 写入归档", |ui| {
                ui.checkbox(&mut s.full_scope, "明确检查全项目（须清空局部编号）");
                ui.label(format!(
                    "工程 {} · 引擎 {} · 范围 {} · 规则 {}",
                    vm.project,
                    if s.scope.is_empty() {
                        "spatial"
                    } else {
                        &s.scope
                    },
                    if s.full_scope { "全项目" } else { &s.source },
                    s.rules
                ));
                let able = vm.user_profile.authenticated
                    && !s.rules.trim().is_empty()
                    && !session.busy
                    && session.exchange.pending.is_none()
                    && session.exchange.run.is_none()
                    && (s.full_scope == s.source.trim().is_empty())
                    && s == state.spec;
                if ui
                    .add_enabled(able, egui::Button::new("管理员确认启动正式批次"))
                    .clicked()
                {
                    send(
                        cmds,
                        Action::Exchange(exchange::Command::Formal(Box::new(s.clone()))),
                    )
                }
            });
        }
        Task::Workbench => {
            use crate::measurement::engineering::Search;
            ui.horizontal_wrapped(|ui| {
                for (scope, label) in [
                    (Search::Archive, "历史批次"),
                    (Search::Branches, "支管周边"),
                    (Search::Rooms, "房间支管"),
                ] {
                    if ui.selectable_value(&mut s.search, scope, label).changed() {
                        s.source.clear();
                        s.scope.clear();
                        s.full_scope = false;
                    }
                }
            });
            if s.search != Search::Archive {
                if s.search == Search::Rooms {
                    refs(ui, "房间 FRMW", &mut s.source, vm);
                    if let Some(room) = &vm.room_view
                        && ui
                            .button(format!("使用当前房间 {}", room.room_num))
                            .clicked()
                    {
                        s.source = room.room.to_slash_string()
                    }
                } else {
                    refs(ui, "支管 BRAN", &mut s.source, vm);
                }
                number(ui, "搜索半径", &mut s.reach);
                number(ui, "参考限值，0 表示不判断", &mut s.limit);
                ui.weak("局部网格核对，不写批次。相同管对只算一次，最多 128 根来源、500 对候选。");
            } else {
                ui.label("运行号，留空读取最近批次");
                ui.text_edit_singleline(&mut s.scope);
                ui.weak("在当前项目查阅归档。运行中的批次可重新读取。");
                if let Some(id) = &session.exchange.run {
                    if ui.button(format!("查阅本次批次 {id}")).clicked() {
                        s.scope = id.clone()
                    }
                    if ui
                        .add_enabled(
                            session.exchange.pending.is_none(),
                            egui::Button::new("取消本次正式批次"),
                        )
                        .clicked()
                    {
                        send(
                            cmds,
                            Action::Exchange(exchange::Command::CancelRun(id.clone())),
                        )
                    }
                }
            }
        }
    }
    if matches!(task, Task::Workbench | Task::Rules) {
        if !session.exchange.message.is_empty() {
            ui.label(&session.exchange.message);
        }
        if session.exchange.pending.is_some() {
            ui.spinner();
        }
        if let Some(id) = &session.exchange.handoff
            && ui.button("打开已交接工单").clicked()
        {
            send(cmds, Action::Exchange(exchange::Command::Load(id.clone())));
            send(cmds, Action::Panel(Some(Panel::Review)));
        }
    }
    let changed = s != state.spec;
    let name = match task {
        Task::Valve | Task::Equipment | Task::Path if s.read_design => "读取并预览设计基准",
        Task::Support if s.read_design => "核实支吊点",
        Task::Motion => "检查全程",
        Task::Workbench if s.search != crate::measurement::engineering::Search::Archive => {
            "检查支管周边"
        }
        Task::Workbench => "读取批次",
        Task::Rules if s.rules.trim().is_empty() => "读取规则目录",
        Task::Rules => "快速检查",
        Task::Opening if s.read_design => "复核套管整件净距",
        Task::Opening => "试算余量",
        _ => "预览并检查",
    };
    let enabled = !session.busy
        && !(task == Task::Rules && s.scope == "rooms" && !s.rules.trim().is_empty())
        && (task == Task::Opening && !s.read_design
            || vm.access_point.read_face != ReadFaceKind::Store);
    if primary(ui, t, d, name, enabled)
        .on_disabled_hover_text("请切换模型服务或等待计算结束")
        .clicked()
    {
        emit(cmds, C::Run(Box::new(s)));
        return;
    }
    if changed {
        emit(cmds, C::Configure(Box::new(s)));
        return;
    }
    let Some(rep) = &state.report else { return };
    controls::section(ui, t, d, "结果与依据");
    for note in &rep.notes {
        ui.add(egui::Label::new(RichText::new(note).font(Font::body(d)).color(t.warn)).wrap());
    }
    if let Some(proposal) = &rep.proposal {
        if ui.button("应用基准，核对后再检查").clicked() {
            emit(cmds, C::Configure(proposal.clone()));
        }
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if ui.button("离线 HTML / 打印").clicked() {
            emit(cmds, C::Html)
        }
        if task == Task::Workbench || task == Task::Rules {
            if ui.selectable_label(state.heatmap, "风险热力图").clicked() {
                emit(cmds, C::Heatmap(!state.heatmap))
            }
        }
        if ui.button("CSV").clicked() {
            emit(cmds, C::Export(false))
        }
        if !rep.json.is_empty() && ui.button("证据 JSON").clicked() {
            emit(cmds, C::Export(true))
        }
        if (task != Task::Workbench || rep.snapshot.is_some()) && ui.button("设为基线").clicked()
        {
            emit(cmds, C::Baseline)
        }
    });
    if task == Task::Workbench
        && let Some((_, baseline)) = &state.baseline
    {
        if let Some((added, same, missing)) = rep
            .snapshot
            .as_ref()
            .zip(baseline.snapshot.as_ref())
            .and_then(|(new, old)| new.difference(old))
        {
            ui.label(format!(
                "同口径指纹 · 新增 {added} · 重合 {same} · 未再出现 {missing}，不代表已解决"
            ));
        } else {
            ui.colored_label(t.warn, "不能对比基线，请核对范围、规则、版本和覆盖。");
        }
    }
    let key = ui.scope_id().with(("engineering-filter", task));
    let mut filters = ui
        .data_mut(|d| d.get_temp::<(String, bool, usize)>(key))
        .unwrap_or_default();
    if rep.lines.len() > 10 || matches!(task, Task::Rules | Task::Workbench) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut filters.0)
                    .desired_width(132.)
                    .hint_text("筛选对象或依据"),
            );
            ui.checkbox(&mut filters.1, "仅待复核");
            ui.label("前 N 项，0 为全部");
            ui.add(egui::DragValue::new(&mut filters.2).range(0..=100000));
        });
        ui.data_mut(|d| d.insert_temp(key, filters.clone()));
    } else {
        filters = Default::default();
    }
    if task == Task::Workbench
        && s.search == crate::measurement::engineering::Search::Archive
        && vm.user_profile.authenticated
        && !s.scope.is_empty()
    {
        ui.collapsing("将当前选中违规交接至校审", |ui| {
            if let Ok(doc) = serde_json::from_str::<serde_json::Value>(&rep.json) {
                let item = &doc["findings"][state.selected];
                if let (Some(seq), Some(fp), Some(run)) = (
                    item["seq"].as_u64(),
                    item["fingerprint"].as_str(),
                    item["run_id"].as_str(),
                ) && item["kind"] == "violation"
                    && doc["run"]["durable"] == true
                {
                    ui.label(format!("运行号 {run} · 违规 {seq} · 不创建豁免"));
                    if ui
                        .add_enabled(
                            session.exchange.pending.is_none(),
                            egui::Button::new("确认创建校审工单"),
                        )
                        .clicked()
                    {
                        send(
                            cmds,
                            Action::Exchange(exchange::Command::Handoff(
                                run.into(),
                                seq,
                                fp.into(),
                            )),
                        );
                    }
                } else {
                    ui.weak("只能交接已归档的违规项。");
                }
            }
        });
    }
    let (needle, risk, top) = filters;
    let rows = rep
        .lines
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            (!risk || row.risk)
                && (needle.is_empty() || row.name.contains(&needle) || row.note.contains(&needle))
        })
        .take(if top == 0 { usize::MAX } else { top })
        .collect::<Vec<_>>();
    ui.strong(format!(
        "结果 · 显示 {} / {} 项，导出含全部",
        rows.len(),
        rep.lines.len()
    ));
    for (i, line) in rows {
        let value = line
            .value
            .map(|x| format!(" {x:.2} mm"))
            .unwrap_or_default();
        controls::rule(ui, t);
        let title = format!("{}{value}", line.name);
        if ui
            .add(
                egui::Button::new(
                    RichText::new(&title)
                        .font(Font::strong(d))
                        .color(if line.risk { t.warn } else { t.accent_strong }),
                )
                .frame(false)
                .selected(i == state.selected)
                .wrap(),
            )
            .clicked()
        {
            emit(cmds, C::Select(i));
            if let Some([a, b]) = line.points {
                cmds.push(Cmd::Model(ModelAction::FocusBounds {
                    min_mm: std::array::from_fn(|i| (a[i].min(b[i]) - 250.) as _),
                    max_mm: std::array::from_fn(|i| (a[i].max(b[i]) + 250.) as _),
                }))
            }
            if line.points.is_none()
                && let Some(pose) = rep.focus.get(i).and_then(|j| rep.poses.get(*j))
            {
                let corners = pose.corners();
                cmds.push(Cmd::Model(ModelAction::FocusBounds {
                    min_mm: std::array::from_fn(|i| {
                        (corners.iter().map(|c| c[i]).fold(f64::INFINITY, f64::min) - 250.) as _
                    }),
                    max_mm: std::array::from_fn(|i| {
                        (corners
                            .iter()
                            .map(|c| c[i])
                            .fold(f64::NEG_INFINITY, f64::max)
                            + 250.) as _
                    }),
                }));
            }
            if task == Task::Rules && s.scope != "rooms" && !line.risk && s.rules.trim().is_empty()
            {
                let mut q = s.clone();
                q.rules = line.name.clone();
                emit(cmds, C::Configure(Box::new(q)));
            }
            if task == Task::Workbench
                && s.search == crate::measurement::engineering::Search::Archive
                && s.scope.trim().is_empty()
            {
                let mut q = state.spec.clone();
                q.scope = line.name.clone();
                emit(cmds, C::Configure(Box::new(q)))
            }
        }
        if task == Task::Rules
            && let Some(threshold) = line.value
            && !line.risk
        {
            ui.collapsing(format!("与测量读数对照 · {}", line.name), |ui| {
                for record in session
                    .saved
                    .records
                    .iter()
                    .filter(|r| r.tool.clearance() && r.status == Status::Current && r.valid())
                {
                    ui.label(format!(
                        "{} · {} · {:.3} mm · 读数减阈值 {:+.3} mm，非正式判定",
                        record.id,
                        record.method.label(),
                        record.value,
                        record.value - threshold
                    ));
                }
            });
        }
        ui.add(
            egui::Label::new(
                RichText::new(&line.note)
                    .font(Font::body(d))
                    .color(if line.risk { t.warn } else { t.text_secondary }),
            )
            .wrap(),
        );
        if let Some((old, base)) = &state.baseline
            && old == &s
            && base.notes.is_empty()
            && rep.notes.is_empty()
            && !line.risk
            && let Some(prev) = base.lines.iter().find(|v| v.name == line.name && !v.risk)
            && let Some((x, y)) = line.value.zip(prev.value)
        {
            ui.label(format!("同条件读数变化 {:+.2} mm", x - y));
        }
    }
}
pub(super) fn paint(
    ui: &mut Ui,
    vm: &WorkbenchVm,
    rect: Rect,
    uv: Rect,
    t: &Tokens,
    d: Density,
    cmds: &mut Vec<Cmd>,
) -> bool {
    let mut captured = false;
    let state = &vm.measurement.engineering;
    let painter = ui.painter().with_clip_rect(rect);
    let draw = |a, b, color| {
        if let (Some(a), Some(b)) = (screen(vm, rect, uv, a), screen(vm, rect, uv, b)) {
            painter.line_segment([a, b], Stroke::new(1.5, color));
        }
    };
    if state.spec.task == Task::Path
        && let Ok(points) = crate::measurement::engineering::path_points(&state.spec.path)
    {
        for pair in points.windows(2) {
            draw(pair[0], pair[1], t.accent_strong);
        }
    }
    if state.spec.task == Task::Motion {
        let spec = &state.spec;
        if let Ok(m) = spec.motion_at(state.progress) {
            let mut prev = glam::DVec3::from(spec.origin);
            let start = prev;
            if let Ok(via) = crate::measurement::engineering::path_points(&spec.path) {
                for v in via.into_iter().chain([spec.delta]) {
                    let next = start + glam::DVec3::from(v);
                    draw(prev.into(), next.into(), t.accent_strong);
                    prev = next;
                }
            }
            let stride = state
                .meshes
                .iter()
                .map(|a| a.mesh.len())
                .sum::<usize>()
                .div_ceil(12000)
                .max(1);
            for tri in state
                .meshes
                .iter()
                .filter(|a| !a.hidden(&vm.room_range.scene))
                .flat_map(|a| a.mesh.iter())
                .step_by(stride)
            {
                let p = tri.map(|v| m.transform_point3(v.into()).to_array());
                for i in 0..3 {
                    draw(p[i], p[(i + 1) % 3], t.accent.gamma_multiply(0.45));
                }
            }
        }
    }
    if state.spec.task == Task::Motion && !state.meshes.is_empty() && !vm.measurement.busy {
        use glam::DVec3 as V;
        let base = V::from(state.meshes[0].p);
        let center = base + V::from(state.spec.delta);
        if let Some(origin) = screen(vm, rect, uv, center.into()) {
            for (i, axis) in [V::X, V::Y, V::Z].into_iter().enumerate() {
                let color = super::super::viewcube::axis_color(t, i);
                let Some(to) = screen(vm, rect, uv, (center + 100. * axis).into()) else {
                    continue;
                };
                let px = (to - origin) / 100.;
                if px.length_sq() < 1e-7 {
                    continue;
                }
                let arrow = px.normalized() * d.px(68.);
                let end = origin + arrow;
                painter.arrow(origin, arrow, Stroke::new(2., color));
                painter.text(
                    end + px.normalized() * d.px(12.),
                    egui::Align2::CENTER_CENTER,
                    ["X", "Y", "Z"][i],
                    Font::title(d),
                    color,
                );
                let key = ui.scope_id().with((
                    "motion-drag",
                    i,
                    vm.refresh_generation,
                    state.spec.source.as_str(),
                ));
                let h = ui.interact(
                    Rect::from_center_size(end, egui::Vec2::splat(d.px(24.))),
                    key,
                    egui::Sense::drag(),
                );
                captured |= h.hovered() || h.dragged() || h.drag_stopped();
                if h.dragged() || h.drag_stopped() {
                    let delta = ui
                        .input(|i| {
                            i.pointer
                                .interact_pos()
                                .zip(i.pointer.press_origin())
                                .map(|(to, from)| to - from)
                        })
                        .or_else(|| h.total_drag_delta())
                        .unwrap_or_default();
                    let mut next = state.spec.clone();
                    next.delta[i] += f64::from(delta.dot(px) / px.length_sq());
                    let preview = end + px * delta.dot(px) / px.length_sq();
                    painter.line_segment([end, preview], Stroke::new(2., color));
                    painter.text(
                        preview,
                        egui::Align2::LEFT_BOTTOM,
                        format!("{:.2} mm", next.delta[i]),
                        Font::strong(d),
                        color,
                    );
                    if h.drag_stopped() && next != state.spec {
                        if next.motion().is_ok() {
                            emit(cmds, C::Run(Box::new(next)))
                        } else {
                            emit(cmds, C::Configure(Box::new(next)))
                        }
                    }
                }
            }
        }
    }
    let Some(report) = &state.report else {
        return captured;
    };
    if state.heatmap {
        for r in &report.lines {
            if let Some([a, b]) = r.points {
                draw(a, b, if r.risk { t.warn } else { t.accent });
                if let Some(at) = screen(vm, rect, uv, a) {
                    painter.circle_filled(
                        at,
                        if r.risk { 9. } else { 5. },
                        if r.risk { t.warn } else { t.accent }.gamma_multiply(0.6),
                    );
                }
            }
        }
    }
    for (i, p) in report.poses.iter().enumerate() {
        if state.spec.task != Task::Path
            && report.focus.get(state.selected).is_some_and(|j| *j != i)
        {
            continue;
        }
        if p.shape == "cylinder" {
            let [axis, y, z] = p.basis();
            let endpoint = |i: usize, sign: f64| -> P {
                let angle = i as f64 * std::f64::consts::TAU / 24.;
                (glam::DVec3::from(p.center_mm)
                    + axis * sign * p.size_mm[0] * 0.5
                    + (y * angle.cos() + z * angle.sin()) * p.size_mm[1] * 0.5)
                    .into()
            };
            for i in 0..24 {
                for sign in [-1., 1.] {
                    draw(endpoint(i, sign), endpoint(i + 1, sign), t.accent);
                }
                if i % 6 == 0 {
                    draw(endpoint(i, -1.), endpoint(i, 1.), t.accent);
                }
            }
            continue;
        }
        let c = p.corners();
        for i in 0..8 {
            for mask in [1, 2, 4] {
                if i & mask == 0 {
                    draw(c[i], c[i | mask], t.accent.gamma_multiply(0.55))
                }
            }
        }
    }
    if let Some(row) = report.lines.get(state.selected)
        && let Some([a, b]) = row.points
    {
        draw(a, b, if row.risk { t.warn } else { t.accent_strong });
        for p in [a, b] {
            if let Some(at) = screen(vm, rect, uv, p) {
                painter.circle_filled(at, 4., t.accent_strong);
            }
        }
    }
    captured
}
