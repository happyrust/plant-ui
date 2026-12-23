//! Three-dimensional history in the workbench viewport. Camera input is limited to
//! the scene. The transport, popovers and panels have their own hit regions.
use super::*;
use crate::style::{theme_tokens::Font, tokens::Density};
use egui::{Align2, Rect, TextStyle, pos2};
use egui_phosphor::regular as ph;

pub(super) fn color(ui: &Ui, kind: &str) -> Color32 {
    let t = Tokens::of(ui.visuals().dark_mode).workbench();
    match kind {
        "deleted" | "left" | "tombstone" => t.danger,
        "entered" | "added" | "created" => t.success,
        "metadata" => t.accent,
        _ => t.warn,
    }
}

fn badge(s: &Studio) -> &'static str {
    if s.confirm.is_some() {
        return "等待确认";
    }
    if s.error.is_some() {
        return "读取失败";
    }
    if s.playback.ended() {
        return "播放结束";
    }
    if !s.playback.playing() && s.pos.cursor.is_some() && !s.playback.loading() {
        return "已暂停";
    }
    match s.phase() {
        Phase::Empty => "空场",
        Phase::Reveal => "初始展示",
        Phase::Transition if !s.playback.playing() => "已暂停",
        Phase::Transition => "过渡中",
        _ if s.playback.loading() => "读取中",
        _ if s.playback.playing() => "播放中",
        _ => "只读",
    }
}
fn button(
    ui: &mut Ui,
    s: &mut Studio,
    key: &str,
    icon: &str,
    hint: &str,
    active: bool,
    enabled: bool,
) -> bool {
    let d = s.inline.density.unwrap_or(Density::Standard);
    let t = Tokens::of(ui.visuals().dark_mode).workbench();
    let primary = key == "play";
    let size = if primary { 30. } else { 25. };
    let icon = RichText::new(icon)
        .font(Font::icon(d, if primary { 18. } else { 16. }))
        .color(if primary {
            t.accent_ink
        } else if active {
            t.accent
        } else {
            t.text_primary
        });
    let r = ui
        .add_enabled(
            enabled,
            egui::Button::new(icon)
                .min_size(vec2(size, size))
                .corner_radius(if primary { 15. } else { 4. })
                .fill(if primary {
                    t.accent
                } else if active {
                    t.accent_bg
                } else {
                    Color32::TRANSPARENT
                })
                .stroke(Stroke::NONE),
        )
        .on_hover_text(hint);
    s.inline.mark(key, r.rect);
    r.clicked()
}

fn go(s: &Studio, key: egui::Key) -> Option<Action> {
    let saves = s.saves();
    let idx = s
        .playback
        .target()
        .or(s.pos.cursor)
        .and_then(|at| saves.binary_search_by_key(&at, |v| v.sesno).ok());
    let to = match key {
        egui::Key::Home => 0,
        egui::Key::End => saves.len().checked_sub(1)?,
        egui::Key::ArrowLeft => idx?.checked_sub(1)?,
        egui::Key::ArrowRight => idx.map_or(0, |i| i + 1),
        egui::Key::Space if !saves.is_empty() => {
            return Some(if s.playback.playing() {
                Action::Stop
            } else {
                Action::Play
            });
        }
        _ => return None,
    };
    Some(Action::Seek(saves.get(to)?.sesno))
}

pub(super) fn shortcuts(ui: &mut Ui, s: &mut Studio, actions: &mut Vec<Action>) {
    use egui::Key::*;
    let ctx = ui.ctx();
    if !ui.is_enabled()
        || ctx.text_edit_focused()
        || crate::settings::shortcuts::composing(ctx)
        || egui::Popup::is_any_open(ctx)
        || ui.memory(|m| m.top_modal_layer().is_some())
    {
        return;
    }
    let consume = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
    if consume(Escape) {
        if s.inline.editing {
            return;
        }
        if s.range_picker.take().is_some()
            || std::mem::take(&mut s.inline.more)
            || s.inline.drawer.take().is_some()
        {
            return;
        }
        actions.push(if s.presentation.full {
            Action::ToggleFull
        } else if s.can_return {
            Action::Return
        } else {
            Action::Close
        });
    } else if s.range_picker.is_none()
        && !s.inline.more
        && s.confirm.is_none()
        && !s.scene.as_ref().is_some_and(|v| v.a.is_some())
    {
        for key in [Space, Home, End, ArrowLeft, ArrowRight] {
            if consume(key)
                && let Some(action) = go(s, key)
            {
                actions.push(action);
            }
        }
    }
}

fn scrub(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    let t = Tokens::of(ui.visuals().dark_mode).workbench();
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 35.));
    let resp = ui.interact(
        rect,
        egui::Id::unique("history-scrub-track"),
        Sense::click_and_drag(),
    );
    let r = rect.shrink2(vec2(8., 0.));
    s.inline.mark("track", r);
    let Some(timeline) = &s.timeline else {
        s.inline.scrubbing = false;
        return;
    };
    let saves = timeline.window(s.pos.range);
    let n = saves.len();
    if n == 0 {
        return;
    }
    let y = r.top() + 10.;
    let at = |i| r.left() + r.width() * timeline_position(i, n);
    let current = s
        .pos
        .cursor
        .and_then(|v| saves.binary_search_by_key(&v, |row| row.sesno).ok());
    let painter = ui.painter();
    painter.hline(r.x_range(), y, Stroke::new(2., t.border_strong));
    if let Some(i) = current {
        painter.hline(r.left()..=at(i), y, Stroke::new(2., t.accent));
    }
    let stride = ((n as f32 * 8. / r.width().max(1.)).ceil() as usize).max(1);
    for i in (0..n).step_by(stride).chain([n - 1]) {
        let p = pos2(at(i), y);
        let color = if current.is_some_and(|c| i <= c) {
            t.accent
        } else {
            t.border_strong
        };
        painter.circle(
            p,
            2.8,
            if saves[i].attribute_only {
                t.bg_panel
            } else {
                color
            },
            Stroke::new(1.4, color),
        );
    }
    if let Some(i) = current {
        painter.circle(pos2(at(i), y), 6., t.accent, Stroke::new(2., t.bg_panel));
    }
    if let Some(i) = s
        .playback
        .target()
        .filter(|at| Some(*at) != s.pos.cursor)
        .and_then(|v| saves.binary_search_by_key(&v, |row| row.sesno).ok())
    {
        painter.circle_stroke(pos2(at(i), y), 5., Stroke::new(1.5, t.warn));
    }
    let divisions = ((r.width() / 145.) as usize)
        .clamp(1, 6)
        .min(n.saturating_sub(1));
    let mut last_x = f32::NEG_INFINITY;
    let mut last_day = String::new();
    for step in 0..=divisions {
        let i = step * (n - 1) / divisions.max(1);
        let align = if i == n - 1 {
            Align2::RIGHT_TOP
        } else if i == 0 {
            Align2::LEFT_TOP
        } else {
            Align2::CENTER_TOP
        };
        let stamp = short_time(saves[i].session_time.as_deref());
        if i != n - 1 && (at(i) - last_x < 116. || at(n - 1) - at(i) < 116.) {
            continue;
        }
        let day = stamp.get(0..10).unwrap_or("");
        let title = if day.is_empty() {
            format!("#{}", saves[i].sesno)
        } else if day == last_day {
            stamp.get(11..19).unwrap_or(day).to_owned()
        } else {
            day.to_owned()
        };
        last_day = day.to_owned();
        last_x = at(i);
        painter.text(
            pos2(at(i), y + 8.),
            align,
            title,
            TextStyle::Small.resolve(ui.style()),
            t.text_secondary,
        );
    }
    // Keep capture through redraws. A fast drag may deliver a move and release in
    // the same egui pass, before the next frame's Response has seen a drag.
    let (press, down, latest, origin) = ui.input(|i| {
        let ptr = &i.pointer;
        (
            ptr.button_pressed(egui::PointerButton::Primary),
            ptr.primary_down(),
            ptr.latest_pos(),
            ptr.press_origin(),
        )
    });
    if press {
        s.inline.scrubbing = ui.is_enabled()
            && !egui::Popup::is_any_open(ui.ctx())
            && origin
                .or(latest)
                .is_some_and(|pos| rect.contains(pos) && ui.clip_rect().contains(pos));
    }
    let captured = s.inline.scrubbing;
    let released = resp.drag_stopped() || captured && !down;
    if !down {
        s.inline.scrubbing = false;
    }
    let pointer = if captured || released {
        latest
    } else {
        resp.interact_pointer_pos().or_else(|| resp.hover_pos())
    };
    if let Some(p) = pointer {
        let i = (((p.x - r.left()) / r.width().max(1.)).clamp(0., 1.) * (n - 1) as f32).round()
            as usize;
        let row = &saves[i];
        if captured || resp.clicked() || resp.dragged() || resp.drag_started() || released {
            if s.playback.target().or(s.pos.cursor) != Some(row.sesno)
                || s.playback.loading() && (s.playback.playing() || resp.clicked() || released)
            {
                out.push(Action::Seek(row.sesno));
            } else if s.playback.playing() {
                out.push(Action::Stop);
            }
        }
        resp.on_hover_text(format!(
            "#{}   {} UTC\n{}  {}",
            row.sesno,
            short_time(row.session_time.as_deref()),
            row.user,
            row.comment
        ));
    }
}

fn transport(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>, narrow: bool) {
    use egui::Key::{ArrowLeft, ArrowRight, End, Home, Space};
    let width = ui.available_width();
    let n = s.saves().len();
    let idx = s
        .pos
        .cursor
        .and_then(|v| s.saves().binary_search_by_key(&v, |row| row.sesno).ok())
        .map_or(0, |i| i + 1);
    let info = s.pos.cursor.map_or_else(
        || format!("{}  ·  等待首帧", badge(s)),
        |v| {
            let save = s.saves().get(idx.wrapping_sub(1));
            let time = save
                .map(|r| short_time(r.session_time.as_deref()))
                .unwrap_or_default();
            if width < 510. {
                format!("{}   #{v}", badge(s))
            } else {
                format!(
                    "{}   #{v}    {time} UTC    {}",
                    badge(s),
                    save.map_or("", |r| r.comment.as_str())
                )
            }
        },
    );
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button(ui, s, "close", ph::X, "退出历史回放  Esc", false, true) {
                out.push(Action::Close);
            }
            if button(
                ui,
                s,
                "more",
                ph::DOTS_THREE,
                "回放选项与版本查询",
                s.inline.more,
                true,
            ) {
                s.inline.more = !s.inline.more;
                s.range_picker = None;
                out.push(Action::Stop);
            }
            range_picker::button(ui, s, out);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&info).strong()).truncate())
                    .on_hover_text(info);
            });
        });
    });
    scrub(ui, s, out);
    ui.horizontal(|ui| {
        ui.spacing_mut().button_padding = vec2(3., 2.);
        ui.spacing_mut().item_spacing.x = if width < 430. { 1. } else { 5. };
        for (key, name, icon, hint) in [
            (Home, "first", ph::SKIP_BACK, "首帧  Home"),
            (ArrowLeft, "prev", ph::CARET_LEFT, "上一帧  ←"),
            (
                Space,
                "play",
                if s.playback.playing() {
                    ph::PAUSE
                } else {
                    ph::PLAY
                },
                if s.playback.playing() {
                    "暂停  空格"
                } else {
                    "播放  空格"
                },
            ),
            (ArrowRight, "next", ph::CARET_RIGHT, "下一帧  →"),
            (End, "last", ph::SKIP_FORWARD, "末帧  End"),
        ] {
            let act = go(s, key);
            if button(
                ui,
                s,
                name,
                icon,
                hint,
                false,
                act.is_some() && s.confirm.is_none(),
            ) && let Some(a) = act
            {
                out.push(a);
            }
        }
        ui.strong(format!("{idx}/{n}"));
        let speed = egui::ComboBox::from_id_salt("clock-speed")
            .width(48.)
            .selected_text(SPEED_NAMES[s.pos.speed])
            .show_ui(ui, |ui| {
                for i in [3, 0, 1, 2, 4] {
                    let r = ui.selectable_value(&mut s.pos.speed, i, SPEED_NAMES[i]);
                    s.inline.mark(format!("speed-{i}"), r.rect);
                }
            });
        s.inline.mark("speed", speed.response.rect);
        if width > 365.
            && button(
                ui,
                s,
                "loop",
                ph::REPEAT,
                "循环播放",
                s.presentation.looped,
                true,
            )
        {
            s.presentation.looped = !s.presentation.looped;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if button(
                ui,
                s,
                "panel",
                ph::SIDEBAR_SIMPLE,
                "展开或收起版本历史",
                !narrow && !s.inline.panel_closed,
                true,
            ) {
                super::inline::toggle(s, narrow, Side::B);
            }
            if width > 350.
                && button(
                    ui,
                    s,
                    "records",
                    ph::LIST,
                    "全部保存记录",
                    s.tab == Tab::Saves,
                    true,
                )
            {
                s.tab = Tab::Saves;
                s.inline.scroll_save = true;
                s.inline.panel_closed = false;
                if narrow {
                    s.inline.drawer = Some(Side::B);
                }
            }
            if width > 425.
                && button(
                    ui,
                    s,
                    "highlight",
                    ph::CROSSHAIR_SIMPLE,
                    "高亮本次变化",
                    !s.view.hide_changes,
                    true,
                )
            {
                s.view.hide_changes = !s.view.hide_changes;
            }
            if width > 520.
                && button(
                    ui,
                    s,
                    "full",
                    ph::CORNERS_OUT,
                    "专注播放",
                    s.presentation.full,
                    true,
                )
            {
                out.push(Action::ToggleFull);
            }
            if s.playback.intro() && width > 615. && s.confirm.is_none() {
                let skip = ui.small_button("跳过初始展示");
                s.inline.mark("skip", skip.rect);
                if skip.clicked() {
                    out.push(Action::SkipIntro);
                }
            }
        });
    });
}

fn options(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    ui.horizontal_wrapped(|ui| {
        ui.strong("回放选项");
        if ui.button("收起").clicked() {
            s.inline.more = false;
        }
        if ui.button("复制链接").clicked() {
            out.push(Action::Share);
        }
        if ui.button("从头播放").clicked() {
            out.push(Action::FromStart);
            s.inline.more = false;
        }
        if s.playback.intro() {
            let r = ui.button("跳过初始展示");
            s.inline.mark("skip", r.rect);
            if r.clicked() {
                out.push(Action::SkipIntro);
                s.inline.more = false;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut s.presentation.looped, "循环");
        let mut highlight = !s.view.hide_changes;
        if ui.checkbox(&mut highlight, "高亮变化").changed() {
            s.view.hide_changes = !highlight;
        }
        if ui
            .button(if s.presentation.full {
                "恢复侧栏"
            } else {
                "专注播放"
            })
            .clicked()
        {
            out.push(Action::ToggleFull);
            s.inline.more = false;
        }
        if ui.button("适合窗口").clicked() {
            s.view.controls.fit = true;
            s.inline.more = false;
        }
        if ui
            .button(if s.view.orthographic {
                "切换透视"
            } else {
                "切换正交"
            })
            .clicked()
        {
            s.view.controls.toggle_projection = true;
        }
    });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        let submitted = field(ui, &mut s.input, "节点参考号", 126.);
        if submitted || ui.button("查询").clicked() {
            out.push(Action::Open(s.input.clone(), s.pos.scope, true));
        }
        if let Some(t) = &s.timeline {
            for (scope, name) in [(Scope::Own, "仅自身"), (Scope::Subtree, "含子节点")] {
                if ui.selectable_label(t.scope == scope, name).clicked() && t.scope != scope {
                    out.push(Action::Open(t.root.to_string(), Some(scope), true));
                }
            }
        }
    });
    pins(ui, s, out);
    ui.weak(format!(
        "已显示 {} 帧 · 读取 {} · 复用 {} · 取消 {}",
        s.displayed, s.queries, s.reuse, s.canceled
    ));
    if let Some(t) = &s.timeline {
        for warning in &t.warnings {
            ui.label(warning);
        }
    }
}

fn compare_bar(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>, narrow: bool) {
    ui.horizontal_wrapped(|ui| {
        if s.can_return {
            let back = ui.button("返回回放");
            s.inline.mark("return", back.rect);
            if back.clicked() {
                out.push(Action::Return);
            }
        }
        for side in [Side::A, Side::B] {
            let r = ui.selectable_label(!s.view.split && s.view.side == side, side.label());
            s.inline.mark(side.label(), r.rect);
            if r.clicked() {
                s.view.split = false;
                s.view.side = side;
                s.update_tree();
                if let Some(id) = s.view.selected {
                    out.push(Action::Select(side, id));
                }
            }
        }
        let r = ui.selectable_value(&mut s.view.split, true, "双视口");
        s.inline.mark("split", r.rect);
        ui.checkbox(&mut s.view.diff_only, "只看差异");
        if ui
            .button("刷新环境")
            .on_hover_text("仅对比时使用当前模型作为周边参照")
            .clicked()
        {
            out.push(Action::RefreshEnvironment);
        }
        if button(ui, s, "panel", ph::SIDEBAR_SIMPLE, "版本历史", false, true) {
            super::inline::toggle(s, narrow, Side::B);
        }
        if button(ui, s, "close", ph::X, "退出历史", false, true) {
            out.push(Action::Close);
        }
    });
    ui.horizontal_wrapped(|ui| {
        for d in [Difference::Added, Difference::Modified, Difference::Deleted] {
            ui.colored_label(difference_color(ui, d), format!("● {}", d.text()));
        }
        if !s.view.diff_only {
            ui.weak("周边为打开时的当前模型");
        }
    });
}

fn layer(ui: &mut Ui, rect: Rect, name: &str, draw: impl FnOnce(&mut Ui)) {
    let t = Tokens::of(ui.visuals().dark_mode).workbench();
    let mut sub = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(name)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    sub.set_clip_rect(rect.intersect(ui.clip_rect()));
    sub.painter().rect(
        rect,
        8.,
        t.bg_panel,
        Stroke::new(1., t.border_strong),
        egui::StrokeKind::Inside,
    );
    let mut inner = sub.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.)));
    inner.spacing_mut().item_spacing = vec2(5., 4.);
    draw(&mut inner);
}

pub(super) fn show(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>, narrow: bool) {
    let r = ui.available_rect_before_wrap();
    if r.width() < 8. || r.height() < 8. {
        return;
    }
    s.inline.mark("viewport", r);
    let t = Tokens::of(ui.visuals().dark_mode).workbench();
    let d = s.inline.density.unwrap_or(Density::Standard);
    s.view.dark = t.dark;
    let compare = s.scene.as_ref().is_some_and(|sc| sc.a.is_some());
    let split = compare && s.view.split;
    let pad = if r.width() < 590. { 5. } else { 16. };
    let h = if compare {
        if r.width() < 550. { 118. } else { 84. }
    } else {
        124.
    };
    let bar = Rect::from_min_max(
        pos2(r.left() + pad, (r.bottom() - h - pad).max(r.top())),
        r.right_bottom() - vec2(pad, pad),
    );
    s.inline.mark("transport", bar);
    let pop = s.range_picker.is_some() || s.inline.more;
    let alert = s.confirm.is_some() || s.error.is_some();
    let blocking = pop || alert || s.inline.drawer.is_some() || egui::Popup::is_any_open(ui.ctx());
    let msg = !s.notice.is_empty() || s.playback.loading();
    let tools = Rect::from_min_size(r.right_top() + vec2(-52., 113.), vec2(42., 196.));
    let large = tools.bottom() + 8. < bar.top() && r.width() > 396.;
    let cube = if large {
        Rect::from_min_size(r.right_top() + vec2(-120., 0.), vec2(120., 113.))
    } else {
        Rect::NOTHING
    };
    let title = Rect::from_min_size(
        r.left_top() + vec2(10., 10.),
        vec2(
            (r.width() - if large { 144. } else { 20. }).clamp(
                1.,
                if s.can_back || s.playback.intro() {
                    360.
                } else {
                    280.
                },
            ),
            41.,
        ),
    );
    let ppp = ui.ctx().pixels_per_point();
    let mut pending_pick = None;
    ui.painter().rect_filled(r, 0., t.viewport_top);
    let mut occupied = vec![bar, title, cube];
    if large {
        occupied.push(tools);
    }
    let notice = Rect::from_min_size(title.left_bottom() + vec2(0., 5.), vec2(title.width(), 42.));
    if msg {
        occupied.push(notice);
    }
    for side in [Side::A, Side::B] {
        if !split && side != s.view.side {
            continue;
        }
        let mut rect = r;
        if split {
            if side == Side::A {
                rect.max.x = r.center().x - 1.;
            } else {
                rect.min.x = r.center().x + 1.;
            }
        }
        s.view.controls.size = [(rect.width() * ppp) as u32, (rect.height() * ppp) as u32];
        s.inline
            .mark(if side == Side::A { "viewA" } else { "viewB" }, rect);
        let phase = s.phase();
        let show_texture = (s.scene.is_some() || phase == Phase::Reveal) && phase != Phase::Empty;
        if show_texture && let Some(texture) = s.view.textures[side.index()] {
            egui::Image::new((texture, rect.size())).paint_at(ui, rect);
        }
        let frame = s.scene.as_ref().map(|sc| sc.frame(side));
        if compare && let Some(f) = frame {
            let pos = rect.left_bottom() + vec2(10., -(h + pad + 26.));
            ui.painter()
                .rect_filled(Rect::from_min_size(pos, vec2(105., 22.)), 4., t.bg_panel);
            ui.painter().text(
                pos + vec2(6., 10.),
                Align2::LEFT_CENTER,
                format!("{}   #{}", side.label(), f.sesno()),
                TextStyle::Body.resolve(ui.style()),
                t.text_primary,
            );
        }
        let empty = if !show_texture {
            if phase == Phase::Empty {
                "空场 · 尚未展示初始模型"
            } else if s.playback.loading() {
                "正在准备历史快照…"
            } else if s.error.is_some() {
                "历史读取失败"
            } else {
                "选择保存记录或对比版本"
            }
        } else if let Some(f) = frame
            && f.objects().next().is_none()
            && !s.playback.loading()
        {
            if f.manifest.exists {
                "此时没有可显示的几何"
            } else {
                "此时节点不存在"
            }
        } else {
            ""
        };
        if !empty.is_empty() {
            ui.painter().with_clip_rect(rect).text(
                pos2(rect.center().x, (rect.top() + bar.top()) * 0.5),
                Align2::CENTER_CENTER,
                empty,
                TextStyle::Body.resolve(ui.style()),
                t.text_primary,
            );
        }
        let response = ui.interact(
            rect,
            ui.scope_id().with(("history-view", side)),
            Sense::click_and_drag(),
        );
        let on_overlay = |p| occupied.iter().any(|rect| rect.contains(p));
        let over = ui.input(|i| i.pointer.hover_pos().is_some_and(on_overlay));
        let started = ui.input(|i| i.pointer.press_origin().is_some_and(on_overlay));
        if blocking || started || over {
            continue;
        }
        if response.dragged() {
            let delta = ui.input(|i| i.pointer.delta());
            if !s.inline.pan
                && response.dragged_by(egui::PointerButton::Primary)
                && !ui.input(|i| i.modifiers.shift)
            {
                s.view.controls.drag = [delta.x, delta.y];
            } else {
                s.view.controls.pan = [delta.x, delta.y];
            }
        }
        if response.hovered() {
            s.view.controls.zoom = ui.input(|i| i.smooth_scroll_delta.y);
        }
        if response.clicked()
            && !s.playback.loading()
            && let Some(p) = response.interact_pointer_pos()
        {
            pending_pick = Some((
                side,
                [
                    (p.x - rect.left()) / rect.width(),
                    (p.y - rect.top()) / rect.height(),
                ],
            ));
        }
    }
    if let Some(pick) = pending_pick {
        s.view.controls.pick = Some(pick);
        out.push(Action::Stop);
    }
    if !s.view.hide_changes
        && !s.playback.loading()
        && !compare
        && s.view.selected.is_none()
        && let Some([x, y]) = s.view.status.center
        && let Some(spot) = s.view.status.groups.get(s.presentation.group)
    {
        let point = r.min + vec2(x * r.width(), y * r.height());
        let ink = color(ui, &spot.kind);
        ui.painter()
            .circle(point, 6., ink, Stroke::new(1.5, t.bg_panel));
        ui.painter()
            .circle_stroke(point, 10., Stroke::new(1.5, ink));
    }
    layer(ui, title, "history-title", |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = vec2(3., 1.);
            if button(
                ui,
                s,
                "tree",
                ph::TREE_STRUCTURE,
                "展开或收起历史模型树",
                !narrow && !s.inline.tree_closed,
                true,
            ) {
                super::inline::toggle(s, narrow, Side::A);
            }
            if s.can_back && ui.small_button("上级").clicked() {
                out.push(Action::Back);
            }
            ui.colored_label(t.accent, "历史只读");
            let label = if s.playback.intro() {
                format!(
                    "{}   {}/{} 图元",
                    badge(s),
                    s.view.status.visible,
                    s.view.status.total
                )
            } else {
                format!(
                    "{}   {}",
                    s.pos.root,
                    s.pos.cursor.map(|v| format!("#{v}")).unwrap_or_default()
                )
            };
            ui.add(egui::Label::new(label).truncate());
        });
    });
    if large {
        let mut camera_cmds = Vec::new();
        let cube_rect = crate::workbench::viewcube::show_rotation(
            ui,
            &t,
            d,
            s.view.camera_rot,
            r,
            ui.scope_id().with("history-cube"),
            &mut camera_cmds,
        );
        s.inline.mark("cube", cube_rect);
        if !blocking {
            for cmd in camera_cmds {
                if let Cmd::SnapView { forward, fit, .. } = cmd {
                    let [x, y, z] = forward;
                    s.view.controls.direction = Some([
                        if x.abs() + z.abs() < 1e-5 {
                            0.
                        } else {
                            (-x).atan2(-z)
                        },
                        (-y).asin(),
                    ]);
                    s.view.controls.fit = fit;
                }
            }
        }
        layer(ui, tools, "camera-tools", |ui| {
            ui.spacing_mut().button_padding = vec2(2., 2.);
            if button(
                ui,
                s,
                "locate",
                ph::CROSSHAIR_SIMPLE,
                "定位选中构件",
                false,
                s.view.selected.is_some(),
            ) {
                s.view.controls.focus = s.view.selected;
            }
            if button(
                ui,
                s,
                "pan",
                ph::HAND,
                "平移 · 也可按住 Shift 拖动",
                s.inline.pan,
                true,
            ) {
                s.inline.pan = !s.inline.pan;
            }
            if button(
                ui,
                s,
                "zoomIn",
                ph::MAGNIFYING_GLASS_PLUS,
                "放大",
                false,
                true,
            ) {
                s.view.controls.zoom = 90.;
            }
            if button(
                ui,
                s,
                "zoomOut",
                ph::MAGNIFYING_GLASS_MINUS,
                "缩小",
                false,
                true,
            ) {
                s.view.controls.zoom = -90.;
            }
            if button(ui, s, "fit", ph::CORNERS_OUT, "适合窗口", false, true) {
                s.view.controls.fit = true;
            }
            if button(
                ui,
                s,
                "projection",
                ph::CUBE,
                "正交 / 透视",
                s.view.orthographic,
                true,
            ) {
                s.view.controls.toggle_projection = true;
            }
        });
    }
    if msg && !alert {
        layer(ui, notice, "message", |ui| {
            ui.horizontal(|ui| {
                if s.playback.loading() {
                    ui.spinner();
                    let r = ui.small_button("取消");
                    s.inline.mark("cancel", r.rect);
                    if r.clicked() {
                        out.push(Action::Cancel);
                    }
                }
                let message = if s.playback.loading() {
                    let (a, b) = if s.playback.preparing() {
                        s.view.progress
                    } else {
                        s.read_progress
                    };
                    let at = s
                        .playback
                        .target()
                        .map_or(String::new(), |n| format!(" #{n}"));
                    let units = if b > 0 {
                        format!("  {a}/{b}")
                    } else {
                        String::new()
                    };
                    format!("{}{at}{units}", badge(s))
                } else {
                    s.notice.clone()
                };
                ui.add(egui::Label::new(&message).truncate())
                    .on_hover_text(message);
            });
        });
    }
    layer(ui, bar, "transport", |ui| {
        if compare {
            compare_bar(ui, s, out, narrow);
        } else {
            transport(ui, s, out, narrow);
        }
    });
    if s.range_picker.is_some() || s.inline.more || alert {
        let w = (r.width() - 2. * pad).clamp(1., if alert { 490. } else { 540. });
        let end = if bar.top() - r.top() > 220. {
            bar.top() - 6.
        } else {
            r.bottom() - pad
        };
        let height = if alert {
            114.
        } else if s.range_picker.is_some() {
            if w < 440. { 224. } else { 186. }
        } else {
            258.
        };
        let popup = Rect::from_min_max(
            pos2(r.right() - pad - w, (end - height).max(r.top() + pad)),
            pos2(r.right() - pad, end),
        );
        s.inline.mark("popover", popup);
        layer(ui, popup, "history-options", |ui| {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(count) = s.confirm {
                        ui.strong(format!("将加载 {count} 个历史单元"));
                        ui.label("首次读取大范围模型可能需要较长时间。");
                        ui.horizontal_wrapped(|ui| {
                            let ok = ui.button("全部加载");
                            s.inline.mark("confirm", ok.rect);
                            if ok.clicked() {
                                out.push(Action::Confirm(false));
                            }
                            if s.confirm_pair
                                && count > 20
                                && ui.button("仅加载变化最大的 20 个").clicked()
                            {
                                out.push(Action::Confirm(true));
                            }
                            if ui.button("取消").clicked() {
                                out.push(Action::Cancel);
                            }
                        });
                    } else if let Some(err) = &s.error {
                        ui.horizontal_wrapped(|ui| {
                            let retry = ui.button("重试");
                            s.inline.mark("retry", retry.rect);
                            if retry.clicked() {
                                out.push(Action::Retry);
                            }
                            if ui.button("重新查询").clicked() {
                                out.push(Action::Open(
                                    s.pos.root.clone(),
                                    s.pos.scope,
                                    s.pos.replay,
                                ));
                            }
                        });
                        ui.colored_label(t.danger, err);
                    } else if s.range_picker.is_some() {
                        s.inline.more = false;
                        range_picker::show(ui, s, out);
                    } else {
                        options(ui, s, out);
                    }
                });
        });
    }
}
