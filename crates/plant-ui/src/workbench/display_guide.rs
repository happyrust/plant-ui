//! 引导和选中浮条共用显示命令。选中对象和界面重绘均不主动请求几何。
use super::{Pane, ribbon::Tool};
use crate::{
    Cmd,
    settings::shortcuts::Action,
    style::{
        theme_tokens::Font,
        tokens::{Density, Tokens},
    },
    vm::{DisplayIssue, WorkbenchVm},
};
use egui::{
    Align, Button, Id, Label, Layout, Rect, RichText, Stroke, StrokeKind, Ui, UiBuilder, vec2,
};
use egui_phosphor::regular as ph;

pub(super) fn needed(vm: &WorkbenchVm) -> bool {
    let selection = !vm.selection.is_empty();
    let issue = vm.selected_issue();
    let pending = vm.display.pending > 0;
    !(vm.shortcuts_blocked
        || !vm.data_source_ok
        || vm.measuring
        || vm.room_view.is_some()
        || vm.isolated
        || vm.room_range.picking.is_some()
        || (!vm.scene_empty && issue.is_none())
        || (!selection && vm.model_load.is_some())
        || (selection && !vm.show_first() && !pending && issue.is_none()))
}

pub(super) fn show(
    ui: &mut Ui,
    view: Rect,
    occupied: &[Rect],
    vm: &WorkbenchVm,
    t: &Tokens,
    d: Density,
    cmds: &mut Vec<Cmd>,
) -> Rect {
    let selection = !vm.selection.is_empty();
    let issue = vm.selected_issue();
    let pending = vm.display.pending > 0;
    if !ui.is_enabled() || !needed(vm) {
        return Rect::NOTHING;
    }
    let short = view.height() < d.px(295.);
    let narrow = view.width() < d.px(700.);
    let width = d.px(314.).min(view.width() - d.px(20.));
    // 短窗口先使用导航上方的整条空白。最小高度只保留操作行。
    let mut band = view;
    if short {
        for r in occupied
            .iter()
            .filter(|r| r.is_finite() && r.is_positive() && r.width() > view.width() * 0.4)
        {
            if r.top() > view.center().y {
                band.max.y = band.bottom().min(r.top() - d.px(4.));
            } else if r.bottom() < view.center().y {
                band.min.y = band.top().max(r.bottom() + d.px(4.));
            }
        }
    }
    let actions_only = band.height() < d.px(87.);
    let height = d.px(if actions_only {
        52.
    } else if short {
        79.
    } else {
        114.
    });
    if width < d.px(210.) || height > band.height() - d.px(3.) {
        return Rect::NOTHING;
    }
    let size = vec2(width, height);
    let mut area = Rect::from_center_size(band.center(), size);
    if occupied.iter().any(|r| r.intersects(area)) {
        let Some(strip) = super::picking::navigation::clear_strip(
            band,
            Rect::from_center_size(band.center(), vec2(view.width(), height)),
            occupied,
            d.px(8.),
            width,
            view.center().x,
        ) else {
            return Rect::NOTHING;
        };
        if strip.width() < d.px(205.) {
            return Rect::NOTHING;
        }
        area = Rect::from_center_size(strip.center(), vec2(strip.width().min(width), height));
    }
    let (title, description) = if !selection {
        (
            "开始浏览模型".to_owned(),
            "选择构件后，点击「显示所选」".into(),
        )
    } else {
        let name = if vm.selection.len() == 1 {
            vm.selected_name()
        } else {
            format!("已选 {} 项", vm.selection.len())
        };
        if pending && short {
            ("正在加载模型…".into(), String::new())
        } else if pending {
            (name, "正在加载模型…".into())
        } else if let Some((id, reason)) = issue {
            let title = if vm.selection.len() > 1 {
                format!("{} · {} 项异常", id.to_e3d_id(), vm.display.failed)
            } else {
                name
            };
            (title, reason.message().into())
        } else {
            (name, vm.selection_status())
        }
    };
    let failure = issue.is_some() && !pending;
    let empty = issue.is_some_and(|(_, reason)| reason == DisplayIssue::Empty);
    let border = if failure && !empty {
        t.danger
    } else {
        t.border_strong
    };
    let painter = ui.painter();
    painter.rect(
        area,
        8.,
        t.bg_panel,
        Stroke::new(1., border),
        StrokeKind::Inside,
    );
    let inner = area.shrink2(vec2(d.px(10.), d.px(6.)));
    let mut content = ui.new_child(
        UiBuilder::new()
            .id_salt(("model-guide", vm.selection.primary(), failure, pending))
            .max_rect(inner)
            .layout(Layout::top_down(Align::Center)),
    );
    content.set_clip_rect(area.intersect(ui.clip_rect()));
    content.spacing_mut().item_spacing.y = d.px(3.);
    let heading = if failure {
        format!("{}  {title}", if empty { ph::INFO } else { ph::WARNING })
    } else {
        title
    };
    if !actions_only && (!short || !failure) {
        content
            .add(
                Label::new(
                    RichText::new(&heading)
                        .font(Font::strong(d))
                        .color(t.text_primary),
                )
                .truncate(),
            )
            .on_hover_text(heading);
    }
    if !actions_only && (!short || failure) {
        content
            .add(
                Label::new(
                    RichText::new(&description)
                        .font(Font::label(d))
                        .color(t.text_secondary),
                )
                .truncate(),
            )
            .on_hover_text(description);
    }
    let mut actions = Vec::new();
    if !selection {
        let tree_button = if narrow {
            "打开模型树"
        } else {
            "浏览模型树"
        };
        actions.push((
            tree_button.to_owned(),
            Some(Cmd::FocusPane(Pane::ModelTree)),
        ));
        actions.push(("搜索构件".to_owned(), None));
    } else if failure {
        if let Some(cmd) = vm.retry_selection() {
            let retry = match issue.map(|(_, v)| v) {
                _ if vm.display.failed > 1 => format!("重试 {} 项", vm.display.failed),
                Some(DisplayIssue::Mesh) => "重试网格".to_owned(),
                Some(DisplayIssue::Empty) => "重新查询".to_owned(),
                _ => "重试".to_owned(),
            };
            actions.push((retry, Some(cmd)));
        }
        actions.push(("查看日志".to_owned(), Some(Cmd::FocusPane(Pane::Logs))));
    } else if pending {
        content.spinner();
    } else if let Ok(cmd) = Tool::Show.command(vm) {
        let label = if vm.selection.len() == 1 {
            "显示所选".to_owned()
        } else {
            format!("显示 {} 项", vm.selection.len())
        };
        let title = if view.width() >= d.px(700.) {
            format!("{label}   {}", vm.shortcuts.label(Action::Show))
        } else {
            label
        };
        actions.push((title, Some(cmd)));
    }
    let n = actions.len();
    if n > 0 {
        let gap = d.px(8.);
        let w = if n > 1 {
            ((inner.width() - gap) * 0.5).min(d.px(116.))
        } else {
            d.px(148.).min(inner.width())
        };
        let h = d.px(if short {
            36.
        } else if narrow {
            44.
        } else {
            40.
        });
        let total = w * n as f32 + gap * (n - 1) as f32;
        for (index, (label, cmd)) in actions.into_iter().enumerate() {
            let min = egui::pos2(
                area.center().x - total * 0.5 + (w + gap) * index as f32,
                inner.bottom() - h - d.px(2.),
            );
            let button = if index == 0 {
                Button::new(
                    RichText::new(label)
                        .font(Font::strong(d))
                        .color(t.accent_ink),
                )
                .fill(t.accent)
                .stroke(Stroke::NONE)
            } else {
                Button::new(
                    RichText::new(label)
                        .font(Font::label(d))
                        .color(t.text_primary),
                )
                .fill(t.bg_panel)
                .stroke(Stroke::new(1., t.border_strong))
            };
            if content
                .place(Rect::from_min_size(min, vec2(w, h)), button.truncate())
                .clicked()
            {
                if let Some(cmd) = cmd {
                    if !narrow && matches!(cmd, Cmd::FocusPane(Pane::ModelTree)) {
                        ui.ctx()
                            .data_mut(|m| m.insert_temp(Id::unique("guide-tree"), true));
                    }
                    cmds.push(cmd);
                } else {
                    ui.ctx()
                        .data_mut(|m| m.insert_temp(Id::unique("guide-search"), true));
                    ui.ctx().request_repaint();
                }
            }
        }
    }
    area
}
