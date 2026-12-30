//! 固定搜索栏和页脚，分类与表单各自滚动。
use super::*;
use egui::{
    Align, Align2, Color32, ComboBox, FontId, Layout, Rect, RichText, Sense, Stroke, StrokeKind,
    TextEdit, Ui, pos2, vec2,
};

use crate::style::theme_tokens::Font;
use crate::style::widgets;
use crate::{AntiAlias, LookPreset};

/// 内容使用独立滚动区，页脚、搜索和分类在切换页面或出现设备提示时保持原位。
pub fn show(ctx: &egui::Context, t: &Tokens, d: Density, state: &mut State) -> Option<Settings> {
    if !state.open {
        return None;
    }
    let id = egui::Id::unique("plant-settings-window");
    let available = ctx.content_rect().size();
    let size = vec2(
        d.px(910.).min(available.x - 32.).max(220.),
        d.px(608.).min(available.y - 36.).max(210.),
    );
    let popup = egui::Popup::is_any_open(ctx);
    let recording = !popup && state.recorder.capture(ctx, &mut state.draft.shortcuts);
    let keys_available = !popup && !recording && !shortcuts::composing(ctx);
    let mut action = SettingsAction::None;
    if keys_available && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        if state.query.is_empty() {
            action = SettingsAction::Cancel;
        } else {
            state.query.clear();
        }
    }
    let frame = egui::Frame::window(&ctx.style_of(if t.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    }))
    .fill(t.bg_panel)
    .inner_margin(0)
    .corner_radius(9)
    .stroke(Stroke::new(1.0, t.border_strong));
    egui::Modal::new(id)
        .frame(frame)
        .area(egui::Modal::default_area(id).default_size(size))
        .backdrop_color(Color32::from_black_alpha(if t.dark { 104 } else { 60 }))
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let narrow = rect.width() < d.px(720.);
            let h = d.px(56.);
            let bottom = rect.bottom() - d.px(58.);
            let head = Rect::from_min_size(rect.min, vec2(rect.width(), h));
            let footer = Rect::from_min_max(pos2(rect.left(), bottom), rect.max);
            let mut body = Rect::from_min_max(head.left_bottom(), footer.right_top());
            let margin = d.px(18.);
            let search_id = id.with("filter");
            let search_width = d.px(270.).min(rect.width() * 0.46);
            let close = Rect::from_center_size(
                pos2(rect.right() - d.px(25.), head.center().y),
                vec2(d.px(30.), d.px(30.)),
            );
            let p = ui.painter().clone();
            let title = "设置";
            p.text(
                pos2(head.left() + margin, head.center().y),
                Align2::LEFT_CENTER,
                ph::GEAR,
                FontId::proportional(d.px(20.)),
                t.accent,
            );
            p.text(
                pos2(head.left() + margin + d.px(28.), head.center().y),
                Align2::LEFT_CENTER,
                title,
                Font::page(d),
                t.text_primary,
            );
            let search = Rect::from_center_size(
                pos2(
                    close.left() - d.px(14.) - search_width / 2.,
                    head.center().y,
                ),
                vec2(search_width, d.px(30.)),
            );
            p.rect_filled(search, 5., t.bg_input);
            p.text(
                search.left_center() + vec2(d.px(10.), 0.),
                Align2::LEFT_CENTER,
                ph::MAGNIFYING_GLASS,
                FontId::proportional(d.px(16.)),
                t.text_secondary,
            );
            let edit = search.shrink2(vec2(d.px(27.), d.px(3.)));
            let filter_hint = format!(
                "搜索设置    {}",
                state.saved.shortcuts.label(shortcuts::Action::FindSetting)
            );
            let response = ui.put(
                edit,
                TextEdit::singleline(&mut state.query)
                    .id(search_id)
                    .hint_text(if narrow {
                        "搜索设置"
                    } else {
                        filter_hint.as_str()
                    })
                    .font(Font::label(d))
                    .frame(egui::Frame::NONE)
                    .desired_width(edit.width()),
            );
            if keys_available
                && state
                    .saved
                    .shortcuts
                    .consume(ctx, shortcuts::Action::FindSetting)
            {
                response.request_focus();
            }
            p.rect_stroke(
                search,
                5.,
                Stroke::new(
                    1.,
                    if response.has_focus() {
                        t.accent
                    } else {
                        t.border_strong
                    },
                ),
                StrokeKind::Inside,
            );
            if !state.query.is_empty()
                && ui
                    .put(
                        Rect::from_center_size(
                            search.right_center() - vec2(d.px(14.), 0.),
                            vec2(22., 22.),
                        ),
                        egui::Button::new(ph::X_CIRCLE).frame(false),
                    )
                    .on_hover_text("清空搜索")
                    .clicked()
            {
                state.query.clear();
                response.request_focus();
            }
            if ui
                .put(
                    close,
                    egui::Button::new(RichText::new(ph::X).size(d.px(18.))).frame(false),
                )
                .on_hover_text("关闭设置  Esc")
                .clicked()
            {
                action = SettingsAction::Cancel;
            }

            if narrow {
                let mut row = section_ui(
                    ui,
                    "pages-narrow",
                    Rect::from_min_size(body.min, vec2(body.width(), d.px(42.)))
                        .shrink2(vec2(12., 4.)),
                    Layout::left_to_right(Align::Center),
                );
                egui::ComboBox::from_id_salt("category")
                    .selected_text(state.page.title())
                    .width(d.px(158.))
                    .show_ui(&mut row, |ui| {
                        for page in Page::ALL {
                            if ui
                                .selectable_label(state.page == page, page.title())
                                .clicked()
                            {
                                state.recorder = Default::default();
                                state.page = page;
                                state.query.clear();
                                ui.close();
                            }
                        }
                    });
                body.min.y += d.px(42.);
            } else {
                let mut side = body;
                side.max.x = side.left() + d.px(188.);
                body.min.x = side.right();
                p.rect_filled(side, 0., t.bg_header);
                p.vline(side.right(), side.y_range(), Stroke::new(1., t.border));
                let mut list = section_ui(
                    ui,
                    "pages",
                    side.shrink2(vec2(d.px(10.), d.px(15.))),
                    Layout::top_down(Align::Min),
                );
                egui::ScrollArea::vertical()
                    .id_salt("sidebar")
                    .auto_shrink([false, false])
                    .show(&mut list, |ui| {
                        ui.spacing_mut().item_spacing.y = d.px(4.);
                        for page in Page::ALL {
                            let selected = state.query.trim().is_empty() && state.page == page;
                            let (r, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), d.px(39.)),
                                Sense::click(),
                            );
                            let fill = if selected {
                                t.accent_bg
                            } else if resp.hovered() {
                                t.bg_hover
                            } else {
                                Color32::TRANSPARENT
                            };
                            let color = if selected { t.accent } else { t.text_primary };
                            let painter = ui.painter();
                            painter.rect_filled(r, 5., fill);
                            if selected {
                                painter.rect_filled(
                                    Rect::from_center_size(
                                        r.left_center() + vec2(2., 0.),
                                        vec2(3., d.px(20.)),
                                    ),
                                    2.,
                                    t.accent,
                                );
                            }
                            painter.text(
                                r.left_center() + vec2(d.px(15.), 0.),
                                Align2::LEFT_CENTER,
                                page.icon(),
                                FontId::proportional(d.px(18.)),
                                if selected { t.accent } else { t.text_secondary },
                            );
                            painter.text(
                                r.left_center() + vec2(d.px(44.), 0.),
                                Align2::LEFT_CENTER,
                                page.title(),
                                if selected {
                                    Font::strong(d)
                                } else {
                                    Font::label(d)
                                },
                                color,
                            );
                            if resp.clicked() {
                                state.recorder = Default::default();
                                state.page = page;
                                state.query.clear();
                            }
                        }
                    });
            }
            let inset = if narrow { d.px(14.) } else { d.px(26.) };
            let mut content = section_ui(
                ui,
                "content",
                body.shrink2(vec2(inset, d.px(12.))),
                Layout::top_down(Align::Min),
            );
            let query = state.query.trim().to_owned();
            let matches: Vec<_> = Field::ALL
                .into_iter()
                .filter(|field| {
                    if query.is_empty() {
                        field.page() == state.page
                    } else {
                        field.matches(&query)
                    }
                })
                .collect();
            let heading = if query.is_empty() {
                state.page.title().to_owned()
            } else {
                format!("搜索结果  ·  {} 项", matches.len())
            };
            content.add_space(d.px(6.));
            content.label(
                RichText::new(heading)
                    .font(Font::page(d))
                    .color(t.text_primary),
            );
            content.add_space(d.px(4.));
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(("settings-page", state.page, !query.is_empty()))
                .auto_shrink([false, false]);
            if query != state.last_query {
                scroll = scroll.vertical_scroll_offset(0.);
                state.last_query = query.clone();
            }
            scroll.show(&mut content, |ui| {
                ui.set_width(ui.available_width().max(1.));
                if state.page == Page::Colours && query.is_empty() {
                    colour_editor::show(ui, t, d, state);
                    return;
                }
                if matches.is_empty() {
                    ui.add_space(d.px(42.));
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(ph::MAGNIFYING_GLASS)
                                .size(d.px(30.))
                                .color(t.text_muted),
                        );
                        ui.label(
                            RichText::new("没有匹配的设置")
                                .font(Font::strong(d))
                                .color(t.text_primary),
                        );
                        ui.label(
                            RichText::new("试试“描边”“主题”或“服务地址”").color(t.text_secondary),
                        );
                        if ui.add(widgets::button(t, d, "清空搜索")).clicked() {
                            state.query.clear();
                        }
                    });
                    return;
                }
                let mut previous = None;
                for field in matches {
                    let page = field.page();
                    if !query.is_empty() && previous != Some(page) {
                        ui.label(
                            RichText::new(page.title())
                                .font(Font::meta_strong(d))
                                .color(t.accent),
                        );
                    }
                    if page == Page::Selection && previous != Some(page) {
                        selection_preview(
                            ui,
                            t,
                            d,
                            state.draft.selection_appearance,
                        );
                    }
                    ui.push_id(field, |ui| field_ui(ui, t, d, field, state));
                    if field == Field::Stats && query.is_empty() {
                        graphics_footer(ui, t, d, state);
                    }
                    if field == Field::Colour && ui.button("编辑模型配色…").clicked() {
                        state.page=Page::Colours;state.query.clear();
                    }
                    previous = Some(page);
                }
                ui.add_space(d.px(6.));
            });

            p.hline(rect.x_range(), head.bottom(), Stroke::new(1., t.border));
            p.hline(rect.x_range(), footer.top(), Stroke::new(1., t.border));
            let dirty = state.draft != state.saved || state.reference_requested || state.palette_requested || state.follow_site || state.save_warning.is_some();
            let colour_error = state.editor.invalid.clone().or_else(||state.draft.profiles.validate().err());
            let valid = state.draft.shortcuts.valid() && colour_error.is_none();
            let mut buttons = section_ui(
                ui,
                "footer",
                footer.shrink2(vec2(margin, 4.)),
                Layout::right_to_left(Align::Center),
            );
            if buttons
                .add_enabled(valid, widgets::button(t, d, "确定").primary())
                .on_disabled_hover_text(colour_error.as_deref().unwrap_or("请先处理快捷键冲突"))
                .clicked()
            {
                action = SettingsAction::Ok;
            }
            if buttons.add(widgets::button(t, d, "取消")).clicked() {
                action = SettingsAction::Cancel;
            }
            if buttons
                .add_enabled(dirty && valid, widgets::button(t, d, "应用"))
                .on_disabled_hover_text(if valid {
                    "没有更改"
                } else {
                    colour_error.as_deref().unwrap_or("请先处理快捷键冲突")
                })
                .on_hover_text("保存更改并继续编辑")
                .clicked()
            {
                action = SettingsAction::Apply;
            }
            if let Some(error) = colour_error {
                if buttons.button("检查配色").on_hover_text(error).clicked(){
                    state.page=Page::Colours;state.query.clear();
                }
            } else if let Some(warning) = &state.save_warning {
                if buttons.button("未保存").on_hover_text(warning).clicked() {
                    state.page = Page::Colours;
                    state.query.clear();
                }
            } else if !valid && state.page != Page::Shortcuts {
                if buttons.button("解决冲突").clicked() {
                    state.page = Page::Shortcuts;
                    state.query.clear();
                }
            } else if state.query.trim().is_empty() {
                buttons.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let label = if ui.available_width() >= d.px(132.) {
                        "恢复本页默认值"
                    } else {
                        ""
                    };
                    if ui
                        .add(widgets::button(t, d, label).icon(ph::ARROW_COUNTER_CLOCKWISE))
                        .on_hover_text("仅恢复当前分类，点击应用或确定后生效")
                        .clicked()
                    {
                        state.reset_page();
                    }
                });
            }
        });
    if action != SettingsAction::None {
        ctx.request_repaint();
    }
    state.finish(action)
}

fn section_ui(ui: &mut Ui, id: &str, rect: Rect, layout: Layout) -> Ui {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(layout),
    );
    child.shrink_clip_rect(rect);
    child
}

fn theme_preview(ui: &mut Ui, t: &Tokens, d: Density, selected: &mut Theme) {
    let gap = d.px(14.);
    let width = ((ui.available_width() - gap) / 2.).floor().min(d.px(250.));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (theme, name, icon) in [
            (Theme::Light, "亮色", ph::SUN),
            (Theme::Dark, "深色", ph::MOON),
        ] {
            let (r, resp) = ui.allocate_exact_size(vec2(width, d.px(133.)), Sense::click());
            if resp.clicked() {
                *selected = theme;
            }
            let active = *selected == theme;
            let p = ui.painter();
            let s = theme.tokens();
            p.rect_filled(
                r,
                6.,
                if active {
                    t.accent_bg
                } else if resp.hovered() {
                    t.bg_hover
                } else {
                    t.bg_panel
                },
            );
            let preview = Rect::from_min_max(r.min + vec2(6., 6.), r.max - vec2(6., d.px(34.)));
            p.rect_filled(preview, 3., s.bg_panel);
            let rel = |x: f32, y: f32| preview.lerp_inside(vec2(x, y));
            let block = |x1, y1, x2, y2, color| {
                p.rect_filled(Rect::from_min_max(rel(x1, y1), rel(x2, y2)), 1., color);
            };
            block(0., 0., 1., 0.15, s.bg_chrome);
            block(0.24, 0.33, 1., 0.91, s.viewport_top);
            block(0.01, 0.4, 0.23, 0.51, s.accent_bg);
            block(0., 0.91, 1., 1., s.bg_chrome);
            for i in 0..5 {
                let x = 0.04 + 0.073 * i as f32;
                block(
                    x,
                    0.19,
                    x + 0.032,
                    0.28,
                    if i == 0 { s.accent } else { s.text_muted },
                );
                let y = 0.44 + 0.09 * i as f32;
                block(0.06, y, 0.18, y + 0.022, s.text_secondary);
            }
            let a = rel(0.62, 0.425);
            let b = rel(0.52, 0.53);
            let c = rel(0.62, 0.64);
            let e = rel(0.72, 0.53);
            let dz = vec2(0., preview.height() * 0.185);
            for (face, color) in [
                (vec![a, b, c, e], Color32::from_rgb(158, 203, 245)),
                (vec![b, c, c + dz, b + dz], Color32::from_rgb(66, 131, 192)),
                (vec![c, e, e + dz, c + dz], Color32::from_rgb(95, 164, 224)),
            ] {
                p.add(egui::Shape::convex_polygon(
                    face,
                    color,
                    Stroke::new(1., s.bg_panel),
                ));
            }
            p.rect_stroke(preview, 3., Stroke::new(1., s.border), StrokeKind::Inside);
            p.rect_stroke(
                r,
                6.,
                Stroke::new(
                    if active { 2. } else { 1. },
                    if active { t.accent } else { t.border },
                ),
                StrokeKind::Inside,
            );
            let at = pos2(r.left() + d.px(12.), r.bottom() - d.px(18.));
            p.text(
                at,
                Align2::LEFT_CENTER,
                icon,
                FontId::proportional(d.px(17.)),
                t.text_secondary,
            );
            p.text(
                at + vec2(d.px(24.), 0.),
                Align2::LEFT_CENTER,
                name,
                Font::strong(d),
                t.text_primary,
            );
            if active {
                p.text(
                    pos2(r.right() - d.px(11.), at.y),
                    Align2::RIGHT_CENTER,
                    ph::CHECK_CIRCLE,
                    FontId::proportional(d.px(17.)),
                    t.accent,
                );
            }
        }
    });
}

fn selection_preview(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    style: SelectionAppearance,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), d.px(133.)), Sense::hover());
    let p = ui.painter();
    use engineering_selection as engineering;
    let classic = style.style == SelectionStyle::Classic;
    let engineering = style.style == SelectionStyle::Engineering;
    let swatch = Tokens::selection_swatch;
    let original = style.style == SelectionStyle::OutlineOnly;
    let core = if engineering {
        swatch(engineering::OUTLINE)
    } else if classic {
        Color32::from_rgb(255, 69, 0)
    } else {
        Color32::from_rgb(0, 127, 255)
    };
    let w = style.weight.points() * d.scale();
    p.rect_filled(rect, 6., t.viewport_top);
    let fills = if engineering {
        [swatch(engineering::PRIMARY), swatch(engineering::SECONDARY)]
    } else if classic {
        [swatch(0xffff4f), swatch(0xffffff)]
    } else if original {
        [
            Color32::from_rgb(139, 160, 177),
            Color32::from_rgb(139, 160, 177),
        ]
    } else {
        [
            Color32::from_rgb(110, 170, 235),
            Color32::from_rgb(76, 127, 203),
        ]
    };
    for (i, label) in ["主选中", "追加选择", "悬停预选"].iter().enumerate() {
        let x = rect.left() + rect.width() * (i as f32 + 0.5) / 3.;
        let y = rect.top() + d.px(49.);
        let length = (rect.width() / 10.).min(d.px(55.));
        let f = |a: f32, b: f32| pos2(x + a * length, y + b * d.px(22.));
        let path = [
            f(-0.94, 0.58),
            f(-0.42, 0.02),
            f(-0.15, -0.65),
            f(0.14, -0.65),
            f(0.93, 0.28),
        ];
        let line = |path: &[egui::Pos2], width, color| {
            p.add(egui::Shape::line(path.to_vec(), Stroke::new(width, color)));
        };
        let radius = d.px(9.);
        if i < 2 {
            if !classic {
                line(
                    &path,
                    2. * radius + 3.5 * w,
                    swatch(if engineering { engineering::RIM } else { engineering::BLUE_RIM }),
                );
            }
            line(&path, 2. * radius + 2. * w, core);
        }
        let color = if i < 2 {
            fills[i]
        } else {
            swatch(engineering::HOVER)
        };
        line(&path, 2. * radius, color.gamma_multiply(0.74));
        line(&path.map(|v| v - vec2(0., 1.5)), 1.6 * radius, color);
        line(
            &path.map(|v| v - vec2(0., 4.)),
            d.px(2.),
            Color32::from_white_alpha(112),
        );
        if i == 1 {
            let cover =
                Rect::from_center_size(pos2(x + length * 0.25, y), vec2(length * 0.63, d.px(74.)));
            p.rect_filled(cover, 3., t.text_secondary.gamma_multiply(0.85));
            let alpha = match style.hidden_edges {
                HiddenEdges::Hidden => 0.,
                HiddenEdges::Faded => 0.45,
                HiddenEdges::Full => 1.,
            };
            if alpha > 0. {
                let ink = core.gamma_multiply(alpha);
                let weight = if alpha < 1. { (w * 0.7).max(1.) } else { w };
                // 被挡住的直线管段在遮挡块中只显示边界。
                let clipped = p.with_clip_rect(cover.intersect(p.clip_rect()));
                let offset = vec2(-(path[4].y - path[3].y), path[4].x - path[3].x).normalized()
                    * (radius + weight * 0.5);
                for delta in [offset, -offset] {
                    clipped
                        .line_segment([path[3] + delta, path[4] + delta], Stroke::new(weight, ink));
                }
            }
        }
        p.text(
            pos2(x, rect.bottom() - d.px(23.)),
            Align2::CENTER_CENTER,
            *label,
            Font::body(d),
            t.text_primary,
        );
    }
    p.rect_stroke(rect, 6., Stroke::new(1., t.border), StrokeKind::Inside);
}

pub(super) fn tree_source_widget(
    ui: &mut Ui,
    d: Density,
    draft: &mut Settings,
    locked: bool,
) -> egui::Response {
    let store = draft.read_face == ReadFaceKind::Store;
    ui.add_enabled_ui(!store && !locked, |ui| {
        let label = if store {
            "数据库查询接口（库供数）"
        } else {
            draft.tree_source.label()
        };
        ComboBox::from_id_salt("plant-tree-source")
            .selected_text(label)
            .width(d.px(200.))
            .show_ui(ui, |ui| {
                for kind in TreeSourceKind::ALL {
                    ui.selectable_value(&mut draft.tree_source, kind, kind.label());
                }
            })
            .response
    })
    .inner
}

fn field_ui(ui: &mut Ui, t: &Tokens, d: Density, field: Field, state: &mut State) {
    use Field as F;
    let lock = state.post_effects_lock.as_deref();
    let draft = &mut state.draft;
    let effect_enabled = POST_EFFECTS_AVAILABLE && lock.is_none();
    let local = !cfg!(target_arch = "wasm32");
    let mut note = None;
    let detail = match field {
        F::Shortcuts => return shortcuts::editor(ui, t, d, state),
        F::Theme => "工具栏与面板切换主题。选择跟随主题时，视口背景也会切换。",
        F::Density => "调整文字、按钮和列表行高。",
        F::Background => "工程灰上深下浅，出厂灰较亮。也可跟随主题。",
        F::Selection => "工程紫用于主选中。仅描边保留原色。",
        F::Weight => "宽度随屏幕缩放，同步调整外沿。",
        F::HiddenEdges => "仅影响不透明实体。半透明件、线框和穿透视图保留完整轮廓。",
        F::EditColours => "复制方案，修改元素和高亮颜色，或导入规则。",
        F::Preset => draft.look.preset.description(),
        F::Colour => "默认按类型着色。直管和弯头为绿色，管夹与支吊架为暖棕色。",
        F::Edges => "根据法线和深度变化绘制构件边线。",
        F::Ambient => "增强管口和接触面的明暗层次。",
        F::Gradient => "工程灰和出厂灰可关闭渐变。跟随主题时使用主题自带的背景。",
        F::AntiAlias => "超采样保留更多细节，FXAA 开销较低。",
        F::MeshLod => "远处优先使用已有粗网格。拾取保留原始精度，缺少副本时继续显示原网格。",
        F::Stats => "在视口中显示绘制数量和帧率。",
        F::SelectionToolbar => "在所选构件旁显示定位、隔离、隐藏等操作。",
        F::FollowSelection => "选中构件后在模型树中展开原路径。筛选、输入或滚动时暂停。",
        F::FullNames => "在模型树中显示包含上级路径的完整名称。",
        F::Generate => "默认仅查询已有模型。开启后可能向服务端提交生成任务。",
        F::MeshDir => {
            if local {
                "留空时使用默认网格目录。"
            } else {
                WEB_MESH_DIR_HINT
            }
        }
        F::ModelUrl => "模型预览与更新入口。更改后重新连接并装载项目。",
        F::DataUrl => "用于提资和房间查询。",
        F::ReadFace => "切换后重新加载模型树、属性和三维实例。",
        F::TreeSource => "选择直接读取 E3D 项目，或使用数据库查询接口。",
    };
    let wide = matches!(field, F::Theme | F::MeshDir | F::ModelUrl | F::DataUrl);
    let stacked = wide || ui.available_width() < d.px(510.);
    let heading = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = d.px(3.);
        ui.label(
            RichText::new(field.label())
                .font(Font::strong(d))
                .color(t.text_primary),
        );
        ui.label(
            RichText::new(detail)
                .font(Font::body(d))
                .color(t.text_secondary),
        );
    };
    let controls = |ui: &mut Ui| {
        let look = &mut draft.look;
        match field {
            F::EditColours => {if ui.button("打开模型配色").clicked(){state.page=Page::Colours;state.query.clear();}},
            F::Shortcuts => unreachable!(),
            F::Theme => theme_preview(ui, t, d, &mut draft.theme),
            F::Density => {
                widgets::segmented(
                    ui,
                    t,
                    d,
                    &mut draft.density,
                    &[
                        (Density::Compact, "紧凑"),
                        (Density::Standard, "标准"),
                        (Density::Relaxed, "宽松"),
                    ],
                );
            }
            F::Background => {
                widgets::segmented(
                    ui,
                    t,
                    d,
                    &mut draft.viewport_background,
                    &[
                        (ViewportBackground::EngineeringGrey, "工程灰"),
                        (ViewportBackground::E3dGrey, "出厂灰"),
                        (ViewportBackground::Theme, "跟随主题"),
                    ],
                );
            }
            F::Selection => {
                widgets::segmented(
                    ui,
                    t,
                    d,
                    &mut draft.selection_appearance.style,
                    &[
                        (SelectionStyle::Engineering, "工程紫"),
                        (SelectionStyle::Blue, "蓝色双层"),
                        (SelectionStyle::OutlineOnly, "仅描边"),
                        (SelectionStyle::Classic, "经典"),
                    ],
                );
            }
            F::Weight => {
                widgets::segmented(
                    ui,
                    t,
                    d,
                    &mut draft.selection_appearance.weight,
                    &[
                        (OutlineWeight::Fine, "细"),
                        (OutlineWeight::Regular, "标准"),
                        (OutlineWeight::Bold, "粗"),
                    ],
                );
            }
            F::HiddenEdges => {
                widgets::segmented(
                    ui,
                    t,
                    d,
                    &mut draft.selection_appearance.hidden_edges,
                    &[
                        (HiddenEdges::Hidden, "隐藏"),
                        (HiddenEdges::Faded, "淡显"),
                        (HiddenEdges::Full, "完整"),
                    ],
                );
            }
            F::Preset => {
                let mut preset = look.preset;
                if widgets::segmented(
                    ui,
                    t,
                    d,
                    &mut preset,
                    &[
                        (LookPreset::E3d31Factory, LookPreset::E3d31Factory.label()),
                        (LookPreset::SglMachine, LookPreset::SglMachine.label()),
                    ],
                ) {
                    look.apply_preset(preset);
                }
            }
            F::Colour => {
                ui.add_enabled_ui(!state.scheme_lock, |ui| {
                    let label=draft.profiles.selected(look.colour_scheme).map(|p|p.name.as_str())
                        .unwrap_or_else(||crate::colours::scheme_name(look.colour_scheme));
                    egui::ComboBox::from_id_salt("palette-scheme").selected_text(label.to_owned()).show_ui(ui, |ui|{
                        for (scheme, _) in crate::colours::SCHEMES {
                            if ui.selectable_label(draft.profiles.active.is_none() && look.colour_scheme == scheme, crate::colours::scheme_name(scheme)).clicked(){
                                look.colour_scheme=scheme;draft.profiles.active=None;state.editor=Default::default();state.follow_site=false;state.palette_requested=true;
                            }
                        }
                    });
                });
            }
            F::Edges | F::Ambient | F::Gradient => {
                let on = match field {
                    F::Edges => &mut look.hlr,
                    F::Ambient => &mut look.ao,
                    _ => &mut look.gradient,
                };
                let enabled = if field == F::Gradient {
                    draft.viewport_background != ViewportBackground::Theme
                } else {
                    effect_enabled
                };
                let response = ui.add_enabled(enabled, widgets::toggle(t, d, on));
                if !enabled {
                    response.on_disabled_hover_text(if field == F::Gradient {
                        "背景跟随主题时，不能单独调整渐变"
                    } else {
                        lock.unwrap_or(PENDING_HINT)
                    });
                }
            }
            F::AntiAlias => {
                let response = ui
                    .add_enabled_ui(ANTI_ALIAS_AVAILABLE && lock.is_none(), |ui| {
                        widgets::segmented(
                            ui,
                            t,
                            d,
                            &mut look.aa,
                            &[
                                (AntiAlias::Ssaa2x2, "2×2 超采样"),
                                (AntiAlias::Fxaa, "FXAA"),
                                (AntiAlias::Off, "关"),
                            ],
                        );
                    })
                    .response;
                response.on_disabled_hover_text(if lock.is_some() {
                    AA_LOCK_HINT
                } else {
                    PENDING_HINT
                });
            }
            F::MeshLod => {
                ui.add(widgets::toggle(t, d, &mut look.mesh_lod));
            }
            F::Stats => {
                ui.add(widgets::toggle(t, d, &mut draft.viewport_stats));
            }
            F::SelectionToolbar => {
                ui.add(widgets::toggle(t, d, &mut draft.selection_toolbar));
            }
            F::FollowSelection => {
                ui.add(widgets::toggle(t, d, &mut draft.follow_selection));
            }
            F::FullNames => {
                ui.add(widgets::toggle(t, d, &mut draft.tree_full_names));
            }
            F::Generate => {
                ui.add(widgets::toggle(t, d, &mut draft.generate_on_display));
            }
            F::MeshDir => {
                ui.horizontal(|ui| {
                    let browse = widgets::button(t, d, "浏览…");
                    let width = (ui.available_width()
                        - browse.desired_width(ui)
                        - ui.spacing().item_spacing.x)
                        .max(40.);
                    ui.add_enabled(
                        local,
                        TextEdit::singleline(&mut draft.mesh_dir)
                            .desired_width(width - 12.)
                            .font(Font::mono(d))
                            .hint_text(state.mesh_dir_hint.as_str()),
                    )
                    .on_disabled_hover_text(WEB_MESH_DIR_HINT);
                    let button = ui.add_enabled(local, browse);
                    if button.clicked() {
                        state.browse_requested = true;
                    }
                    button.on_disabled_hover_text(WEB_MESH_DIR_HINT);
                });
                if local {
                    note = mesh_dir_notice(t, &state.mesh_dir_status);
                }
            }
            F::ModelUrl | F::DataUrl => {
                let (url, hint) = if field == F::ModelUrl {
                    (&mut draft.model_api_url, DEFAULT_MODEL_API_URL)
                } else {
                    (&mut draft.data_api_url, DEFAULT_DATA_API_URL)
                };
                ui.add(
                    TextEdit::singleline(url)
                        .desired_width((ui.available_width() - 12.).max(50.))
                        .font(Font::mono(d))
                        .hint_text(hint),
                );
            }
            F::ReadFace => {
                let lock = state.read_face_lock.as_deref();
                let combo = ui.add_enabled_ui(lock.is_none(), |ui| {
                    ComboBox::from_id_salt("plant-read-face")
                        .selected_text(draft.read_face.label())
                        .width(d.px(200.))
                        .show_ui(ui, |ui| {
                            for kind in ReadFaceKind::ALL {
                                ui.selectable_value(&mut draft.read_face, kind, kind.label());
                            }
                        })
                        .response
                });
                if let Some(lock) = lock {
                    combo.inner.on_disabled_hover_text(lock);
                    note = Some((lock.to_owned(), t.warn));
                }
            }
            F::TreeSource => {
                let store = draft.read_face == ReadFaceKind::Store;
                let lock = state.tree_source_lock.as_deref();
                let combo = tree_source_widget(ui, d, draft, lock.is_some());
                if store {
                    combo.on_disabled_hover_text("库供数模式固定使用数据库查询接口");
                } else if let Some(lock) = lock {
                    combo.on_disabled_hover_text(lock);
                    note = Some((lock.to_owned(), t.warn));
                }
            }
        }
    };
    ui.add_space(d.px(5.));
    if stacked {
        ui.vertical(heading);
        ui.add_space(d.px(2.));
        ui.scope(controls);
    } else {
        ui.horizontal(|ui| {
            let label_width = (ui.available_width() - d.px(264.)).min(ui.available_width() * 0.55);
            ui.vertical(|ui| {
                ui.set_width(label_width);
                heading(ui);
            });
            ui.with_layout(Layout::right_to_left(Align::Center), controls);
        });
    }
    if let Some((message, color)) = note {
        ui.label(RichText::new(message).font(Font::body(d)).color(color));
    }
    ui.add_space(d.px(5.));
    ui.separator();
}

fn graphics_footer(ui: &mut Ui, t: &Tokens, d: Density, state: &mut State) {
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(!state.scheme_lock, widgets::button(t, d, "采用 E3D 原厂参考外观"))
            .on_hover_text("预览 Design、出厂灰渐变、出厂光照、边线、伪阴影、2×2 超采样和方案状态色。不会覆盖个人副本。")
            .clicked()
        {
            state.use_design_reference();
        }
        if ui.add_enabled(!state.scheme_lock, widgets::button(t, d, "采用默认外观"))
            .on_hover_text("预览 E3D 3.1、按类型配色、工程灰、边线、伪阴影、渐变、2×2 超采样和工程紫选择。确定或应用后保存。")
            .clicked()
        {
            state.use_default_look();
        }
        let look = &mut state.draft.look;
        if ui
            .add_enabled(
                look.is_modified_from_preset(),
                widgets::button(t, d, "恢复预设出厂位"),
            )
            .clicked()
        {
            look.apply_preset(look.preset);
        }
        if cfg!(target_arch = "wasm32") {
            ui.label(
                RichText::new("配色与背景可保存。采用整套外观时同时保存光照和选择样式。地址栏覆盖不落盘。")
                    .font(Font::meta(d))
                    .color(t.text_secondary),
            );
        }
    });
}

pub(super) fn mesh_dir_notice(
    t: &Tokens,
    status: &MeshDirStatus,
) -> Option<(String, egui::Color32)> {
    match status {
        MeshDirStatus::Unknown => None,
        MeshDirStatus::Ok => Some(("已找到网格文件".to_owned(), t.success)),
        MeshDirStatus::NoMeshFiles => Some((
            "这个目录里没有网格文件；网格通常在资产根底下的 meshes 里".to_owned(),
            t.warn,
        )),
        MeshDirStatus::Unreachable(reason) => Some((reason.clone(), t.danger)),
    }
}
