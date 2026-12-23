//! Playback transport, overview, and a second camera sharing the same historical scene.
use super::*;
use egui::{Align2, FontId, Pos2, Rect, StrokeKind};
const INK: Color32 = Color32::from_rgb(210, 226, 243);
const TEAL: Color32 = Color32::from_rgb(65, 222, 188);
const MUTED: Color32 = Color32::from_rgb(157, 183, 209);
const SURFACE: Color32 = Color32::from_rgb(17, 32, 50);
const BG: Color32 = Color32::from_rgb(12, 24, 39);
const RULE: Color32 = Color32::from_rgb(44, 66, 90);
fn text(ui: &Ui, pos: Pos2, align: Align2, body: impl ToString, size: f32, color: Color32) {
    ui.painter()
        .text(pos, align, body, FontId::proportional(size), color);
}
fn btn(ui: &mut Ui, label: &str, on: bool) -> bool {
    let b = egui::Button::new(
        RichText::new(label)
            .size(13.)
            .color(if on { BG } else { INK }),
    )
    .min_size(vec2(0., 28.))
    .fill(if on {
        TEAL
    } else {
        Color32::from_rgb(33, 54, 77)
    })
    .stroke(Stroke::new(1., if on { TEAL } else { RULE }));
    ui.add(b).clicked()
}
fn current(s: &Studio) -> Option<&Save> {
    let at = if s.phase() == Phase::Transition {
        s.target
    } else {
        s.pos.cursor
    }?;
    s.timeline.as_ref()?.saves.iter().find(|v| v.sesno == at)
}
fn stamp(s: &Studio) -> String {
    let Some(t) = &s.timeline else {
        return "读取保存记录…".into();
    };
    let saves = t.window(s.pos.range);
    let i = s
        .pos
        .cursor
        .and_then(|v| saves.binary_search_by_key(&v, |row| row.sesno).ok())
        .map_or(0, |i| i + 1);
    format!("{i} / {} 帧", saves.len())
}
fn label_phase(s: &Studio) -> &'static str {
    if s.confirm.is_some() {
        return "等待加载确认";
    }
    if !s.playing
        && !s.presentation.ended
        && s.error.is_none()
        && matches!(
            s.phase(),
            Phase::Empty | Phase::Reveal | Phase::Holding | Phase::Transition
        )
    {
        return "已暂停";
    }
    match s.phase() {
        Phase::Idle | Phase::Preparing => "准备中",
        Phase::Empty => "空场",
        Phase::Reveal => "初始模型分步展示",
        Phase::Transition => "变化过渡",
        Phase::Holding => "历史回放",
        Phase::Buffering => "缓冲中",
        Phase::Ended => "播放结束",
        Phase::Failed => "加载失败",
    }
}
fn seed_path(ui: &mut Ui, s: &Studio) {
    ui.strong("初始模型层级");
    ui.add_space(8.);
    let Some(f) = &s.preview else {
        ui.label(&s.pos.root);
        ui.weak("等待首份历史快照");
        return;
    };
    let mut id = s.view.status.seed.unwrap_or(f.manifest.root);
    let mut chain = vec![];
    for _ in 0..64 {
        let Some(n) = f.tree.nodes.get(&id) else {
            break;
        };
        chain.push(n);
        let Some(parent) = n.parent else { break };
        id = parent;
    }
    if chain.is_empty() {
        ui.label(format!("交付单元 {id}"));
    }
    for (i, n) in chain.iter().rev().enumerate() {
        ui.horizontal(|ui| {
            ui.add_space(i.min(7) as f32 * 10.);
            ui.colored_label(
                if i + 1 == chain.len() { TEAL } else { MUTED },
                format!(
                    "{}  {}",
                    n.noun,
                    n.name.clone().unwrap_or_else(|| n.refno.to_string())
                ),
            );
        });
    }
    ui.separator();
    ui.weak(format!(
        "保存 {} · {} 个交付单元",
        f.sesno(),
        f.manifest.units.len()
    ));
    ui.weak("完成开场后显示完整历史树");
}
fn thumbnail(ui: &mut Ui, s: &Studio, r: Rect) {
    ui.painter().rect_filled(r, 6., BG);
    if s.view.status.detail
        && let Some(tex) = s.view.textures[0]
    {
        let [w, h] = s.view.controls.size;
        let aspect = if w > 1 && h > 1 {
            w as f32 / h as f32
        } else {
            1.
        };
        let k = (r.width() / aspect).min(r.height());
        let image = Rect::from_center_size(r.center(), vec2(k * aspect, k));
        ui.painter().image(
            tex,
            image,
            Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE,
        );
    } else {
        text(
            ui,
            r.center(),
            Align2::CENTER_CENTER,
            if s.phase() == Phase::Reveal {
                "按历史层级分批显示"
            } else if s.view.status.groups.is_empty() {
                "全景展示"
            } else {
                "本次变化无独立几何"
            },
            13.,
            MUTED,
        );
    }
    ui.painter()
        .rect_stroke(r, 6., Stroke::new(1., RULE), StrokeKind::Inside);
}
fn details(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.strong("局部特写");
        let n = s.view.status.groups.len();
        if n > 1 && !s.loading {
            let i = s.presentation.group.min(n - 1);
            if btn(ui, "‹", false) {
                out.push(Action::Spot((i + n - 1) % n))
            }
            ui.label(format!("{} / {n}", i + 1));
            if btn(ui, "›", false) {
                out.push(Action::Spot((i + 1) % n))
            }
        }
    });
    let h = (ui.available_height() * 0.32).clamp(90., 240.);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    thumbnail(ui, s, r);
    if let Some(g) = s.view.status.groups.get(s.presentation.group) {
        let color = match g.kind.as_str() {
            "deleted" | "left" => Color32::from_rgb(255, 125, 142),
            "entered" | "added" => TEAL,
            "metadata" => Color32::from_rgb(130, 201, 255),
            _ => Color32::from_rgb(255, 198, 101),
        };
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(color, change_label(&g.kind));
            ui.strong(&g.title);
        });
        ui.label(format!("{}  ·  {} 项变化", g.focus, g.changes));
        if let (Some(from), Some(to)) = (s.view.status.start, s.view.status.position) {
            let [x, y, z] = std::array::from_fn(|i| to[i] - from[i]);
            ui.add(
                egui::Label::new(format!("位移 (mm)   X {x:+.1}   Y {y:+.1}   Z {z:+.1}"))
                    .truncate(),
            );
        }
        if let Some((a, b)) = g.owner {
            ui.label(format!("归属  {a} → {b}"));
        }
        if matches!(g.kind.as_str(), "deleted" | "left") {
            ui.colored_label(
                color,
                if s.view.status.detail {
                    "特写保留变更前的位置"
                } else {
                    "可回到变更前查看该构件"
                },
            );
            if !s.loading
                && s.scene
                    .as_ref()
                    .is_some_and(|v| v.b.tree.previous.is_some())
                && btn(ui, "回到变更前", false)
            {
                out.push(Action::Previous(g.focus));
            }
        }
        if let Some(save) = current(s) {
            let fields = save
                .change_keys
                .iter()
                .find(|c| c.refno == g.focus)
                .map(|c| c.attributes.join("、"))
                .unwrap_or_default();
            if !fields.is_empty() {
                ui.add(egui::Label::new(format!("变化属性  {fields}")).truncate())
                    .on_hover_text(fields);
            }
        }
        if let Some((id, d)) = &s.delta
            && s.phase() != Phase::Transition
            && *id == g.focus
        {
            for item in d.changes.iter().filter(|v| !v.stamp).take(2) {
                ui.add(
                    egui::Label::new(format!(
                        "{}   {} → {}",
                        item.name,
                        item.before.as_deref().unwrap_or("未设置"),
                        item.after.as_deref().unwrap_or("未设置")
                    ))
                    .truncate(),
                );
            }
        }
        if !s.loading && btn(ui, "查看前后值", false) {
            out.push(Action::Spot(s.presentation.group))
        }
    } else if s.presentation.intro {
        ui.label("初始快照按历史树顺序展示。分批顺序仅用于演示。");
    } else if let Some(sc) = &s.scene {
        ui.label(format!(
            "保存 {} · {} 个单元",
            sc.b.sesno(),
            sc.b.units.len()
        ));
    }
    if s.presentation.intro || s.phase() == Phase::Transition {
        return;
    }
    ui.separator();
    if ui.available_height() > 95. {
        super::inspector(ui, s, out);
    }
}
fn overview(ui: &mut Ui, s: &mut Studio, out: &mut Vec<Action>, small: bool) {
    let avail = ui.available_size().max(vec2(1., 1.));
    let (r, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());
    ui.painter()
        .rect_filled(r, 6., Color32::from_rgb(28, 40, 56));
    let ppp = ui.ctx().pixels_per_point();
    s.view.controls.size = [(r.width() * ppp) as u32, (r.height() * ppp) as u32];
    let phase = s.phase();
    let empty = matches!(phase, Phase::Empty | Phase::Preparing)
        || s.pos.cursor.is_none() && phase == Phase::Failed;
    if !empty && let Some(texture) = s.view.textures[1] {
        ui.painter().image(
            texture,
            r,
            Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
            Color32::WHITE,
        );
    }
    if empty || phase == Phase::Reveal {
        let floor = r.top() + r.height() * 0.73;
        let color = Color32::from_white_alpha(if phase == Phase::Reveal { 16 } else { 32 });
        let paint = ui.painter().with_clip_rect(r);
        for k in -16..=16 {
            let x = r.center().x + k as f32 * r.width() / 13.;
            paint.line_segment(
                [
                    egui::pos2(x, r.bottom()),
                    egui::pos2(r.center().x + (x - r.center().x) * 0.27, floor),
                ],
                Stroke::new(1., color),
            );
        }
        for i in 0..9 {
            let y = floor + (i as f32 / 8.).powi(2) * (r.bottom() - floor);
            paint.hline(r.x_range(), y, Stroke::new(1., color));
        }
        if empty {
            let zero = egui::pos2(r.left() + 36., r.bottom() - 38.);
            for (v, axis, color) in [
                (vec2(26., 4.), "X", Color32::from_rgb(251, 137, 128)),
                (vec2(-16., 11.), "Y", TEAL),
                (vec2(0., -26.), "Z", Color32::from_rgb(129, 187, 255)),
            ] {
                paint.arrow(zero, v, Stroke::new(1.5, color));
                text(ui, zero + v * 1.4, Align2::CENTER_CENTER, axis, 11., color);
            }
            text(
                ui,
                r.center() - vec2(0., 25.),
                Align2::CENTER_CENTER,
                &s.pos.root,
                19.,
                INK,
            );
            text(
                ui,
                r.center() + vec2(0., 10.),
                Align2::CENTER_CENTER,
                if s.confirm.is_some() {
                    "确认后开始"
                } else if phase == Phase::Empty {
                    "空场 · 尚未展示初始模型"
                } else if s.error.is_some() {
                    "历史读取失败"
                } else {
                    "正在准备首个历史快照…"
                },
                14.,
                MUTED,
            );
        }
    }
    if !s.presentation.intro
        && !s.loading
        && s.scene
            .as_ref()
            .is_some_and(|sc| sc.b.objects().next().is_none())
    {
        text(
            ui,
            r.center(),
            Align2::CENTER_CENTER,
            "此时没有可显示的几何",
            14.,
            INK,
        );
    }
    let place = r.left_top() + vec2(12., 12.);
    let caption = if phase == Phase::Preparing {
        let (ready, total) = s.read_progress;
        if total > 0 {
            format!("读取交付单元  ·  {ready} / {total}")
        } else {
            label_phase(s).to_string()
        }
    } else if s.presentation.intro {
        format!(
            "{}  ·  {}/{} 个图元",
            label_phase(s),
            s.view.status.visible,
            s.view.status.total
        )
    } else if let Some(row) = current(s) {
        format!(
            "保存 {}  ·  {}  ·  {}",
            row.sesno,
            short_time(row.session_time.as_deref()),
            row.user
        )
    } else {
        label_phase(s).to_string()
    };
    let rect = Rect::from_min_size(place, vec2((r.width() - 24.).clamp(1., 326.), 30.));
    ui.painter()
        .rect_filled(rect, 5., Color32::from_black_alpha(160));
    text(
        ui,
        place + vec2(10., 15.),
        Align2::LEFT_CENTER,
        caption,
        13.,
        INK,
    );
    if phase == Phase::Reveal || phase == Phase::Empty {
        let msg = "初始模型分步展示 · 演示顺序不代表实际施工顺序";
        text(
            ui,
            r.center_bottom() - vec2(0., 26.),
            Align2::CENTER_CENTER,
            msg,
            12.,
            TEAL,
        );
    } else if let Some(save) = current(s) {
        let [a, m, d] = s.frame_changes;
        let info = if phase == Phase::Transition {
            format!(
                "正在切换至保存 {}  ·  {} 项变化",
                save.sesno, save.changed_nodes
            )
        } else if save.attribute_only {
            format!("仅属性变化  ·  {} 个节点", save.changed_nodes)
        } else if s.changes_since.is_some() {
            format!("新增 {a}     修改 {m}     删除 {d}")
        } else if s
            .timeline
            .as_ref()
            .and_then(|t| t.saves.first())
            .is_some_and(|v| v.sesno == save.sesno)
        {
            format!(
                "初始快照  ·  {} 个节点",
                s.scene.as_ref().map_or(0, |sc| sc.b.tree.total)
            )
        } else {
            format!("保存 {}  ·  {} 项变化", save.sesno, save.changed_nodes)
        };
        let p = r.left_bottom() + vec2(12., -42.);
        ui.painter().rect_filled(
            Rect::from_min_size(p, vec2(240., 29.)),
            4.,
            Color32::from_black_alpha(155),
        );
        text(ui, p + vec2(8., 14.), Align2::LEFT_CENTER, info, 13., INK);
    }
    if let Some([x, y]) = s.view.status.center
        && s.view.status.detail
        && !s.presentation.intro
    {
        let pt = r.min + vec2(x * r.width(), y * r.height());
        let mark = match s
            .view
            .status
            .groups
            .get(s.presentation.group)
            .map(|g| g.kind.as_str())
        {
            Some("deleted" | "left") => Color32::from_rgb(255, 106, 125),
            Some("entered" | "added") => TEAL,
            Some("metadata") => Color32::from_rgb(123, 199, 255),
            _ => Color32::from_rgb(255, 183, 76),
        };
        let overlay = ui.painter().with_clip_rect(r);
        overlay.circle_stroke(pt, 13., Stroke::new(3.5, Color32::from_black_alpha(125)));
        overlay.circle_stroke(pt, 13., Stroke::new(1.5, mark));
        for delta in [vec2(1., 0.), vec2(-1., 0.), vec2(0., 1.), vec2(0., -1.)] {
            overlay.line_segment([pt + delta * 10., pt + delta * 17.], Stroke::new(1.5, mark));
        }
    }
    if small && s.view.status.detail && r.width() > 240. && r.height() > 180. {
        let width = (r.width() * 0.28).clamp(110., 260.);
        let card = Rect::from_min_size(
            r.right_top() + vec2(-width - 12., 55.),
            vec2(width, width * 0.7),
        );
        thumbnail(ui, s, card);
        if let Some(g) = s.view.status.groups.get(s.presentation.group) {
            text(
                ui,
                card.center_bottom() + vec2(0., 10.),
                Align2::CENTER_TOP,
                format!("{} · {}", change_label(&g.kind), g.focus),
                12.,
                TEAL,
            );
        }
    }
    if response.dragged() {
        let v = ui.input(|i| i.pointer.delta());
        if response.dragged_by(egui::PointerButton::Primary) && !ui.input(|i| i.modifiers.shift) {
            s.view.controls.drag = [v.x, v.y]
        } else {
            s.view.controls.pan = [v.x, v.y]
        }
    }
    if response.hovered() {
        s.view.controls.zoom = ui.input(|i| i.smooth_scroll_delta.y);
    }
    if response.double_clicked() {
        s.view.controls.fit = true
    }
    if response.clicked()
        && !s.loading
        && let Some(p) = response.interact_pointer_pos()
    {
        out.push(Action::Stop);
        s.view.controls.pick = Some((
            Side::B,
            [(p.x - r.left()) / r.width(), (p.y - r.top()) / r.height()],
        ));
    }
}
pub(super) fn show(ui: &mut Ui, s: &mut Studio) -> Vec<Action> {
    let mut out = Vec::new();
    let mut style = ui.style().as_ref().clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.override_text_color = Some(INK);
    style.visuals.selection.bg_fill = Color32::from_rgb(27, 106, 109);
    style.spacing.item_spacing = vec2(7., 6.);
    ui.set_style(style);
    ui.painter().rect_filled(ui.max_rect().expand(8.), 0., BG);
    let compact = ui.available_width() < 880.;
    let phone = ui.available_width() < 580.;
    let phase = s.phase();
    ui.horizontal_wrapped(|ui| {
        ui.heading(RichText::new("模型生长动画").color(INK).size(19.));
        if !phone {
            ui.label(format!(
                "{}  {}",
                s.timeline.as_ref().map(|v| v.noun.as_str()).unwrap_or(""),
                s.pos.root
            ));
        }
        ui.colored_label(TEAL, label_phase(s));
        ui.strong(stamp(s));
        if !compact {
            ui.add_space(8.);
        }
        if btn(
            ui,
            if s.presentation.full {
                "退出全屏"
            } else {
                "全屏演示"
            },
            false,
        ) {
            out.push(Action::ToggleFull)
        }
        if s.can_back && btn(ui, "返回上级", false) {
            out.push(Action::Back);
        }
        if btn(ui, "退出回放", false) {
            out.push(Action::Close)
        }
        if !phone && btn(ui, "复制链接", false) {
            out.push(Action::Share)
        }
        super::range_picker::button(ui, s, &mut out);
        if s.timeline.is_some() && btn(ui, "历史记录", false) {
            out.push(Action::Records);
        }
    });
    super::range_picker::show(ui, s, &mut out);
    if let Some(count) = s.confirm {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("首次需要加载 {count} 个历史单元"));
            if btn(ui, "全部加载", true) {
                out.push(Action::Confirm(false))
            }
            if btn(ui, "取消", false) {
                out.push(Action::Cancel)
            }
        });
    }
    if let Some(err) = &s.error {
        ui.horizontal_wrapped(|ui| {
            if btn(ui, "重试", true) {
                out.push(Action::Retry)
            }
            if btn(ui, "重新查询", false) {
                out.push(Action::Open(s.pos.root.clone(), s.pos.scope, true))
            }
            ui.colored_label(Color32::LIGHT_RED, err);
        });
    } else if !s.notice.is_empty() {
        ui.label(&s.notice);
    }
    if compact && !s.presentation.full {
        ui.horizontal(|ui| {
            for (i, name) in ["全景", "历史树", "局部与变更"].iter().enumerate() {
                ui.selectable_value(&mut s.side_tab, i, *name);
            }
        });
    }
    let width = ui.available_width();
    let height = (ui.available_height()
        - if phone {
            175.
        } else if compact {
            143.
        } else {
            115.
        })
    .max(70.);
    let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter().rect_filled(r, 6., SURFACE);
    let single = compact || s.presentation.full;
    let left = (width * 0.19).clamp(185., 306.);
    let right = (width * 0.26).clamp(280., 395.);
    for i in [1, 0, 2] {
        if single && i != if s.presentation.full { 0 } else { s.side_tab } {
            continue;
        }
        let (x, w) = if single {
            (0., width)
        } else {
            match i {
                1 => (0., left),
                2 => (width - right, right),
                _ => (left, width - left - right),
            }
        };
        let cell = Rect::from_min_size(r.left_top() + vec2(x, 0.), vec2(w, r.height()))
            .shrink(if i == 0 { 2. } else { 9. });
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(cell)
                .id_salt(("movie", i))
                .layout(Layout::top_down(Align::Min)),
        );
        child.set_clip_rect(cell.intersect(ui.clip_rect()));
        match i {
            1 if s.presentation.intro => seed_path(&mut child, s),
            1 => super::tree(&mut child, s, &mut out),
            2 => details(&mut child, s, &mut out),
            _ => overview(&mut child, s, &mut out, single),
        }
    }
    let n = s.saves().len();
    let index = s
        .pos
        .cursor
        .and_then(|at| s.saves().binary_search_by_key(&at, |v| v.sesno).ok());
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::click_and_drag());
    let line = r.shrink2(vec2(9., 11.));
    let pos = index.map_or(0., |i| timeline_position(i, n));
    if s.presentation.intro {
        let base = r.shrink2(vec2(9., 0.));
        let end = base.left() + base.width() * s.view.status.progress;
        ui.painter()
            .hline(base.left()..=end, r.top() + 1., Stroke::new(2., MUTED));
    }
    ui.painter().rect_filled(line, 2., RULE);
    if let Some(t) = &s.timeline {
        let saves = t.window(s.pos.range);
        let stride = saves.len().div_ceil(line.width().max(1.) as usize).max(1);
        for (i, save) in saves.iter().enumerate().step_by(stride) {
            let x = line.left() + line.width() * timeline_position(i, n);
            let tall = save.attribute_only || n <= 80;
            let h = if tall { 7. } else { 3. };
            ui.painter().vline(
                x,
                line.center().y - h..=line.center().y + h,
                Stroke::new(
                    1.,
                    if save.attribute_only {
                        Color32::from_rgb(118, 181, 246)
                    } else {
                        MUTED
                    },
                ),
            );
        }
    }
    let x = line.left() + line.width() * pos;
    ui.painter().rect_filled(
        Rect::from_min_max(line.min, egui::pos2(x, line.bottom())),
        2.,
        TEAL,
    );
    ui.painter()
        .circle_filled(egui::pos2(x, line.center().y), 5.5, TEAL);
    if let Some(p) = response
        .hover_pos()
        .or_else(|| response.interact_pointer_pos())
        && let Some(t) = s.timeline.as_ref()
        && n > 0
    {
        let i = (((p.x - line.left()) / line.width().max(1.)).clamp(0., 1.) * (n - 1) as f32)
            .round() as usize;
        let row = &t.window(s.pos.range)[i];
        // Releasing over an in-flight target is an explicit seek too. A paused
        // transition must resolve to that save even when its number did not change.
        if response.clicked() || response.dragged() || response.drag_stopped() {
            if Some(row.sesno) == s.pos.cursor && !s.loading {
                out.push(Action::Stop);
            } else if Some(row.sesno) != s.target || !s.presentation.pause_after_seek {
                out.push(Action::Seek(row.sesno))
            }
        }
        response.on_hover_text(format!(
            "第 {} 帧 · 保存 {} · {}",
            i + 1,
            row.sesno,
            short_time(row.session_time.as_deref())
        ));
    }
    ui.horizontal_wrapped(|ui| {
        if btn(
            ui,
            if s.pos.range.is_some() {
                "重播区间"
            } else {
                "从头播放"
            },
            false,
        ) {
            out.push(Action::FromStart)
        }
        if s.presentation.intro && s.confirm.is_none() && btn(ui, "跳过开场", false) {
            out.push(Action::SkipIntro)
        }
        if s.confirm.is_none()
            && btn(
                ui,
                if s.playing {
                    "暂停"
                } else if s.presentation.ended {
                    "重播"
                } else {
                    "继续"
                },
                true,
            )
        {
            out.push(if s.playing {
                Action::Stop
            } else {
                Action::Play
            })
        }
        for (name, idx) in [
            ("首帧", Some(0)),
            ("上一帧", index.and_then(|i| i.checked_sub(1))),
            ("下一帧", Some(index.map_or(0, |i| i + 1))),
            ("末帧", n.checked_sub(1)),
        ] {
            if btn(ui, name, false)
                && let Some(save) = idx.and_then(|i| s.saves().get(i))
            {
                out.push(Action::Seek(save.sesno))
            }
        }
        egui::ComboBox::from_id_salt("movie-speed")
            .width(60.)
            .selected_text(SPEED_NAMES[s.pos.speed])
            .show_ui(ui, |ui| {
                for (i, name) in SPEED_NAMES.iter().enumerate() {
                    ui.selectable_value(&mut s.pos.speed, i, *name);
                }
            });
        ui.checkbox(&mut s.presentation.looped, "循环");
        if btn(ui, "全景复位", false) {
            s.view.controls.fit = true
        }
        if btn(ui, "版本对比", false) {
            out.push(Action::Open(s.pos.root.clone(), s.pos.scope, false))
        }
    });
    ui.horizontal_wrapped(|ui| {
        if s.confirm.is_none() && s.loading && matches!(phase, Phase::Preparing | Phase::Buffering)
        {
            ui.spinner();
            let at = s.target.map_or("…".into(), |v| v.to_string());
            let (read, total) = s.read_progress;
            ui.label(if s.view.preparing && s.view.progress.1 > 0 {
                format!(
                    "正在准备保存 {at}  ·  网格 {}/{}",
                    s.view.progress.0, s.view.progress.1
                )
            } else if total > 0 {
                format!("正在读取保存 {at}  ·  交付单元 {read}/{total}")
            } else if s.target.is_some() {
                format!("正在读取保存 {at} 的历史清单…")
            } else {
                "正在读取保存记录…".into()
            });
            if btn(ui, "取消", false) {
                out.push(Action::Cancel)
            }
        } else if let Some(row) = current(s) {
            ui.colored_label(
                MUTED,
                format!(
                    "保存 {}  ·  {}  ·  {}  ·  {} 项变化",
                    row.sesno,
                    short_time(row.session_time.as_deref()),
                    row.user,
                    row.changed_nodes
                ),
            );
            if !row.comment.is_empty() && row.comment != "Default session comment" {
                ui.add(egui::Label::new(&row.comment).truncate());
            }
        } else {
            ui.colored_label(MUTED, "空场和开场动画不计入历史帧数。");
        }
    });
    if !ui.ctx().text_edit_focused() && !egui::Popup::is_any_open(ui.ctx()) {
        if ui.input(|i| i.key_pressed(egui::Key::Space)) {
            out.push(if s.playing {
                Action::Stop
            } else {
                Action::Play
            })
        }
        for (key, idx) in [
            (egui::Key::ArrowLeft, index.and_then(|i| i.checked_sub(1))),
            (egui::Key::ArrowRight, Some(index.map_or(0, |i| i + 1))),
        ] {
            if ui.input(|i| i.key_pressed(key))
                && let Some(save) = idx.and_then(|i| s.saves().get(i))
            {
                out.push(Action::Seek(save.sesno))
            }
        }
    }
    out
}
