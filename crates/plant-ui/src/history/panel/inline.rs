//! Temporary side panels use their own ids. Resizing them or opening a narrow
//! drawer never writes to the normal workspace's dock or selection state.
use super::visual::*;
use super::*;
use crate::style::theme_tokens::Font;
use egui::{Align2, Rect, pos2};
use egui_phosphor::regular as ph;

pub(super) fn toggle(s: &mut Studio, narrow: bool, side: Side) {
    s.presentation.full = false;
    if narrow {
        s.inline.drawer = (s.inline.drawer != Some(side)).then_some(side);
    } else if side == Side::A {
        s.inline.tree_closed = !s.inline.tree_closed;
    } else {
        s.inline.panel_closed = !s.inline.panel_closed;
    }
}

pub(super) fn show(ui: &mut Ui, s: &mut Studio) -> Vec<Action> {
    let t = visual::theme(ui);
    ui.spacing_mut().item_spacing = vec2(6., 4.);
    ui.visuals_mut().selection.bg_fill = t.accent_bg;
    ui.visuals_mut().selection.stroke.color = t.accent;
    let narrow = ui.available_width() < 1000.;
    let full = s.presentation.full;
    if !narrow || full {
        s.inline.drawer = None;
    }
    s.inline.bounds.clear();
    let mut out = Vec::new();
    presentation::shortcuts(ui, s, &mut out);
    let shell = ui.available_rect_before_wrap();
    s.inline.mark("workspace", shell);
    for side in [Side::A, Side::B] {
        let left = side == Side::A;
        if full
            || narrow
            || (if left {
                s.inline.tree_closed
            } else {
                s.inline.panel_closed
            })
        {
            continue;
        }
        let panel = if left {
            egui::Panel::left("history-model-tree")
                .default_size(254.)
                .size_range(190.0..=(shell.width() * 0.25).clamp(220., 420.))
        } else {
            egui::Panel::right("history-inspector")
                .default_size(372.)
                .size_range(300.0..=(shell.width() * 0.33).clamp(328., 530.))
        };
        panel
            .resizable(true)
            .frame(
                egui::Frame::new()
                    .fill(t.bg_panel)
                    .inner_margin(egui::Margin::symmetric(if left { 8 } else { 14 }, 0)),
            )
            .show(ui, |ui| {
                // Only the divider owns the panel width. A long model name must never resize the viewport.
                let bounds = ui.available_rect_before_wrap();
                ui.allocate_rect(bounds, Sense::hover());
                let mut content = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(bounds)
                        .id_salt(("history-content", side)),
                );
                pane(&mut content, s, &mut out, side, false);
            });
    }
    let center = ui.available_rect_before_wrap();
    let mut sub = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(center)
            .id_salt("history-viewport"),
    );
    sub.set_clip_rect(ui.clip_rect().intersect(center));
    presentation::show(&mut sub, s, &mut out, narrow);
    if let Some(side) = s.inline.drawer {
        let width =
            (if side == Side::A { 286_f32 } else { 380_f32 }).min((center.width() - 10.).max(1.));
        let x = if side == Side::A {
            center.left()
        } else {
            center.right() - width
        };
        let drawer = Rect::from_min_size(
            pos2(x, center.top()),
            vec2(width, (center.height() - 138.).max(1.)),
        );
        let mut sub = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(drawer)
                .id_salt(("history-drawer", side))
                .sense(Sense::click_and_drag()),
        );
        sub.set_clip_rect(drawer.intersect(ui.clip_rect()));
        sub.painter().rect_filled(drawer, 0., t.bg_panel);
        egui::Frame::new()
            .inner_margin(9.)
            .show(&mut sub, |ui| pane(ui, s, &mut out, side, true));
    }
    s.inline.editing = ui.ctx().text_edit_focused();
    out
}

fn pane(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>, side: Side, narrow: bool) {
    let rect = ui.available_rect_before_wrap();
    let left = side == Side::A;
    ui.set_max_width(rect.width());
    s.inline
        .mark(if left { "treePane" } else { "historyPane" }, rect);
    ui.set_clip_rect(ui.clip_rect().intersect(rect));
    let t = theme(ui);
    let d = density(s);
    let title = if left {
        HISTORY_TREE_TITLE
    } else {
        "版本历史"
    };
    let version = s
        .scene
        .as_deref()
        .filter(|_| left)
        .map(|scene| history_tree_version(scene, s.view.side));
    let available = ui.available_width() - if left && s.can_back { 59. } else { 29. };
    let version_width = version.as_ref().map_or(0., |label| {
        ui.painter()
            .layout_no_wrap(label.clone(), Font::meta(d), t.text_secondary)
            .size()
            .x
            .ceil()
            + 2.
    });
    let wrap_version = version.is_some()
        && ui
            .painter()
            .layout_no_wrap(title.to_owned(), Font::title(d), t.text_primary)
            .size()
            .x
            .ceil()
            + version_width
            + 33.
            > available;
    let title_width = if !left {
        80.
    } else if wrap_version || version.is_none() {
        available - 25.
    } else {
        available - version_width - 33.
    };
    let header = row(ui, if wrap_version { 60. } else { 40. });
    let h = if wrap_version { 34. } else { 40. };
    icon(
        ui,
        slot(header, 0., 0., 21., h),
        if left {
            ph::TREE_STRUCTURE
        } else {
            ph::CLOCK_COUNTER_CLOCKWISE
        },
        d,
        if left { t.text_secondary } else { t.accent },
    );
    text(
        ui,
        slot(header, 25., 0., title_width, h),
        Align2::LEFT_CENTER,
        title,
        Font::title(d),
        t.text_primary,
    );
    if let Some(version) = version {
        let (rect, align) = if wrap_version {
            (
                slot(header, 25., 31., header.width() - 25., 23.),
                Align2::LEFT_CENTER,
            )
        } else {
            (
                slot(header, available - version_width, 0., version_width, h),
                Align2::RIGHT_CENTER,
            )
        };
        text(ui, rect, align, version, Font::meta(d), t.text_secondary);
    }
    if !left && header.width() > 240. {
        let chip = slot(header, 105., 8., 62., 24.);
        ui.painter().rect_filled(chip, 4., t.bg_header);
        text(
            ui,
            chip,
            Align2::CENTER_CENTER,
            "只读",
            Font::meta(d),
            t.text_secondary,
        );
    }
    let action_y = (h - 26.) * 0.5;
    let close = tool(
        ui,
        s,
        slot(header, header.width() - 25., action_y, 25., 26.),
        if left { "closeTree" } else { "closePanel" },
        ph::X,
        if left {
            "收起历史模型树"
        } else {
            "收起版本历史"
        },
        false,
    );
    if close {
        toggle(s, narrow, side);
    }
    if !left
        && tool(
            ui,
            s,
            slot(header, header.width() - 55., 7., 26., 26.),
            "share",
            ph::LINK_SIMPLE,
            "复制历史链接",
            false,
        )
    {
        out.push(Action::Share);
    }
    if left
        && s.can_back
        && tool(
            ui,
            s,
            slot(header, header.width() - 55., action_y, 25., 26.),
            "up",
            ph::ARROW_LEFT,
            "返回上级",
            false,
        )
    {
        out.push(Action::Back);
    }
    rule(ui, header, t);
    if left {
        tree(ui, s, out);
        return;
    }
    let compact = ui.available_height() < 530.;
    if let Some(history) = s.timeline.as_ref() {
        let info = row(ui, if compact { 48. } else { 65. });
        let name = s
            .scene
            .as_ref()
            .and_then(|v| v.frame(s.view.side).tree.nodes.get(&history.root))
            .and_then(|n| n.name.as_deref())
            .filter(|n| !n.is_empty())
            .unwrap_or(&s.pos.root);
        let w = info.width();
        text(
            ui,
            slot(info, 0., if compact { 1. } else { 7. }, w - 108., 24.),
            Align2::LEFT_CENTER,
            name,
            Font::title(d),
            t.text_primary,
        );
        let caption = format!(
            "{}  ·  {}",
            history.noun,
            if history.scope == Scope::Own {
                "仅自身"
            } else {
                "含全部子节点"
            }
        );
        text(
            ui,
            slot(info, 0., if compact { 23. } else { 33. }, w - 103., 22.),
            Align2::LEFT_CENTER,
            caption,
            Font::label(d),
            t.text_secondary,
        );
        hit(
            ui,
            slot(info, 0., 0., w - 106., info.height()),
            "history-scope",
        )
        .on_hover_text(format!("库 {}  ·  {}  ·  UTC", history.db, s.pos.root));
        let btn = slot(info, w - 97., (info.height() - 32.) * 0.5, 96., 32.);
        ui.painter()
            .rect_stroke(btn, 5., Stroke::new(1., t.border), egui::StrokeKind::Inside);
        if tool(
            ui,
            s,
            btn,
            "panelRange",
            ph::CALENDAR_BLANK,
            "回放范围",
            s.range_picker.is_some(),
        ) {
            range_picker::toggle(s, out);
        }
    }
    let compare = s.scene.as_ref().is_some_and(|v| v.a.is_some()) || s.summary.is_some();
    let count = s
        .scene
        .as_ref()
        .map_or(0, |sc| sc.frame(s.view.side).tree.changes.len());
    let tabs = row(ui, 36.);
    rule(ui, tabs, t);
    let follow_w = if tabs.width() > 308. { 98. } else { 28. };
    let w = ((tabs.width() - follow_w - 12.) * 0.5).min(115.);
    let ch = section(
        ui,
        slot(tabs, 0., 0., w - 3., 36.),
        s.tab != Tab::Saves,
        if compare {
            "对比详情".into()
        } else {
            format!("本次变化 {count}")
        },
        d,
    );
    s.inline.mark("changesTab", ch.rect);
    if ch.clicked() {
        s.tab = if compare { Tab::Model } else { Tab::Changes };
        s.inline.scroll_change = s.view.selected;
    }
    let saves_tab = section(
        ui,
        slot(tabs, w + 2., 0., w, 36.),
        s.tab == Tab::Saves,
        format!("全部保存 {}", s.saves().len()),
        d,
    );
    s.inline.mark("savesTab", saves_tab.rect);
    if saves_tab.clicked() {
        s.tab = Tab::Saves;
        s.inline.scroll_save = true;
    }
    if tool(
        ui,
        s,
        slot(tabs, tabs.width() - follow_w, 4., follow_w, 28.),
        "follow",
        ph::LINK_SIMPLE,
        "跟随时间轴",
        !s.inline.detached,
    ) {
        s.inline.detached = !s.inline.detached;
        s.inline.scroll_save = true;
        s.inline.scroll_change = s.view.selected;
    }
    ui.add_space(5.);
    if s.tab == Tab::Saves {
        saves(ui, s, out);
    } else if compare {
        if s.busy_detail {
            ui.spinner();
        }
        if let Some(e) = &s.detail_error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        compare_details(ui, s, out);
    } else {
        changes(ui, s, out);
    }
}

fn saves(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    let Some(t) = s.timeline.clone() else {
        ui.weak("正在读取保存记录…");
        return;
    };
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut s.pos.filter)
                .align(egui::Align2::LEFT_CENTER)
                .margin(egui::Margin::symmetric(7, 2))
                .desired_width((ui.available_width() - 130.).max(60.))
                .hint_text("保存号、用户、注释或构件"),
        );
        s.inline.mark("saveFilter", r.rect);
        egui::ComboBox::from_id_salt("versions-kind")
            .width(75.)
            .selected_text(label(&s.pos.kind))
            .show_ui(ui, |ui| {
                for (k, l) in KINDS {
                    ui.selectable_value(&mut s.pos.kind, k.to_owned(), l);
                }
            });
    });
    pins(ui, s, out);
    if !s.pos.replay && s.summary.is_none() && s.scene.is_none() {
        ui.weak("选择 A、B 查看差异摘要，或单击记录浏览该次保存。");
    }
    let rows: Vec<_> = s.matched().iter().map(|v| v.sesno).collect();
    s.inline.matched = rows.len();
    let stats = row(ui, 28.);
    let count = if rows.len() == s.saves().len() {
        "保存记录".to_owned()
    } else {
        format!("匹配 {} / {} 次保存", rows.len(), s.saves().len())
    };
    text(
        ui,
        stats,
        Align2::LEFT_CENTER,
        count,
        Font::strong(density(s)),
        theme(ui).text_primary,
    );
    text(
        ui,
        stats,
        Align2::RIGHT_CENTER,
        "时间顺序 ↑",
        Font::meta(density(s)),
        theme(ui).text_secondary,
    );
    let mut area = ScrollArea::vertical()
        .id_salt("version-saves")
        .auto_shrink([false, false]);
    if std::mem::take(&mut s.inline.scroll_save)
        && !s.inline.detached
        && let Some(i) = s.pos.cursor.and_then(|at| rows.binary_search(&at).ok())
    {
        area = area.vertical_scroll_offset(
            (i as f32 * (54. + ui.spacing().item_spacing.y) - ui.available_height() * 0.42).max(0.),
        );
    }
    let theme = visual::theme(ui);
    let d = density(s);
    area.show_rows(ui, 54., rows.len(), |ui, range| {
        for i in range {
            let at = rows[i];
            let row = &t.saves[t.saves.binary_search_by_key(&at, |v| v.sesno).unwrap()];
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.), Sense::hover());
            let hit = Rect::from_min_max(rect.min, rect.max - vec2(58., 0.));
            let r = ui.interact(hit, ui.scope_id().with(("save", at)), Sense::click());
            s.inline.mark(format!("save-{at}"), hit);
            if r.clicked() {
                out.push(Action::Seek(at));
                if s.inline.drawer.is_some() {
                    s.inline.drawer = None;
                }
            }
            let selected = Some(at) == s.pos.cursor;
            if selected || r.hovered() {
                ui.painter().rect_filled(
                    rect,
                    4.,
                    if selected {
                        theme.accent_bg
                    } else {
                        theme.bg_hover
                    },
                );
            }
            let ink = if selected {
                theme.accent
            } else {
                theme.text_primary
            };
            if selected {
                ui.painter()
                    .rect_filled(slot(rect, 0., 1., 3., 52.), 2., theme.accent);
            }
            let x = hit.left() + 14.;
            ui.painter()
                .vline(x, hit.y_range(), Stroke::new(1., theme.border));
            ui.painter().circle(
                pos2(x, hit.top() + 15.),
                if selected { 4.5 } else { 3.5 },
                if selected {
                    theme.accent
                } else {
                    theme.bg_panel
                },
                Stroke::new(
                    1.5,
                    if selected {
                        theme.accent
                    } else {
                        theme.border_strong
                    },
                ),
            );
            let stamp = short_time(row.session_time.as_deref());
            text(
                ui,
                slot(hit, 26., 3., 60., 22.),
                Align2::LEFT_CENTER,
                format!("#{at}"),
                Font::strong(d),
                ink,
            );
            text(
                ui,
                slot(hit, 84., 3., hit.width() - 86., 22.),
                Align2::LEFT_CENTER,
                stamp.get(..16).unwrap_or(&stamp),
                Font::label(d),
                theme.text_secondary,
            );
            let impact = if row.attribute_only {
                "仅属性"
            } else {
                label(&row.impact)
            };
            let subtitle = if row.comment.is_empty() {
                format!("{impact}  ·  {} 项   {}", row.changed_nodes, row.user)
            } else {
                row.comment.clone()
            };
            text(
                ui,
                slot(hit, 26., 26., hit.width() - 28., 23.),
                Align2::LEFT_CENTER,
                &subtitle,
                Font::label(d),
                theme.text_secondary,
            );
            ui.painter().hline(
                hit.left() + 26.0..=rect.right(),
                rect.bottom(),
                Stroke::new(1., theme.border),
            );
            r.on_hover_text(format!(
                "#{at}  {stamp} UTC   {}\n{impact}  ·  {} 项\n{}",
                row.user, row.changed_nodes, row.comment
            ));
            let mut pins = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_max(hit.right_top(), rect.max))
                    .id_salt(("pin", at))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            pins.spacing_mut().button_padding.x = 4.;
            for side in [Side::A, Side::B] {
                let r = pins.selectable_label(
                    if side == Side::A { s.pos.a } else { s.pos.b } == Some(at),
                    side.label(),
                );
                s.inline.mark(format!("pin{}-{at}", side.label()), r.rect);
                if r.clicked() {
                    out.push(Action::Pin(side, at));
                }
            }
        }
    });
}

// A save may have many changed members, including members with no geometry.
// Build the index once per filter/commit and paint only the visible rows.
fn category(kind: &str) -> usize {
    match kind {
        "added" | "created" | "delivery" => 1,
        "metadata" => 3,
        "deleted" | "tombstone" => 4,
        "entered" | "left" | "reparented" => 5,
        _ => 2,
    }
}
const FILTERS: [(&str, &str); 6] = [
    ("", "全部"),
    ("added", "新增"),
    ("modified", "修改"),
    ("metadata", "属性"),
    ("deleted", "删除"),
    ("reparented", "层级"),
];

fn changes(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    let Some(sc) = s.scene.clone() else {
        if matches!(s.phase(), Phase::Empty | Phase::Reveal) {
            ui.strong("从空场展示初始模型");
            ui.label(format!(
                "已展示 {} / {} 个图元",
                s.view.status.visible, s.view.status.total
            ));
            ui.weak("初始展示完成后计入第一次保存。");
        } else if !s.notice.is_empty() {
            ui.label(&s.notice);
        } else {
            ui.weak("等待历史快照显示…");
        }
        return;
    };
    let frame = sc.frame(s.view.side);
    let at = frame.sesno();
    let save = s.timeline.as_deref().and_then(|t| {
        t.saves
            .binary_search_by_key(&at, |v| v.sesno)
            .ok()
            .map(|i| &t.saves[i])
    });
    let t = visual::theme(ui);
    let d = density(s);
    let compact = ui.available_height() < 410.;
    let list = &frame.tree.changes;
    let info = row(ui, if compact { 51. } else { 90. });
    ui.painter().rect_filled(info, 6., t.bg_header);
    let w = info.width();
    text(
        ui,
        slot(info, 12., 6., 61., 24.),
        Align2::LEFT_CENTER,
        format!("#{at}"),
        Font::title(d),
        t.accent,
    );
    let stamp = save
        .map(|v| short_time(v.session_time.as_deref()))
        .unwrap_or_default();
    text(
        ui,
        slot(info, 70., 6., w - 153., 24.),
        Align2::LEFT_CENTER,
        stamp.get(..16).unwrap_or(&stamp),
        Font::strong(d),
        t.text_primary,
    );
    text(
        ui,
        slot(info, w - 82., 6., 70., 24.),
        Align2::RIGHT_CENTER,
        save.map_or("", |v| v.user.as_str()),
        Font::strong(d),
        t.text_secondary,
    );
    let comment = save.map_or("", |v| v.comment.trim());
    if !compact {
        text(
            ui,
            slot(info, 12., 32., w - 24., 23.),
            Align2::LEFT_CENTER,
            if comment.is_empty() {
                "历史保存"
            } else {
                comment
            },
            Font::strong(d),
            t.text_primary,
        );
    }
    let prev = frame
        .tree
        .previous
        .map_or_else(|| "无前次保存".to_owned(), |n| format!("相比上次保存 #{n}"));
    text(
        ui,
        slot(info, 12., if compact { 26. } else { 59. }, w - 24., 21.),
        Align2::LEFT_CENTER,
        prev,
        Font::label(d),
        t.text_secondary,
    );
    ui.interact(info, ui.scope_id().with("save-info"), Sense::hover())
        .on_hover_text(format!("{stamp} UTC\n{comment}"));
    let filter = ui.add_sized(
        vec2(w, if compact { 22. } else { 26. }),
        egui::TextEdit::singleline(&mut s.inline.change_filter)
            .align(egui::Align2::LEFT_CENTER)
            .margin(egui::Margin::symmetric(7, 2))
            .hint_text("搜索构件、参考号或属性"),
    );
    s.inline.mark("changeFilter", filter.rect);
    let query = s.inline.change_filter.trim().to_lowercase();
    if s.inline
        .index_key
        .as_ref()
        .is_none_or(|(id, q)| *id != sc.id || q != &query)
    {
        let index = &mut s.inline;
        index.index_key = Some((sc.id, query.clone()));
        for rows in &mut index.rows {
            rows.clear();
        }
        let keys: HashSet<Id> = save
            .into_iter()
            .flat_map(|r| &r.change_keys)
            .filter(|c| !query.is_empty() && c.matches("", &query))
            .map(|c| c.refno)
            .collect();
        for (i, c) in list.iter().enumerate() {
            if c.matches("", &query) || keys.contains(&c.refno) {
                index.rows[0].push(i);
                index.rows[category(&c.kind)].push(i);
            }
        }
    }
    let filters = row(ui, if compact { 25. } else { 32. });
    let visible = FILTERS
        .iter()
        .enumerate()
        .filter(|(i, (k, _))| {
            *i == 0 || !s.inline.rows[*i].is_empty() || s.inline.change_kind == *k
        })
        .count();
    let fw = (filters.width() / visible as f32).min(72.);
    let mut fx = 0.;
    for (i, (key, title)) in FILTERS.iter().enumerate() {
        let count = s.inline.rows[i].len();
        if count == 0 && i != 0 && s.inline.change_kind != *key {
            continue;
        }
        let rect = slot(filters, fx, 1., fw - 2., filters.height() - 2.);
        let active = s.inline.change_kind == *key;
        let link = hit(ui, rect, ("kind", key));
        s.inline.mark(format!("kind-{key}"), rect);
        if active || link.hovered() {
            ui.painter()
                .rect_filled(rect, 4., if active { t.accent_bg } else { t.bg_hover });
        }
        text(
            ui,
            rect,
            Align2::CENTER_CENTER,
            format!("{title} {count}"),
            if active {
                Font::strong(d)
            } else {
                Font::label(d)
            },
            if i == 0 {
                t.accent
            } else {
                presentation::color(ui, key)
            },
        );
        if link.clicked() {
            s.inline.change_kind = key.to_string();
            s.inline.scroll_change = s.view.selected;
        }
        fx += fw;
    }
    let heading = row(ui, if compact { 21. } else { 30. });
    ui.painter().rect_filled(heading, 2., t.bg_header);
    let col = (heading.width() * 0.65).floor();
    for (x, width, caption) in [
        (5., 59., "变化"),
        (72., col - 72., "构件 / 位号"),
        (col, heading.width() - col, "变更项"),
    ] {
        text(
            ui,
            slot(heading, x, 0., width, heading.height()),
            Align2::LEFT_CENTER,
            caption,
            Font::meta(d),
            t.text_secondary,
        );
    }
    let ix = FILTERS
        .iter()
        .position(|(k, _)| *k == s.inline.change_kind)
        .unwrap_or(0);
    let rows = &s.inline.rows[ix];
    s.inline.matched = rows.len();
    let details =
        s.view.selected.is_some() || s.delta.is_some() || s.busy_detail || s.detail_error.is_some();
    let h = ui.available_height();
    let row_h = if compact { 36. } else { 46. };
    let detail_h = if details {
        if compact {
            (h * 0.54).clamp(112., 170.)
        } else {
            (h * 0.43).clamp(166., 194.)
        }
    } else {
        0.
    };
    let list_height = (h - detail_h - if compact { 5. } else { 40. }).max(32.);
    let mut area = ScrollArea::vertical()
        .id_salt(("changes", ix))
        .max_height(list_height)
        .auto_shrink([false, false]);
    let active = s
        .view
        .selected
        .or_else(|| s.delta.as_ref().map(|(id, _)| *id))
        .or_else(|| {
            (!s.playback.loading())
                .then(|| {
                    s.view
                        .status
                        .groups
                        .get(s.presentation.group)
                        .map(|g| g.focus)
                })
                .flatten()
        });
    if let Some(id) = s.inline.scroll_change.take()
        && !s.inline.detached
        && let Some(i) = rows.iter().position(|&i| list[i].refno == id)
    {
        area = area.vertical_scroll_offset(
            (i as f32 * (row_h + ui.spacing().item_spacing.y) - list_height * 0.35).max(0.),
        );
    }
    if rows.is_empty() {
        ui.weak(if list.is_empty() {
            "本次保存没有构件变化记录"
        } else {
            "没有匹配的变化，清空筛选可查看全部。"
        });
    } else {
        let mut marks = Vec::new();
        area.show_rows(ui, row_h, rows.len(), |ui, range| {
            for i in range {
                let c = &list[rows[i]];
                let r = row(ui, row_h);
                let selected = Some(c.refno) == active;
                let focus = slot(r, r.width() - 25., 0., 25., row_h);
                let link = hit(
                    ui,
                    slot(r, 0., 0., r.width() - 25., row_h),
                    ("change", c.refno, i),
                );
                marks.push((format!("change-{}", c.refno), link.rect));
                marks.push((format!("locate-{}", c.refno), focus));
                let ink = presentation::color(ui, &c.kind);
                let kind = category(&c.kind);
                let bg = match kind {
                    1 => t.success_bg,
                    5 if c.kind == "entered" => t.success_bg,
                    5 if c.kind == "left" => t.danger_bg,
                    3 => t.accent_bg,
                    4 => t.danger_bg,
                    _ => t.warn_bg,
                };
                if selected || link.hovered() {
                    ui.painter().rect_filled(
                        r,
                        3.,
                        if selected { t.accent_bg } else { t.bg_hover },
                    );
                }
                if selected {
                    ui.painter()
                        .rect_filled(slot(r, 0., 0., 3., row_h), 2., t.accent);
                }
                let badge = slot(r, 5., (row_h - 24.) * 0.5, 57., 24.);
                ui.painter().rect_filled(badge, 4., bg);
                icon(
                    ui,
                    slot(badge, 2., 0., 17., 24.),
                    match kind {
                        1 => ph::PLUS,
                        3 => ph::LIST,
                        4 => ph::MINUS,
                        5 => ph::GIT_BRANCH,
                        _ => ph::PENCIL_SIMPLE,
                    },
                    d,
                    ink,
                );
                text(
                    ui,
                    slot(badge, 20., 0., 36., 24.),
                    Align2::LEFT_CENTER,
                    if kind == 3 {
                        "属性"
                    } else {
                        change_label(&c.kind)
                    },
                    Font::meta_strong(d),
                    ink,
                );
                let name = c
                    .name
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .map_or_else(|| c.refno.to_string(), str::to_owned);
                let second = if c.name.as_deref().is_some_and(|v| !v.is_empty()) {
                    format!("{}  {}", c.noun, c.refno)
                } else {
                    c.noun.clone()
                };
                text(
                    ui,
                    slot(r, 72., 2., col - 79., row_h * 0.51),
                    Align2::LEFT_CENTER,
                    &name,
                    Font::strong(d),
                    if selected { t.accent } else { t.text_primary },
                );
                text(
                    ui,
                    slot(r, 72., row_h * 0.5, col - 79., row_h * 0.46),
                    Align2::LEFT_CENTER,
                    &second,
                    Font::meta(d),
                    t.text_secondary,
                );
                let what = if kind == 4 {
                    "已移除".to_owned()
                } else if kind == 5 {
                    "归属变化".to_owned()
                } else if let Some(attr) = c.attributes.first() {
                    attr.clone()
                } else if let Some((_, delta)) = s.delta.as_ref().filter(|(id, _)| *id == c.refno)
                    && let Some(field) = delta.changes.first()
                {
                    field.name.clone()
                } else {
                    change_label(&c.kind).to_owned()
                };
                text(
                    ui,
                    slot(r, col, 0., r.width() - col - 26., row_h),
                    Align2::LEFT_CENTER,
                    &what,
                    Font::label(d),
                    t.text_secondary,
                );
                let locate = hit(ui, focus, ("row-locate", i)).on_hover_text("定位构件");
                icon(
                    ui,
                    focus,
                    ph::CROSSHAIR_SIMPLE,
                    d,
                    if selected || locate.hovered() {
                        t.accent
                    } else {
                        t.text_muted
                    },
                );
                rule(ui, r, t);
                if link.clicked() || locate.clicked() {
                    out.push(Action::Select(s.view.side, c.refno));
                }
                if locate.clicked() {
                    s.view.controls.focus = Some(c.refno);
                }
                link.on_hover_text(format!("{name} · {second}\n{what}"));
            }
        });
        for (key, rect) in marks {
            s.inline.mark(key, rect);
        }
    }
    if details {
        detail(ui, s, out, frame);
    }
    if !compact {
        let foot = row(ui, 30.);
        icon(ui, slot(foot, 0., 0., 20., 30.), ph::INFO, d, t.text_muted);
        text(
            ui,
            slot(foot, 24., 0., foot.width() - 24., 30.),
            Align2::LEFT_CENTER,
            "仅筛选变化列表，播放范围保持不变",
            Font::meta(d),
            t.text_secondary,
        );
    }
}

fn detail(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>, frame: &Frame) {
    let t = theme(ui);
    let d = density(s);
    let Some(id) = s.view.selected.or_else(|| s.delta.as_ref().map(|p| p.0)) else {
        if let Some(e) = &s.detail_error {
            ui.label(e);
        }
        if s.busy_detail {
            ui.spinner();
        }
        return;
    };
    let c = frame.tree.changes.iter().find(|c| c.refno == id);
    let compact = ui.available_height() < 168.;
    let head = row(ui, if compact { 25. } else { 33. });
    ui.painter()
        .hline(head.x_range(), head.top(), Stroke::new(1., t.border));
    text(
        ui,
        slot(head, 2., 0., 78., head.height()),
        Align2::LEFT_CENTER,
        if c.is_some() {
            "变更明细"
        } else {
            "构件属性"
        },
        Font::strong(d),
        t.text_primary,
    );
    let title = c
        .and_then(|v| v.name.as_deref())
        .filter(|n| !n.is_empty())
        .map_or_else(|| id.to_string(), str::to_owned);
    text(
        ui,
        slot(head, 83., 0., head.width() - 154., head.height()),
        Align2::LEFT_CENTER,
        title,
        Font::strong(d),
        t.accent,
    );
    if tool(
        ui,
        s,
        slot(head, head.width() - 25., 0., 25., head.height()),
        "deselect",
        ph::X,
        "取消选中",
        false,
    ) {
        out.push(Action::Deselect);
    }
    if id != frame.manifest.root
        && tool(
            ui,
            s,
            slot(head, head.width() - 55., 0., 25., head.height()),
            "drill",
            ph::CLOCK_COUNTER_CLOCKWISE,
            "查看构件历史",
            false,
        )
    {
        out.push(Action::Drill(id));
    }
    let available = (ui.available_height() - if compact { 40. } else { 75. }).clamp(39., 107.);
    ScrollArea::vertical()
        .max_height(available)
        .auto_shrink([false, false])
        .id_salt(("history-values", id))
        .show(ui, |ui| {
            if c.is_none() {
                ui.weak("本次保存中此构件未变化。");
            }
            if let Some(message) = s.view.outline.message() {
                ui.weak(message);
            } else if s.view.outline.ready().is_some() && s.view.ghost_count > 0 {
                ui.colored_label(t.danger, "红色半透明轮廓为变更前位置");
            }
            if s.busy_detail {
                ui.spinner();
            }
            if let Some(err) = &s.detail_error {
                ui.colored_label(t.danger, err);
            }
            let changes = s
                .delta
                .as_ref()
                .filter(|(item, _)| *item == id)
                .map(|(_, v)| v);
            if let Some(change) = c
                && change.before_owner != change.after_owner
            {
                pair_values(
                    ui,
                    d,
                    t,
                    "归属",
                    &id_text(change.before_owner),
                    &id_text(change.after_owner),
                );
            }
            if let Some(delta) = changes {
                if delta.complete == Some(false) {
                    ui.label("属性不完整，仅比较可读项");
                }
                if let Some(note) = &delta.attributes_unavailable {
                    ui.weak(note);
                }
                if let Some([before, after]) = delta.owner
                    && c.is_none_or(|v| v.before_owner == v.after_owner)
                {
                    pair_values(ui, d, t, "归属", &before.to_string(), &after.to_string());
                }
                if let Some(m) = &delta.members {
                    for v in &m.added {
                        ui.label(format!("新增成员 {v}"));
                    }
                    for v in &m.removed {
                        ui.label(format!("移除成员 {v}"));
                    }
                    if m.reordered {
                        ui.label("成员顺序改变");
                    }
                }
                for field in &delta.changes {
                    if field.name == "OWNER" && c.is_some_and(|v| v.before_owner != v.after_owner) {
                        continue;
                    }
                    pair_values(
                        ui,
                        d,
                        t,
                        &field.name,
                        field.before.as_deref().unwrap_or("未设置"),
                        field.after.as_deref().unwrap_or("未设置"),
                    );
                }
                if delta.changes.is_empty()
                    && delta.members.is_none()
                    && delta.owner.is_none()
                    && c.is_none_or(|v| v.before_owner == v.after_owner)
                {
                    ui.weak("无标量属性变化");
                }
            }
            if let Some(p) = &s.props
                && p.refno == id
            {
                if !p.exists {
                    ui.weak("当前保存中不存在该节点");
                }
                if p.complete == Some(false) {
                    ui.weak("部分属性尚未解析");
                }
                for a in &p.attributes {
                    ui.label(format!(
                        "{}   {}",
                        a.name,
                        if a.is_unset { "未设置" } else { &a.display }
                    ));
                }
            }
        });
    let buttons = row(ui, 32.);
    let bw = (buttons.width() - 12.) * 0.5;
    let prev = slot(buttons, 0., 0., bw, 32.);
    let focus = slot(buttons, bw + 12., 0., bw, 32.);
    ui.painter().rect_stroke(
        prev,
        5.,
        Stroke::new(1., t.border),
        egui::StrokeKind::Inside,
    );
    if tool(
        ui,
        s,
        prev,
        "previous",
        ph::CLOCK_COUNTER_CLOCKWISE,
        "查看变更前",
        false,
    ) && frame.tree.previous.is_some()
        && !s.playback.loading()
    {
        out.push(Action::Previous(id));
    }
    if tool(
        ui,
        s,
        focus,
        "focus",
        ph::CROSSHAIR_SIMPLE,
        "定位构件",
        true,
    ) {
        s.view.controls.focus = Some(id);
    }
}

fn pair_values(
    ui: &mut Ui,
    d: crate::style::tokens::Density,
    t: Tokens,
    label: &str,
    before: &str,
    after: &str,
) {
    let header = row(ui, 18.);
    text(
        ui,
        header,
        Align2::LEFT_CENTER,
        label,
        Font::meta_strong(d),
        t.text_secondary,
    );
    let values = row(ui, 54.);
    let w = (values.width() - 34.) * 0.5;
    icon(
        ui,
        slot(values, w, 0., 34., 54.),
        ph::ARROW_RIGHT,
        d,
        t.text_muted,
    );
    for (x, key, value, bg, ink) in [
        (0., "变更前", before, t.bg_header, t.text_secondary),
        (w + 34., "变更后", after, t.warn_bg, t.warn),
    ] {
        let r = slot(values, x, 0., w, 54.);
        ui.painter().rect_filled(r, 5., bg);
        text(
            ui,
            slot(r, 10., 4., w - 18., 18.),
            Align2::LEFT_CENTER,
            key,
            Font::meta(d),
            ink,
        );
        text(
            ui,
            slot(r, 10., 22., w - 18., 27.),
            Align2::LEFT_CENTER,
            value,
            Font::title(d),
            ink,
        );
        ui.interact(r, ui.auto_id_with((key, label)), Sense::hover())
            .on_hover_text(format!("{label} · {key}\n{value}"));
    }
}
