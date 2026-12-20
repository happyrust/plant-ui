use super::{
    ALL_KINDS, Drawing, Kind, Options, Projection,
    inspector::{Inspector, View},
    layout,
};
use crate::style::theme_tokens::Font;
use crate::{
    Cmd,
    style::tokens::{Density, Tokens},
    vm::DimensionsVm,
};
use egui::{Align, Layout, Rect, RichText, Shape, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2};
use std::sync::Arc;

struct Cache {
    drawing: Arc<Drawing>,
    projection: Projection,
    view: Rect,
    uv: Rect,
    avoid: Vec<Rect>,
    dpi: f32,
    theme: Tokens,
    options: Options,
    result: layout::Output,
    counts: layout::Counts,
}

#[derive(Clone, Default)]
struct State {
    expanded: bool,
    small: bool,
    open_epoch: u64,
    options: Options,
    inspector: Inspector,
    branch: Option<crate::RefU64>,
    drawing: std::sync::Weak<Drawing>,
}

impl State {
    fn sync(&mut self, data: &DimensionsVm, small: bool) {
        if self.branch != data.refno() {
            self.expanded = !small;
            self.branch = data.refno();
        } else if small && !self.small {
            self.expanded = false;
        }
        self.small = small;
        if let DimensionsVm::Ready(data) = data {
            let current = Arc::downgrade(&data.drawing);
            if !self.drawing.ptr_eq(&current) {
                self.inspector = Inspector::default();
                self.options.hidden = Arc::default();
                self.options.selected = None;
                self.drawing = current;
            }
        }
    }
}

fn panel_rect(
    view: Rect,
    avoid: [Rect; 6],
    d: Density,
    expanded: bool,
    content_height: f32,
) -> Rect {
    let gap = d.px(8.);
    let [bar, cube, hud, room, stats, nav] = avoid;
    let left = if bar.is_positive() {
        bar.right() + gap
    } else {
        view.left() + gap
    };
    let top = hud.bottom().max(room.bottom()).max(view.top()) + gap;
    let bottom = nav.top().min(view.bottom()) - gap;
    let right = stats.left().min(cube.left()).min(view.right()) - gap;
    let width = (right - left).min(d.px(if expanded { 302. } else { 246. }));
    let height = (bottom - top).min(d.px(if expanded { content_height } else { 34. }));
    if width < d.px(86.) || height < d.px(29.) {
        return Rect::NOTHING;
    }
    Rect::from_min_size(pos2(left, top), vec2(width, height))
}

fn switches(ui: &mut Ui, options: &mut Options) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(options.kinds == ALL_KINDS, "全部")
            .clicked()
        {
            options.kinds = ALL_KINDS;
        }
        if ui
            .selectable_label(options.kinds == Kind::Linear.bit(), "只看长度")
            .clicked()
        {
            options.kinds = Kind::Linear.bit();
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut options.spatial, "三维标注")
            .on_hover_text("关闭后按求解器原位几何绘制");
        ui.checkbox(&mut options.lod, "分级显示")
            .on_hover_text("按投影大小和文字冲突隐藏次要标注");
    });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        for (kind, name) in Kind::ALL {
            let mut on = options.shows(kind);
            if ui
                .add_enabled(
                    !on || options.kinds != kind.bit(),
                    egui::Checkbox::new(&mut on, name),
                )
                .changed()
            {
                options.kinds ^= kind.bit();
            }
        }
    });
}

pub(crate) struct Panel {
    floating: bool,
    pub bounds: Rect,
    state: State,
    id: egui::Id,
}

/// 先为管道面板占位，选中工具条和测量卡确定位置后，再给标注文字排版。
pub(crate) fn panel(
    ui: &mut Ui,
    response: &egui::Response,
    view: Rect,
    vm: &crate::vm::WorkbenchVm,
    fixed: [Rect; 6],
    d: Density,
) -> Option<Panel> {
    let data = &vm.dimensions;
    let id = response.id.with("pipe-dimensions");
    let cache_id = id.with("layout");
    if data.refno().is_none() {
        ui.data_mut(|m| {
            m.remove::<Arc<Cache>>(cache_id);
            m.remove::<State>(id);
        });
        return None;
    }
    let mut state = ui.data(|m| m.get_temp::<State>(id)).unwrap_or_default();
    // 视口缩小时只自动收起一次，允许用户重新展开浏览明细。
    let small = view.width() < d.px(570.)
        || view.height() < d.px(345.)
        || panel_rect(view, fixed, d, true, 380.)
            .expand(d.px(24.))
            .contains(view.center());
    if state.branch != data.refno() {
        state.open_epoch = vm.dimensions_open;
    }
    state.sync(data, small);
    if state.open_epoch != vm.dimensions_open {
        state.open_epoch = vm.dimensions_open;
        state.expanded = true;
    }
    // 取数和失败时只为状态信息留出空间，避免挡住模型。
    let content_height = match data {
        DimensionsVm::Loading(_) | DimensionsVm::WaitingForModel(_) => 64.,
        DimensionsVm::Failed { .. } => 126.,
        DimensionsVm::Ready(r) if r.drawing.records.is_empty() => 104.,
        _ if state.inspector.list => 380.,
        _ => 304.,
    };
    let mut bounds = panel_rect(view, fixed, d, state.expanded, content_height);
    let needs_list = matches!(data, DimensionsVm::Ready(r) if !r.drawing.records.is_empty());
    let floating = state.expanded
        && (bounds.width() < d.px(260.)
            || bounds.height() < d.px(if needs_list { 235. } else { content_height }));
    if floating || !bounds.is_positive() {
        let work = ui.ctx().content_rect().shrink(d.px(6.));
        let size = if floating {
            vec2(d.px(340.), d.px(420.))
        } else {
            vec2(d.px(220.), d.px(34.))
        };
        let size = size.min(work.size().max(vec2(1., 1.)));
        let origin = if floating {
            pos2(view.left() + d.px(12.), view.top() + d.px(8.))
        } else {
            let right = (view.right() - size.x - d.px(8.)).max(view.left());
            pos2(right, view.top() + d.px(6.))
        };
        bounds = Rect::from_min_size(origin.min(work.max - size).max(work.min), size);
    }
    Some(Panel {
        bounds,
        state,
        id,
        floating,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn overlay(
    ui: &mut Ui,
    response: &egui::Response,
    pointer_reserved: bool,
    slot: egui::layers::ShapeIdx,
    view: Rect,
    uv: Rect,
    projection: Option<&Projection>,
    vm: &crate::vm::WorkbenchVm,
    panel: Panel,
    avoid: &[Rect],
    t: &Tokens,
    d: Density,
    cmds: &mut Vec<Cmd>,
) -> bool {
    let data = &vm.dimensions;
    let Some(bran) = data.refno() else {
        return false;
    };
    let Panel {
        bounds: panel,
        floating,
        mut state,
        id,
    } = panel;
    let cache_id = id.with("layout");
    let old_options = state.options.clone();
    let expanded = state.expanded;
    let list = state.inspector.list;
    let mut over_annotation = false;
    let mut layout_cache = None;
    let mut summary = String::new();
    let mut detail = String::new();
    let mut warning = false;
    match data {
        DimensionsVm::Ready(data) => {
            if data.drawing.records.is_empty() {
                summary = "没有标注".to_owned();
            } else if let Some(projection) = projection {
                let dpi = ui.ctx().pixels_per_point();
                let cache = ui
                    .data(|m| m.get_temp::<Arc<Cache>>(cache_id))
                    .filter(|c| {
                        Arc::ptr_eq(&c.drawing, &data.drawing)
                            && Arc::ptr_eq(&c.projection.obstacles_mm, &projection.obstacles_mm)
                            && c.projection.clip_from_mm == projection.clip_from_mm
                            && c.options == state.options
                            && c.view == view
                            && c.uv == uv
                            && c.avoid == avoid
                            && c.dpi == dpi
                            && c.theme == *t
                    })
                    .unwrap_or_else(|| {
                        let result = layout::draw(
                            t,
                            &data.drawing,
                            projection,
                            ui.painter(),
                            view,
                            uv,
                            avoid,
                            state.options.clone(),
                        );
                        let cache = Arc::new(Cache {
                            drawing: data.drawing.clone(),
                            projection: projection.clone(),
                            view,
                            uv,
                            avoid: avoid.to_vec(),
                            dpi,
                            theme: *t,
                            options: state.options.clone(),
                            counts: result.counts(),
                            result,
                        });
                        ui.data_mut(|m| m.insert_temp(cache_id, cache.clone()));
                        cache
                    });
                let result = &cache.result;
                ui.painter()
                    .with_clip_rect(view.intersect(ui.clip_rect()))
                    .set(slot, Shape::Vec(result.shapes.clone()));
                // 模型悬停按本帧指针位置判定。egui 首次移入 Area 时 hovered 可能晚一帧。
                if !pointer_reserved
                    && !response.dragged()
                    && !ui.input(|i| i.modifiers.shift || i.modifiers.command || i.modifiers.ctrl)
                    && panel.is_positive()
                    && !egui::Popup::is_any_open(ui.ctx())
                    && let Some(at) = ui.ctx().pointer_hover_pos()
                    && view.contains(at)
                    && !avoid.iter().any(|r| r.contains(at))
                    && let Some(index) = result.hit_at(at)
                {
                    over_annotation = true;
                    if response.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        response.clone().on_hover_ui_at_pointer(|ui| {
                            let record = &data.drawing.records[index];
                            ui.label(
                                RichText::new(record.display_name()).font(Font::meta_strong(d)),
                            );
                            if let Some(label) = &record.label {
                                ui.label(&label.text);
                            }
                            if let Some(id) = record.object {
                                ui.label(RichText::new(id.to_string()).font(Font::mono_meta(d)));
                            }
                            ui.label("Ctrl 或 Shift 单击可选取模型");
                        });
                    }
                    if response.clicked_by(egui::PointerButton::Primary) {
                        state.expanded = true;
                        state
                            .inspector
                            .reveal(&data.drawing, &mut state.options, index);
                        ui.ctx().request_repaint();
                    }
                }
                let counts = &cache.counts;
                summary = format!(
                    "显示 {}  隐藏 {}  画外 {}",
                    counts.drawn,
                    counts.hidden(),
                    counts.offscreen
                );
                detail = format!(
                    "{} 个图元 · {} 条记录\n类别过滤 {} · 临时隐藏 {} · 主项未显示 {}\n远距细节 {} · 短尺寸 {} · 排版冲突 {}",
                    data.primitives,
                    data.drawing.records.len(),
                    counts.filtered,
                    counts.suppressed,
                    counts.missing_parent,
                    counts.distant,
                    counts.short,
                    counts.conflicts,
                );
                layout_cache = Some(cache);
            }
            if !data.diagnostics.is_empty() {
                warning = true;
                detail.push('\n');
                detail.push_str(&data.diagnostics.join("\n"));
            }
        }
        DimensionsVm::Loading(_) => summary = "正在读取标注…".into(),
        DimensionsVm::WaitingForModel(_) => summary = "正在加载管道…".into(),
        DimensionsVm::Failed { message, .. } => {
            warning = true;
            summary = "加载失败".into();
            detail.clone_from(message);
        }
        DimensionsVm::Off => unreachable!(),
    }
    if !panel.is_positive() {
        return false;
    }
    let mut paint = |ui: &mut Ui| {
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt(id)
                .max_rect(panel.shrink2(vec2(d.px(7.), d.px(4.))))
                .layout(Layout::top_down(Align::Min)),
        );
        child.set_clip_rect(panel.intersect(ui.clip_rect()));
        child.painter().rect_filled(panel, 6., t.bg_elevated);
        child.painter().rect_stroke(
            panel,
            6.,
            Stroke::new(1., t.border_strong),
            StrokeKind::Inside,
        );
        child.spacing_mut().item_spacing = vec2(d.px(6.), d.px(3.));
        let color = if warning { t.warn } else { t.text_secondary };
        child.horizontal(|ui| {
            let failed = matches!(data, DimensionsVm::Failed { .. });
            let title = if panel.width() < d.px(125.) {
                ""
            } else if panel.width() < d.px(195.) {
                " MBD"
            } else {
                " 管道标注"
            };
            let icon = if state.expanded { "−" } else { "+" };
            if ui
                .button(format!("{icon}{title}"))
                .on_hover_text(format!("BRAN {bran}\n{summary}\n{detail}"))
                .clicked()
            {
                state.expanded = !state.expanded;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if floating && ui.small_button("×").on_hover_text("收起浮窗").clicked() {
                    state.expanded = false;
                }
                if ui
                    .small_button(if floating { "清除" } else { "×" })
                    .on_hover_text("清除尺寸标注")
                    .clicked()
                {
                    cmds.push(Cmd::ClearPipeDimensions);
                }
                if failed && panel.width() >= d.px(125.) && ui.small_button("重试").clicked() {
                    cmds.push(Cmd::ShowPipeDimensions(bran));
                }
                if ui.available_width() < d.px(26.) {
                    return;
                }
                let caption = RichText::new(&summary).color(color).font(Font::meta(d));
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), d.px(20.)),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(egui::Label::new(caption).truncate())
                            .on_hover_text(format!("{summary}\n{detail}"));
                    },
                );
            });
        });
        if expanded && vm.dimensions_refreshing {
            child.label("正在刷新，暂时显示上次结果");
        } else if expanded && let Some(error) = &vm.dimensions_refresh_error {
            child.horizontal_wrapped(|ui| {
                if ui.small_button("重试刷新").clicked() {
                    cmds.push(Cmd::RefreshPipeDimensions(bran));
                }
                ui.add(
                    egui::Label::new(RichText::new("刷新失败，保留上次结果").color(t.warn))
                        .truncate(),
                )
                .on_hover_text(error);
            });
        }
        if expanded && panel.height() > d.px(50.) {
            let ready = match data {
                DimensionsVm::Ready(r) if !r.drawing.records.is_empty() => Some(r),
                _ => None,
            };
            if ready.is_some() {
                child.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut state.inspector.list, false, "显示设置");
                    ui.selectable_value(&mut state.inspector.list, true, "标注明细");
                });
            }
            if list && let Some(ready) = ready {
                let before = cmds.len();
                child.push_id(bran, |ui| {
                    let mut rows = |ui: &mut Ui| {
                        state.inspector.show(
                            ui,
                            View {
                                drawing: &ready.drawing,
                                visibility: layout_cache
                                    .as_ref()
                                    .map_or(&[], |c| c.result.visibility.as_slice()),
                                models: projection.map_or(&[], |p| p.obstacles_mm.as_slice()),
                            },
                            &mut state.options,
                            t,
                            d,
                            cmds,
                        )
                    };
                    if floating && ui.available_height() < d.px(166.) {
                        egui::ScrollArea::vertical()
                            .id_salt("short-pipe-list")
                            .show(ui, |ui| {
                                ui.set_min_height(d.px(240.));
                                ui.allocate_ui(vec2(ui.available_width(), d.px(240.)), &mut rows);
                            });
                    } else {
                        rows(ui);
                    }
                });
                if state.small
                    && cmds[before..].iter().any(|cmd| {
                        matches!(cmd, Cmd::Model(crate::ModelAction::FocusBounds { .. }))
                    })
                {
                    state.expanded = false;
                }
            } else {
                egui::ScrollArea::vertical()
                    .id_salt(("options", bran))
                    .auto_shrink([false, true])
                    .show(&mut child, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if panel.width() < d.px(125.)
                                && matches!(data, DimensionsVm::Failed { .. })
                                && ui.small_button("重试").clicked()
                            {
                                cmds.push(Cmd::ShowPipeDimensions(bran));
                            }
                            ui.label(
                                RichText::new(format!("BRAN {bran}"))
                                    .color(t.text_secondary)
                                    .font(Font::body(d)),
                            );
                            if matches!(data, DimensionsVm::Ready(_))
                                && ui
                                    .add_enabled(
                                        !vm.dimensions_refreshing,
                                        egui::Button::new("刷新").small(),
                                    )
                                    .on_hover_text("刷新成功后重置搜索、高亮、折叠和临时隐藏")
                                    .clicked()
                            {
                                cmds.push(Cmd::RefreshPipeDimensions(bran));
                            }
                        });
                        if let Some(ready) = ready {
                            let previous = (state.options.kinds, state.options.spatial);
                            switches(ui, &mut state.options);
                            if previous != (state.options.kinds, state.options.spatial) {
                                state.options.clear_hidden_selection(&ready.drawing);
                            }
                        }
                        if !detail.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&detail).font(Font::meta(d)).color(color),
                                )
                                .wrap(),
                            );
                        }
                    });
            }
        }
    };
    if floating || !view.contains_rect(panel) {
        egui::Area::new(id.with("floating"))
            .order(egui::Order::Middle)
            .movable(false)
            .fixed_pos(panel.min)
            .default_size(panel.size())
            .fade_in(false)
            .show(ui.ctx(), |ui| {
                ui.set_min_size(panel.size());
                paint(ui);
            });
        if floating && !vm.shortcuts_blocked && crate::style::widgets::close_on_escape(ui.ctx()) {
            state.expanded = false;
        }
    } else {
        paint(ui);
    }
    if state.options != old_options || state.expanded != expanded || state.inspector.list != list {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|m| m.insert_temp(id, state));
    over_annotation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizing_to_a_small_view_collapses_only_once_and_keeps_selection() {
        let mut state = State::default();
        let data = DimensionsVm::Ready(crate::vm::DimensionsDataVm {
            refno: crate::RefU64(42),
            ..Default::default()
        });
        state.sync(&data, false);
        state.options.selected = Some(2);
        state.inspector.list = true;
        assert!(state.expanded);
        state.sync(&data, true);
        assert!(!state.expanded && state.inspector.list);
        assert_eq!(state.options.selected, Some(2));
        state.expanded = true;
        state.sync(&data, true);
        assert!(state.expanded);
    }

    #[test]
    fn same_branch_refresh_does_not_reuse_record_indices() {
        let ready = || {
            DimensionsVm::Ready(crate::vm::DimensionsDataVm {
                refno: crate::RefU64(41),
                ..Default::default()
            })
        };
        let mut state = State::default();
        let data = ready();
        state.sync(&data, false);
        state.options.selected = Some(6);
        state.options.hidden = Arc::new([5, 8].into());
        state.options.lod = false;
        state.inspector.list = true;
        state.sync(&data.clone(), false);
        assert_eq!(state.options.selected, Some(6));
        assert!(state.inspector.list);
        state.sync(&ready(), false);
        assert_eq!(state.options.selected, None);
        assert!(state.options.hidden.is_empty());
        assert!(!state.inspector.list);
        assert!(!state.options.lod);
    }

    #[test]
    fn panel_respects_content_height_and_navigation() {
        let view = Rect::from_min_size(egui::Pos2::ZERO, vec2(800., 600.));
        for d in Density::ALL {
            let mut avoid = [Rect::NOTHING; 6];
            for height in [64., 104., 126., 265.] {
                let rect = panel_rect(view, avoid, d, true, height);
                assert!((rect.height() - d.px(height)).abs() < 0.01);
            }
            avoid[5] = Rect::from_min_size(pos2(0., 140.), vec2(800., 30.));
            let limited = panel_rect(view, avoid, d, true, 265.);
            assert!(limited.is_positive() && limited.bottom() < avoid[5].top());
            assert_eq!(
                panel_rect(view, avoid, d, false, 265.),
                panel_rect(view, avoid, d, false, 64.)
            );
        }
    }
}
