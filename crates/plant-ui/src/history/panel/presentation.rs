//! Three-dimensional history in the workbench viewport. Camera input is limited to
//! the scene. The transport, popovers and panels have their own hit regions.
use super::*;
use crate::style::{theme_tokens::Font, tokens::Density};
use egui::{Align2, Rect, TextStyle, pos2};
use egui_phosphor::regular as ph;

pub(super) fn color(ui: &Ui, kind: &str) -> Color32 {
    let t = super::visual::theme(ui);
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
    let t = super::visual::theme(ui);
    let primary = key == "play";
    let size = if primary { 30. } else { 25. };
    let ink = if !enabled {
        t.text_muted
    } else if primary {
        t.accent_ink
    } else if active {
        t.accent
    } else {
        t.text_primary
    };
    let r = ui
        .add_enabled(
            enabled,
            egui::Button::new("")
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
    super::visual::icon_sized(ui, r.rect, icon, d, if primary { 18. } else { 16. }, ink);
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
    let t = super::visual::theme(ui);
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
    painter.hline(r.x_range(), y, Stroke::new(3., t.border));
    if let Some(i) = current {
        painter.hline(r.left()..=at(i), y, Stroke::new(3., t.accent));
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
        painter.circle_filled(pos2(at(i), y), 11., t.accent.linear_multiply(0.16));
        painter.circle(pos2(at(i), y), 6.5, t.accent, Stroke::new(2., t.bg_panel));
    }
    if let Some(i) = s
        .playback
        .target()
        .filter(|at| Some(*at) != s.pos.cursor)
        .and_then(|v| saves.binary_search_by_key(&v, |row| row.sesno).ok())
    {
        painter.circle_stroke(pos2(at(i), y), 5., Stroke::new(1.5, t.warn));
    }
    let divisions = ((r.width() / 126.) as usize)
        .clamp(1, 6)
        .min(n.saturating_sub(1));
    let mut labels = vec![0, n - 1];
    if let Some(i) = current
        && at(i) - at(0) > 62.
        && at(n - 1) - at(i) > 62.
    {
        labels.push(i);
    }
    for step in 1..divisions {
        let i = step * (n - 1) / divisions;
        if labels.iter().all(|j| (at(*j) - at(i)).abs() > 78.) {
            labels.push(i);
        }
    }
    labels.sort_unstable();
    labels.dedup();
    let mut last_day = String::new();
    for i in labels {
        let align = if i == n - 1 {
            Align2::RIGHT_TOP
        } else if i == 0 {
            Align2::LEFT_TOP
        } else {
            Align2::CENTER_TOP
        };
        let stamp = short_time(saves[i].session_time.as_deref());
        let day = stamp.get(..10).unwrap_or("");
        let title = if day.is_empty() {
            format!("#{}", saves[i].sesno)
        } else if day == last_day {
            stamp.get(11..16).unwrap_or(day).to_owned()
        } else {
            day.get(5..).unwrap_or(day).replace('-', "/")
        };
        last_day = day.to_owned();
        painter.text(
            pos2(at(i), y + 12.),
            align,
            title,
            if current == Some(i) {
                Font::meta_strong(super::visual::density(s))
            } else {
                TextStyle::Small.resolve(ui.style())
            },
            if current == Some(i) {
                t.accent
            } else {
                t.text_secondary
            },
        );
    }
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
    use super::visual::*;
    use egui::Key::{ArrowLeft, ArrowRight, End, Home, Space};
    let t = theme(ui);
    let d = density(s);
    let width = ui.available_width();
    let wide = width >= 690. && ui.available_height() >= 124.;
    let n = s.saves().len();
    let idx = s
        .pos
        .cursor
        .and_then(|at| s.saves().binary_search_by_key(&at, |v| v.sesno).ok());
    ui.spacing_mut().item_spacing = vec2(4., 0.);
    let header = row(ui, if wide { 34. } else { 30. });
    let close = slot(header, width - 29., 1., 28., 28.);
    if tool(ui, s, close, "close", ph::X, "退出回放  Esc", false) {
        out.push(Action::Close);
    }
    let more = slot(header, width - 58., 1., 26., 28.);
    if tool(
        ui,
        s,
        more,
        "more",
        ph::DOTS_THREE,
        "回放选项",
        s.inline.more,
    ) {
        s.inline.more = !s.inline.more;
        s.range_picker = None;
        out.push(Action::Stop);
    }
    let span = if width >= 830. {
        226.
    } else if wide {
        196.
    } else {
        91.
    };
    let picker = slot(header, width - span - 65., 1., span, 28.);
    let dates = s.saves().first().zip(s.saves().last()).map(|(a, b)| {
        let first = short_time(a.session_time.as_deref());
        let last = short_time(b.session_time.as_deref());
        if let (Some(a), Some(b)) = (first.get(5..10), last.get(5..10)) {
            format!("{} – {}", a.replace('-', "/"), b.replace('-', "/"))
        } else {
            format!("#{} – #{}", a.sesno, b.sesno)
        }
    });
    let range = hit(ui, picker, "timeline-range").on_hover_text("按日期或保存点选择范围，包含两端");
    s.inline.mark("range", picker);
    ui.painter().rect(
        picker,
        5.,
        if range.hovered() || s.range_picker.is_some() {
            t.accent_bg
        } else {
            t.bg_header
        },
        Stroke::new(1., t.border),
        egui::StrokeKind::Inside,
    );
    icon(
        ui,
        slot(picker, 5., 0., 22., 28.),
        ph::CALENDAR_BLANK,
        d,
        t.text_secondary,
    );
    text(
        ui,
        slot(picker, 28., 0., span - 32., 28.),
        Align2::LEFT_CENTER,
        "时间范围",
        Font::strong(d),
        t.text_secondary,
    );
    if wide {
        text(
            ui,
            slot(picker, 86., 0., span - 109., 28.),
            Align2::CENTER_CENTER,
            dates.as_deref().unwrap_or("全部"),
            Font::strong(d),
            t.text_primary,
        );
        icon(
            ui,
            slot(picker, span - 23., 0., 20., 28.),
            ph::CARET_DOWN,
            d,
            t.text_secondary,
        );
    }
    if range.clicked() {
        range_picker::toggle(s, out);
    }
    let status = slot(
        header,
        1.,
        3.,
        if s.playback.intro() { 96. } else { 76. },
        24.,
    );
    ui.painter().rect_filled(status, 5., t.accent_bg);
    icon_caption(
        ui,
        status,
        ph::CLOCK_COUNTER_CLOCKWISE,
        badge(s),
        d,
        t.accent,
    );
    let mut x = status.width() + 11.;
    if let Some(at) = s.pos.cursor {
        let save = idx.and_then(|i| s.saves().get(i));
        if width >= 556. {
            let stamp = save
                .map(|v| short_time(v.session_time.as_deref()))
                .unwrap_or_default();
            text(
                ui,
                slot(header, x, 0., 144., 30.),
                Align2::LEFT_CENTER,
                stamp.get(..16).unwrap_or(&stamp),
                Font::title(d),
                t.text_primary,
            );
            x += 150.;
            ui.painter().vline(
                header.left() + x,
                header.top() + 7.0..=header.top() + 23.,
                Stroke::new(1., t.border),
            );
            x += 11.;
        }
        text(
            ui,
            slot(
                header,
                x,
                0.,
                (picker.left() - header.left() - x).min(66.),
                30.,
            ),
            Align2::LEFT_CENTER,
            format!("#{at}"),
            Font::title(d),
            t.accent,
        );
        x += 63.;
        let comment = save.map_or("", |s| s.comment.trim());
        text(
            ui,
            slot(header, x, 0., picker.left() - header.left() - x - 6., 30.),
            Align2::LEFT_CENTER,
            comment,
            Font::strong(d),
            t.text_secondary,
        );
    } else {
        text(
            ui,
            slot(header, x, 0., picker.left() - header.left() - x - 6., 30.),
            Align2::LEFT_CENTER,
            "等待首帧",
            Font::strong(d),
            t.text_secondary,
        );
    }
    if wide {
        ui.add_space(5.);
    }
    scrub(ui, s, out);
    if wide {
        ui.add_space(13.);
    } else {
        ui.add_space(2.);
    }
    let controls = row(ui, if wide { 44. } else { 34. });
    ui.painter().hline(
        controls.x_range(),
        controls.top(),
        Stroke::new(1., t.border),
    );
    let height = controls.height();
    let mut x = 0.;
    for (key, name, glyph, hint) in [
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
        let primary = key == Space;
        let size = match (wide, primary) {
            (true, true) => 36.,
            (true, false) => 29.,
            (false, true) => 30.,
            _ => 23.,
        };
        let r = slot(controls, x, (height - size) * 0.5, size, size);
        let action = go(s, key).filter(|_| s.confirm.is_none());
        let response = hit(ui, r, name).on_hover_text(hint);
        s.inline.mark(name, r);
        if primary {
            ui.painter().circle_filled(
                r.center(),
                size * 0.5,
                if action.is_none() {
                    t.border_strong
                } else if response.hovered() {
                    t.accent_strong
                } else {
                    t.accent
                },
            );
        } else if response.hovered() && action.is_some() {
            ui.painter().rect_filled(r, 5., t.bg_hover);
        }
        let ink = if primary {
            t.accent_ink
        } else if action.is_some() {
            t.text_primary
        } else {
            t.text_muted
        };
        icon_sized(ui, r, glyph, d, if primary { 20. } else { 17. }, ink);
        if response.clicked()
            && let Some(action) = action
        {
            out.push(action);
        }
        x += size + if wide { 8. } else { 1. };
    }
    let counter = if wide {
        if n > 99 { 120. } else { 94. }
    } else if n > 99 {
        68.
    } else {
        48.
    };
    if wide {
        ui.painter().vline(
            controls.left() + x,
            controls.top() + 11.0..=controls.bottom() - 11.,
            Stroke::new(1., t.border),
        );
        x += 8.;
    }
    let ordinal = idx.map_or(0, |v| v + 1);
    text(
        ui,
        slot(controls, x, 0., counter, height),
        Align2::CENTER_CENTER,
        if wide {
            format!("{ordinal} / {n}  帧")
        } else {
            format!("{ordinal}/{n}")
        },
        if wide {
            Font::title(d)
        } else {
            Font::strong(d)
        },
        t.text_primary,
    );
    x += counter + if wide { 14. } else { 2. };
    let speed_w = if wide { 66. } else { 47. };
    let mut speed_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(slot(controls, x, (height - 30.) * 0.5, speed_w, 30.))
            .layout(Layout::left_to_right(Align::Center)),
    );
    speed_ui.spacing_mut().button_padding = vec2(4., 5.);
    speed_ui.visuals_mut().widgets.inactive.weak_bg_fill = t.bg_header;
    let speed = egui::ComboBox::from_id_salt("clock-speed")
        .width(speed_w)
        .selected_text(SPEED_NAMES[s.pos.speed])
        .show_ui(&mut speed_ui, |ui| {
            for i in [3, 0, 1, 2, 4] {
                let r = ui.selectable_value(&mut s.pos.speed, i, SPEED_NAMES[i]);
                s.inline.mark(format!("speed-{i}"), r.rect);
            }
        });
    s.inline.mark("speed", speed.response.rect);
    x += speed_w + 5.;
    if width - x > 90. {
        if tool(
            ui,
            s,
            slot(controls, x, (height - 28.) * 0.5, 28., 28.),
            "loop",
            ph::REPEAT,
            "循环播放",
            s.presentation.looped,
        ) {
            s.presentation.looped = !s.presentation.looped;
        }
        x += 31.;
    }
    let mut end = width;
    for (key, glyph, title, active) in [
        (
            "panel",
            ph::SIDEBAR_SIMPLE,
            if narrow || s.inline.panel_closed || s.presentation.full {
                "展开面板"
            } else {
                "收起面板"
            },
            false,
        ),
        ("records", ph::LIST, "保存记录", s.tab == Tab::Saves),
        (
            "highlight",
            ph::CROSSHAIR_SIMPLE,
            "高亮变化",
            !s.view.hide_changes,
        ),
        ("full", ph::CORNERS_OUT, "专注播放", s.presentation.full),
    ] {
        let span = if wide && key != "full" && width - x > 315. {
            94.
        } else {
            28.
        };
        if end - span < x {
            continue;
        }
        end -= span;
        if tool(
            ui,
            s,
            slot(controls, end, (height - 30.) * 0.5, span, 30.),
            key,
            glyph,
            title,
            active,
        ) {
            match key {
                "panel" => super::inline::toggle(s, narrow, Side::B),
                "records" => {
                    s.tab = Tab::Saves;
                    s.inline.scroll_save = true;
                    s.presentation.full = false;
                    s.inline.panel_closed = false;
                    if narrow {
                        s.inline.drawer = Some(Side::B);
                    }
                }
                "highlight" => s.view.hide_changes = !s.view.hide_changes,
                _ => out.push(Action::ToggleFull),
            }
        }
        end -= 5.;
    }
    if s.playback.intro() && s.confirm.is_none() && end - x > 86. {
        let skip = slot(
            controls,
            x + 3.,
            (height - 28.) * 0.5,
            (end - x - 3.).min(106.),
            28.,
        );
        if tool(ui, s, skip, "skip", ph::SKIP_FORWARD, "跳过开场", false) {
            out.push(Action::SkipIntro);
        }
    }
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
                if let Some(id) = s.view.selected {
                    out.push(Action::Select(side, id));
                } else if s.view.side != side {
                    s.select_side(side);
                    out.push(Action::Deselect);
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
    let t = super::visual::theme(ui);
    let mut sub = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(name)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    sub.set_clip_rect(rect.intersect(ui.clip_rect()));
    super::visual::card(&sub, rect, t, if name == "transport" { 10 } else { 6 });
    let inset = match name {
        "transport" if rect.width() >= 720. => vec2(16., 9.),
        "history-title" => vec2(6., 3.),
        "camera-tools" => vec2(8., 7.),
        _ => vec2(8., 8.),
    };
    let mut inner = sub.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(inset)));
    inner.spacing_mut().item_spacing = vec2(5., 4.);
    draw(&mut inner);
}

fn backdrop(ui: &Ui, r: Rect, s: &Studio, t: Tokens, bar: Rect) {
    let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(r));
    p.rect_filled(r, 0., t.viewport_top);
    let [right, up, _] = s.view.camera_rot;
    let project = |v: [f32; 3]| {
        let dot = |a: [f32; 3]| a[0] * v[0] + a[1] * v[1] + a[2] * v[2];
        vec2(dot(right), -dot(up))
    };
    let a = project([1., 0., 0.]);
    let b = project([0., 0., -1.]);
    let z = project([0., 1., 0.]);
    let (a, b, z) = if a.length_sq() + b.length_sq() < 0.001 {
        (vec2(0.82, 0.35), vec2(0.58, -0.5), vec2(0., -0.8))
    } else {
        (a, b, z)
    };
    let (u, v) = if (a.x * b.y - a.y * b.x).abs() < 0.15 {
        (if a.length_sq() > b.length_sq() { a } else { b }, z)
    } else {
        (a, b)
    };
    let center = r.center();
    let extent = r.width() + r.height();
    let pitch = 48.;
    for (dir, shift) in [(u, v), (v, u)] {
        let step =
            (pitch * (dir.x * shift.y - dir.y * shift.x).abs() / dir.length().max(0.01)).max(7.);
        let n = (extent / step * 0.55).ceil() as i32;
        for i in -n..=n {
            let origin = center + shift * (i as f32 * pitch);
            let delta = dir.normalized() * extent;
            p.line_segment(
                [origin - delta, origin + delta],
                Stroke::new(
                    1.,
                    t.viewport_grid
                        .gamma_multiply(if i % 5 == 0 { 0.55 } else { 0.34 }),
                ),
            );
        }
    }
    if r.width() > 490. && bar.top() - r.top() > 250. {
        let axis = pos2(r.left() + 60., bar.top() - 36.);
        for (dir, name, ink) in [(a, "X", t.danger), (b, "Y", t.success), (z, "Z", t.accent)] {
            let end = axis + dir * 39.;
            p.line_segment([axis, end], Stroke::new(1.8, ink));
            p.text(
                end + dir * 10.,
                Align2::CENTER_CENTER,
                name,
                Font::meta_strong(super::visual::density(s)),
                ink,
            );
        }
    }
}

fn annotation(ui: &Ui, s: &Studio, r: Rect, bar: Rect, t: Tokens) {
    use super::visual::*;
    let Some(id) = s.view.selected else {
        return;
    };
    let Some([x, y]) = s.view.selected_uv else {
        return;
    };
    let Some(sc) = &s.scene else {
        return;
    };
    let Some(change) = sc.b.tree.changes.iter().find(|c| c.refno == id) else {
        return;
    };
    let point = r.min + vec2(x * r.width(), y * r.height());
    if point.y < r.top() + 76. || point.y > bar.top() - 10. || r.width() < 450. {
        return;
    }
    let ink = color(ui, &change.kind);
    let d = density(s);
    let p = ui.painter();
    let left = if point.x + 242. < r.right() - 58. {
        point.x + 42.
    } else {
        point.x - 225.
    };
    let top = if point.y - 122. > r.top() + 52. {
        point.y - 121.
    } else {
        (point.y + 37.).min(bar.top() - 68.)
    };
    let label = Rect::from_min_size(pos2(left, top), vec2(184., 61.));
    let corner = if point.x < left {
        label.left_center()
    } else {
        label.right_center()
    };
    p.line_segment([point, corner], Stroke::new(1.3, ink));
    p.circle_stroke(point, 10., Stroke::new(1.4, ink));
    p.circle(point, 5., ink, Stroke::new(1.8, t.bg_panel));
    card(ui, label, t, 6);
    p.rect_filled(slot(label, 0., 4., 3., 53.), 2., ink);
    let name = change
        .name
        .as_deref()
        .filter(|n| !n.is_empty())
        .map_or_else(|| id.to_string(), str::to_string);
    text(
        ui,
        slot(label, 11., 5., 115., 23.),
        Align2::LEFT_CENTER,
        name,
        Font::strong(d),
        t.text_primary,
    );
    text(
        ui,
        slot(label, 123., 5., 52., 23.),
        Align2::RIGHT_CENTER,
        change_label(&change.kind),
        Font::meta_strong(d),
        ink,
    );
    let desc = if s.view.ghost_count > 0 {
        "变更前位置".to_owned()
    } else if let Some((_, delta)) = s.delta.as_ref().filter(|(item, _)| *item == id)
        && let Some(field) = delta.changes.first()
    {
        format!(
            "{}  {}",
            field.name,
            field.after.as_deref().unwrap_or("未设置")
        )
    } else {
        format!("{}  ·  #{}", change.noun, sc.b.sesno())
    };
    text(
        ui,
        slot(label, 11., 30., 162., 24.),
        Align2::LEFT_CENTER,
        desc,
        Font::label(d),
        t.text_secondary,
    );
}

struct Divider {
    hit: Rect,
    highlighted: bool,
}

impl Divider {
    fn interact(
        ui: &mut Ui,
        s: &mut Studio,
        r: Rect,
        bar: Rect,
        occupied: &[Rect],
        blocked: bool,
    ) -> Self {
        let limit = (128. / r.width()).clamp(0.1, 0.35);
        let mut fraction = s
            .inline
            .split_fraction
            .unwrap_or(0.5)
            .clamp(limit, 1. - limit);
        let band = |fraction: f32| {
            let x = r.left() + fraction * r.width();
            Rect::from_min_max(
                pos2(x - 11., r.top()),
                pos2(x + 11., bar.top().max(r.top())),
            )
        };
        let mut hit = band(fraction);
        let mut highlighted = false;
        if blocked {
            s.inline.divider_grab = None;
        } else {
            let response = ui.interact(
                hit,
                ui.scope_id().with("history-divider"),
                Sense::click_and_drag(),
            );
            let available = |p| hit.contains(p) && !occupied.iter().any(|o| o.contains(p));
            let (origin, pos, pressed, down, released) = ui.input(|i| {
                let p = &i.pointer;
                (
                    p.press_origin(),
                    p.interact_pos(),
                    p.primary_pressed(),
                    p.primary_down(),
                    p.primary_released(),
                )
            });
            let hovered = response.hovered() && pos.is_some_and(available);
            if pressed
                && response.is_pointer_button_down_on()
                && let Some(p) = origin.filter(|p| available(*p))
            {
                s.inline.divider_grab = Some(p.x - hit.center().x);
            }
            let dragging = s.inline.divider_grab.is_some() && (down || released);
            // egui can count the immediately preceding split-button click as part of a triple.
            if (response.double_clicked() || response.triple_clicked()) && pos.is_some_and(available)
            {
                fraction = 0.5;
                s.inline.split_fraction = None;
            } else if dragging && let (Some(p), Some(offset)) = (pos, s.inline.divider_grab) {
                fraction = ((p.x - offset - r.left()) / r.width()).clamp(limit, 1. - limit);
                s.inline.split_fraction = Some(fraction);
            }
            if !down {
                s.inline.divider_grab = None;
            }
            highlighted = hovered || dragging;
            if highlighted {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                if !dragging {
                    response.on_hover_text_at_pointer("左右拖动调整视口宽度，双击恢复等分");
                }
            }
            hit = band(fraction);
        }
        s.inline.mark("divider", hit);
        Self { hit, highlighted }
    }

    fn paint(&self, ui: &Ui, r: Rect) {
        let t = super::visual::theme(ui);
        let c = self.hit.center();
        let painter = ui.painter();
        let stroke = if self.highlighted { 3. } else { 2. };
        painter.vline(c.x, r.y_range(), Stroke::new(stroke + 2., t.bg_panel));
        painter.vline(c.x, r.y_range(), Stroke::new(stroke, t.accent));
        if self.hit.height() < 44. {
            return;
        }
        let grip = Rect::from_center_size(c, vec2(self.hit.width(), 36.));
        let (fill, ink) = if self.highlighted {
            (t.accent, t.bg_panel)
        } else {
            (t.bg_panel, t.accent)
        };
        painter.rect(
            grip,
            9.,
            fill,
            Stroke::new(1.5, t.accent),
            egui::StrokeKind::Inside,
        );
        for sign in [-1., 1.] {
            for dy in [-3.5, 3.5] {
                painter.line_segment(
                    [c + vec2(sign * 6., 0.), c + vec2(sign * 2.5, dy)],
                    Stroke::new(1.6, ink),
                );
            }
        }
    }
}

pub(super) fn show(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>, narrow: bool) {
    let r = ui.available_rect_before_wrap();
    if r.width() < 8. || r.height() < 8. {
        return;
    }
    s.inline.mark("viewport", r);
    let t = super::visual::theme(ui);
    let d = s.inline.density.unwrap_or(Density::Standard);
    let compare = s.scene.as_ref().is_some_and(|sc| sc.a.is_some());
    let split = compare && s.view.split;
    let pad = if r.width() < 590. { 5. } else { 20. };
    let h = if compare {
        if r.width() < 550. { 118. } else { 84. }
    } else if r.width() >= 768. && r.height() >= 450. {
        145.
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
    let tools = Rect::from_min_size(r.right_top() + vec2(-58., 119.), vec2(42., 190.));
    let large = tools.bottom() + 8. < bar.top() && r.width() > 396.;
    let cube = if large {
        Rect::from_min_size(r.right_top() + vec2(-120., 0.), vec2(120., 113.))
    } else {
        Rect::NOTHING
    };
    let title = Rect::from_min_size(
        r.left_top() + vec2(18., 16.),
        vec2(
            (r.width() - if large { 144. } else { 20. }).clamp(
                1.,
                if s.can_back || s.playback.intro() {
                    360.
                } else {
                    280.
                },
            ),
            34.,
        ),
    );
    let ppp = ui.ctx().pixels_per_point();
    let mut pending_pick = None;
    backdrop(ui, r, s, t, bar);
    let mut occupied = vec![bar, title, cube];
    if large {
        occupied.push(tools);
    }
    let notice = Rect::from_min_size(title.left_bottom() + vec2(0., 5.), vec2(title.width(), 42.));
    if msg {
        occupied.push(notice);
    }
    let divider = if split {
        Some(Divider::interact(ui, s, r, bar, &occupied, blocking))
    } else {
        s.inline.divider_grab = None;
        None
    };
    // Keep both render targets stable while dragging. Crop each image around its optical axis.
    s.view.controls.size = [
        (r.width() * ppp).round() as u32,
        (r.height() * ppp).round() as u32,
    ];
    s.view.controls.fit_aspect = divider.as_ref().map(|d| {
        let x = d.hit.center().x;
        ((x - r.left()).min(r.right() - x) - 1.) / r.height()
    });
    for side in [Side::A, Side::B] {
        if !split && side != s.view.side {
            continue;
        }
        let mut rect = r;
        let mut input = r;
        if let Some(d) = &divider {
            if side == Side::A {
                rect.max.x = d.hit.center().x - 1.;
                input.max.x = d.hit.left().max(r.left());
            } else {
                rect.min.x = d.hit.center().x + 1.;
                input.min.x = d.hit.right().min(r.right());
            }
        }
        let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(rect.width() / r.width(), 1.));
        s.inline
            .mark(if side == Side::A { "viewA" } else { "viewB" }, rect);
        let phase = s.phase();
        let show_texture = (s.scene.is_some() || phase == Phase::Reveal) && phase != Phase::Empty;
        if show_texture && let Some(texture) = s.view.textures[side.index()] {
            ui.painter().image(texture, rect, uv, Color32::WHITE);
        }
        let frame = s.scene.as_ref().map(|sc| sc.frame(side));
        if compare && let Some(f) = frame {
            let pos = rect.left_bottom() + vec2(10., -(h + pad + 26.));
            let painter = ui.painter().with_clip_rect(rect);
            painter.rect_filled(Rect::from_min_size(pos, vec2(105., 22.)), 4., t.bg_panel);
            painter.text(
                pos + vec2(6., 11.),
                Align2::LEFT_CENTER,
                format!("{}   #{}", side.label(), f.sesno()),
                TextStyle::Body.resolve(ui.style()),
                t.text_primary,
            );
        }
        let empty_frame = frame.filter(|f| !s.playback.loading() && f.objects().next().is_none());
        let own_without_geometry =
            empty_frame.is_some_and(|f| f.scope == Scope::Own && f.manifest.exists);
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
        } else if let Some(f) = empty_frame {
            if own_without_geometry {
                "此节点无自身几何"
            } else if f.manifest.exists {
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
        let subtree_button = (!compare && !blocking && show_texture && own_without_geometry)
            .then(|| {
                let center = pos2(rect.center().x, (rect.top() + bar.top()) * 0.5 + 34.);
                Rect::from_center_size(center, vec2(156., 32.))
            })
            .filter(|button| button.bottom() < bar.top() && rect.contains_rect(*button));
        if let Some(button) = subtree_button {
            occupied.push(button);
        }
        let response = ui.interact(
            input,
            ui.scope_id().with(("history-view", side)),
            Sense::click_and_drag(),
        );
        if let Some(button) = subtree_button {
            let action = ui.put(
                button,
                egui::Button::new("查看含子节点模型").min_size(button.size()),
            );
            s.inline.mark("showSubtree", action.rect);
            if action.clicked() {
                out.push(Action::Open(s.pos.root.clone(), Some(Scope::Subtree), true));
            }
        }
        let on_overlay = |p| occupied.iter().any(|rect| rect.contains(p));
        let over = ui.input(|i| i.pointer.hover_pos().is_some_and(on_overlay));
        let started = ui.input(|i| i.pointer.press_origin().is_some_and(on_overlay));
        if blocking || started || over || divider.as_ref().is_some_and(|d| d.highlighted) {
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
            let point = egui::emath::RectTransform::from_to(rect, uv) * p;
            pending_pick = Some((side, [point.x, point.y]));
        }
    }
    if let Some(divider) = &divider {
        divider.paint(ui, r);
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
    if !s.view.hide_changes && !compare && !s.playback.loading() && !pop && !alert {
        annotation(ui, s, r, bar, t);
    }
    layer(ui, title, "history-title", |ui| {
        use super::visual::*;
        let r = ui.available_rect_before_wrap();
        let tree = slot(r, 0., 0., 26., r.height());
        if tool(
            ui,
            s,
            tree,
            "tree",
            ph::TREE_STRUCTURE,
            HISTORY_TREE_TITLE,
            false,
        ) {
            super::inline::toggle(s, narrow, Side::A);
        }
        let mut x = 28.;
        if s.can_back {
            if tool(
                ui,
                s,
                slot(r, x, 0., 25., r.height()),
                "back",
                ph::CARET_LEFT,
                "返回上级",
                false,
            ) {
                out.push(Action::Back);
            }
            x += 25.;
        }
        text(
            ui,
            slot(r, x, 0., 65., r.height()),
            Align2::LEFT_CENTER,
            badge(s),
            Font::strong(d),
            t.accent,
        );
        x += 64.;
        ui.painter().vline(
            r.left() + x,
            r.top() + 5.0..=r.bottom() - 5.,
            Stroke::new(1., t.border),
        );
        if s.playback.intro() {
            text(
                ui,
                slot(r, x + 10., 0., r.width() - x - 10., r.height()),
                Align2::LEFT_CENTER,
                format!("{}/{} 图元", s.view.status.visible, s.view.status.total),
                Font::strong(d),
                t.text_secondary,
            );
        } else {
            let saved = s.scene.as_ref().map_or_else(
                || "—".to_owned(),
                |scene| format!("#{}", scene.frame(s.view.side).sesno()),
            );
            let name = s
                .scene
                .as_ref()
                .and_then(|sc| {
                    let frame = sc.frame(s.view.side);
                    frame.tree.nodes.get(&frame.manifest.root)
                })
                .and_then(|n| n.name.as_deref())
                .filter(|v| !v.is_empty())
                .unwrap_or(&s.pos.root);
            let lock_x = r.width() - 91.;
            text(
                ui,
                slot(r, x + 9., 0., lock_x - x - 14., r.height()),
                Align2::LEFT_CENTER,
                name,
                Font::strong(d),
                t.text_secondary,
            );
            ui.painter().vline(
                r.left() + lock_x,
                r.top() + 5.0..=r.bottom() - 5.,
                Stroke::new(1., t.border),
            );
            icon(
                ui,
                slot(r, lock_x + 4., 0., 19., r.height()),
                ph::LOCK_SIMPLE,
                d,
                t.text_muted,
            );
            text(
                ui,
                slot(r, lock_x + 25., 0., 65., r.height()),
                Align2::LEFT_CENTER,
                saved,
                Font::strong(d),
                t.text_secondary,
            );
        }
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
        let w = (r.width() - 2. * pad).clamp(
            1.,
            if alert {
                490.
            } else if s.range_picker.is_some() {
                476.
            } else {
                540.
            },
        );
        let end = if bar.top() - r.top() > 220. {
            bar.top() - 12.
        } else {
            r.bottom() - pad
        };
        let height = if alert {
            114.
        } else if s.range_picker.is_some() {
            258.
        } else {
            258.
        };
        let right = r.right()
            - pad
            - if s.range_picker.is_some() && r.width() > 640. {
                32.
            } else {
                0.
            };
        let popup = Rect::from_min_max(
            pos2(
                (right - w).max(r.left() + pad),
                (end - height).max(r.top() + pad),
            ),
            pos2(right, end),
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
