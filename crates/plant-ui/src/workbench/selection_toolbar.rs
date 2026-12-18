//! Selection actions share Ribbon commands. Placement is in logical viewport points.
use super::ribbon::Tool;
use crate::{
    Cmd,
    style::{
        theme_tokens::Font,
        tokens::{Density, Tokens},
    },
    vm::WorkbenchVm,
};
use egui::{Popup, Pos2, Rect, RichText, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use egui_phosphor::regular as ph;

#[derive(Debug, Clone, Copy)]
struct Placement {
    rect: Rect,
    variant: usize,
    target: Option<Pos2>,
}

pub(super) struct Overlay {
    pub bounds: Rect,
    pub captured: bool,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Anchor {
    pub point: Option<Pos2>,
    pub bounds: Option<Rect>,
}

fn place(
    view: Rect,
    anchor: Anchor,
    sizes: [Vec2; 3],
    occupied: &[Rect],
    gap: f32,
    previous: Option<Placement>,
    frozen: bool,
) -> Option<Placement> {
    let target = anchor.point;
    let clear = |r: Rect| view.contains_rect(r) && !occupied.iter().any(|o| o.intersects(r));
    if let Some(old) = previous
        && clear(old.rect)
        && (old.rect.size() - sizes[old.variant]).length() < 1.
        && (frozen
            || (anchor.bounds.is_none_or(|b| !old.rect.intersects(b))
                && (old.target == target
                    || old
                        .target
                        .zip(target)
                        .is_some_and(|(a, b)| a.distance(b) < 2.))))
    {
        return Some(old);
    }
    // 先让出整件，再在构件铺满画布时退回保护拾取点。HUD 始终不能覆盖。
    for obstacle in anchor.bounds.into_iter().map(Some).chain([None]) {
        let fits = |r: &Rect| {
            clear(*r)
                && target.is_none_or(|p| !r.expand(gap * 0.7).contains(p))
                && obstacle.is_none_or(|b| !r.intersects(b))
        };
        for (variant, size) in sizes.into_iter().enumerate() {
            if let Some(p) = target {
                let b = obstacle.unwrap_or_else(|| Rect::from_min_max(p, p));
                let above = b.top() - gap - size.y;
                let below = b.bottom() + gap;
                let right = b.right() + gap;
                let left = b.left() - gap - size.x;
                for origin in [
                    pos2(p.x + gap, above),
                    pos2(p.x - gap - size.x, above),
                    pos2(p.x + gap, below),
                    pos2(p.x - gap - size.x, below),
                    pos2(right, p.y - size.y / 2.),
                    pos2(left, p.y - size.y / 2.),
                    pos2(p.x - size.x / 2., above),
                    pos2(p.x - size.x / 2., below),
                ] {
                    let rect = Rect::from_min_size(origin, size);
                    if fits(&rect) {
                        return Some(Placement {
                            rect,
                            variant,
                            target,
                        });
                    }
                }
            }
            let xs = [
                view.center().x - size.x / 2.,
                view.right() - size.x,
                view.left(),
            ];
            let ys = [
                view.top(),
                view.top() + size.y + gap,
                view.bottom() - size.y,
                view.bottom() - 2. * size.y - gap,
            ];
            for y in ys {
                for x in xs {
                    let rect = Rect::from_min_size(pos2(x, y), size);
                    if fits(&rect) {
                        return Some(Placement {
                            rect,
                            variant,
                            target,
                        });
                    }
                }
            }
        }
    }
    None
}

fn action(
    ui: &mut Ui,
    tool: Tool,
    vm: &WorkbenchVm,
    label: String,
    size: Vec2,
    d: Density,
    cmds: &mut Vec<Cmd>,
) {
    let command = if tool == Tool::Show && vm.display.pending > 0 {
        Err("正在加载所选模型")
    } else if tool == Tool::Show && vm.selected_issue().is_some() {
        vm.retry_selection().ok_or("请先连接数据源")
    } else {
        tool.command(vm)
    };
    let button = egui::Button::new(RichText::new(label).font(Font::label(d)))
        .min_size(size)
        .frame(false);
    let hit = ui.add_enabled(command.is_ok(), button).on_hover_text(
        if tool == Tool::Show && vm.selected_issue().is_some() {
            "仅重试选中项中失败的模型或网格".to_owned()
        } else {
            tool.display_name(vm)
        },
    );
    match command {
        Ok(cmd) if hit.clicked() => {
            cmds.push(cmd);
            ui.close_kind(egui::UiKind::Menu);
        }
        Err(reason) => {
            hit.on_disabled_hover_text(reason);
        }
        _ => {}
    }
}

pub(super) fn show(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    rect: Rect,
    vm: &WorkbenchVm,
    occupied: &[Rect],
    anchor: Anchor,
    response: &egui::Response,
    choosing: bool,
    cmds: &mut Vec<Cmd>,
) -> Overlay {
    let capture = response.id.with("selection-pointer");
    let (pointer, origin, down, pressed, released, scroll) = ui.input(|i| {
        (
            i.pointer.interact_pos(),
            i.pointer.press_origin(),
            i.pointer.any_down(),
            i.pointer.any_pressed(),
            i.pointer.any_released(),
            i.smooth_scroll_delta.y != 0.,
        )
    });
    let held = ui.data_mut(|m| {
        let held = m.get_temp::<bool>(capture).unwrap_or(false);
        if !down {
            m.remove::<bool>(capture);
        }
        held && (down || released)
    });
    let hidden = Overlay {
        bounds: Rect::NOTHING,
        captured: held,
    };
    let Some(primary) = vm.selection.primary() else {
        return hidden;
    };
    let n = vm.selection.len();
    let key = response
        .id
        .with(("selection-actions", &vm.project, primary, n, vm.isolated));
    let popup_id = key.with("more");
    let open = Popup::is_id_open(ui.ctx(), popup_id);
    if vm.hide_selection_toolbar
        || vm.measuring
        || choosing
        || vm.room_view.is_some()
        || !ui.is_enabled()
        || !vm.view3d.as_ref().is_some_and(|v| v.live)
        || ui.memory(|m| m.top_modal_layer().is_some())
        || (Popup::is_any_open(ui.ctx()) && !open)
        || (response.dragged() && !held)
    {
        if open {
            Popup::close_id(ui.ctx(), popup_id);
        }
        return hidden;
    }
    let old = ui.data(|m| m.get_temp::<Placement>(key));
    let frozen = open || held || old.is_some_and(|p| pointer.is_some_and(|x| p.rect.contains(x)));
    let show = vm.show_first() || vm.display.pending > 0 || vm.selected_issue().is_some();
    let tools = if show {
        [Tool::Show, Tool::Focus, Tool::Isolate, Tool::Distance]
    } else {
        [Tool::Focus, Tool::Isolate, Tool::Hide, Tool::Distance]
    };
    let count = if n > 1 { 3 } else { 4 };
    let summary =
        if n > 1 && (vm.display.shown > 0 || vm.display.partial > 0) && vm.display.shown < n {
            format!("已完整显示 {} / {n} 项", vm.display.shown)
        } else if n > 1 {
            format!("已选 {n} 项")
        } else {
            String::new()
        };
    let label = |tool: Tool| match tool {
        Tool::Show if vm.display.pending > 0 => "加载中…".to_owned(),
        Tool::Show if n == 1 && vm.selected_issue().is_some() => {
            if matches!(
                vm.selected_issue(),
                Some((_, crate::vm::DisplayIssue::Empty))
            ) {
                "重新查询".into()
            } else {
                "重试".into()
            }
        }
        Tool::Show if vm.selected_issue().is_some() => {
            format!("重试 {} 项", vm.display.failed.max(1))
        }
        Tool::Show if n == 1 => "显示所选".to_owned(),
        Tool::Hide if n == 1 => "隐藏".to_owned(),
        Tool::Distance => "测距".to_owned(),
        _ => tool.display_name(vm),
    };
    let text_width = |s: String| {
        ui.painter()
            .layout_no_wrap(s, Font::label(d), t.text_primary)
            .size()
            .x
            .ceil()
            + d.px(14.)
    };
    let summary_w = if n > 1 {
        text_width(summary.clone())
    } else {
        0.
    };
    let widths = tools.map(|tool| text_width(label(tool)).max(d.px(26.)));
    let touch = rect.width() < d.px(700.);
    let icon_w = d.px(if touch { 40. } else { 29. });
    let h = d.px(if touch { 40. } else { 28. });
    let more_w = text_width("更多".into()).max(icon_w);
    let sizes = [
        summary_w + widths[..count].iter().sum::<f32>() + more_w,
        icon_w * (count + 1) as f32,
        icon_w,
    ]
    .map(|width| vec2(width + d.px(8.), h + d.px(6.)));
    let Some(placement) = place(
        rect.shrink(d.px(8.)),
        anchor,
        sizes,
        occupied,
        d.px(12.),
        old,
        frozen,
    ) else {
        if open {
            Popup::close_id(ui.ctx(), popup_id);
        }
        return hidden;
    };
    ui.data_mut(|m| m.insert_temp(key, placement));
    let bounds = placement.rect;
    let over = pointer.is_some_and(|p| bounds.contains(p));
    let starts = pressed && origin.or(pointer).is_some_and(|p| bounds.contains(p));
    if starts && down {
        ui.data_mut(|m| m.insert_temp(capture, true));
    }
    if scroll && over {
        ui.input_mut(|i| i.smooth_scroll_delta.y = 0.);
    }
    let captured = held || starts || open || (over && (down || released || scroll));
    ui.painter().rect(
        bounds,
        d.px(5.),
        t.bg_panel,
        Stroke::new(1., t.border),
        StrokeKind::Inside,
    );
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(key)
            .max_rect(bounds.shrink(d.px(3.)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    bar.set_clip_rect(bounds.intersect(ui.clip_rect()));
    bar.spacing_mut().item_spacing.x = 0.;
    bar.spacing_mut().button_padding.x = d.px(4.);
    if placement.variant == 0 && n > 1 {
        bar.add_sized(
            vec2(summary_w, h),
            egui::Label::new(RichText::new(summary).font(Font::label(d)).color(t.accent)),
        );
    }
    if placement.variant < 2 {
        for (i, &tool) in tools[..count].iter().enumerate() {
            let (caption, width) = if placement.variant == 0 {
                (label(tool), widths[i])
            } else {
                (tool.label(vm).0.to_owned(), icon_w)
            };
            action(&mut bar, tool, vm, caption, vec2(width, h), d, cmds);
        }
    }
    let (caption, width) = if placement.variant == 0 {
        ("更多", more_w)
    } else {
        (ph::DOTS_THREE, icon_w)
    };
    let more = bar
        .add_sized(
            vec2(width, h),
            egui::Button::new(RichText::new(caption).font(Font::label(d))).frame(false),
        )
        .on_hover_text("更多选择操作");
    Popup::menu(&more).id(popup_id).show(|ui| {
        if placement.variant == 2 {
            for &tool in &tools[..count] {
                action(ui, tool, vm, label(tool), Vec2::ZERO, d, cmds);
            }
            ui.separator();
        }
        let alternate = if show { Tool::Hide } else { Tool::Show };
        action(
            ui,
            alternate,
            vm,
            alternate.display_name(vm),
            Vec2::ZERO,
            d,
            cmds,
        );
        action(ui, Tool::Properties, vm, "属性".into(), Vec2::ZERO, d, cmds);
        if ui.button("在模型树中显示主项").clicked() {
            cmds.push(Cmd::RevealTree(primary));
            ui.close();
        }
        if ui.button(vm.selection.scope_label("复制参考号")).clicked() {
            ui.ctx().copy_text(
                vm.selection
                    .to_vec()
                    .iter()
                    .map(|r| r.to_e3d_id())
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            ui.close();
        }
    });
    Overlay { bounds, captured }
}

#[test]
fn avoids_controls_target_and_clipped_edges_at_every_size() {
    let sizes = [vec2(240., 34.), vec2(136., 34.), vec2(36., 34.)];
    for (width, variant) in [(320., 0), (150., 1), (55., 2)] {
        let view = Rect::from_min_size(pos2(0., 0.), vec2(width, 200.));
        let target = view.center();
        let anchor = Anchor {
            point: Some(target),
            bounds: None,
        };
        let first = place(view, anchor, sizes, &[], 12., None, false).unwrap();
        assert_eq!(first.variant, variant);
        let moved = place(view, anchor, sizes, &[first.rect], 12., Some(first), false).unwrap();
        assert!(!first.rect.intersects(moved.rect));
        assert!(!moved.rect.contains(target));
        assert!(place(view, Anchor::default(), sizes, &[view], 12., None, false).is_none());
        let locked = place(
            view,
            Anchor {
                point: Some(first.rect.center()),
                bounds: Some(view),
            },
            sizes,
            &[],
            12.,
            Some(first),
            true,
        )
        .unwrap();
        assert_eq!(locked.rect, first.rect);
    }
}

#[test]
fn clears_the_whole_projected_pipe_even_if_its_center_has_not_moved() {
    let view = Rect::from_min_max(pos2(256., 195.), pos2(1072., 733.));
    let pipe = Rect::from_min_max(pos2(555., 360.), pos2(816., 640.));
    let sizes = [vec2(208., 34.), vec2(153., 34.), vec2(37., 34.)];
    let mut anchor = Anchor {
        point: Some(pos2(664., 465.)),
        bounds: None,
    };
    let old = place(view, anchor, sizes, &[], 12., None, false).unwrap();
    assert!(old.rect.intersects(pipe));
    anchor.bounds = Some(pipe);
    let above = place(view, anchor, sizes, &[], 12., Some(old), false).unwrap();
    assert_eq!(above.rect.bottom(), pipe.top() - 12.);
    let over_viewport = Anchor {
        bounds: Some(view),
        ..anchor
    };
    let fallback = place(view, over_viewport, sizes, &[], 12., None, false).unwrap();
    assert!(!fallback.rect.contains(anchor.point.unwrap()));
    assert_eq!(
        place(view, anchor, sizes, &[], 12., Some(old), true)
            .unwrap()
            .rect,
        old.rect
    );
}
