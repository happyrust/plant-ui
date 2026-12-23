//! Temporary side panels use their own ids. Resizing them or opening a narrow
//! drawer never writes to the normal workspace's dock or selection state.
use super::*;
use egui::{Align2, Rect, TextStyle, pos2};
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
    let t = Tokens::of(ui.visuals().dark_mode).workbench();
    ui.spacing_mut().item_spacing = vec2(6., 5.);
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
            .frame(egui::Frame::new().fill(t.bg_panel).inner_margin(10.))
            .show(ui, |ui| pane(ui, s, &mut out, side, false));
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
    if left {
        ui.horizontal(|ui| {
            ui.strong("模型树");
            ui.weak("历史只读");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let close = ui.small_button(ph::X).on_hover_text("收起模型树");
                s.inline.mark("closeTree", close.rect);
                if close.clicked() {
                    toggle(s, narrow, side);
                }
            });
        });
        ui.separator();
        tree(ui, s, out);
        return;
    }
    ui.horizontal(|ui| {
        ui.strong(format!("{}  版本历史", ph::CLOCK_COUNTER_CLOCKWISE));
        ui.weak("只读");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let close = ui
                .small_button(ph::X)
                .on_hover_text("收起版本历史，时间轴仍可使用");
            s.inline.mark("closePanel", close.rect);
            if close.clicked() {
                toggle(s, narrow, side);
            }
            if s.can_back && ui.small_button("返回上级").clicked() {
                out.push(Action::Back);
            }
            if ui.small_button("复制链接").clicked() {
                out.push(Action::Share);
            }
        });
    });
    ui.separator();
    let t = s.timeline.clone();
    if let Some(t) = &t {
        let root = s
            .scene
            .as_ref()
            .and_then(|v| v.b.tree.nodes.get(&t.root))
            .and_then(|n| n.name.as_deref())
            .filter(|n| !n.is_empty())
            .unwrap_or(&s.pos.root);
        ui.add(
            egui::Label::new(RichText::new(format!("{}  {}", t.noun, root)).strong()).truncate(),
        )
        .on_hover_text(&s.pos.root);
        ui.weak(format!(
            "库 {}  ·  {}  ·  UTC",
            t.db,
            if t.scope == Scope::Own {
                "仅自身"
            } else {
                "含所有子节点"
            }
        ));
    }
    let compare = s.scene.as_ref().is_some_and(|v| v.a.is_some()) || s.summary.is_some();
    let count = s
        .scene
        .as_ref()
        .map_or(0, |sc| sc.frame(s.view.side).tree.changes.len());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        let ch = ui.selectable_label(
            s.tab != Tab::Saves,
            if compare {
                "对比详情".to_owned()
            } else {
                format!("本次变化 {count}")
            },
        );
        s.inline.mark("changesTab", ch.rect);
        if ch.clicked() {
            s.tab = if compare { Tab::Model } else { Tab::Changes };
            s.inline.scroll_change = s.view.selected;
        }
        let r = ui.selectable_label(s.tab == Tab::Saves, format!("全部保存 {}", s.saves().len()));
        s.inline.mark("savesTab", r.rect);
        if r.clicked() {
            s.tab = Tab::Saves;
            s.inline.scroll_save = true;
        }
        let follow = ui
            .selectable_label(!s.inline.detached, "跟随时间轴")
            .on_hover_text("自动滚动到已显示的保存或变化项");
        s.inline.mark("follow", follow.rect);
        if follow.clicked() {
            s.inline.detached = !s.inline.detached;
            s.inline.scroll_save = true;
            s.inline.scroll_change = s.view.selected;
        }
    });
    ui.separator();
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
    ui.weak(format!(
        "匹配 {} / {} 次保存 · 筛选不改变播放范围",
        rows.len(),
        s.saves().len()
    ));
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
    let theme = Tokens::of(ui.visuals().dark_mode).workbench();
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
            let painter = ui.painter().with_clip_rect(hit.intersect(ui.clip_rect()));
            painter.text(
                hit.min + vec2(5., 5.),
                Align2::LEFT_TOP,
                format!("#{at}    {}", short_time(row.session_time.as_deref())),
                TextStyle::Body.resolve(ui.style()),
                if selected {
                    theme.accent
                } else {
                    theme.text_primary
                },
            );
            let impact = if row.attribute_only {
                "仅属性"
            } else {
                label(&row.impact)
            };
            painter.text(
                hit.min + vec2(5., 29.),
                Align2::LEFT_TOP,
                format!(
                    "{impact}  ·  {} 项  {}  {}",
                    row.changed_nodes, row.user, row.comment
                ),
                TextStyle::Small.resolve(ui.style()),
                theme.text_secondary,
            );
            r.on_hover_text(format!("{}  {}\n{}", row.user, at, row.comment));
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
    let t = Tokens::of(ui.visuals().dark_mode).workbench();
    let compact = ui.available_height() < 450.;
    egui::Frame::new()
        .fill(t.bg_header)
        .inner_margin(7.)
        .corner_radius(5.)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let stamp = save
                .map(|v| short_time(v.session_time.as_deref()))
                .unwrap_or_default();
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "#{at}   {stamp}   {}",
                        save.map_or("", |v| v.user.as_str())
                    ))
                    .strong(),
                )
                .truncate(),
            );
            if !compact
                && let Some(comment) = save.map(|v| v.comment.trim()).filter(|v| !v.is_empty())
            {
                ui.add(egui::Label::new(comment).truncate())
                    .on_hover_text(comment);
            }
            ui.weak(frame.tree.previous.map_or_else(
                || "无前次保存".to_owned(),
                |n| format!("与库内上一次保存 #{n} 比较"),
            ));
        });
    let list = &frame.tree.changes;
    let filter = ui.add(
        egui::TextEdit::singleline(&mut s.inline.change_filter)
            .desired_width(f32::INFINITY)
            .hint_text("筛选构件、参考号、类型或属性"),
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
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.;
        ui.spacing_mut().button_padding.x = 4.;
        for (i, (key, title)) in FILTERS.iter().enumerate() {
            let count = s.inline.rows[i].len();
            if count == 0 && !key.is_empty() && s.inline.change_kind != *key {
                continue;
            }
            let r = ui.selectable_label(
                s.inline.change_kind == *key,
                RichText::new(format!("{title} {count}")).color(if i == 0 {
                    t.accent
                } else {
                    presentation::color(ui, key)
                }),
            );
            s.inline.mark(format!("kind-{key}"), r.rect);
            if r.clicked() {
                s.inline.change_kind = key.to_string();
                s.inline.scroll_change = s.view.selected;
            }
        }
    });
    let ix = FILTERS
        .iter()
        .position(|(k, _)| *k == s.inline.change_kind)
        .unwrap_or(0);
    let rows = &s.inline.rows[ix];
    s.inline.matched = rows.len();
    let details =
        s.view.selected.is_some() || s.delta.is_some() || s.busy_detail || s.detail_error.is_some();
    let h = ui.available_height();
    let list_height =
        (h - if details {
            (h * 0.46).clamp(100., 245.)
        } else {
            0.
        } - if compact { 0. } else { 27. })
        .max(40.);
    let mut area = ScrollArea::vertical()
        .id_salt(("changes", ix))
        .max_height(list_height)
        .auto_shrink([false, false]);
    let active = s
        .view
        .selected
        .or_else(|| s.delta.as_ref().map(|(id, _)| *id))
        .or_else(|| {
            (!s.loading)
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
            (i as f32 * (42. + ui.spacing().item_spacing.y) - list_height * 0.35).max(0.),
        );
    }
    if rows.is_empty() {
        ui.weak(if list.is_empty() {
            "本次保存没有构件变化记录"
        } else {
            "没有匹配的变化，清空筛选可查看全部。"
        });
    } else {
        let visible = ui.clip_rect();
        let mut marks = Vec::new();
        area.show_rows(ui, 42., rows.len(), |ui, range| {
            for i in range {
                let c = &list[rows[i]];
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::click());
                marks.push((format!("change-{}", c.refno), r));
                let selected = Some(c.refno) == active;
                let painter = ui
                    .painter()
                    .with_clip_rect(visible.intersect(ui.clip_rect()).intersect(r));
                if selected || resp.hovered() {
                    painter.rect_filled(r, 4., if selected { t.accent_bg } else { t.bg_hover });
                }
                let color = presentation::color(ui, &c.kind);
                let badge = Rect::from_min_size(r.min + vec2(3., 9.), vec2(56., 24.));
                painter.rect_filled(badge, 4., color.gamma_multiply(0.12));
                painter.text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    change_label(&c.kind),
                    TextStyle::Small.resolve(ui.style()),
                    color,
                );
                let title = c
                    .name
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .unwrap_or(&c.noun);
                painter.text(
                    r.min + vec2(68., 2.),
                    Align2::LEFT_TOP,
                    format!("{}   {}", title, c.refno),
                    TextStyle::Body.resolve(ui.style()),
                    if selected { t.accent } else { t.text_primary },
                );
                let subtitle = if c.before_owner != c.after_owner {
                    format!(
                        "归属 {} → {}",
                        id_text(c.before_owner),
                        id_text(c.after_owner)
                    )
                } else if !c.attributes.is_empty() {
                    c.attributes.join("、")
                } else {
                    c.noun.clone()
                };
                painter.text(
                    r.min + vec2(68., 24.),
                    Align2::LEFT_TOP,
                    &subtitle,
                    TextStyle::Small.resolve(ui.style()),
                    t.text_secondary,
                );
                painter.hline(r.x_range(), r.bottom() - 1., Stroke::new(1., t.border));
                if resp.clicked() {
                    out.push(Action::Select(s.view.side, c.refno));
                }
                resp.on_hover_text(format!("{}  {}\n{}", c.refno, title, subtitle));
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
        ui.weak("筛选仅影响列表，播放范围保持不变。");
    }
}

fn detail(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>, frame: &Frame) {
    ui.separator();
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
    ui.horizontal(|ui| {
        ui.strong(if c.is_some() {
            "变更明细"
        } else {
            "构件属性"
        });
        ui.label(id.to_string());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let r = ui.small_button(ph::X).on_hover_text("取消选中");
            s.inline.mark("deselect", r.rect);
            if r.clicked() {
                out.push(Action::Deselect);
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        let prev = ui.add_enabled(
            frame.tree.previous.is_some() && !s.loading,
            egui::Button::new("查看变更前"),
        );
        s.inline.mark("previous", prev.rect);
        if prev.clicked() {
            out.push(Action::Previous(id));
        }
        let locate = ui.button("定位构件");
        s.inline.mark("focus", locate.rect);
        if locate.clicked() {
            s.view.controls.focus = Some(id);
        }
        if frame.manifest.root != id {
            let drill = ui.small_button("历史");
            s.inline.mark("drill", drill.rect);
            if drill.clicked() {
                out.push(Action::Drill(id));
            }
        }
    });
    ScrollArea::vertical()
        .max_height((ui.available_height() - 23.).max(40.))
        .id_salt(("history-values", id))
        .show(ui, |ui| {
            if c.is_none() {
                ui.weak("本次保存中此构件未变化。");
            }
            if let Some(c) = c
                && c.before_owner != c.after_owner
                && s.delta.as_ref().is_none_or(|(_, d)| d.owner.is_none())
            {
                ui.label(format!(
                    "归属 {} → {}",
                    id_text(c.before_owner),
                    id_text(c.after_owner)
                ));
            }
            if s.inline.loading_previous {
                ui.weak("正在读取删除前的几何…");
            } else if let Some(err) = &s.inline.ghost_error {
                ui.weak(err);
            } else if s.view.ghost_count > 0 {
                ui.colored_label(
                    Tokens::of(ui.visuals().dark_mode).danger,
                    "红色半透明轮廓为变更前位置",
                );
            }
            if s.busy_detail {
                ui.spinner();
            }
            if let Some(err) = &s.detail_error {
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
            if let Some((item, d)) = &s.delta
                && *item == id
            {
                delta(ui, d);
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
}
