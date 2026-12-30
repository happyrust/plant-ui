//! The measuring panel is part of the viewport. Geometry is read-only here.
//! Every operation, including a retained label's context action, goes through Cmd.
mod drawing;
mod engineering;
mod overlay;
mod review;
mod special;
pub(in crate::workbench) mod support;
use super::picking::project_point;
use crate::style::{room_controls as controls, tokens::radius};
use crate::{
    Cmd, ModelAction, RefU64,
    measurement::*,
    room_range::parse_id,
    settings::ReadFaceKind,
    style::{
        theme_tokens::Font,
        tokens::{Density, Tokens},
    },
    vm::WorkbenchVm,
};
use egui::{Align, Layout, Pos2, Rect, RichText, Stroke, Ui, pos2, vec2};
use egui_phosphor::regular as ph;
pub(super) use overlay::overlay;
use std::sync::Arc;

fn primary(ui: &mut Ui, t: &Tokens, d: Density, label: &str, enabled: bool) -> egui::Response {
    controls::button(ui, t, d, label, "", true, enabled)
}

fn title_bar(
    ui: &mut Ui,
    vm: &WorkbenchVm,
    current: Panel,
    t: &Tokens,
    d: Density,
    cmds: &mut Vec<Cmd>,
) {
    let s = &vm.measurement;
    let (icon, title) = match current {
        Panel::History => (
            ph::LIST_DASHES,
            format!("测量记录 · {}", s.saved.records.len()),
        ),
        Panel::Engineering => (ph::BOUNDING_BOX, "工程净空".to_owned()),
        Panel::Dimensions => (ph::RULER, "尺寸标注".to_owned()),
        Panel::Review => (ph::LIST_DASHES, "交换与校审".to_owned()),
        Panel::Settings => (ph::CROSSHAIR_SIMPLE, "捕捉设置".to_owned()),
        Panel::Aids => (ph::CROSSHAIR_SIMPLE, "辅助线面".to_owned()),
        Panel::Tools => (ph::RULER, "测量工具".to_owned()),
        _ => s
            .tool
            .map(|tool| {
                let (glyph, label) = super::ribbon::Tool::Measure(tool).label(vm);
                (glyph, label.to_owned())
            })
            .unwrap_or((ph::RULER, "测量工具".to_owned())),
    };
    let width = ui.available_width();
    let h = d.px(36.);
    let (r, _) = ui.allocate_exact_size(vec2(width, h), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(
        r,
        egui::CornerRadius {
            nw: radius::LG,
            ne: radius::LG,
            sw: 0,
            se: 0,
        },
        t.bg_header,
    );
    painter.hline(r.x_range(), r.bottom(), Stroke::new(1., t.border));
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(r.shrink2(vec2(d.px(7.), 0.)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    bar.spacing_mut().item_spacing.x = d.px(3.);
    for (glyph, help, action) in [
        (ph::X, "退出测量", Action::Exit),
        (ph::MINUS, "收起面板", Action::Panel(None)),
    ] {
        let response = bar
            .add_sized(
                vec2(d.px(26.), d.px(26.)),
                egui::Button::new(
                    RichText::new(glyph)
                        .font(Font::icon(d, 15.))
                        .color(t.text_secondary),
                )
                .frame(false),
            )
            .on_hover_text(help);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, help));
        if response.clicked() {
            send(cmds, action)
        }
    }
    bar.with_layout(Layout::left_to_right(Align::Center), |ui| {
        ui.add_space(d.px(4.));
        ui.label(RichText::new(icon).font(Font::icon(d, 18.)).color(t.accent));
        ui.add_space(d.px(3.));
        ui.add(
            egui::Label::new(
                RichText::new(&title)
                    .font(Font::title(d))
                    .color(t.text_primary),
            )
            .truncate(),
        )
        .on_hover_text(title);
    });
}

fn tabs(ui: &mut Ui, s: &Session, current: Panel, t: &Tokens, d: Density, cmds: &mut Vec<Cmd>) {
    let main = if s.tool.is_some_and(Tool::panel) {
        Panel::Special
    } else {
        Panel::Result
    };
    let design = s.interactive() && s.tool.is_some_and(Tool::design);
    let entries = [
        (Panel::Tools, "工具", true),
        (
            main,
            "测量",
            s.interactive() && s.dimensions.edit.is_none() && !s.engineering.picking,
        ),
        (Panel::Settings, "捕捉", design),
        (Panel::Aids, "辅助", design),
        (Panel::History, "记录", true),
        (Panel::Dimensions, "尺寸", true),
        (Panel::Review, "校审", true),
    ];
    let count = entries.iter().filter(|(_, _, on)| *on).count();
    let full = ui.available_width();
    let cols = ((full / d.px(40.)).floor() as usize).clamp(1, count);
    let w = full / cols as f32;
    let h = d.px(32.);
    let (strip, _) = ui.allocate_exact_size(
        vec2(full, h * count.div_ceil(cols) as f32),
        egui::Sense::hover(),
    );
    ui.painter()
        .hline(strip.x_range(), strip.bottom(), Stroke::new(1., t.border));
    for (i, (key, label, _)) in entries.into_iter().filter(|(_, _, on)| *on).enumerate() {
        let rect = Rect::from_min_size(
            strip.min + vec2((i % cols) as f32 * w, (i / cols) as f32 * h),
            vec2(w, h),
        );
        let response = ui.interact(
            rect,
            ui.scope_id().with(("measure-tab", key as usize)),
            egui::Sense::click(),
        );
        let active = key == current;
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
        if response.hovered() || response.has_focus() {
            ui.painter()
                .rect_filled(rect.shrink(2.), radius::SM, t.bg_hover);
        }
        if active || response.has_focus() {
            ui.painter().hline(
                (rect.left() + d.px(5.))..=(rect.right() - d.px(5.)),
                rect.bottom() - 1.,
                Stroke::new(2., t.accent),
            );
        }
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            if active {
                Font::strong(d)
            } else {
                Font::label(d)
            },
            if active {
                t.accent_strong
            } else {
                t.text_secondary
            },
        );
        if response.clicked() && !active {
            send(cmds, Action::Panel(Some(key)))
        }
    }
}

fn reading(ui: &mut Ui, row: &Record, prefs: &Settings, s: &Session, t: &Tokens, d: Density) {
    let caution = row.method.approximate() || row.status != Status::Current;
    let (ink, bg) = if caution {
        (t.warn, t.warn_bg)
    } else {
        (t.accent_strong, t.accent_bg)
    };
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(radius::MD)
        .inner_margin(egui::Margin::symmetric(d.px(11.) as i8, d.px(8.) as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width().max(1.));
            ui.horizontal_wrapped(|ui| {
                let mut font = Font::page(d);
                font.size = d.px(21.);
                ui.add(
                    egui::Label::new(
                        RichText::new(row.label(prefs, &s.frame))
                            .font(font)
                            .color(ink),
                    )
                    .wrap(),
                );
                let frame = if row.method == Method::Perpendicular {
                    "世界坐标系"
                } else {
                    &s.frame.name
                };
                ui.label(
                    RichText::new(format!("{} · {frame}", row.method.label()))
                        .font(Font::body(d))
                        .color(ink),
                );
            });
            ui.add(
                egui::Label::new(
                    RichText::new(row.components(prefs, &s.frame))
                        .font(Font::body(d))
                        .color(t.text_primary),
                )
                .wrap(),
            );
            if !row.detail.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new(&row.detail)
                            .font(Font::body(d))
                            .color(t.text_secondary),
                    )
                    .wrap(),
                );
            }
        });
}

fn send(cmds: &mut Vec<Cmd>, action: Action) {
    cmds.push(Cmd::Measure(action))
}
fn screen(vm: &WorkbenchVm, rect: Rect, uv: Rect, p: P) -> Option<Pos2> {
    let at = project_point(vm.measurement_projection.as_ref()?, viewer(p))?;
    super::view3d::texture_uv_to_view(rect, uv, at)
}
fn projected(vm: &WorkbenchVm, ray: &Ray, layer: usize, rect: Rect) -> Vec<snap::Candidate> {
    let Some(view) = &vm.view3d else {
        return vec![];
    };
    let uv = super::view3d::cover_uv(rect.size(), view.size);
    let Some(at) = super::view3d::texture_uv_to_view(rect, uv, ray.uv) else {
        return vec![];
    };
    let s = &vm.measurement;
    let snaps = s.snaps();
    let pixels = |p| screen(vm, rect, uv, p).map(|q| at.distance(q));
    let mut candidates = ray.candidates(&snaps, &s.design, &s.aids, layer, pixels);
    if layer == 0
        && s.design_needed()
        && let Some(near) = s.nearby.as_ref().filter(|h| {
            h.revision == ray.revision
                && h.hits.first().is_some_and(|a| {
                    !vm.room_range.scene.hit_hidden(a.id, a.segment.as_ref())
                        && ray.hits.first().is_none_or(|b| b.instance != a.instance)
                })
        })
    {
        candidates.extend(
            near.candidates(&snaps, &s.design, &[], 0, pixels)
                .into_iter()
                .filter(|c| {
                    let a = &c.anchor;
                    matches!(
                        a.source,
                        Source::Connection | Source::Key | Source::Design | Source::Origin
                    ) && pixels(a.p).is_some_and(|n| n <= snaps.radius[a.source as usize])
                        && !a.hidden(&vm.room_range.scene)
                        && (glam::DVec3::from(a.p) - glam::DVec3::from(near.origin)).length()
                            <= distance(near.hits[0].p, near.origin) + 0.01
                }),
        );
        snap::rank(&mut candidates);
    }
    candidates
}
pub(super) fn pick(
    vm: &WorkbenchVm,
    ray: Arc<Ray>,
    layer: usize,
    other: bool,
    rect: Rect,
    cmds: &mut Vec<Cmd>,
) {
    if matches!(
        vm.measurement.dimensions.edit,
        Some(dimensions::Edit::Place { .. })
    ) {
        return;
    }
    let items = projected(vm, &ray, layer, rect);
    send(
        cmds,
        Action::Hit {
            ray,
            layer,
            items,
            other,
        },
    );
}
#[derive(Clone, Default)]
struct Form {
    review: review::Fields,
    reference: String,
    name: String,
    points: [P; 3],
    kind: usize,
    size: f64,
    message: String,
    filter: String,
    special: special::Form,
}
fn button(ui: &mut Ui, caption: &str, cmds: &mut Vec<Cmd>, action: Action) {
    if ui.button(caption).clicked() {
        send(cmds, action)
    }
}
fn copy(ui: &Ui, text: String) {
    ui.ctx().copy_text(text)
}
pub(super) fn menu(ui: &mut Ui, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    for (i, t) in Tool::ALL.into_iter().enumerate() {
        if let Some(label) = match i {
            0 => Some("基础测量"),
            4 => Some("最近距离"),
            7 => Some("管道测量"),
            10 => Some("专项工具"),
            _ => None,
        } {
            if i > 0 {
                ui.separator();
            }
            ui.weak(label);
        }
        let tool = super::ribbon::Tool::Measure(t);
        let result = tool.command(vm);
        let r = ui.add_enabled(
            result.is_ok(),
            egui::Button::new(format!("{}  {}", tool.label(vm).0, t.label()))
                .selected(vm.measurement.tool == Some(t) && !vm.measurement.quick)
                .frame(false),
        );
        if let Ok(cmd) = result {
            if r.on_hover_text(t.hint()).clicked() {
                cmds.push(cmd);
                ui.close();
            }
        } else if let Err(why) = result {
            r.on_disabled_hover_text(why);
        }
    }
    ui.separator();
    ui.menu_button("工程净空", |ui| {
        for task in crate::measurement::engineering::Task::ALL {
            if ui.button(task.title()).clicked() {
                send(
                    cmds,
                    Action::Engineering(crate::measurement::engineering::Command::Open(task)),
                );
                ui.close()
            }
        }
    });
    if ui.button("尺寸标注").clicked() {
        send(cmds, Action::Dimension(dimensions::Command::Open));
        ui.close();
    }
    if ui.button("支吊架计算").clicked() {
        send(cmds, Action::OpenSupport);
        ui.close();
    }
    for (name, which) in [("清空测量", false), ("清空净距", true)] {
        if ui.button(name).clicked() {
            send(cmds, Action::AskClear(which));
            ui.close()
        }
    }
    if ui.button("测量记录").clicked() {
        send(cmds, Action::Panel(Some(Panel::History)));
        ui.close();
    }
}
fn tools(ui: &mut Ui, vm: &WorkbenchVm, t: &Tokens, d: Density, cmds: &mut Vec<Cmd>) {
    for (title, group) in [
        ("基础测量", &Tool::ALL[0..4]),
        ("最近距离", &Tool::ALL[4..7]),
        ("管道测量", &Tool::ALL[7..10]),
        ("专项工具", &Tool::ALL[10..]),
    ] {
        controls::section(ui, t, d, title);
        ui.horizontal_wrapped(|ui| {
            for &tool in group {
                let item = super::ribbon::Tool::Measure(tool);
                let action = item.command(vm);
                let (icon, label) = item.label(vm);
                let selected = vm.measurement.tool == Some(tool) && !vm.measurement.quick;
                let response = ui.add_enabled(
                    action.is_ok(),
                    egui::Button::new(RichText::new(format!("{icon}  {label}")).color(
                        if selected {
                            t.accent_strong
                        } else {
                            t.text_primary
                        },
                    ))
                    .min_size(vec2(0., d.px(28.)))
                    .selected(selected),
                );
                match action {
                    Ok(cmd) => {
                        if response.on_hover_text(tool.hint()).clicked() {
                            cmds.push(cmd)
                        }
                    }
                    Err(e) => {
                        response.on_disabled_hover_text(e);
                    }
                }
            }
        });
    }
    controls::section(ui, t, d, "工程净空");
    ui.horizontal_wrapped(|ui| {
        for task in crate::measurement::engineering::Task::ALL {
            if ui.button(task.title()).clicked() {
                send(
                    cmds,
                    Action::Engineering(crate::measurement::engineering::Command::Open(task)),
                )
            }
        }
        button(ui, "支吊架计算", cmds, Action::OpenSupport);
    });
    if vm.access_point.read_face == ReadFaceKind::Store {
        ui.weak("库供数可使用表面、网格和辅助几何。设计数据与管道专项需切换到模型服务。");
    }
}
fn focus(row: &Record, cmds: &mut Vec<Cmd>) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for p in &row.points {
        for j in 0..3 {
            lo[j] = lo[j].min(p[j] as f32);
            hi[j] = hi[j].max(p[j] as f32);
        }
    }
    let size = (0..3).map(|j| hi[j] - lo[j]).fold(0_f32, f32::max);
    let pad = (0.15 * size).max(100.);
    cmds.push(Cmd::Model(ModelAction::FocusBounds {
        min_mm: lo.map(|x| x - pad),
        max_mm: hi.map(|x| x + pad),
    }));
}
fn row_actions(ui: &mut Ui, row: &Record, s: &Session, cmds: &mut Vec<Cmd>) {
    ui.horizontal_wrapped(|ui| {
        if ui.button("定位").clicked() {
            focus(row, cmds)
        }
        if ui.button("复制值").clicked() {
            copy(ui, row.number(&s.saved.settings, &s.frame))
        }
        if ui.button("复制报告").clicked() {
            copy(ui, row.report(&s.saved.settings, &s.frame))
        }
        if row.id != 0 {
            let visibility = if row.hidden { "显示" } else { "隐藏" };
            let allowed = dimensions::Body::convert(row, &s.frame);
            let response = ui.add_enabled(allowed.is_ok(), egui::Button::new("转尺寸"));
            if response.clicked() {
                send(
                    cmds,
                    Action::Dimension(dimensions::Command::Convert(row.id)),
                )
            }
            if let Err(reason) = allowed {
                response.on_disabled_hover_text(reason);
            }
            button(
                ui,
                visibility,
                cmds,
                Action::Record(row.id, Change::Visible),
            );
            ui.menu_button("更多", |ui| {
                if ui
                    .add_enabled(
                        row.status != Status::Missing && !s.busy,
                        egui::Button::new("重测"),
                    )
                    .on_disabled_hover_text("请先加载被测构件，或等待当前计算完成")
                    .clicked()
                {
                    send(cmds, Action::Record(row.id, Change::Remeasure));
                    ui.close()
                }
                if ui.button("删除此条").clicked() {
                    send(cmds, Action::Record(row.id, Change::Delete));
                    ui.close()
                }
            });
        }
    });
}
fn history(ui: &mut Ui, s: &Session, form: &mut Form, t: &Tokens, d: Density, cmds: &mut Vec<Cmd>) {
    ui.horizontal_wrapped(|ui| {
        button(ui, "全部显示", cmds, Action::ShowAll(true));
        button(ui, "全部隐藏", cmds, Action::ShowAll(false));
        for (name, which) in [("清空测量", false), ("清空净距", true)] {
            if ui.button(name).clicked() {
                send(cmds, Action::AskClear(which))
            }
        }
    });
    if let Some(which) = s.confirm_clear {
        let n = s
            .saved
            .records
            .iter()
            .filter(|x| x.tool.clearance() == which)
            .count();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "删除 {n} 条{}记录？",
                if which { "净距" } else { "测量" }
            ));
            if ui.button("确认删除").clicked() {
                send(cmds, Action::Clear(which));
            }
            if ui.button("取消").clicked() {
                send(cmds, Action::Panel(Some(Panel::History)))
            }
        });
    }
    ui.add(
        egui::TextEdit::singleline(&mut form.filter)
            .hint_text("按构件编号、类型或读数筛选")
            .desired_width(f32::INFINITY),
    );
    let needle = form.filter.trim().to_lowercase();
    let mut found = false;
    for r in s.saved.records.iter().rev() {
        let text = r.report(&s.saved.settings, &s.frame);
        if !needle.is_empty() && !text.to_lowercase().contains(&needle) {
            continue;
        }
        found = true;
        ui.push_id(r.id, |ui| {
            controls::rule(ui, t);
            let active = s.selected == Some(r.id);
            let label = format!(
                "{}    {}{}",
                r.tool.label(),
                r.label(&s.saved.settings, &s.frame),
                if r.hidden { "  ·  已隐藏" } else { "" }
            );
            let tone = if r.status != Status::Current || r.method.approximate() {
                t.warn
            } else {
                t.accent_strong
            };
            let response = ui
                .add(
                    egui::Button::new(RichText::new(&label).font(Font::strong(d)).color(tone))
                        .frame(false)
                        .selected(active)
                        .wrap(),
                )
                .on_hover_text(text);
            if response.clicked() {
                send(cmds, Action::Record(r.id, Change::Activate));
            }
            ui.horizontal_wrapped(|ui| {
                controls::badge(ui, t, d, r.method.label(), r.method.approximate());
                if r.status != Status::Current {
                    ui.label(
                        RichText::new(r.status.text())
                            .font(Font::body(d))
                            .color(t.warn),
                    );
                }
                if !active {
                    ui.label(
                        RichText::new(format!("#{}", r.id))
                            .font(Font::meta(d))
                            .color(t.text_muted),
                    );
                }
            });
            if active {
                for a in &r.inputs {
                    ui.label(a.caption());
                }
                ui.label(r.components(&s.saved.settings, &s.frame));
                let warning = r.support_warning();
                if !warning.is_empty() {
                    ui.label(warning);
                }
                if !r.detail.is_empty() {
                    ui.weak(&r.detail);
                }
            }
            row_actions(ui, r, s, cmds);
        });
    }
    if !found {
        controls::message(
            ui,
            t,
            d,
            if s.saved.records.is_empty() {
                "尚无记录。测量后自动保留，专项结果需点击「保留可见结果」。"
            } else {
                "没有匹配的记录，请更换关键词。"
            },
            false,
        );
    }
}
fn settings(ui: &mut Ui, vm: &WorkbenchVm, form: &mut Form, cmds: &mut Vec<Cmd>) {
    let s = &vm.measurement;
    let mut prefs = s.saved.settings.clone();
    let store = vm.access_point.read_face == ReadFaceKind::Store;
    ui.strong("拾取对象");
    ui.horizontal_wrapped(|ui| {
        for filter in Filter::ALL {
            let allowed =
                !store || matches!(filter, Filter::Screen | Filter::Graphics | Filter::Aid);
            if ui
                .add_enabled(
                    allowed,
                    egui::Button::new(filter.label())
                        .selected(filter == prefs.snaps.filter && !s.free),
                )
                .on_disabled_hover_text("需要模型服务的设计数据")
                .clicked()
            {
                prefs.snaps.filter = filter;
                if filter == Filter::Screen {
                    prefs.snaps.enabled[0] = true
                }
                send(cmds, Action::Free(false))
            }
        }
        ui.add_enabled(false, egui::Button::new("外部模型"))
            .on_disabled_hover_text("当前不支持外部模型拾取");
    });
    let sn = &mut prefs.snaps;
    let editable = !s.free && !matches!(sn.filter, Filter::Connection | Filter::Screen);
    ui.add_enabled_ui(editable, |ui| {
        ui.strong("拾取方式");
        ui.horizontal_wrapped(|ui| {
            for m in PickMethod::ALL {
                ui.selectable_value(&mut sn.method, m, m.label());
            }
        });
        match sn.method {
            PickMethod::Offset => {
                ui.add(
                    egui::DragValue::new(&mut sn.offset)
                        .prefix("定距 ")
                        .suffix(" mm")
                        .speed(1.),
                );
            }
            PickMethod::Fraction => {
                ui.add(
                    egui::DragValue::new(&mut sn.fraction)
                        .prefix("等分数 ")
                        .range(1..=10000),
                );
            }
            PickMethod::Ratio => {
                ui.add(
                    egui::DragValue::new(&mut sn.ratio)
                        .prefix("比例 ")
                        .speed(0.01),
                );
            }
            _ => (),
        }
    });
    if !editable {
        ui.weak("连接点和屏幕按实际位置取点");
    }
    ui.checkbox(&mut sn.significant, "捕捉显著点");
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut sn.cut, "使用斜切端点");
        for (i, label) in ["配件", "接头", "节点"].iter().enumerate() {
            ui.checkbox(&mut sn.split[i], *label);
        }
    });
    ui.collapsing("来源与像素范围", |ui| {
        egui::Grid::new("pick-sources")
            .striped(true)
            .show(ui, |ui| {
                for label in ["来源", "显示", "捕捉", "半径 px"] {
                    ui.weak(label);
                }
                ui.end_row();
                for source in Source::ALL {
                    let i = source as usize;
                    ui.label(source.label());
                    ui.checkbox(&mut sn.show[i], "");
                    ui.checkbox(&mut sn.enabled[i], "");
                    ui.add(egui::DragValue::new(&mut sn.radius[i]).range(1.0..=100.));
                    ui.end_row();
                }
            });
    });
    ui.separator();
    units(ui, &mut prefs);
    frame(ui, vm, form, cmds);
    if ui.button("恢复默认设置").clicked() {
        prefs = Default::default()
    }
    if prefs != s.saved.settings {
        send(cmds, Action::Configure(Box::new(prefs)))
    }
}
fn units(ui: &mut Ui, prefs: &mut Settings) {
    ui.horizontal_wrapped(|ui| {
        ui.label("长度");
        for (u, label) in [
            (LengthUnit::Mm, "毫米"),
            (LengthUnit::Cm, "厘米"),
            (LengthUnit::M, "米"),
        ] {
            ui.selectable_value(&mut prefs.unit, u, label);
        }
        ui.add(
            egui::DragValue::new(&mut prefs.precision)
                .range(0..=8)
                .suffix(" 位"),
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("距离单位");
        for (u, label) in [
            (None, "跟随全局"),
            (Some(LengthUnit::Mm), "mm"),
            (Some(LengthUnit::Cm), "cm"),
            (Some(LengthUnit::M), "m"),
        ] {
            ui.selectable_value(&mut prefs.distance_unit, u, label);
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("角度");
        for (u, label) in [
            (AngleUnit::Degrees, "度"),
            (AngleUnit::Radians, "弧度"),
            (AngleUnit::Gradians, "百分度"),
        ] {
            ui.selectable_value(&mut prefs.angles, u, label);
        }
        ui.add(
            egui::DragValue::new(&mut prefs.angle_precision)
                .range(0..=8)
                .suffix(" 位"),
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut prefs.direct, "直线尺寸");
        ui.checkbox(&mut prefs.axes, "分轴");
        ui.checkbox(&mut prefs.shortest_axes, "最短距分轴");
        ui.checkbox(&mut prefs.markers, "端点");
        ui.checkbox(&mut prefs.guides, "高差引线");
        ui.checkbox(&mut prefs.keep_lines, "保留旧距离图形");
        ui.checkbox(&mut prefs.angle_label, "角度标签");
        ui.checkbox(&mut prefs.angle_markers, "角度端点");
        ui.checkbox(&mut prefs.elevation_leader, "标高引线");
        ui.checkbox(&mut prefs.delta_ends, "起终点标高");
        ui.checkbox(&mut prefs.delta_label, "高差标签");
    });
}
fn frame(ui: &mut Ui, vm: &WorkbenchVm, form: &mut Form, cmds: &mut Vec<Cmd>) {
    let s = &vm.measurement;
    ui.label(format!("参考系 · {}", s.frame.name));
    ui.horizontal_wrapped(|ui| {
        button(ui, "世界", cmds, Action::Frame(None));
        ui.add_enabled_ui(
            vm.access_point.read_face != ReadFaceKind::Store && !s.frame_pending,
            |ui| {
                for (label, owner) in [("当前构件", false), ("上级构件", true)] {
                    if ui
                        .add_enabled(vm.selection.primary().is_some(), egui::Button::new(label))
                        .on_disabled_hover_text("请先选择构件")
                        .clicked()
                        && let Some(id) = vm.selection.primary()
                    {
                        send(cmds, Action::Frame(Some((id, owner))))
                    }
                }
                let id = parse_id(&form.reference);
                ui.add(
                    egui::TextEdit::singleline(&mut form.reference)
                        .desired_width(125.)
                        .hint_text("如 24381/145018"),
                );
                if ui
                    .add_enabled(id.is_some(), egui::Button::new("指定构件"))
                    .clicked()
                    && let Some(id) = id
                {
                    send(cmds, Action::Frame(Some((id, false))))
                }
            },
        );
    });
    if s.frame_pending {
        ui.weak("正在解析参考系…");
    }
}
fn aids(ui: &mut Ui, s: &Session, form: &mut Form, cmds: &mut Vec<Cmd>) {
    ui.weak("仅本次会话可用。按东、北、上填写世界坐标，单位为毫米。");
    ui.horizontal_wrapped(|ui| {
        for (i, label) in ["两点线", "方向线", "法向面", "三点面"].iter().enumerate() {
            ui.selectable_value(&mut form.kind, i, *label);
        }
    });
    ui.add(egui::TextEdit::singleline(&mut form.name).hint_text("辅助几何名称"));
    let labels = match form.kind {
        0 => &["起点", "终点"][..],
        1 => &["位置", "方向"][..],
        2 => &["位置", "法向"][..],
        _ => &["点一", "点二", "点三"][..],
    };
    for (i, label) in labels.iter().enumerate() {
        ui.label(*label);
        ui.horizontal_wrapped(|ui| {
            for (k, v) in form.points[i].iter_mut().enumerate() {
                ui.add(
                    egui::DragValue::new(v)
                        .speed(1.)
                        .prefix(["E ", "N ", "U "][k]),
                );
            }
        });
    }
    if form.kind != 0 {
        ui.add(
            egui::DragValue::new(&mut form.size)
                .range(0.001..=1e8)
                .prefix(if form.kind == 1 {
                    "长度 "
                } else {
                    "面边长 "
                })
                .suffix(" mm"),
        );
    }
    if ui.button("添加并捕捉").clicked() {
        let name = if form.name.trim().is_empty() {
            format!(
                "辅助{} {}",
                if form.kind < 2 { "线" } else { "面" },
                s.aids.len() + 1
            )
        } else {
            form.name.trim().to_string()
        };
        match Feature::aid(name, form.points, form.kind, form.size) {
            Ok(f) => {
                send(cmds, Action::AddAid(f));
                form.message.clear();
                form.name.clear()
            }
            Err(e) => form.message = e,
        }
    }
    if !form.message.is_empty() {
        ui.label(&form.message);
    }
    for (i, f) in s.aids.iter().enumerate() {
        ui.horizontal_wrapped(|ui| {
            ui.label(&f.label);
            button(
                ui,
                if f.hidden { "显示" } else { "隐藏" },
                cmds,
                Action::ToggleAid(i),
            );
            button(ui, "删除", cmds, Action::RemoveAid(i));
        });
    }
    if !s.aids.is_empty() {
        button(ui, "清空辅助线面", cmds, Action::ClearAids)
    }
}
fn result(
    ui: &mut Ui,
    vm: &WorkbenchVm,
    form: &mut Form,
    rect: Rect,
    t: &Tokens,
    d: Density,
    cmds: &mut Vec<Cmd>,
) {
    let s = &vm.measurement;
    let mut prefs = s.saved.settings.clone();
    let Some(tool) = s.tool else { return };
    ui.horizontal_wrapped(|ui| {
        match tool {
            Tool::Angle => {
                ui.selectable_value(&mut prefs.two_lines, false, "三点角度");
                ui.selectable_value(&mut prefs.two_lines, true, "两线夹角");
            }
            Tool::Distance => {
                ui.checkbox(&mut prefs.perpendicular, "测量垂距");
                ui.add_enabled_ui(!prefs.perpendicular, |ui| {
                    ui.checkbox(&mut prefs.continuous, "连续测量");
                });
            }
            Tool::Elevation | Tool::Delta => {
                ui.add(
                    egui::DragValue::new(&mut prefs.datum)
                        .prefix("标高基准 ")
                        .suffix(" mm")
                        .speed(1.),
                );
                if ui.button("归零").clicked() {
                    prefs.datum = 0.
                }
                ui.checkbox(&mut prefs.absolute, "绝对标高");
                ui.checkbox(&mut prefs.relative, "相对标高");
            }
            _ => (),
        }
        if !tool.clearance() {
            ui.checkbox(&mut prefs.retain, "自动保留标注");
        }
    });
    if !s.choices.is_empty() {
        ui.strong("选择捕捉候选");
        for (i, c) in s.choices.iter().enumerate() {
            button(ui, &c.anchor.caption(), cmds, Action::SelectCandidate(i))
        }
        button(ui, "取消", cmds, Action::Cancel);
    }
    let input = if !s.inputs.is_empty() {
        &s.inputs[..]
    } else {
        s.latest
            .as_ref()
            .map(|r| r.inputs.as_slice())
            .unwrap_or_default()
    };
    for (i, a) in input.iter().enumerate() {
        ui.horizontal_wrapped(|ui| {
            controls::badge(ui, t, d, ["A", "B", "C"].get(i).unwrap_or(&"·"), false);
            ui.label(
                RichText::new(a.caption())
                    .font(Font::label(d))
                    .color(t.text_primary),
            );
            if let Some(ray) = s
                .layers
                .get(i)
                .filter(|r| r.revision == vm.pick_revision && r.hits.len() > 1)
                && !tool.panel()
                && !s.busy
                && (!tool.service() || !s.inputs.is_empty())
            {
                let layer = s.layer_indices.get(i).copied().unwrap_or_default();
                ui.menu_button(format!("{}/{} 换层", layer + 1, ray.hits.len()), |ui| {
                    for (j, h) in ray.hits.iter().enumerate() {
                        if ui
                            .button(format!("{}  {} {}", j + 1, h.noun, h.id.to_slash_string()))
                            .clicked()
                        {
                            send(cmds, Action::SwitchLayer(i));
                            pick(vm, ray.clone(), j, false, rect, cmds);
                            ui.close()
                        }
                    }
                });
            }
        });
    }
    if tool == Tool::Wall && s.inputs.len() == 2 {
        if primary(ui, t, d, "确认计算  Enter", !s.busy).clicked() {
            send(cmds, Action::Confirm)
        }
    }
    if let Some(row) = &s.latest {
        reading(ui, row, &prefs, s, t, d);
        row_actions(ui, row, s, cmds);
        if row.id == 0 {
            if primary(ui, t, d, "保留本次标注", true).clicked() {
                send(cmds, Action::Retain)
            }
        }
        if let Some(text) = &s.previous
            && ui.button("复制上一组").clicked()
        {
            copy(ui, text.clone())
        }
    }
    ui.horizontal_wrapped(|ui| {
        if !s.busy
            && (!s.inputs.is_empty() || !s.cross.is_empty() || s.latest.is_some() && tool.design())
        {
            button(ui, "退回一步", cmds, Action::Back)
        }
        if tool == Tool::Distance
            && !prefs.perpendicular
            && s.inputs.is_empty()
            && s.latest.is_some()
        {
            if primary(ui, t, d, "从终点继续  空格", true).clicked() {
                send(cmds, Action::Repeat)
            }
        }
    });
    if tool.design() {
        ui.collapsing("单位、标注与参考系", |ui| {
            units(ui, &mut prefs);
            frame(ui, vm, form, cmds);
        });
    }
    if prefs != s.saved.settings {
        send(cmds, Action::Configure(Box::new(prefs)))
    }
}
pub(super) fn panel(
    ui: &mut Ui,
    rect: Rect,
    vm: &WorkbenchVm,
    t: &Tokens,
    d: Density,
    cmds: &mut Vec<Cmd>,
    avoid: &[Rect],
) -> Rect {
    let s = &vm.measurement;
    if s.dimensions.dirty && s.dimensions.since.is_some() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(420))
    }
    if s.design_needed()
        && s.hover
            .as_ref()
            .and_then(|r| r.hits.first())
            .is_some_and(|h| !s.design.contains_key(&h.id) && !s.loading.contains(&h.id))
    {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100))
    }
    if let Some((ray, index, other)) = &s.pending_hit
        && ray.revision == vm.pick_revision
        && ray
            .hits
            .get(*index)
            .is_some_and(|h| s.design.contains_key(&h.id))
    {
        pick(vm, ray.clone(), *index, *other, rect, cmds)
    }
    let Some(current) = s.panel else {
        return Rect::NOTHING;
    };
    let key = ui.scope_id().with((
        "survey-panel",
        &vm.project,
        &vm.measurement.dimensions.local.document.document_id,
        vm.refresh_generation,
    ));
    let mut form = ui
        .data_mut(|data| data.remove_temp::<Form>(key))
        .unwrap_or_else(|| Form {
            size: 1000.,
            ..Default::default()
        });
    let width = d.px(356.).min((rect.width() - d.px(24.)).max(1.));
    let top = if rect.height() < d.px(300.) {
        d.px(4.)
    } else {
        d.px(46.)
    };
    let max_height = (rect.height() - top - d.px(72.))
        .max(d.px(65.))
        .min((rect.height() - top - 2.).max(1.));
    let mut pos = pos2(rect.right() - width - d.px(14.), rect.top() + top);
    if let Some(strip) = super::picking::navigation::clear_strip(
        rect,
        Rect::from_min_size(pos, vec2(width, max_height)),
        avoid,
        d.px(6.),
        width,
        pos.x,
    ) {
        pos.x = (strip.right() - width - d.px(8.)).max(strip.left());
    }
    let t = &t.workbench();
    let layer = egui::Window::new("测量")
        .id(ui.scope_id().with((
            "survey-window",
            d.base() as i32,
            rect.width().round() as i32,
            rect.height().round() as i32,
        )))
        .default_pos(pos)
        .default_size(vec2(width + 2., max_height + 2.))
        .min_size(vec2(0., 0.))
        .constrain_to(rect)
        .resizable(false)
        .title_bar(false)
        .frame(
            egui::Frame::NONE
                .fill(t.bg_panel)
                .stroke(Stroke::new(1., t.border_strong))
                .corner_radius(radius::LG)
                .shadow(t.room_shadow()),
        )
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let start = ui.cursor().top();
            title_bar(ui, vm, current, t, d, cmds);
            let fixed = max_height >= d.px(135.) && width >= d.px(280.);
            if fixed {
                tabs(ui, s, current, t, d, cmds);
            }
            let remaining = (max_height - (ui.cursor().top() - start)).max(1.);
            egui::ScrollArea::vertical()
                .id_salt((
                    "measure-body",
                    current as usize,
                    s.tool,
                    s.engineering.spec.task as usize,
                ))
                .max_height(remaining)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if !fixed {
                        tabs(ui, s, current, t, d, cmds);
                    }
                    egui::Frame::NONE
                        .inner_margin(egui::Margin::symmetric(d.px(10.) as i8, d.px(9.) as i8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width().max(1.));
                            ui.spacing_mut().item_spacing = vec2(d.px(5.), d.px(5.));
                            ui.spacing_mut().button_padding = vec2(d.px(7.), d.px(4.));
                            if let Some(tool) = s.tool.filter(|_| {
                                s.interactive()
                                    && matches!(
                                        current,
                                        Panel::Result
                                            | Panel::Special
                                            | Panel::Aids
                                            | Panel::Settings
                                            | Panel::Dimensions
                                    )
                            }) {
                                ui.label(
                                    RichText::new(
                                        if s.latest.is_some()
                                            && s.inputs.is_empty()
                                            && current == Panel::Result
                                        {
                                            "测量完成，可继续拾点".to_owned()
                                        } else {
                                            s.prompt()
                                        },
                                    )
                                    .color(t.accent_strong)
                                    .font(Font::strong(d)),
                                );
                                if tool.design() {
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .add_enabled(
                                                vm.access_point.read_face != ReadFaceKind::Store,
                                                egui::Button::new("设计捕捉").selected(!s.free),
                                            )
                                            .on_disabled_hover_text("设计捕捉需要模型服务")
                                            .clicked()
                                        {
                                            send(cmds, Action::Free(false))
                                        }
                                        if ui.selectable_label(s.free, "自由表面").clicked() {
                                            send(cmds, Action::Free(true))
                                        }
                                        if !s.free {
                                            ui.weak(format!(
                                                "{} · {}",
                                                s.snaps().filter.label(),
                                                s.snaps().method().label()
                                            ));
                                        }
                                    });
                                }
                            }
                            if !s.choices.is_empty() && current != Panel::Result {
                                for (i, c) in s.choices.iter().enumerate() {
                                    button(
                                        ui,
                                        &c.anchor.caption(),
                                        cmds,
                                        Action::SelectCandidate(i),
                                    )
                                }
                                button(ui, "取消", cmds, Action::Cancel);
                            }
                            if s.pending_hit.is_some() {
                                ui.label("正在加载设计点…");
                                button(ui, "取消拾取", cmds, Action::Cancel);
                            }
                            if !s.info.is_empty() {
                                ui.weak(&s.info);
                            }
                            if s.design_needed()
                                && let Some(hit) = s.hover.as_ref().and_then(|ray| ray.hits.first())
                            {
                                if s.loading.contains(&hit.id) && s.pending_hit.is_none() {
                                    ui.weak("正在读取连接点和构件原点…");
                                }
                                if let Some(data) = s.design.get(&hit.id)
                                    && !data.note.is_empty()
                                    && s.error.is_empty()
                                {
                                    ui.colored_label(t.warn, &data.note);
                                }
                            }
                            if !s.error.is_empty() {
                                controls::message(ui, t, d, &s.error, true);
                                button(ui, "重试", cmds, Action::Retry)
                            }
                            if !s.warning.is_empty() {
                                ui.collapsing("数据与覆盖提示", |ui| {
                                    ui.colored_label(t.warn, &s.warning);
                                });
                            }
                            if !s.storage_error.is_empty() {
                                controls::message(ui, t, d, &s.storage_error, true);
                                button(ui, "重试保存", cmds, Action::Save)
                            }
                            if s.busy {
                                ui.spinner();
                                button(ui, "停止计算", cmds, Action::Stop);
                            }
                            match current {
                                Panel::Engineering => engineering::panel(ui, vm, t, d, cmds),
                                Panel::Dimensions => drawing::panel(ui, vm, t, d, cmds),
                                Panel::Review => {
                                    review::panel(ui, vm, &mut form.review, t, d, cmds)
                                }
                                Panel::Tools => tools(ui, vm, t, d, cmds),
                                Panel::Result => result(ui, vm, &mut form, rect, t, d, cmds),
                                Panel::Settings => settings(ui, vm, &mut form, cmds),
                                Panel::Aids => aids(ui, s, &mut form, cmds),
                                Panel::History => history(ui, s, &mut form, t, d, cmds),
                                Panel::Special => {
                                    special::show(ui, vm, &mut form.special, t, d, cmds)
                                }
                            }
                        });
                });
        });
    ui.data_mut(|data| data.insert_temp(key, form));
    layer.map_or(Rect::NOTHING, |w| w.response.rect)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tools_and_panels_fit_both_themes_and_densities() {
        for size in [vec2(1366., 768.), vec2(536., 328.)] {
            for density in Density::ALL {
                for t in [Tokens::light(), Tokens::dark()] {
                    let ctx = egui::Context::default();
                    let rect = Rect::from_min_size(Pos2::ZERO, size);
                    let mut vm = WorkbenchVm::default();
                    let mut cmds = vec![];
                    for tool in Tool::ALL {
                        vm.measurement.enter(Some(tool), false, false);
                        for page in [vm.measurement.panel.unwrap(), Panel::History, Panel::Tools] {
                            vm.measurement.panel = Some(page);
                            let raw = egui::RawInput {
                                screen_rect: Some(rect),
                                ..Default::default()
                            };
                            let mut output = ctx.run_ui(raw, |ui| {
                                egui::CentralPanel::default().show(ui, |ui| {
                                    let bounds = panel(ui, rect, &vm, &t, density, &mut cmds, &[]);
                                    assert!(bounds.is_positive() && bounds.is_finite());
                                });
                            });
                            output.textures_delta.clear();
                        }
                    }
                    assert!(cmds.is_empty());
                }
            }
        }
    }

    #[test]
    fn measured_window_keeps_the_model_center_clear_and_uses_available_height() {
        for d in Density::ALL {
            for t in [Tokens::light(), Tokens::dark()] {
                let ctx = egui::Context::default();
                crate::style::theme_tokens::apply(&ctx, &t, d);
                let mut vm = WorkbenchVm::default();
                let mut cmds = vec![];
                let view = Rect::from_min_max(pos2(272., 128.), pos2(1320., 962.));
                let cube = Rect::from_min_size(pos2(1228., 145.), vec2(75., 80.));
                let bar = Rect::from_min_size(pos2(650., 904.), vec2(292., 40.));
                let mut bounds = Rect::NOTHING;
                let mut tick = 0;
                for active in [
                    Panel::Result,
                    Panel::Engineering,
                    Panel::History,
                    Panel::Dimensions,
                    Panel::Review,
                    Panel::Aids,
                    Panel::Settings,
                    Panel::Tools,
                ] {
                    vm.measurement.enter(Some(Tool::Distance), false, false);
                    vm.measurement.panel = Some(active);
                    if active == Panel::Engineering {
                        vm.measurement.tool = None;
                        vm.measurement.engineering.spec =
                            crate::measurement::engineering::Spec::new(
                                crate::measurement::engineering::Task::Opening,
                            );
                        vm.measurement.engineering.spec.path = "0 0 -500; 0 0 500".into();
                    }
                    let mut prior = Rect::NOTHING;
                    for frame in 0..24 {
                        tick += 1;
                        let raw = egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600., 990.))),
                            time: Some(tick as f64 / 60.),
                            ..Default::default()
                        };
                        let mut output = ctx.run_ui(raw, |ui| {
                            egui::CentralPanel::default().show(ui, |ui| {
                                bounds = panel(ui, view, &vm, &t, d, &mut cmds, &[cube, bar]);
                            });
                        });
                        output.textures_delta.clear();
                        if frame >= 12 {
                            assert!(
                                bounds.is_positive() && view.expand(2.).contains_rect(bounds),
                                "{active:?} {d:?} {bounds:?}"
                            );
                            assert!(
                                !bounds.contains(view.center())
                                    && !bounds.intersects(cube)
                                    && !bounds.intersects(bar),
                                "{active:?} {d:?} {bounds:?}"
                            );
                            assert!(
                                (bounds.height() - prior.height()).abs() < 1.1
                                    && (bounds.width() - prior.width()).abs() < 1.1,
                                "unstable {active:?} {prior:?} {bounds:?}"
                            );
                        }
                        prior = bounds;
                    }
                    if active == Panel::Engineering {
                        assert!(bounds.height() > d.px(500.), "short body {d:?} {bounds:?}");
                    }
                }
                assert!(cmds.is_empty());
            }
        }
    }
}
