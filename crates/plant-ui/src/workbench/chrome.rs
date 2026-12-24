//! 工作台标题栏、分组工具区与项目状态栏。
use egui::{
    Align, Color32, CornerRadius, Layout, Margin, PointerButton, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
};
use egui_phosphor::regular as ph;

use super::{DockSide, DockVisibility};
use crate::settings::shortcuts::{Action, Bindings};
use crate::style::theme_tokens::Font;
use crate::style::tokens::{Density, Status, Tokens, radius, space};
use crate::style::widgets;
use crate::vm::{ModelLoadVm, NavEntryVm, NavHistoryVm, WorkbenchVm};
use crate::{Cmd, NavStep};

/// 右键列表最多列几条。栈上限 50，全摆出来是一屏菜单；围着游标取最近的十来条，
/// 再远的多按几次箭头也到得了。
const NAV_MENU_ROWS: usize = 12;

pub(super) fn workbench_tokens(t: &Tokens) -> Tokens {
    t.workbench()
}

pub fn title_bar(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    vis: DockVisibility,
    focused: bool,
    search: &mut super::search::State,
    queue: &crate::task_queue::Vm,
    retries: &mut crate::task_queue::State,
    cmds: &mut Vec<Cmd>,
) {
    let app = t.app_bar();
    ui.spacing_mut().item_spacing.y = 0.;
    egui::Frame::new()
        .fill(app.bg_chrome)
        .inner_margin(Margin::symmetric(d.px(10.) as i8, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(d.title_bar_h());
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = d.px(5.);
                let width = ui.available_width() / d.scale();
                let tight = width < 680.;
                if width > 415. {
                    logo(ui, &app, d);
                }
                if width > 340. {
                    ui.label(
                        RichText::new(crate::help::PRODUCT_NAME)
                            .font(Font::title(d))
                            .color(app.text_primary),
                    );
                    version_badge(ui, &app, d, vm, cmds);
                }
                if !tight {
                    divider(ui, &app, d);
                    let name = if vm.project.is_empty() {
                        "当前项目".into()
                    } else {
                        format!("项目名 {}", vm.project)
                    };
                    let name_width = ui
                        .painter()
                        .layout_no_wrap(name.clone(), Font::body(d), app.text_primary)
                        .size()
                        .x;
                    let w = (name_width + d.px(27.))
                        .clamp(d.px(85.), d.px(if width > 900. { 186. } else { 114. }));
                    let button = ui.add_sized(
                        [w, d.px(27.)],
                        egui::Button::new(
                            RichText::new(&name)
                                .font(Font::body(d))
                                .color(app.text_primary),
                        )
                        .truncate()
                        .fill(app.bg_header)
                        .stroke(Stroke::new(1., app.border)),
                    );
                    if button
                        .on_hover_text(format!("{name} · 查看或切换项目"))
                        .clicked()
                    {
                        cmds.push(Cmd::OpenProjectPicker);
                    }
                    if !vm.project_code.is_empty() && width > 1120. {
                        let code = format!("项目代号 {}", vm.project_code);
                        let label =
                            ui.painter()
                                .layout_no_wrap(code, Font::mono_meta(d), app.text_muted);
                        if label.size().x <= d.px(154.) {
                            ui.label(label);
                        }
                    }
                    if width > 870. {
                        nav_buttons(ui, &app, d, &vm.nav, &vm.shortcuts, cmds);
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !tight {
                        user_badge(ui, t, d, vm, cmds);
                        divider(ui, &app, d);
                    }
                    if width > 585. {
                        notification_bell(ui, t, d, vm, queue, retries, cmds);
                    }
                    if width > 840. || focused {
                        let icon = if focused {
                            ph::CORNERS_IN
                        } else {
                            ph::CORNERS_OUT
                        };
                        if ui
                            .add(widgets::tool_btn(&app, d, icon, focused))
                            .on_hover_text(format!(
                                "{}专注视图  {}",
                                if focused { "退出" } else { "" },
                                vm.shortcuts.label(Action::FocusMode)
                            ))
                            .clicked()
                        {
                            cmds.push(Cmd::ToggleFocusView);
                        }
                    }
                    if width > 520. {
                        if ui
                            .add(widgets::tool_btn(
                                &app,
                                d,
                                if t.dark { ph::SUN } else { ph::MOON },
                                false,
                            ))
                            .on_hover_text(if t.dark {
                                "切换到亮色主题"
                            } else {
                                "切换到深色主题"
                            })
                            .clicked()
                        {
                            cmds.push(Cmd::ToggleTheme);
                        }
                    }
                    if width > 420. || width < 340. {
                        for (side, on) in [
                            (DockSide::Right, vis.right),
                            (DockSide::Bottom, vis.bottom),
                            (DockSide::Left, vis.left),
                        ] {
                            if dock_toggle(ui, &app, d, side, on).clicked() {
                                cmds.push(Cmd::ToggleDock(side));
                            }
                        }
                    }
                    divider(ui, &app, d);
                    super::search::search_box(ui, t, d, vm, search, cmds);
                });
            });
        });
    hairline(ui, t);
}

pub(super) fn command_bar(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    ribbon: &mut super::ribbon::State,
    cmds: &mut Vec<Cmd>,
) {
    nav_shortcuts(ui, vm, cmds);
    let width = ui.available_width();
    let height = ribbon.height(d);
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let inset = ribbon.inset(d);
    let narrow = width < d.px(680.);
    let tight = width < d.px(896.);
    let panel = area.shrink2(vec2(if inset > 0. { d.px(9.) } else { 0. }, inset));
    let ws = if narrow { d.px(36.) } else { d.px(94.) };
    let workspace = Rect::from_min_size(panel.min, vec2(ws, panel.height()));
    let heading = Rect::from_min_max(pos2(workspace.right() + inset, panel.top()), panel.max);
    ui.painter().rect_filled(area, 0., t.bg_app);
    ribbon.workspace_button(ui, workspace, t, d, vm, cmds);
    ui.painter().rect(
        heading,
        if inset > 0. { 8. } else { 0. },
        t.bg_panel,
        Stroke::new(1., t.border),
        StrokeKind::Inside,
    );
    let content = heading.shrink2(vec2(d.px(if narrow { 3. } else { 9. }), 0.));
    let tabs_height = d.px(30.).min(heading.height());
    let tabs = Rect::from_min_size(content.min, vec2(content.width(), tabs_height));
    let mut top = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("wb-tabs")
            .max_rect(tabs)
            .layout(Layout::left_to_right(Align::Center)),
    );
    top.spacing_mut().item_spacing.x = d.px(3.);
    let menu_width = if narrow { d.px(48.) } else { d.px(318.) };
    let mut menu = top.new_child(
        egui::UiBuilder::new()
            .id_salt("wb-menu")
            .max_rect(Rect::from_min_max(
                pos2(tabs.right() - menu_width, tabs.top()),
                tabs.max,
            ))
            .layout(Layout::right_to_left(Align::Center)),
    );
    let mut tab_area = top.new_child(
        egui::UiBuilder::new()
            .id_salt("wb-group-tabs")
            .max_rect(Rect::from_min_max(
                tabs.min,
                pos2(tabs.right() - menu_width - d.px(4.), tabs.bottom()),
            ))
            .layout(Layout::left_to_right(Align::Center)),
    );
    ribbon.tabs(&mut tab_area, t, d, vm, cmds);
    {
        let ui = &mut menu;
        ui.spacing_mut().button_padding.x = d.px(4.);
        let project = ui.add(command_menu_button(
            d,
            if narrow { ph::DOTS_THREE } else { "项目" },
            !narrow,
        ));
        crate::history::targets::mark(ui.ctx(),||"project-menu".into(),project.rect);
        let project_popup = egui::Popup::menu(&project);
        open_menu_marker(ui, t, d, &project, project_popup.is_open());
        project_popup.show(|ui| {
            ui.set_min_width(d.px(236.0));
            if ui
                .add(command_menu_action(
                    d,
                    ph::FOLDER_OPEN,
                    "当前项目…",
                    "查看配置",
                ))
                .clicked()
            {
                cmds.push(Cmd::OpenProjectPicker);
                ui.close();
            }
            ui.separator();
            // 没连上库时取回工作无从谈起：没有树可重查，也没有
            // 模型可重载。禁用而不是隐藏——菜单项换位置比灰着更难找。
            //
            // 重新生成 / 清理跑着的时候也灰。那一趟正在逐个删掉（并重做）库里的产物，
            // 中间插一次清场重装，重装的是一份删了一半的模型。
            if tight {
                ui.horizontal(|ui| {
                    nav_buttons(ui, t, d, &vm.nav, &vm.shortcuts, cmds);
                    ui.label("视图历史");
                });
                ui.separator();
            }
            let focused = ribbon.focused();
            if ui
                .add(command_menu_action(
                    d,
                    if focused {
                        ph::CORNERS_IN
                    } else {
                        ph::CORNERS_OUT
                    },
                    if focused {
                        "退出专注视图"
                    } else {
                        "专注视图"
                    },
                    &vm.shortcuts.label(Action::FocusMode),
                ))
                .clicked()
            {
                cmds.push(Cmd::ToggleFocusView);
                ui.close();
            }
            if ui
                .add(command_menu_action(
                    d,
                    ph::ARROW_COUNTER_CLOCKWISE,
                    "恢复默认布局",
                    "重置分栏",
                ))
                .on_hover_text("恢复默认栏宽、面板和页签，保留工具收藏与主题")
                .clicked()
            {
                cmds.push(Cmd::ResetWorkbenchLayout);
                ui.close();
            }
            ui.separator();
            let busy = vm.get_work_busy;
            let regen = vm.regen_busy;
            let label = if busy {
                "正在取回工作…"
            } else {
                "取回工作"
            };
            let get_work = ui
                .add_enabled(
                    vm.data_source_ok && !busy && !regen,
                    command_menu_action(
                        d,
                        ph::ARROW_CLOCKWISE,
                        label,
                        if busy || regen {
                            "请稍候"
                        } else {
                            "GET WORK"
                        },
                    ),
                )
                .on_disabled_hover_text(if busy {
                    "取回工作正在进行"
                } else if regen {
                    "重新生成 / 清理模型正在进行"
                } else {
                    "连接数据源后可用"
                });
            if get_work.clicked() {
                cmds.push(Cmd::GetWork);
                ui.close();
            }
            for (enabled, label, tip) in [
                (
                    false,
                    "手动取回",
                    "不轮询后台。点击「取回工作」刷新树和已加载的模型。",
                ),
                (
                    true,
                    "后台监控",
                    "定期查看任务和库版本，有变化时提示，仍需手动取回。",
                ),
            ] {
                if ui
                    .radio(vm.background_monitoring == enabled, label)
                    .on_hover_text(tip)
                    .clicked()
                {
                    if vm.background_monitoring != enabled {
                        cmds.push(Cmd::SetBackgroundMonitoring(enabled));
                    }
                    ui.close();
                }
            }
            if let Some(detail) = vm.update_notice.as_deref() {
                ui.label(
                    RichText::new(update_notice_text(vm.update_processing, false))
                        .font(Font::micro(d))
                        .color(t.text_muted),
                )
                .on_hover_text(detail);
            }
            // 取回工作只取界面。哪一枚水位落后于文件时，
            // 这一行是唯一告诉人「该去的是另一个入口」的地方。
            if let Some(lag) = vm.watermark_lag.filter(|l| !l.is_empty()) {
                ui.label(
                    RichText::new(watermark_hint(lag))
                        .font(Font::micro(d))
                        .color(t.text_muted),
                );
            }
            ui.separator();
            // 虚拟孔洞预览（ADR-0031）：导入 AMS 提资表，布尔结果只改画面、
            // 不写回正式模型。与取回工作同理，连不上库时没得映射，灰掉。
            if ui
                .add_enabled(
                    vm.data_source_ok,
                    command_menu_action(d, ph::CIRCLE_DASHED, "导入虚拟孔洞…", "AMS 提资表"),
                )
                .on_disabled_hover_text("连接数据源后可用")
                .clicked()
            {
                cmds.push(Cmd::ImportVirtualHoles);
                ui.close();
            }
            if narrow {
                ui.separator();
                let versions=ui.menu_button("版本管理", |ui| {
                    crate::history::version_menu(ui, vm, vm.selection.primary(), cmds);
                });
                crate::history::targets::mark(ui.ctx(),||"versions-menu".into(),versions.response.rect);
                if ui.button("设置").clicked() {
                    cmds.push(Cmd::OpenSettings);
                    ui.close();
                }
                if ui.button("帮助").clicked() {
                    cmds.push(Cmd::OpenHelp);
                    ui.close();
                }
                if ui.button("关于").clicked() {
                    cmds.push(Cmd::OpenAbout);
                    ui.close();
                }
                if ui.button("切换主题").clicked() {
                    cmds.push(Cmd::ToggleTheme);
                    ui.close();
                }
            }
        });
        if !narrow {
            let create = ui.add(command_menu_button(d, "创建", true));
            let create_popup = egui::Popup::menu(&create);
            open_menu_marker(ui, t, d, &create, create_popup.is_open());
            create_popup.show(|ui| {
                ui.set_min_width(d.px(236.0));
                if ui
                    .add(command_menu_action(
                        d,
                        ph::SHARE_NETWORK,
                        "普通提资",
                        "创建提资任务",
                    ))
                    .clicked()
                {
                    cmds.push(Cmd::OpenDataPublish);
                    ui.close();
                }
                // 新入口，与上面那一项并排：同一组提资接口，多一道提资前检查（数据不是最新就先更新，
                // 追平了才让提交）。旧的那一项原样保留。
                if ui
                    .add(command_menu_action(
                        d,
                        ph::SHIELD_CHECK,
                        "检查提资",
                        "先检查再提资",
                    ))
                    .clicked()
                {
                    cmds.push(Cmd::DataHandover(crate::data_handover::Action::OpenChecked));
                    ui.close();
                }
                if ui
                    .add(command_menu_action(
                        d,
                        ph::HAND_POINTING,
                        "手动提资",
                        "手动创建提资任务",
                    ))
                    .clicked()
                {
                    cmds.push(Cmd::OpenManualDataPublish);
                    ui.close();
                }
            });

            let versions = ui.add(command_menu_button(d, "版本管理", true));
            crate::history::targets::mark(ui.ctx(),||"versions-menu".into(),versions.rect);
            let popup = egui::Popup::menu(&versions)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            open_menu_marker(ui, t, d, &versions, popup.is_open());
            popup.show(|ui| {
                crate::history::version_menu(ui, vm, vm.selection.primary(), cmds);
            });
            if ui.add(command_menu_button(d, "设置", false)).clicked() {
                cmds.push(Cmd::OpenSettings);
            }
            let help = ui.add(command_menu_button(d, "帮助", true));
            let help_popup = egui::Popup::menu(&help);
            open_menu_marker(ui, t, d, &help, help_popup.is_open());
            help_popup.show(|ui| {
                ui.set_min_width(d.px(236.0));
                if ui
                    .add(command_menu_action(
                        d,
                        ph::QUESTION,
                        "使用指引与快捷键",
                        "操作与视图",
                    ))
                    .clicked()
                {
                    cmds.push(Cmd::OpenHelp);
                    ui.close();
                }
                if ui
                    .add(command_menu_action(
                        d,
                        ph::TERMINAL_WINDOW,
                        "命令行参考",
                        "运行 help",
                    ))
                    .clicked()
                {
                    cmds.push(Cmd::FocusPane(super::Pane::CommandLine));
                    cmds.push(Cmd::SubmitCommand("help".to_owned()));
                    ui.close();
                }
                ui.separator();
                if ui
                    .add(command_menu_action(
                        d,
                        ph::INFO,
                        crate::help::ABOUT_TITLE,
                        crate::help::PRODUCT_VERSION,
                    ))
                    .clicked()
                {
                    cmds.push(Cmd::OpenAbout);
                    ui.close();
                }
            });
        }
    }
    if height == ribbon.height(d) && heading.bottom() > tabs.bottom() + 1. {
        ui.painter()
            .hline(heading.x_range(), tabs.bottom(), Stroke::new(1., t.border));
        let commands = Rect::from_min_max(pos2(content.left(), tabs.bottom() + 1.), content.max);
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("wb-group-tools")
                .max_rect(commands)
                .layout(Layout::left_to_right(Align::Center)),
        );
        row.set_clip_rect(row.clip_rect().intersect(heading));
        ribbon.tools(&mut row, t, d, vm, cmds);
    }
    ui.painter()
        .hline(area.x_range(), area.bottom(), Stroke::new(1., t.border));
}

/// 只展示当前选择的真实名称和参考号，保留完整名称供悬停查看。
fn selected_path(vm: &WorkbenchVm) -> Option<String> {
    let id = vm.selection.primary()?;
    let name = vm
        .selection_summary
        .iter()
        .find(|s| s.refno == id)
        .map(|s| s.name.as_str())
        .or_else(|| match &vm.props {
            crate::vm::PropsVm::Ready(data) if data.refno == id => Some(data.name.as_str()),
            _ => None,
        })
        .unwrap_or_default();
    let path = name
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("  ›  ");
    if path.is_empty() {
        Some(id.to_e3d_id())
    } else {
        Some(format!("{path}   {}", id.to_e3d_id()))
    }
}

pub fn status_bar(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    ui.spacing_mut().item_spacing.y = 0.;
    hairline(ui, t);
    egui::Frame::new()
        .fill(t.bg_panel)
        .inner_margin(Margin::symmetric(d.px(10.) as i8, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(d.status_bar_h());
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = d.px(5.);
                ui.spacing_mut().button_padding = vec2(d.px(4.), d.px(2.));
                let width = ui.available_width() / d.scale();
                let (color, label) = if vm.data_source_ok {
                    (t.success, "已连接")
                } else {
                    (t.warn, "未连接")
                };
                dot(ui, d, color);
                ui.label(
                    RichText::new(label)
                        .font(Font::body(d))
                        .color(t.text_secondary),
                );
                if width >= 870. {
                    access_point_chip(ui, t, d, vm);
                }
                divider(ui, t, d);
                if width > 390. {
                    meta_icon(ui, d, ph::CURSOR, t.text_secondary);
                }
                let summary = if vm.selection.is_empty() {
                    "未选中".into()
                } else {
                    format!("已选 {} 项", vm.selection.len())
                };
                ui.label(
                    RichText::new(summary)
                        .font(Font::body(d))
                        .color(t.text_secondary),
                )
                .on_hover_text(selected_path(vm).unwrap_or_else(|| "当前没有选择".into()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let refresh = super::ribbon::Tool::Refresh.command(vm);
                    let label = if vm.get_work_busy {
                        "取回中"
                    } else if width < 425. {
                        "取回"
                    } else {
                        "取回工作"
                    };
                    if ui
                        .add_enabled(
                            refresh.is_ok(),
                            egui::Button::new(
                                RichText::new(format!("{}  {label}", ph::ARROW_CLOCKWISE))
                                    .font(Font::strong(d))
                                    .color(t.accent_strong),
                            )
                            .frame(false),
                        )
                        .on_hover_text("从服务端取回最新工作")
                        .on_disabled_hover_text(refresh.as_ref().err().copied().unwrap_or_default())
                        .clicked()
                        && let Ok(cmd) = refresh
                    {
                        cmds.push(cmd);
                    }
                    if width > 530. {
                        divider(ui, t, d);
                        ui.label(
                            RichText::new("mm")
                                .font(Font::body(d))
                                .color(t.text_secondary),
                        );
                        if let Some(pose) = vm.camera_pose {
                            let label = if pose.ortho_height.is_some() {
                                "正交投影"
                            } else {
                                "透视投影"
                            };
                            let cmd = super::ribbon::Tool::Projection.command(vm);
                            if ui
                                .add_enabled(
                                    cmd.is_ok(),
                                    egui::Button::new(
                                        RichText::new(format!("{} {label}", ph::CUBE))
                                            .font(Font::body(d))
                                            .color(t.text_secondary),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("切换正交与透视投影")
                                .clicked()
                                && let Ok(cmd) = cmd
                            {
                                cmds.push(cmd);
                            }
                        }
                    }
                    if ui.available_width() > d.px(148.) && vm.model_load.is_some() {
                        model_load_progress(ui, t, d, vm, cmds);
                    } else if ui.available_width() > d.px(140.) && vm.update_notice.is_some() {
                        update_notice_chip(ui, t, d, vm);
                    }
                    if ui.available_width() > d.px(520.) {
                        ui.label(
                            RichText::new(format!("元素 {}", vm.element_count))
                                .font(Font::body(d))
                                .color(t.text_secondary),
                        );
                        ui.label(
                            RichText::new(format!("刷新 {}", vm.refresh_generation))
                                .font(Font::mono_meta(d))
                                .color(t.text_muted),
                        );
                    }
                    if ui.available_width() < d.px(30.) {
                        return;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if ui.available_width() > d.px(142.) {
                            queue_count(ui, t, d, vm, cmds);
                        }
                        if ui.available_width() >= d.px(84.)
                            && let Some(path) = selected_path(vm)
                        {
                            divider(ui, t, d);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&path)
                                        .font(Font::strong(d))
                                        .color(t.accent_strong),
                                )
                                .truncate(),
                            )
                            .on_hover_text(path);
                        }
                    });
                });
            });
        });
}

fn model_load_progress(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    let Some(state) = &vm.model_load else {
        return;
    };
    if let ModelLoadVm::Failed(label) | ModelLoadVm::Empty(label) = state {
        let (icon, short, fill, edge) = if matches!(state, ModelLoadVm::Empty(_)) {
            (ph::INFO, "暂无模型", t.bg_header, t.border_strong)
        } else {
            (ph::WARNING, "加载异常", t.danger_bg, t.danger)
        };
        let label = if ui.available_width() < d.px(211.) {
            short
        } else {
            label.as_str()
        };
        let text = RichText::new(format!("{icon}  {label}  ·  日志"))
            .font(Font::label(d))
            .color(t.text_primary);
        if ui
            .add(
                egui::Button::new(text)
                    .fill(fill)
                    .stroke(Stroke::new(1., edge))
                    .truncate(),
            )
            .on_hover_text("查看模型加载日志")
            .clicked()
        {
            cmds.push(Cmd::FocusPane(super::Pane::Logs));
        }
        return;
    }
    if matches!(
        state,
        ModelLoadVm::Loading { .. } | ModelLoadVm::Resolving(_)
    ) && vm.scene_loading
        && ui
            .small_button("停止")
            .on_hover_text("停止加载，保留已就绪的模型")
            .clicked()
    {
        cmds.push(Cmd::StopSceneLoad);
    }
    let fraction = state.fraction();
    let text = match state {
        ModelLoadVm::Loading {
            label, done, total, ..
        } if *total > 0 => {
            format!("{label}  {done}/{total}  {:.0}%", fraction.unwrap() * 100.0)
        }
        _ => state.label().to_owned(),
    };
    let fill = match state {
        ModelLoadVm::Success(_) => t.success,
        ModelLoadVm::Failed(_) => t.danger,
        _ => t.accent,
    };
    ui.add(
        egui::ProgressBar::new(fraction.unwrap_or(0.0))
            .desired_width(ui.available_width().min(d.px(240.)))
            .desired_height(d.px(14.0))
            .fill(fill)
            .animate(fraction.is_none())
            .text(RichText::new(text).font(Font::micro(d))),
    );
}

/// 状态栏那枚数据库芯片。点开是当前接入点的完整交代。
///
/// **连上之前也画。** 「连不上」正是最需要知道自己冲着谁去的那一刻，而那时候摆的是
/// 配置里的库名而不是项目名——项目名要连上才算数，不许拿配置里的字面值冒充。
fn access_point_chip(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm) {
    let ap = &vm.access_point;
    let connected = !vm.project.is_empty();
    if !connected && ap.db_url.trim().is_empty() {
        return;
    }
    divider(ui, t, d);
    let text = if connected && !vm.project_code.trim().is_empty() {
        vm.project_code.as_str()
    } else if connected {
        vm.project.as_str()
    } else if ap.database.trim().is_empty() {
        "接入点"
    } else {
        ap.database.as_str()
    };
    let width = ui
        .painter()
        .layout_no_wrap(text.to_owned(), Font::body(d), t.text_secondary)
        .size()
        .x;
    let response = ui
        .add_sized(
            [width.min(d.px(115.)) + d.px(12.), d.px(22.)],
            egui::Button::new(
                RichText::new(text)
                    .font(Font::body(d))
                    .color(t.text_secondary),
            )
            .truncate()
            .frame(false),
        )
        .on_hover_text(format!("{text} · 点击查看当前接入点"));
    egui::Popup::menu(&response).show(|ui| access_point_detail(ui, t, d, ap));
}

fn access_point_detail(ui: &mut Ui, t: &Tokens, d: Density, ap: &crate::vm::AccessPointVm) {
    ui.set_min_width(d.px(420.0));
    for (label, value) in [
        ("模型本体库", ap.db_url.as_str()),
        ("命名空间", ap.namespace.as_str()),
        ("数据库", ap.database.as_str()),
        ("MDB", ap.mdb.as_str()),
        ("用户", ap.user.as_str()),
        ("模型服务", ap.model_api_url.as_str()),
        ("数据中心", ap.data_api_url.as_str()),
        // 树 / 属性 / 搜索 / 三维实例此刻从哪儿读（ADR-0026）。库供数是保留档，
        // 用着它的人得看得出来。
        ("供数", ap.read_face.label()),
    ] {
        access_point_row(ui, t, d, label, value);
    }
    ui.separator();
    // 这一行是整块面板存在的理由：没有它，静默回落到工作目录 `DbOption.toml` 的那次
    // 启动与正常启动在界面上一模一样。
    access_point_row(ui, t, d, "配置来自", &ap.source);
}

fn access_point_row(ui: &mut Ui, t: &Tokens, d: Density, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(d.px(72.0));
            ui.label(
                RichText::new(label)
                    .font(Font::micro(d))
                    .color(t.text_muted),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (text, color) = if value.trim().is_empty() {
                ("未配置".to_owned(), t.text_muted)
            } else {
                (value.to_owned(), t.text_secondary)
            };
            ui.label(RichText::new(text).font(Font::mono_micro(d)).color(color));
        });
    });
}

/// 队列计数。队列视图被折起时由它叫住人，**不重复面板上的明细**——同一组数字
/// 两处渲染就是两处维护。
///
/// 还没读到过快照就整格不画：「队列 0」与「还没拿到第一份快照」是两句话，
/// 摆一个假的 0 会让人以为没活可干。
fn queue_count(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    use super::Pane;
    use crate::task_queue::Phase;
    let q = &vm.queue;
    let current = vm.data_source_ok && vm.background_monitoring && q.known && !q.unavailable;
    let (label, tone) = if !vm.data_source_ok {
        ("队列未连接".to_owned(), t.text_muted)
    } else if !vm.background_monitoring {
        ("队列未监控".to_owned(), t.text_muted)
    } else if q.unavailable {
        ("队列更新失败".to_owned(), t.warn)
    } else if !q.known {
        ("等待队列快照".to_owned(), t.text_muted)
    } else if q.paused {
        (format!("队列 {} · 已暂停", q.active), t.warn)
    } else {
        (format!("队列 {}", q.active), t.accent)
    };
    divider(ui, t, d);
    let button = |ui: &mut Ui, label: String, color| {
        ui.add(
            egui::Button::new(RichText::new(label).font(Font::body(d)).color(color))
                .truncate()
                .frame(false)
                .small(),
        )
    };
    let mut hint = "打开任务队列".to_owned();
    if current && (q.filtered_out > 0 || q.malformed > 0) {
        hint.push_str(&format!(
            "\n已过滤 {} 条其他项目记录，{} 条记录缺少库号",
            q.filtered_out, q.malformed
        ));
    }
    if button(ui, format!("{}  {label}", ph::LIST_CHECKS), tone)
        .on_hover_text(hint)
        .clicked()
    {
        cmds.push(Cmd::FocusPane(Pane::TaskQueue));
    }
    if current
        && ui.available_width() >= d.px(114.)
        && let Some((db, id)) = &q.incident
    {
        if button(ui, format!("db{db} 异常"), t.danger)
            .on_hover_text(format!("定位出错任务 {id}"))
            .clicked()
        {
            cmds.push(Cmd::RevealTask(id.clone()));
        }
        if ui.available_width() >= d.px(96.)
            && button(ui, "对应日志".into(), t.warn)
                .on_hover_text(format!("只显示包含任务号 {id} 的日志"))
                .clicked()
        {
            super::logs::filter_task(ui.ctx(), id);
            cmds.push(Cmd::FocusPane(Pane::Logs));
        }
    } else if current
        && ui.available_width() >= d.px(280.)
        && let Some((db, phase)) = q.latest
    {
        let result = match phase {
            Phase::Succeeded => "已完成",
            Phase::Partial => "部分完成",
            Phase::Failed => "失败",
            _ => "未知",
        };
        ui.label(
            RichText::new(format!("最近 db{db} {result}"))
                .font(Font::micro(d))
                .color(t.text_muted),
        );
    }
    if current
        && q.dead_letters > 0
        && ui.available_width() >= d.px(108.)
        && button(ui, format!("{} 个单元已停止重试", q.dead_letters), t.danger).clicked()
    {
        cmds.push(Cmd::FocusPane(Pane::TaskQueue));
    }
    if ui.available_width() >= d.px(136.) {
        let label = vm.jobs.latest_receipt().unwrap_or("作业跟踪");
        if button(ui, format!("{}  {label}", ph::STACK), t.text_secondary)
            .on_hover_text("打开作业跟踪与提资回执")
            .clicked()
        {
            cmds.push(Cmd::FocusPane(Pane::Jobs));
        }
    }
}

fn nav_buttons(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    nav: &NavHistoryVm,
    keys: &Bindings,
    cmds: &mut Vec<Cmd>,
) {
    ui.spacing_mut().item_spacing.x = 2.0;
    for (step, icon) in [
        (NavStep::Back, ph::ARROW_LEFT),
        (NavStep::Forward, ph::ARROW_RIGHT),
    ] {
        let target = match step {
            NavStep::Back => nav.back_target(),
            _ => nav.forward_target(),
        };
        let response = ui
            .add_enabled(target.is_some(), widgets::tool_btn(t, d, icon, false))
            .on_hover_text(nav_hint(step, target, keys))
            .on_disabled_hover_text(nav_hint(step, None, keys));
        if response.clicked() {
            cmds.push(Cmd::Navigate(step));
        }
        // 禁用的那枚接不到右键；栈非空时至少有一枚是亮的，列表从它那儿开。
        if !nav.is_empty() {
            egui::Popup::context_menu(&response)
                .show(|ui| nav_menu(ui, &Tokens::of(t.dark).workbench(), d, nav, keys, cmds));
        }
    }
    ui.spacing_mut().item_spacing.x = space::S1;
}

/// 右键弹出的最近位置列表：新的在上，当前项高亮，点一条直接跳。
fn nav_menu(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    nav: &NavHistoryVm,
    keys: &Bindings,
    cmds: &mut Vec<Cmd>,
) {
    ui.set_min_width(d.px(260.0));
    ui.label(
        RichText::new("最近位置")
            .font(Font::micro(d))
            .color(t.text_muted),
    );
    ui.add_space(space::S1);
    let Some(cursor) = nav.cursor else {
        return;
    };
    for i in nav_menu_range(nav.entries.len(), cursor, NAV_MENU_ROWS).rev() {
        let entry = &nav.entries[i];
        let current = i == cursor;
        let hint = match (current, i > cursor) {
            (true, _) => "当前".to_owned(),
            (false, true) => {
                pane_name(entry.pane).map_or("前进".to_owned(), |p| format!("{p} · 前进"))
            }
            (false, false) => pane_name(entry.pane).unwrap_or_default().to_owned(),
        };
        let (fg, bg) = if current {
            (t.accent_strong, t.accent_bg)
        } else {
            (t.text_primary, Color32::TRANSPARENT)
        };
        let row = egui::Button::new(
            RichText::new(format!(
                "{}  {}",
                super::noun_icon(&entry.noun),
                entry.label
            ))
            .font(Font::label(d))
            .color(fg),
        )
        .shortcut_text(RichText::new(hint).font(Font::micro(d)))
        .fill(bg)
        .min_size(vec2(d.px(248.0), d.px(28.0)));
        if ui.add(row).clicked() {
            cmds.push(Cmd::Navigate(NavStep::Jump(i)));
            ui.close();
        }
    }
    ui.separator();
    ui.label(
        RichText::new(format!(
            "{} / {} · 鼠标侧键",
            keys.label(Action::Back),
            keys.label(Action::Forward)
        ))
        .font(Font::micro(d))
        .color(t.text_muted),
    );
}

/// 列表里露出的那一段下标：围着游标取 `rows` 条，靠边时向另一侧补齐。
fn nav_menu_range(len: usize, cursor: usize, rows: usize) -> std::ops::Range<usize> {
    if len <= rows {
        return 0..len;
    }
    let half = rows / 2;
    let start = cursor.saturating_sub(half).min(len - rows);
    start..start + rows
}

/// `Alt+←` / `Alt+→` 与鼠标侧键。文本框有焦点时不吃键——`Alt+←` 在输入框里另有含义。
fn nav_shortcuts(ui: &mut Ui, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    if !ui.is_enabled()
        || vm.shortcuts_blocked
        || ui.ctx().text_edit_focused()
        || egui::Popup::is_any_open(ui.ctx())
        || ui.memory(|m| m.top_modal_layer().is_some())
        || crate::settings::shortcuts::composing(ui.ctx())
    {
        return;
    }
    let nav = &vm.nav;
    let back = vm.shortcuts.consume(ui.ctx(), Action::Back)
        || ui.input(|i| i.pointer.button_released(PointerButton::Extra1));
    let forward = vm.shortcuts.consume(ui.ctx(), Action::Forward)
        || ui.input(|i| i.pointer.button_released(PointerButton::Extra2));
    if back && nav.back_target().is_some() {
        cmds.push(Cmd::Navigate(NavStep::Back));
    }
    if forward && nav.forward_target().is_some() {
        cmds.push(Cmd::Navigate(NavStep::Forward));
    }
}

/// 箭头的 hover 文案：写出目标与快捷键；没有目标就说没有，不留一枚沉默的灰按钮。
fn nav_hint(step: NavStep, target: Option<&NavEntryVm>, keys: &Bindings) -> String {
    let (verb, key) = match step {
        NavStep::Back => ("后退", keys.label(Action::Back)),
        _ => ("前进", keys.label(Action::Forward)),
    };
    match target {
        Some(entry) => match pane_name(entry.pane) {
            Some(pane) => format!("{verb}到 {} · {pane} ({key})", entry.label),
            None => format!("{verb}到 {} ({key})", entry.label),
        },
        None => format!("没有可{verb}的位置"),
    }
}

fn pane_name(pane: Option<super::Pane>) -> Option<&'static str> {
    pane.map(|p| p.title().1)
}

// ---------------------------------------------------------------- 小零件

fn logo(ui: &mut Ui, t: &Tokens, d: Density) {
    let s = d.px(24.0);
    let (rect, _) = ui.allocate_exact_size(vec2(s, s), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius::MD), t.accent);
    let g =
        ui.painter()
            .layout_no_wrap(ph::CUBE_FOCUS.to_owned(), Font::icon(d, 14.), t.accent_ink);
    let pos = rect.center() - g.size() / 2.0;
    ui.painter().galley(pos, g, t.accent_ink);
}

fn version_badge(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    let tag = crate::help::PRODUCT_VERSION.to_owned();
    let galley = ui
        .painter()
        .layout_no_wrap(tag.clone(), Font::mono_micro(d), t.text_secondary);
    let pad_x = d.px(6.0);
    let pill_w = galley.size().x + pad_x * 2.0;
    let pill_h = d.px(18.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(pill_w, pill_h), Sense::click());
    if ui.is_rect_visible(rect) {
        let (bg, fg, border) = if resp.hovered() {
            (t.bg_hover, t.accent, t.accent)
        } else {
            (t.bg_header, t.text_secondary, t.border)
        };
        ui.painter()
            .rect_filled(rect, CornerRadius::same(radius::SM), bg);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(radius::SM),
            Stroke::new(1.0, border),
            StrokeKind::Inside,
        );
        let text_galley = ui.painter().layout_no_wrap(tag, Font::mono_micro(d), fg);
        ui.painter()
            .galley(rect.center() - text_galley.size() * 0.5, text_galley, fg);
    }
    let tip = version_badge_tooltip(vm);
    if resp.on_hover_text(tip).clicked() {
        cmds.push(Cmd::OpenAbout);
    }
}

fn version_badge_tooltip(vm: &WorkbenchVm) -> String {
    let mut lines = vec![format!(
        "前端 (plant-ui): {}",
        crate::help::app_version_tag()
    )];
    if !vm.versions.backend_version.trim().is_empty() {
        lines.push(format!(
            "模型后端 (aios-database): {}",
            crate::vm::ServiceVersionsVm::display_version(&vm.versions.backend_version)
        ));
    }
    if !vm.versions.data_service_version.trim().is_empty() {
        lines.push(format!(
            "数据服务 (rs-server): {}",
            crate::vm::ServiceVersionsVm::display_version(&vm.versions.data_service_version)
        ));
    }
    lines.push("点击查看版本与服务详情".to_owned());
    lines.join("\n")
}

fn user_badge(ui: &mut Ui, theme: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    let t = &theme.app_bar();
    let profile = &vm.user_profile;
    let label_text = profile.badge_label(&vm.user);
    let initial = profile.avatar_initial(&vm.user);
    let text_color = if profile.authenticated {
        t.text_primary
    } else {
        t.text_secondary
    };
    let label_galley = ui
        .painter()
        .layout_no_wrap(label_text, Font::meta(d), text_color);
    let pad_x = d.px(6.0);
    let avatar_size = d.px(22.0);
    let gap = d.px(6.0);
    // 长账号也要给搜索框留出一段可输入的宽度。
    let full_width = 2.0 * pad_x + avatar_size + gap + label_galley.size().x;
    let show_label = full_width <= d.px(240.0) && full_width + d.px(346.0) <= ui.available_width();
    let pill_w = if show_label {
        full_width
    } else {
        2.0 * pad_x + avatar_size
    };
    let pill_h = d.px(28.0);

    let (rect, resp) = ui.allocate_exact_size(vec2(pill_w, pill_h), Sense::click());
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(radius::MD), t.bg_hover);
        }
        let avatar_center = pos2(rect.left() + pad_x + avatar_size * 0.5, rect.center().y);
        let (avatar_bg, avatar_fg) = if profile.authenticated {
            (t.accent_bg, t.accent)
        } else {
            (t.bg_header, t.text_muted)
        };
        ui.painter()
            .circle_filled(avatar_center, avatar_size * 0.5, avatar_bg);
        let initial_galley = ui
            .painter()
            .layout_no_wrap(initial, Font::micro(d), avatar_fg);
        ui.painter().galley(
            avatar_center - initial_galley.size() * 0.5,
            initial_galley,
            avatar_fg,
        );
        if show_label {
            let text_pos = pos2(
                rect.left() + pad_x + avatar_size + gap,
                rect.center().y - label_galley.size().y * 0.5,
            );
            ui.painter().galley(text_pos, label_galley, text_color);
        }
    }

    let popup =
        egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    if !popup.is_open() {
        resp.clone().on_hover_text("查看账号与登录状态");
    }
    popup.show(|ui| {
        let t = theme;
        user_detail_popup(ui, t, d, vm);
        let label = if cfg!(target_arch = "wasm32") {
            "授权桌面端 / 退出登录"
        } else {
            "登录授权"
        };
        if ui.add(widgets::button(t, d, label).full_width()).clicked() {
            cmds.push(Cmd::LoginAuthorization);
            ui.close();
        }
        if vm.account_failed {
            widgets::notice(
                ui,
                t,
                d,
                Status::Warn,
                "无法确认当前会话",
                "检查数据服务连接后重试。",
            );
        }
        if ui
            .add_enabled(
                !vm.account_loading,
                widgets::button(t, d, "刷新登录状态")
                    .icon(ph::ARROW_CLOCKWISE)
                    .loading(vm.account_loading)
                    .full_width(),
            )
            .on_disabled_hover_text("正在读取当前会话")
            .clicked()
        {
            cmds.push(Cmd::RefreshAccount);
        }
    });
}

fn compact_auth_source(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some((head, _)) = trimmed.split_once(" (") {
        head.trim()
    } else if trimmed.is_empty() {
        "未认证"
    } else {
        trimmed
    }
}

fn compact_major_and_role(profile: &crate::vm::UserProfileVm) -> String {
    let major = profile.user_major.trim();
    let role = profile.role_label();
    match (major.is_empty(), role == "—") {
        (false, false) => format!("{major} · {role}"),
        (false, true) => major.to_owned(),
        (true, false) => role.to_owned(),
        (true, true) => String::new(),
    }
}

fn user_detail_popup(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm) {
    let profile = &vm.user_profile;
    let chinese = profile.chinese_name.trim();
    let account = if profile.user_name.trim().is_empty() {
        vm.user.trim()
    } else {
        profile.user_name.trim()
    };
    let display = profile.badge_label(&vm.user);
    let two_line_name = !chinese.is_empty() && !account.is_empty() && chinese != account;
    let card_w = d
        .px(276.0)
        .min((ui.ctx().content_rect().width() - 32.).max(d.px(164.)));
    let header_h = if two_line_name {
        d.px(34.0)
    } else {
        d.px(28.0)
    };

    ui.set_width(card_w);
    ui.set_max_width(card_w);
    ui.spacing_mut().item_spacing.y = d.px(6.0);

    // Popup has unbounded vertical space, so avoid `horizontal_centered` (which stretches to
    // `available_height`); pin the header band to exact height instead.
    ui.allocate_ui_with_layout(
        vec2(card_w, header_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = space::S2;
            let avatar_size = d.px(26.0);
            let (avatar_rect, _) =
                ui.allocate_exact_size(vec2(avatar_size, avatar_size), Sense::hover());
            let (avatar_bg, avatar_fg, avatar_border) = if profile.authenticated {
                (t.accent_bg, t.accent, t.accent)
            } else {
                (t.bg_header, t.text_muted, t.border)
            };
            ui.painter()
                .circle_filled(avatar_rect.center(), avatar_size * 0.5, avatar_bg);
            ui.painter().circle_stroke(
                avatar_rect.center(),
                avatar_size * 0.5,
                Stroke::new(1.0, avatar_border),
            );
            let initial = profile.avatar_initial(&vm.user);
            let initial_galley = ui
                .painter()
                .layout_no_wrap(initial, Font::label(d), avatar_fg);
            ui.painter().galley(
                avatar_rect.center() - initial_galley.size() * 0.5,
                initial_galley,
                avatar_fg,
            );

            if two_line_name {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = d.px(1.0);
                    ui.label(
                        RichText::new(chinese)
                            .font(Font::strong(d))
                            .color(t.text_primary),
                    );
                    ui.label(
                        RichText::new(account)
                            .font(Font::mono_micro(d))
                            .color(t.text_muted),
                    );
                });
            } else {
                ui.label(
                    RichText::new(&display)
                        .font(Font::strong(d))
                        .color(t.text_primary),
                );
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (status_text, status_kind) = if vm.account_loading {
                    ("查询中", Status::Info)
                } else if vm.account_failed {
                    ("待确认", Status::Warn)
                } else if profile.authenticated {
                    ("已登录", Status::Success)
                } else {
                    ("未登录", Status::Neutral)
                };
                ui.add(widgets::status_tag(t, d, status_text, status_kind));
            });
        },
    );

    let project_line = if vm.project.is_empty() {
        String::new()
    } else if vm.project_code.trim().is_empty() {
        vm.project.clone()
    } else {
        format!("{} · {}", vm.project, vm.project_code.trim())
    };

    egui::Frame::new()
        .fill(t.bg_header)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(radius::MD))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = d.px(4.0);
            if profile.authenticated {
                user_detail_row(ui, t, d, "账号", account, true, true);
                if !chinese.is_empty() {
                    user_detail_row(ui, t, d, "姓名", chinese, false, false);
                }
                let major_role = compact_major_and_role(profile);
                if !major_role.is_empty() {
                    user_detail_row(ui, t, d, "专业", &major_role, false, false);
                }
                user_detail_row(
                    ui,
                    t,
                    d,
                    "来源",
                    compact_auth_source(&profile.auth_source),
                    false,
                    false,
                );
                if !project_line.is_empty() {
                    user_detail_row(ui, t, d, "项目", &project_line, true, false);
                }
            } else {
                if !project_line.is_empty() {
                    user_detail_row(ui, t, d, "项目", &project_line, true, false);
                }
                ui.label(
                    RichText::new("请从项目平台进入工作台完成登录，随后刷新登录状态。")
                        .font(Font::micro(d))
                        .color(t.text_muted),
                );
            }
        });
}

fn user_detail_row(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    label: &str,
    value: &str,
    mono: bool,
    primary: bool,
) {
    let row_w = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(row_w, d.px(16.0)),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.label(
                RichText::new(label)
                    .font(Font::micro(d))
                    .color(t.text_muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let trimmed = value.trim();
                let text = if trimmed.is_empty() { "—" } else { trimmed };
                let color = if trimmed.is_empty() {
                    t.text_muted
                } else if primary {
                    t.text_primary
                } else {
                    t.text_secondary
                };
                let font = if mono {
                    Font::mono_micro(d)
                } else {
                    Font::micro(d)
                };
                ui.label(RichText::new(text).font(font).color(color));
            });
        },
    );
}

pub fn divider(ui: &mut Ui, t: &Tokens, d: Density) {
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, d.px(16.0)), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, t.border);
}

pub fn hairline(ui: &mut Ui, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, t.border);
}

fn dot(ui: &mut Ui, d: Density, color: Color32) {
    let s = d.px(6.0);
    let (rect, _) = ui.allocate_exact_size(vec2(s, s), Sense::hover());
    ui.painter().circle_filled(rect.center(), s / 2.0, color);
}

fn meta_icon(ui: &mut Ui, d: Density, icon: &str, color: Color32) {
    ui.label(RichText::new(icon).font(Font::icon(d, 12.)).color(color));
}

/// 空间管理用的一枚 dock 开关：方形按钮里画一个「窗口」轮廓，某一侧填实表示那一侧的
/// dock。`on`（该侧此刻展开着）时整枚按 accent 高亮，配色与视口工具按钮同一套。
fn dock_toggle(ui: &mut Ui, t: &Tokens, d: Density, side: DockSide, on: bool) -> egui::Response {
    let s = d.px(30.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(s, s), Sense::click());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let (bg, fg) = if on {
        (t.accent_bg, t.accent)
    } else if resp.hovered() {
        (t.bg_hover, t.text_primary)
    } else {
        (Color32::TRANSPARENT, t.text_secondary)
    };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(radius::MD), bg);
    panel_glyph(ui, rect, side, fg, d);
    let tip = match (side, on) {
        (DockSide::Left, true) => "收起左侧面板",
        (DockSide::Left, false) => "展开左侧面板",
        (DockSide::Bottom, true) => "收起底部面板",
        (DockSide::Bottom, false) => "展开底部面板",
        (DockSide::Right, true) => "收起右侧面板",
        (DockSide::Right, false) => "展开右侧面板",
    };
    resp.on_hover_text(tip)
}

/// dock 开关里的「窗口」小图：外框加某一侧的实心分区。内缩 1px 压在描边里侧，
/// 免得实心块盖住圆角。
fn panel_glyph(ui: &Ui, btn: Rect, side: DockSide, color: Color32, d: Density) {
    let frame = Rect::from_center_size(btn.center(), vec2(d.px(15.0), d.px(12.0)));
    let painter = ui.painter();
    painter.rect_stroke(
        frame,
        CornerRadius::same(2),
        Stroke::new(1.0, color),
        StrokeKind::Inside,
    );
    let inner = frame.shrink(1.0);
    let dock = match side {
        DockSide::Left => Rect::from_min_max(
            inner.min,
            pos2(inner.left() + inner.width() * 0.34, inner.bottom()),
        ),
        DockSide::Right => Rect::from_min_max(
            pos2(inner.right() - inner.width() * 0.34, inner.top()),
            inner.max,
        ),
        DockSide::Bottom => Rect::from_min_max(
            pos2(inner.left(), inner.bottom() - inner.height() * 0.42),
            inner.max,
        ),
    };
    painter.rect_filled(dock, CornerRadius::ZERO, color);
}

fn notification_bell(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    queue: &crate::task_queue::Vm,
    retries: &mut crate::task_queue::State,
    cmds: &mut Vec<Cmd>,
) {
    let bell = ui
        .add(widgets::tool_btn(&t.app_bar(), d, ph::BELL, false))
        .on_hover_text("任务通知");
    egui::Popup::menu(&bell)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            let screen = ui.ctx().content_rect().size();
            ui.set_width(d.px(354.).min((screen.x - 28.).max(180.)));
            ui.spacing_mut().item_spacing.y = d.px(5.);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("任务通知")
                        .font(Font::strong(d))
                        .color(t.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("打开任务队列").clicked() {
                        cmds.push(Cmd::FocusPane(super::Pane::TaskQueue));
                        ui.close();
                    }
                });
            });
            let q = &vm.queue;
            let project = if vm.project.trim().is_empty() {
                "未选择项目"
            } else {
                &vm.project
            };
            ui.add(
                egui::Label::new(
                    RichText::new(project)
                        .font(Font::meta_strong(d))
                        .color(t.text_secondary),
                )
                .truncate(),
            )
            .on_hover_text(project);
            let current = !vm.project.trim().is_empty()
                && q.project == vm.project
                && queue.project == vm.project;
            let note = if !vm.data_source_ok {
                Some("数据源未连接")
            } else if !vm.background_monitoring || queue.monitoring_off {
                Some("后台监控未开启，可在任务队列中查看记录")
            } else if !current {
                Some("正在同步当前项目的任务…")
            } else if q.unavailable {
                Some("队列更新失败，可重新获取任务记录")
            } else if !q.known {
                Some("正在获取任务记录…")
            } else {
                None
            };
            if let Some(note) = note {
                ui.label(
                    RichText::new(note)
                        .font(Font::body(d))
                        .color(if q.unavailable { t.warn } else { t.text_muted }),
                );
                if vm.background_monitoring
                    && current
                    && vm.data_source_ok
                    && q.unavailable
                    && ui.button("重新获取").clicked()
                {
                    cmds.push(Cmd::ReconnectQueueFeed);
                }
                return;
            }
            retries.settle_retries(&queue.pending);
            let filter_id = bell.id.with(("issues", &vm.project, &vm.access_point.mdb));
            let mut issues = ui.data(|m| m.get_temp::<bool>(filter_id).unwrap_or_default());
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut issues, false, "最近任务");
                ui.selectable_value(&mut issues, true, "失败及部分完成");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(widgets::tool_btn(t, d, ph::ARROW_CLOCKWISE, false))
                        .on_hover_text("刷新队列并重连任务流")
                        .clicked()
                    {
                        cmds.push(Cmd::ReconnectQueueFeed);
                    }
                });
            });
            ui.data_mut(|m| m.insert_temp(filter_id, issues));
            ui.label(
                RichText::new(format!(
                    "{}  ·  {} 项待处理或执行中  ·  最近 {} 项",
                    if q.paused { "已暂停" } else { "队列" },
                    q.active,
                    q.recent_tasks.len()
                ))
                .font(Font::micro(d))
                .color(t.text_secondary),
            );
            let height = (screen.y - bell.rect.bottom() - d.px(168.))
                .max(d.px(60.))
                .min(d.px(392.));
            egui::ScrollArea::vertical()
                .id_salt((filter_id, issues))
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let mut empty = true;
                    for n in q.recent_tasks.iter().filter(|n| !issues || n.issue()) {
                        empty = false;
                        ui.push_id(&n.task_id, |ui| {
                            use crate::task_queue::Phase;
                            let (label, kind) = match n.phase {
                                Phase::Succeeded => ("已完成", Status::Success),
                                Phase::Failed => ("失败", Status::Error),
                                Phase::Partial => ("部分完成", Status::Warn),
                                _ => return,
                            };
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.add(widgets::status_tag(t, d, label, kind));
                                ui.label(
                                    RichText::new(format!(
                                        "db{}  {}",
                                        n.dbnum,
                                        n.finished.as_deref().unwrap_or("")
                                    ))
                                    .font(Font::meta_strong(d)),
                                );
                                if ui.button("查看任务").on_hover_text(&n.task_id).clicked() {
                                    cmds.push(Cmd::RevealTask(n.task_id.clone()));
                                    ui.close();
                                }
                                if ui.button("日志").clicked() {
                                    super::logs::filter_task(ui.ctx(), &n.task_id);
                                    cmds.push(Cmd::FocusPane(super::Pane::Logs));
                                    ui.close();
                                }
                            });
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&n.task_id)
                                        .font(Font::mono_micro(d))
                                        .color(t.text_muted),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&n.task_id);
                            if !n.note.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&n.note).font(Font::body(d)).color(
                                            if n.issue() {
                                                t.text_primary
                                            } else {
                                                t.text_secondary
                                            },
                                        ),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            }
                            let targets = queue.notification_targets(n);
                            for unit in targets.iter().take(3) {
                                ui.horizontal_wrapped(|ui| {
                                    if retries.is_retrying(&unit.root_refno) {
                                        ui.label("重试已提交，等待刷新");
                                    } else if ui
                                        .add_enabled(
                                            queue.can_execute(),
                                            widgets::button(t, d, "重试")
                                                .icon(ph::ARROW_COUNTER_CLOCKWISE),
                                        )
                                        .on_hover_text("仅重试此交付单元，清零重试次数")
                                        .on_disabled_hover_text(
                                            queue
                                                .execution_blocked_reason()
                                                .unwrap_or("当前项目或服务身份不匹配"),
                                        )
                                        .clicked()
                                        && let Some(cmd) =
                                            retries.retry_notice(queue, n, &unit.root_refno)
                                    {
                                        cmds.push(cmd);
                                    }
                                    ui.label(
                                        RichText::new(&unit.root_refno)
                                            .font(Font::mono_meta(d))
                                            .color(t.text_secondary),
                                    );
                                });
                            }
                            if targets.len() > 3 {
                                ui.weak(format!(
                                    "另有 {} 项，可在任务详情中重试",
                                    targets.len() - 3
                                ));
                            }
                        });
                    }
                    if empty {
                        ui.label(if issues {
                            "最近任务中没有失败或部分完成的记录"
                        } else {
                            "当前项目暂无已结束的任务"
                        });
                    }
                });
        });
}

fn command_menu_button(d: Density, label: &str, has_popup: bool) -> egui::Button<'static> {
    let label = if has_popup {
        format!("{label}  {}", ph::CARET_DOWN)
    } else {
        label.to_owned()
    };
    egui::Button::new(RichText::new(label).font(Font::label(d)))
        .frame(true)
        .frame_when_inactive(false)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(radius::MD))
        .min_size(vec2(0.0, d.px(26.0)))
}

fn command_menu_action(d: Density, icon: &str, label: &str, detail: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(format!("{icon}  {label}")).font(Font::label(d)))
        .shortcut_text(RichText::new(detail).font(Font::micro(d)))
        .min_size(vec2(d.px(224.0), d.px(28.0)))
}

fn open_menu_marker(ui: &mut Ui, t: &Tokens, d: Density, response: &egui::Response, open: bool) {
    if open {
        let marker = egui::Rect::from_min_size(
            pos2(response.rect.left(), response.rect.bottom() - d.px(2.0)),
            vec2(response.rect.width(), d.px(2.0)),
        );
        ui.painter()
            .rect_filled(marker, CornerRadius::ZERO, t.accent);
    }
}

/// 命令栏常驻的紧凑提示，悬停看详情。窄窗口只留短句，免得把后面的菜单挤出栏外。
fn update_notice_chip(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm) {
    let Some(detail) = vm.update_notice.as_deref() else {
        return;
    };
    let compact = ui.available_width() < d.px(680.0);
    ui.add_space(space::S1);
    ui.add(widgets::status_tag(
        t,
        d,
        update_notice_text(vm.update_processing, compact),
        Status::Info,
    ))
    .on_hover_text(detail);
}

fn update_notice_text(processing: bool, compact: bool) -> &'static str {
    match (processing, compact) {
        (true, true) => "有变化 · 处理中",
        (false, true) => "有变化",
        (true, false) => "项目数据有变化，后台处理中，当前三维未更新",
        (false, false) => "项目数据有变化，当前三维未更新",
    }
}

/// 取回工作旁那行提示，按**两枚水位**说话（CONTEXT.md「水位」；2026-09-08 用户口径：
/// 不说「待应用 / pending」）。说「保存」不说「会话」（ADR-0019）。三句各说一件事、不相加：
/// 数据水位落后文件几次保存；几个库尚无数据水位（需初始化——它们没有「落后几次」可数）；
/// 模型水位落后于数据水位的库数（服务端判 `lagging`，「不判」或没给判决时这一句不出现）。
fn watermark_hint(lag: crate::task_queue::WatermarkLag) -> String {
    let mut parts = Vec::new();
    if lag.data_behind > 0 {
        parts.push(format!("数据水位落后 {} 次保存", lag.data_behind));
    }
    if lag.data_unestablished > 0 {
        parts.push(format!(
            "{} 个库尚无数据水位（需初始化）",
            lag.data_unestablished
        ));
    }
    if lag.model_lagging > 0 {
        parts.push(format!("模型水位：{} 个库落后", lag.model_lagging));
    }
    parts.push("去「模型更新」".to_owned());
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::{nav_hint, nav_menu_range, watermark_hint};
    use crate::NavStep;
    use crate::task_queue::WatermarkLag;
    use crate::vm::NavEntryVm;
    use crate::workbench::Pane;

    /// 箭头的 hover 文案要念出目标与页签、带快捷键；没有目标时说「没有」，
    /// 不留一枚不解释自己的灰按钮（S1-D 形态表的态 3 / 态 4）。
    #[test]
    fn the_nav_hint_names_the_target_and_the_shortcut() {
        let entry = NavEntryVm {
            label: "PANE /1RS03TT9204P".into(),
            noun: "PANE".into(),
            pane: Some(Pane::Properties),
        };
        assert_eq!(
            nav_hint(NavStep::Back, Some(&entry), &Default::default()),
            "后退到 PANE /1RS03TT9204P · 属性 (Alt+←)"
        );
        let no_pane = NavEntryVm {
            pane: None,
            ..entry
        };
        assert_eq!(
            nav_hint(NavStep::Forward, Some(&no_pane), &Default::default()),
            "前进到 PANE /1RS03TT9204P (Alt+→)"
        );
        assert_eq!(
            nav_hint(NavStep::Back, None, &Default::default()),
            "没有可后退的位置"
        );
        assert_eq!(
            nav_hint(NavStep::Forward, None, &Default::default()),
            "没有可前进的位置"
        );
    }

    /// 右键列表围着游标取一段：短栈全列；长栈里游标居中，靠边时向另一侧补齐到
    /// 满行，不会出现「列表只剩三条」的稀疏形态。
    #[test]
    fn the_nav_menu_window_follows_the_cursor_and_stays_full() {
        assert_eq!(nav_menu_range(5, 4, 12), 0..5);
        assert_eq!(nav_menu_range(50, 49, 12), 38..50, "站在栈顶：向下补齐");
        assert_eq!(nav_menu_range(50, 0, 12), 0..12, "站在栈底：向上补齐");
        let mid = nav_menu_range(50, 25, 12);
        assert_eq!(mid.len(), 12);
        assert!(mid.contains(&25), "游标在窗口里: {mid:?}");
    }

    /// 文案按水位说话、按 ADR-0019 说「保存」；尚无数据水位的库单独一句，不并进保存次数。
    #[test]
    fn the_watermark_hint_speaks_watermarks_and_saves_and_keeps_unestablished_apart() {
        assert_eq!(
            watermark_hint(WatermarkLag {
                data_behind: 8,
                data_unestablished: 0,
                model_lagging: 0,
            }),
            "数据水位落后 8 次保存 · 去「模型更新」"
        );
        assert_eq!(
            watermark_hint(WatermarkLag {
                data_behind: 8,
                data_unestablished: 2,
                model_lagging: 0,
            }),
            "数据水位落后 8 次保存 · 2 个库尚无数据水位（需初始化） · 去「模型更新」"
        );
        let only_init = watermark_hint(WatermarkLag {
            data_behind: 0,
            data_unestablished: 1,
            model_lagging: 0,
        });
        assert_eq!(only_init, "1 个库尚无数据水位（需初始化） · 去「模型更新」");
        for text in [&only_init] {
            assert!(!text.contains("会话"), "界面上不说会话号：{text}");
            assert!(
                !text.contains("待应用") && !text.contains("未应用"),
                "按水位说话，不说 pending：{text}"
            );
        }
    }

    /// 模型水位单独一句，且只在服务端判 `lagging` 时出现；数据水位已追平而模型水位落后
    /// 也要说——那正是「属性是新的、三维是旧的」这种分叉的解释（09-02 计划 §七）。
    #[test]
    fn the_hint_names_a_lagging_model_watermark_separately() {
        let both = watermark_hint(WatermarkLag {
            data_behind: 8,
            data_unestablished: 0,
            model_lagging: 2,
        });
        assert_eq!(
            both,
            "数据水位落后 8 次保存 · 模型水位：2 个库落后 · 去「模型更新」"
        );
        let model_only = watermark_hint(WatermarkLag {
            data_behind: 0,
            data_unestablished: 0,
            model_lagging: 1,
        });
        assert_eq!(model_only, "模型水位：1 个库落后 · 去「模型更新」");
        assert!(
            !WatermarkLag {
                data_behind: 0,
                data_unestablished: 0,
                model_lagging: 1,
            }
            .is_empty(),
            "只有模型水位落后也值得画那一行"
        );
    }

    #[test]
    fn user_profile_formats_badge_initial_and_role() {
        let with_cn = crate::vm::UserProfileVm {
            user_name: "KANGWP".into(),
            chinese_name: "康文平".into(),
            user_major: "GY".into(),
            b_designer: true,
            authenticated: true,
            auth_source: "普华跳转 (/forward)".into(),
        };
        assert_eq!(with_cn.badge_label("user"), "康文平 (KANGWP)");
        assert_eq!(with_cn.avatar_initial("user"), "康");
        assert_eq!(with_cn.role_label(), "设计人员");

        let account_only = crate::vm::UserProfileVm {
            user_name: "kangwp".into(),
            chinese_name: String::new(),
            user_major: "test".into(),
            b_designer: false,
            authenticated: true,
            auth_source: "普华跳转 (/forward)".into(),
        };
        assert_eq!(account_only.badge_label("user"), "kangwp");
        assert_eq!(account_only.avatar_initial("user"), "K");
        assert_eq!(account_only.role_label(), "普通用户");

        let guest = crate::vm::UserProfileVm::default();
        assert_eq!(guest.badge_label("user"), "user");
        assert_eq!(guest.avatar_initial("user"), "U");
        assert_eq!(guest.role_label(), "—");

        assert_eq!(
            super::compact_auth_source("普华跳转 (/forward)"),
            "普华跳转"
        );
        assert_eq!(
            super::compact_auth_source("未认证（匿名访问）"),
            "未认证（匿名访问）"
        );
        assert_eq!(super::compact_auth_source("  "), "未认证");
        assert_eq!(super::compact_major_and_role(&with_cn), "GY · 设计人员");
        assert_eq!(
            super::compact_major_and_role(&account_only),
            "test · 普通用户"
        );
        assert_eq!(super::compact_major_and_role(&guest), "");
    }

    #[test]
    fn web_title_and_search_share_the_bar_at_high_zoom() {
        use crate::style::tokens::{Density, Tokens};
        use egui::{Pos2, Rect, Shape, vec2};

        let ctx = egui::Context::default();
        ctx.set_fonts(crate::fonts::web_definitions(None));
        let mut vm = crate::vm::WorkbenchVm {
            project: "乙烯装置".into(),
            project_code: "1516".into(),
            ..Default::default()
        };
        let mut search = crate::workbench::search::State::default();
        let t = Tokens::light();
        for d in Density::ALL {
            for width in [560.0, 750.0, 960.0, 1500.0] {
                for account in ["龘鑫淼", &"工程设计".repeat(24)] {
                    vm.user = account.into();
                    let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 180.0));
                    let mut labels = Vec::new();
                    let mut field = None;
                    for _ in 0..2 {
                        ctx.begin_pass(egui::RawInput {
                            screen_rect: Some(screen),
                            ..Default::default()
                        });
                        egui::Area::new(egui::Id::unique("web-title"))
                            .fixed_pos(screen.min)
                            .fade_in(false)
                            .show(&ctx, |ui| {
                                ui.set_width(width);
                                super::title_bar(
                                    ui,
                                    &t,
                                    d,
                                    &vm,
                                    Default::default(),
                                    false,
                                    &mut search,
                                    &Default::default(),
                                    &mut Default::default(),
                                    &mut Vec::new(),
                                );
                            });
                        let mut output = ctx.end_pass();
                        output.textures_delta.clear();
                        labels.clear();
                        field = None;
                        for clipped in output.shapes {
                            match clipped.shape {
                                Shape::Text(text) => labels.push((
                                    text.galley.text().to_owned(),
                                    text.galley.rect.translate(text.pos.to_vec2()),
                                )),
                                Shape::Rect(r) if r.fill == t.bg_input => field = Some(r.rect),
                                _ => {}
                            }
                        }
                    }
                    let field = field.unwrap_or_else(|| panic!("{d:?} {width}: {labels:?}"));
                    for name in [crate::help::PRODUCT_NAME, crate::help::PRODUCT_VERSION] {
                        let (_, rect) = labels.iter().find(|(s, _)| s == name).unwrap();
                        assert!(
                            rect.right() < field.left(),
                            "{d:?} {width}: {field:?} {labels:?}"
                        );
                    }
                    assert!(
                        labels.iter().any(|(s, _)| s.starts_with("搜索")),
                        "{labels:?}"
                    );
                    if width == 1500.0 {
                        assert!(
                            labels.iter().any(|(s, _)| s == "项目名 乙烯装置"),
                            "{labels:?}"
                        );
                        assert!(labels.iter().any(|(s, _)| s == "项目代号 1516"));
                    }
                    for (_, rect) in labels.iter().filter(|(s, _)| s.starts_with("项目")) {
                        assert!(rect.right() < field.left(), "{labels:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn title_bar_renders_product_version_and_tooltip_lists_build_versions() {
        let mut vm = crate::vm::WorkbenchVm::default();
        vm.versions.backend_version = "0.1.55".into();
        vm.versions.data_service_version = "0.2".into();

        let tip = super::version_badge_tooltip(&vm);
        assert!(tip.contains(&crate::help::app_version_tag()), "{tip}");
        assert!(tip.contains("v0.1.55"), "{tip}");
        assert!(tip.contains("v0.2"), "{tip}");

        let t = crate::style::tokens::Tokens::light();
        let d = crate::style::tokens::Density::Standard;
        let vis = crate::workbench::DockVisibility::default();
        let mut search = crate::workbench::search::State::default();
        let rendered = crate::workbench::painted_text(|ui| {
            let mut cmds = Vec::new();
            super::title_bar(
                ui,
                &t,
                d,
                &vm,
                vis,
                false,
                &mut search,
                &Default::default(),
                &mut Default::default(),
                &mut cmds,
            );
            super::command_bar(ui, &t, d, &vm, &mut Default::default(), &mut cmds);
        });
        assert!(rendered.contains("三维布置平台"), "{rendered}");
        assert!(rendered.contains("V1.0"), "{rendered}");
        assert!(
            rendered.contains(egui_phosphor::regular::DOTS_THREE),
            "{rendered}"
        );
    }
}
