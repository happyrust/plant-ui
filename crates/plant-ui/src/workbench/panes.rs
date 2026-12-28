//! dock 视图：常驻视图枚举、egui_dock 样式与页签内容分发。
//!
//! dock 包含模型树 / 三维视图 / 命令行 / 日志 / 属性 / 任务队列六个常驻视图，
//! 一次性任务走任务窗（M4），不再和常驻视图挤同一排页签。
//!
//! 任务队列是常驻而不是任务窗：向导是人主动发起、用完就关，队列一直在跑
//! ——「方便看到某个 dbnum 的进展」这句话里的「方便」，基本上把「得先点开一个
//! 浮窗」排除了（`docs/adr/0011`）。
//!
//! 已知与设计稿的偏差：egui_dock 的 Style 表达不了「激活页签顶部 2px 强调条」，
//! 这里用「激活页签底色与面板底色合并」表达；自绘页签是后续单独的增强项。

use egui::{Color32, CornerRadius, Margin, Stroke, Ui};
use egui_dock::{Style as DockStyle, TabViewer};
use egui_phosphor::regular as ph;

use crate::Cmd;
use crate::style::tokens::{Density, Tokens};
use crate::vm::WorkbenchVm;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Pane {
    ModelTree,
    /// 房间树（plant3d-web「房间」页签移植）：与模型树同一侧、同一组页签。单立一个 dock 页签而不是
    /// 模型树里自画子页签：plant-ui 的面板本身就是页签，再套一层是两套页签样式（计划 D1）。
    RoomTree,
    SpatialQuery,
    SupportCalculation,
    /// PBS 树（plant3d-web「PBS」页签移植，ADR-0037）：与模型树、房间树同一侧、同一组页签，理由同房间树（计划 D1）。
    PbsTree,
    /// Spooling（卷管 / 管段）：`SPLDRG` / `SPOOL` / `PSPOOL` / `HSPOOL` / `FIELD` / `PPIECE`
    /// 六类平铺。与模型树同侧同组，但**不是**模型树的子层：spool 的 owner 链不经过 `SITE`。
    Spooling,
    View3d,
    CommandLine,
    Logs,
    Properties,
    Room,
    VirtualHoles,
    TaskQueue,
    Jobs,
    IncrementRecords,
    History,
}

impl Pane {
    pub fn title(self) -> (&'static str, &'static str) {
        match self {
            Pane::ModelTree => (ph::TREE_STRUCTURE, "模型树"),
            Pane::RoomTree => (ph::TREE_VIEW, "房间树"),
            Pane::SupportCalculation => (ph::RULER, "支吊架计算"),
            Pane::SpatialQuery => (ph::BOUNDING_BOX, "空间查询"),
            Pane::PbsTree => (ph::TREE, "PBS 树"),
            Pane::Spooling => (ph::PACKAGE, "管段"),
            Pane::View3d => (ph::CUBE, "三维视图"),
            Pane::CommandLine => (ph::TERMINAL_WINDOW, "命令行"),
            Pane::Logs => (ph::LIST_DASHES, "日志"),
            Pane::Properties => (ph::SLIDERS_HORIZONTAL, "属性"),
            Pane::Room => (ph::DOOR_OPEN, "房间"),
            Pane::VirtualHoles => (ph::CIRCLE_DASHED, "虚拟孔洞"),
            Pane::TaskQueue => (ph::LIST_CHECKS, "任务队列"),
            Pane::Jobs => (ph::STACK, "作业跟踪"),
            Pane::IncrementRecords => (ph::GIT_COMMIT, "增量记录"),
            Pane::History => (ph::CLOCK, "版本管理"),
        }
    }
}

/// 页签栏 32、激活页签 = 面板底色、未激活 = 页眉底色 + 次级文字（C/Tab 规格）。
pub fn dock_style(ui: &Ui, t: &Tokens, d: Density) -> DockStyle {
    let mut s = DockStyle::from_egui(ui.style());
    s.dock_area_padding = None;
    s.main_surface_border_stroke = Stroke::NONE;
    s.main_surface_border_rounding = CornerRadius::ZERO;

    s.tab_bar.bg_fill = t.bg_header;
    s.tab_bar.height = d.tab_h();
    s.tab_bar.hline_color = t.border;
    s.tab_bar.corner_radius = CornerRadius::ZERO;
    s.tab_bar.inner_margin = Margin::ZERO;

    s.tab.hline_below_active_tab_name = false;
    s.tab.spacing = 0.0;
    s.tab.tab_body.bg_fill = t.bg_panel;
    s.tab.tab_body.stroke = Stroke::NONE;
    s.tab.tab_body.inner_margin = Margin::ZERO;
    s.tab.tab_body.corner_radius = CornerRadius::ZERO;

    for style in [
        &mut s.tab.active,
        &mut s.tab.focused,
        &mut s.tab.active_with_kb_focus,
        &mut s.tab.focused_with_kb_focus,
    ] {
        style.bg_fill = t.bg_panel;
        style.text_color = t.text_primary;
        style.outline_color = Color32::TRANSPARENT;
        style.corner_radius = CornerRadius::ZERO;
    }
    for style in [&mut s.tab.inactive, &mut s.tab.inactive_with_kb_focus] {
        style.bg_fill = t.bg_header;
        style.text_color = t.text_secondary;
        style.outline_color = Color32::TRANSPARENT;
        style.corner_radius = CornerRadius::ZERO;
    }
    s.tab.hovered.bg_fill = t.bg_hover;
    s.tab.hovered.text_color = t.text_primary;
    s.tab.hovered.outline_color = Color32::TRANSPARENT;
    s.tab.hovered.corner_radius = CornerRadius::ZERO;

    s.separator.width = 1.0;
    s.separator.extra = d.px(110.);
    s.separator.color_idle = t.border;
    s.separator.color_hovered = t.accent;
    s.separator.color_dragged = t.accent_strong;

    s.overlay.selection_color = t.accent.linear_multiply(0.35);
    s
}

pub struct Viewer<'a> {
    pub(super) panels: &'a mut Option<super::placement::Panels>,
    pub(super) panel_session: &'a mut super::placement::Session,
    pub(super) focus_mode: bool,
    pub t: &'a Tokens,
    pub d: Density,
    pub vm: &'a WorkbenchVm,
    pub queue: &'a crate::task_queue::Vm,
    pub command: &'a mut super::command_line::State,
    pub(super) spatial: &'a mut super::room_range::Form,
    pub room_tree: &'a mut super::room_tree::State,
    pub pbs_tree: &'a mut super::pbs_tree::State,
    pub(super) tree_filter: &'a mut super::tree::Filter,
    pub queue_state: &'a mut crate::task_queue::State,
    pub records_state: &'a mut crate::increment_records::State,
    pub cmds: &'a mut Vec<Cmd>,
}

impl Viewer<'_> {
    // 页签与面板共享同一种拖放。用当前可见区域命中，子控件（如输入框）也能接收。
    fn site_drop(&mut self, painter: &egui::Painter, rect: egui::Rect, tab: bool) {
        let ctx = painter.ctx();
        let Some(node) = egui::DragAndDrop::payload::<super::tree::IncrementDrag>(ctx) else {
            return;
        };
        let rect = rect.intersect(painter.clip_rect());
        if !rect.is_positive() || ctx.memory(|m| m.top_modal_layer().is_some()) {
            return;
        }
        let over = ctx.rect_contains_pointer(painter.layer_id(), rect);
        let color = if over {
            self.t.accent_strong
        } else {
            self.t.accent
        };
        let painter = painter.with_clip_rect(rect);
        if !tab {
            let banner = egui::Rect::from_center_size(
                rect.center(),
                egui::vec2(rect.width().min(self.d.px(364.)), self.d.px(40.)),
            );
            painter.rect_filled(
                banner,
                5.,
                if over {
                    self.t.accent_strong
                } else {
                    self.t.accent_bg
                },
            );
            let action = if over {
                "松开填入"
            } else {
                "拖至此处填入"
            };
            painter.text(
                banner.center(),
                egui::Align2::CENTER_CENTER,
                format!("{action} 节点 {} · 增量筛选", node.0.to_slash_string()),
                crate::style::theme_tokens::Font::strong(self.d),
                if over {
                    self.t.accent_ink
                } else {
                    self.t.accent_strong
                },
            );
        }
        painter.rect_stroke(
            rect,
            4.,
            (if over { 2. } else { 1. }, color),
            egui::StrokeKind::Inside,
        );
        if over {
            ctx.set_cursor_icon(egui::CursorIcon::Copy);
            if ctx.input(|i| i.pointer.primary_released())
                && let Some(dropped) = egui::DragAndDrop::take_payload::<super::tree::IncrementDrag>(ctx)
            {
                self.cmds.push(Cmd::ViewNodeChanges(dropped.0));
            }
        }
    }

    pub(super) fn hidden_records_target(&mut self, ui: &Ui) {
        let area = ui.max_rect();
        let size = egui::vec2(area.width().min(self.d.px(364.)), self.d.px(40.));
        let center = area.center_bottom() - egui::vec2(0., size.y / 2. + self.d.px(10.));
        self.site_drop(
            ui.painter(),
            egui::Rect::from_center_size(center, size),
            false,
        );
    }
}

impl TabViewer for Viewer<'_> {
    type Tab = Pane;

    fn id(&mut self, tab: &mut Self::Tab) -> egui::Id {
        egui::Id::unique(self.title(tab).text())
    }

    fn title(&mut self, tab: &mut Self::Tab) -> egui::WidgetText {
        let (icon, label) = tab.title();
        // 各专业浏览器共用窄栏，优先让页签名称同时可见。
        if matches!(
            tab,
            Pane::ModelTree | Pane::SpatialQuery | Pane::RoomTree | Pane::PbsTree | Pane::Spooling
        ) {
            return label.into();
        }
        format!("{icon}  {label}").into()
    }

    fn on_tab_button(&mut self, tab: &mut Self::Tab, response: &egui::Response) {
        if *tab == Pane::IncrementRecords && response.enabled() {
            self.site_drop(
                &response.ctx.layer_painter(response.layer_id),
                response.interact_rect,
                true,
            );
        }
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Self::Tab) {
        match tab {
            Pane::ModelTree => {
                super::tree::show_filtered(ui, self.t, self.d, self.vm, self.tree_filter, self.cmds)
            }
            Pane::SupportCalculation => super::measure_ui::support::show(ui,self.t,self.d,self.vm,self.cmds),
            Pane::SpatialQuery => self.spatial.show(ui, self.t, self.vm, self.cmds),
            Pane::RoomTree => {
                super::room_tree::show(ui, self.t, self.d, self.vm, self.room_tree, self.cmds)
            }
            Pane::PbsTree => {
                super::pbs_tree::show(ui, self.t, self.d, self.vm, self.pbs_tree, self.cmds)
            }
            Pane::Spooling => super::spooling::show(ui, self.t, self.d, self.vm, self.cmds),
            Pane::Properties => super::props::show(ui, self.t, self.d, self.vm, self.cmds),
            Pane::Room => super::room::show(ui, self.t, self.d, self.vm, self.cmds),
            Pane::VirtualHoles => {
                super::virtual_holes::show(ui, self.t, self.d, self.vm, self.cmds)
            }
            Pane::CommandLine => {
                super::command_line::show(ui, self.t, self.d, self.vm, self.command, self.cmds)
            }
            Pane::Logs => super::logs::show(ui, self.t, self.d, self.vm, self.cmds),
            Pane::View3d => self.work_area(ui),
            Pane::Jobs => super::jobs::show(ui, self.t, self.d, self.vm, self.queue, self.cmds),
            Pane::TaskQueue => crate::task_queue::show(
                ui,
                self.t,
                self.d,
                self.queue,
                self.queue_state,
                self.vm.regen_busy,
                self.cmds,
            ),
            Pane::History => crate::history::entry(ui, self.vm, self.cmds),
            Pane::IncrementRecords => {
                let rect = ui.available_rect_before_wrap();
                crate::increment_records::show(
                    ui,
                    self.t,
                    self.d,
                    self.queue,
                    self.records_state,
                    self.cmds,
                );
                if ui.is_enabled() {
                    self.site_drop(ui.painter(), rect, false);
                }
            }
        }
    }

    fn closeable(&mut self, _tab: &mut Self::Tab) -> bool {
        false
    }
}
