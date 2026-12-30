use super::*;
use crate::room_range::{self as range, Op, Targets};
use crate::workbench::room_range::along;
#[derive(Clone, Default)]
pub(super) struct Form {
    ids: String,
    filter: String,
    along: along::Panel,
    error: String,
    only_pending: bool,
}
fn select(ui: &mut Ui, vm: &WorkbenchVm, form: &mut Form, q: &mut Query, cmds: &mut Vec<Cmd>) {
    let s = &vm.measurement;
    let single = q.tool == Tool::Structure && q.insulation < 3;
    if s.pick_list {
        ui.horizontal_wrapped(|ui| {
            button(ui, "确认  Enter", cmds, Action::Confirm);
            button(ui, "取消  Esc", cmds, Action::Cancel);
        });
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(!vm.selection.is_empty(), egui::Button::new("读取选中"))
            .clicked()
        {
            let mut targets = vm
                .selection
                .iter()
                .map(|id| Anchor::named(id, [0.; 3], "构件".into()))
                .collect::<Vec<_>>();
            if single {
                targets.retain(|r| r.id() == vm.selection.primary());
                send(cmds, Action::ResetSelection);
            }
            send(cmds, Action::Select(targets));
        }
        button(ui, "点选", cmds, Action::PickList(false));
        if !single {
            button(ui, "框选", cmds, Action::PickList(true));
        }
        button(ui, "重选", cmds, Action::ResetSelection);
    });
    ui.horizontal_wrapped(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut form.ids)
                .desired_width(ui.available_width().min(195.))
                .hint_text(if single {
                    "构件编号"
                } else {
                    "编号用空格或逗号分隔"
                }),
        );
        if ui.button("添加").clicked()
            || r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
        {
            let ids = form
                .ids
                .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，'))
                .filter(|x| !x.is_empty())
                .map(parse_id)
                .collect::<Option<Vec<_>>>();
            if let Some(ids) = ids.filter(|ids| !ids.is_empty() && (!single || ids.len() == 1)) {
                if single {
                    send(cmds, Action::ResetSelection)
                }
                send(
                    cmds,
                    Action::Select(
                        ids.into_iter()
                            .map(|id| Anchor::named(id, [0.; 3], "构件".into()))
                            .collect(),
                    ),
                );
                form.ids.clear();
                form.error.clear();
            } else {
                form.error = "请填写有效编号，如 24381/145018。单个源只能填写一个编号。".into()
            }
        }
    });
    if !form.error.is_empty() {
        ui.label(&form.error);
    }
    ui.label(format!("已选 {} 项", s.targets.len()));
    for (i, a) in s.targets.iter().enumerate().take(12) {
        ui.horizontal(|ui| {
            if ui.small_button(ph::X).on_hover_text("移除").clicked() {
                let mut v = s.targets.clone();
                v.remove(i);
                send(cmds, Action::ResetSelection);
                send(cmds, Action::Select(v));
            }
            ui.add(egui::Label::new(a.caption()).truncate())
                .on_hover_text(a.caption());
        });
    }
    if s.targets.len() > 12 {
        ui.weak(format!("另有 {} 项", s.targets.len() - 12));
    }
}
fn number(ui: &mut Ui, label: &str, v: &mut f64, min: f64, max: f64) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        ui.add(
            egui::DragValue::new(v)
                .range(min..=max)
                .speed(1.)
                .suffix(" mm"),
        );
    });
}
fn insulation(ui: &mut Ui, q: &mut Query) {
    ui.collapsing("保温复核", |ui| {
        let modes = [
            "裸管",
            "读取管段保温",
            "输入厚度",
            "已建保温实体",
            "伴热外扩试算",
        ];
        egui::ComboBox::from_id_salt("insulation")
            .selected_text(modes[q.insulation])
            .show_ui(ui, |ui| {
                for (i, label) in modes.iter().enumerate() {
                    if q.mode != Mode::Row || i < 3 {
                        ui.selectable_value(&mut q.insulation, i, *label);
                    }
                }
            });
        if matches!(q.insulation, 2 | 4) {
            number(ui, "源侧厚度", &mut q.thickness[0], 0., 1000.);
            if q.tool != Tool::Structure {
                number(ui, "另一侧厚度", &mut q.thickness[1], 0., 1000.)
            }
            ui.weak("按径向厚度估算余量，负值需进一步核实。");
        }
        if q.insulation >= 3 {
            ui.weak("选择两个已建实体。按真实网格精算，外扩试算另扣厚度。");
        }
    });
}
pub(super) fn scene(cmds: &mut Vec<Cmd>, op: Op, ids: Vec<RefU64>) {
    cmds.push(Cmd::Spatial(range::Action::Scene(Targets {
        op,
        ids,
        focus: None,
    })));
}
pub(super) fn show(
    ui: &mut Ui,
    vm: &WorkbenchVm,
    form: &mut Form,
    t: &Tokens,
    d: Density,
    cmds: &mut Vec<Cmd>,
) {
    let s = &vm.measurement;
    let mut q = s.query.clone();
    let modes: &[(Mode, &str)] = match q.tool {
        Tool::Structure => &[
            (Mode::Whole, "整管净距"),
            (Mode::Along, "沿线自动测量"),
            (Mode::Support, "支吊架"),
        ],
        Tool::Pipes => &[(Mode::Pairs, "管间净距"), (Mode::Row, "连排相邻")],
        _ => &[],
    };
    ui.horizontal_wrapped(|ui| {
        for &(mode, name) in modes {
            if ui.selectable_label(q.mode == mode, name).clicked() && q.mode != mode {
                if mode == Mode::Support {
                    send(cmds, Action::OpenSupport);
                    return;
                }
                q = Query {
                    mode,
                    tool: q.tool,
                    range: if q.tool == Tool::Structure {
                        5000.
                    } else {
                        500.
                    },
                    ..Default::default()
                };
                if mode == Mode::Along {
                    form.along.active = true
                }
                send(cmds, Action::ResetSelection);
            }
        }
    });
    if q.mode == Mode::Along {
        if s.query != q {
            send(cmds, Action::SetQuery(Box::new(q)))
        }
        form.along.show(ui, vm, cmds, t);
        return;
    }
    if q.mode == Mode::Row {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut q.segment_only, "只选直段");
            ui.checkbox(&mut q.bottom, "管底对齐");
        });
        if q.bottom {
            ui.horizontal_wrapped(|ui| {
                ui.label("支承方向");
                for (i, v) in ["上", "东", "北", "西", "南"].iter().enumerate() {
                    ui.selectable_value(&mut q.normal, i, *v);
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            for (i, v) in ["管壁间隔", "中心距", "同时显示"].iter().enumerate() {
                ui.selectable_value(&mut q.row_metric, i, *v);
            }
        });
        ui.collapsing("识别参数", |ui| {
            number(ui, "相邻上限", &mut q.adjacent, 1., 100000.);
            number(ui, "最短共同段", &mut q.common, 1., 100000.);
            ui.weak("成排偏差 1 mm，夹角容差 0.5°。自动识别至少三根管道。");
        });
    } else if q.mode == Mode::Support {
        button(ui, "打开支吊架计算", cmds, Action::OpenSupport);
        return;
    } else if q.mode == Mode::Whole {
        ui.horizontal_wrapped(|ui| {
            for (key, label) in [
                ("all", "按类型"),
                ("wall", "墙"),
                ("column", "柱"),
                ("beam", "梁"),
                ("slab", "板"),
            ] {
                if ui.selectable_label(q.category == key, label).clicked() {
                    q.category = key.into();
                    q.vertical = if key == "slab" { "FLOOR,SLAB" } else { "FLOOR" }.into()
                }
            }
        });
        number(ui, "搜索半径", &mut q.range, 1., 100000.);
        ui.collapsing("类型筛选与垂直距", |ui| {
            ui.add(
                egui::DragValue::new(&mut q.axis_tolerance)
                    .range(0.0..=45.)
                    .prefix("梁柱容差 ")
                    .suffix("°"),
            );
            for (label, value) in [
                ("目标类型", &mut q.nouns),
                ("垂直距类型", &mut q.vertical),
                ("排除类型", &mut q.exclude),
            ] {
                ui.label(label);
                ui.text_edit_singleline(value);
            }
            ui.add(
                egui::DragValue::new(&mut q.limit)
                    .range(1..=100)
                    .prefix("每类最多 "),
            );
        });
    } else {
        ui.weak("选一根查周边，选多根按管对计算。");
        number(ui, "最大距离", &mut q.range, 50., 2000.);
        ui.checkbox(&mut q.ignore_connected, "排除相连管道");
    }
    if q.mode != Mode::Support {
        insulation(ui, &mut q)
    }
    controls::section(ui, t, d, "测量对象");
    select(ui, vm, form, &mut q, cmds);
    let changed = s.query != q;
    if changed {
        send(cmds, Action::SetQuery(Box::new(q.clone())))
    }
    ui.horizontal_wrapped(|ui| {
        if primary(
            ui,
            t,
            d,
            if q.mode == Mode::Row {
                "检查选中"
            } else {
                "开始计算"
            },
            !s.busy,
        )
        .clicked()
        {
            let mut job = q.clone();
            job.targets = s.targets.clone();
            send(cmds, Action::Query(Box::new(job)))
        }
        if q.mode == Mode::Row
            && ui
                .add_enabled(!s.busy, egui::Button::new("检查已显示"))
                .clicked()
        {
            q.use_scene = true;
            send(cmds, Action::Query(Box::new(q.clone())))
        }
        if vm.room_range.restore {
            if ui.button("恢复场景").clicked() {
                cmds.push(Cmd::Spatial(range::Action::Restore))
            }
        }
    });
    if changed || s.preview.is_empty() {
        return;
    }
    controls::section(ui, t, d, "候选结果");
    if q.mode == Mode::Whole && !s.busy && q.insulation < 3 {
        button(ui, "精算全部候选", cmds, Action::RefineAll);
        if !s.refine_errors.is_empty() {
            button(
                ui,
                &format!("仅重试失败项（{}）", s.refine_errors.len()),
                cmds,
                Action::RefineFailed,
            );
        }
    }
    ui.horizontal_wrapped(|ui| {
        button(
            ui,
            if s.show_preview {
                "隐藏预览"
            } else {
                "显示预览"
            },
            cmds,
            Action::TogglePreview,
        );
        button(ui, "保留可见结果", cmds, Action::KeepPreview);
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut form.filter)
                .hint_text("筛选编号、类型或数值")
                .desired_width(150.),
        );
        ui.checkbox(&mut form.only_pending, "仅待复核");
        button(ui, "恢复全部", cmds, Action::RevealPreview);
        if q.mode == Mode::Whole && !s.busy && q.insulation < 3 {
            button(ui, "精算已标注项", cmds, Action::RefineVisible);
            if ui.button("扩展至每类 100 项").clicked() {
                let mut job = q.clone();
                job.targets = s.targets.clone();
                job.limit = 100;
                send(cmds, Action::Query(Box::new(job)));
            }
        }
    });
    if q.mode == Mode::Row {
        ui.weak("名义管壁间隔按中心距扣除两侧半径，相邻关系随选取范围变化。");
    }
    let mut last_group = "";
    for (i, row) in s.preview.iter().enumerate() {
        if form.only_pending && !row.method.approximate() {
            continue;
        }
        if !row
            .report(&s.saved.settings, &s.frame)
            .to_lowercase()
            .contains(&form.filter.to_lowercase())
        {
            continue;
        }
        if last_group != row.group && !row.group.is_empty() {
            last_group = &row.group;
            ui.add(egui::Label::new(RichText::new(&row.group).strong()).truncate())
                .on_hover_text(&row.group);
            if q.mode == Mode::Row {
                let label = &row.group;
                if ui.small_button("仅标本排").clicked() {
                    send(cmds, Action::OnlyGroup(label.clone()));
                }
                if ui.small_button("隔离本排").clicked() {
                    let mut ids: Vec<_> = s
                        .preview
                        .iter()
                        .filter(|r| &r.group == label)
                        .flat_map(|r| r.inputs.iter().filter_map(Anchor::id))
                        .collect();
                    ids.sort_by_key(|id| id.0);
                    ids.dedup();
                    scene(cmds, Op::Only, ids);
                }
            }
        }
        ui.push_id(i, |ui| {
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "{} · {}",
                    row.label(&s.saved.settings, &s.frame),
                    row.method.label()
                ))
                .color(if row.method.approximate() {
                    t.warn
                } else {
                    t.accent
                }),
            );
            let ids = row.inputs.iter().filter_map(Anchor::id).collect::<Vec<_>>();
            ui.weak(
                row.inputs
                    .iter()
                    .map(|a| a.refno.as_str())
                    .collect::<Vec<_>>()
                    .join(" → "),
            );
            if let Some(why) = s.refine_errors.get(&i) {
                ui.colored_label(t.warn, format!("精算失败，保留原值。{why}"));
            }
            if !row.detail.is_empty() {
                ui.weak(&row.detail);
            }
            ui.horizontal_wrapped(|ui| {
                button(
                    ui,
                    if row.hidden { "显示" } else { "隐藏" },
                    cmds,
                    Action::HidePreview(i),
                );
                if ui.small_button("定位").clicked() {
                    focus(row, cmds)
                }
                if ui.small_button("显示构件").clicked() {
                    scene(cmds, Op::Show, ids.clone())
                }
                if ui.small_button("隔离").clicked() {
                    scene(cmds, Op::Isolate, ids)
                }
                if ui.small_button("复制").clicked() {
                    copy(ui, row.report(&s.saved.settings, &s.frame))
                }
                if q.mode == Mode::Whole && !s.busy && q.insulation < 3 {
                    button(ui, "精算", cmds, Action::Refine(i))
                }
            });
        });
    }
}
