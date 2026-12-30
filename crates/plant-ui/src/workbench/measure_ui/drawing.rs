use super::*;
use crate::measurement::dimensions::{ArcChoice, Axis, Body, Command as C, Edit, Kind, Validity};
use egui::{Color32, Sense};
use glam::DVec3 as V;
use std::fmt::Write as _;

fn dispatch(cmds: &mut Vec<Cmd>, cmd: C) {
    send(cmds, Action::Dimension(cmd))
}
fn control(ui: &mut Ui, cmds: &mut Vec<Cmd>, title: &str, c: C) {
    if ui.button(title).clicked() {
        dispatch(cmds, c)
    }
}
pub(super) fn panel(ui: &mut Ui, vm: &WorkbenchVm, t: &Tokens, d: Density, cmds: &mut Vec<Cmd>) {
    let s = &vm.measurement;
    let ed = &s.dimensions;
    if !ed.warning.is_empty() {
        controls::message(ui, t, d, &ed.warning, true);
        if !ed.blocked {
            control(ui, cmds, "重试保存", C::Retry)
        }
    }
    if ed.actor.is_empty() {
        controls::message(ui, t, d, "请先登录再创建或编辑尺寸。", false);
    }
    if let Some(pending) = &ed.recovery {
        ui.label(format!(
            "检测到未保存草稿，共 {} 项。",
            pending.document.records.len()
        ));
        ui.horizontal_wrapped(|ui| {
            if ui.button("复制草稿").clicked()
                && let Ok(v) = serde_json::to_string(pending)
            {
                copy(ui, v)
            }
            control(ui, cmds, "恢复草稿", C::Recover(true));
            control(ui, cmds, "放弃草稿", C::Recover(false));
        });
    }
    let enabled = !ed.actor.is_empty() && !ed.blocked && ed.recovery.is_none();
    controls::section(ui, t, d, "新建尺寸");
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            for k in Kind::ALL {
                let on = matches!(&ed.edit,Some(Edit::New{kind,..}) if *kind==k);
                if ui.add(egui::Button::new(k.label()).selected(on)).clicked() {
                    dispatch(cmds, C::Start(k))
                }
            }
        });
        if let Some(stage) = &ed.edit {
            if !s.interactive() {
                ui.label(
                    RichText::new(ed.prompt())
                        .font(Font::strong(d))
                        .color(t.accent_strong),
                );
            }
            ui.horizontal_wrapped(|ui| {
                match stage {
                    Edit::New {
                        kind: Kind::Projected | Kind::Radial,
                        pins,
                        ..
                    } if pins.len() == 2 => {
                        for (label, axis) in [("X", Axis::X), ("Y", Axis::Y), ("Z", Axis::Z)] {
                            control(ui, cmds, label, C::Axis(axis));
                        }
                    }
                    Edit::New {
                        kind: Kind::Chain,
                        pins,
                        ..
                    } if pins.len() >= 2 => control(ui, cmds, "结束拾点", C::Finish),
                    Edit::Place { body, .. } => {
                        ui.label(body.label(&s.saved.settings));
                        if primary(ui, t, d, "确认放置", true).clicked() {
                            dispatch(cmds, C::Place)
                        }
                    }
                    _ => {}
                }
                control(ui, cmds, "上一步", C::Back);
                control(ui, cmds, "取消", C::Cancel);
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(ed.can_undo(), egui::Button::new("撤销"))
                .clicked()
            {
                dispatch(cmds, C::Undo)
            }
            if ui
                .add_enabled(ed.can_redo(), egui::Button::new("重做"))
                .clicked()
            {
                dispatch(cmds, C::Redo)
            }
        });
    });
    controls::rule(ui, t);
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("用户尺寸 · {}", ed.local.document.records.len()));
        if ui.button("导出 SVG").clicked() {
            dispatch(cmds, C::Export(String::new()))
        }
        if ui.button("复制文档").clicked()
            && let Ok(json) = serde_json::to_string(&ed.local.document)
        {
            copy(ui, json)
        }
    });
    if ed.local.document.records.is_empty() {
        ui.weak("在视口拾点创建，或在测量记录点「转尺寸」。");
    }
    for row in ed.local.document.records.iter().rev() {
        let id = &row.id;
        let selected = ed.selected.as_ref() == Some(id);
        let state = if row.validity == Validity::Invalid {
            "待重绑 · "
        } else {
            ""
        };
        ui.push_id(id, |ui| {
            if ui
                .selectable_label(
                    selected,
                    format!(
                        "{state}{}  {}",
                        row.body.kind().label(),
                        row.body.label(&s.saved.settings)
                    ),
                )
                .clicked()
            {
                dispatch(cmds, C::Select(id.clone()))
            }
            if !selected {
                return;
            }
            ui.weak(format!("作者 {}", row.author_id));
            if let Some(link) = ed.local.links.get(id) {
                ui.label(format!(
                    "来源 {} #{} · {} {}",
                    link.tool.label(),
                    link.record,
                    link.method.label(),
                    link.signed_value
                ));
                ui.weak(link.sources.join(" → "));
            }
            if !ed.editable(row) {
                ui.weak("只读，仅作者或管理员可编辑");
                return;
            }
            ui.add_enabled_ui(ed.edit.is_none(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    let title = match row.body.kind() {
                        Kind::Radial => "半径/直径",
                        Kind::Angular => "翻转角度",
                        _ => "翻面",
                    };
                    control(ui, cmds, title, C::Flip(id.clone()));
                    if row.body.kind() == Kind::Angular {
                        control(ui, cmds, "近 90° 吸附", C::Snap(id.clone()))
                    }
                    if row.body.kind() == Kind::Chain {
                        if let Body::Chain { show_overall, .. } = &row.body {
                            control(
                                ui,
                                cmds,
                                if *show_overall {
                                    "隐藏总长"
                                } else {
                                    "显示总长"
                                },
                                C::Overall(id.clone()),
                            );
                        }
                        control(ui, cmds, "追加点", C::Append(id.clone()));
                        control(ui, cmds, "删除末点", C::DropLast(id.clone()));
                    }
                    control(ui, cmds, "恢复自动布局", C::Auto(id.clone()));
                    control(ui, cmds, "删除", C::Delete(id.clone()));
                    for (i, pin) in row.body.pins().into_iter().enumerate() {
                        control(
                            ui,
                            cmds,
                            &format!(
                                "{}点 {}",
                                if pin.snapshot.is_none() {
                                    "待重绑"
                                } else {
                                    "重绑"
                                },
                                i + 1
                            ),
                            C::Rebind(id.clone(), i),
                        )
                    }
                });
            });
        });
    }
}
#[derive(Default)]
struct Layout {
    lines: Vec<[Pos2; 2]>,
    labels: Vec<(Pos2, String)>,
}
fn shift(axis: egui::Vec2) -> egui::Vec2 {
    vec2(-axis.y, axis.x).normalized()
}
fn placement(body: &Body, mouse: Pos2, project: impl Fn(P) -> Option<Pos2>) -> Option<(f64, f64)> {
    let points = body.points().ok()?;
    let a = project(points[0])?;
    let start = V::from(points[0]);
    let end = V::from(*points.last()?);
    if body.placement().is_some() {
        let axis = body.axis(&points).ok()?;
        let offset = axis * (end - start).dot(axis);
        let delta = project((start + offset).into())? - a;
        if delta.length() < 0.5 {
            return None;
        }
        let t = (mouse - a).dot(delta) / delta.length_sq();
        return Some((
            f64::from(t),
            f64::from((mouse - a).dot(shift(delta)) / delta.length()) * offset.length(),
        ));
    }
    if let Body::Angular { placement, .. } = body {
        let u = (V::from(points[1]) - start).try_normalize()?;
        let v = (end - start).try_normalize()?;
        let mut y = u.cross(v).try_normalize()?.cross(u);
        if placement.arc_choice == ArcChoice::Major {
            y = -y
        }
        let dx = project((start + 100. * u).into())? - a;
        let dy = project((start + 100. * y).into())? - a;
        let det = dx.x * dy.y - dx.y * dy.x;
        if det.abs() < 0.001 {
            return None;
        }
        let d = mouse - a;
        let p = f64::from((d.x * dy.y - d.y * dy.x) / det);
        let q = f64::from((dx.x * d.y - dx.y * d.x) / det);
        let rad = body.readings().ok()?[0].to_radians();
        let mut angle = q.atan2(p).rem_euclid(std::f64::consts::TAU);
        if angle > rad && std::f64::consts::TAU - angle < angle - rad {
            angle = 0.
        }
        return Some((angle / rad, p.hypot(q) * 100.));
    }
    let width = project(end.into())?.distance(a);
    (width > 0.5).then(|| {
        (
            0.5,
            f64::from(mouse.distance(a) / width) * start.distance(end),
        )
    })
}
fn layout(body: &Body, settings: &Settings, project: impl Fn(P) -> Option<Pos2>) -> Option<Layout> {
    let p = body.points().ok()?;
    let mm = body.readings().ok()?;
    let mut out = Layout::default();
    let a = project(p[0])?;
    let b = project(p[1])?;
    let label = body.label(settings);
    match body {
        Body::Angular { placement, .. } => {
            let c = project(p[2])?;
            let mid = V::from(p[0]);
            let u = (V::from(p[1]) - mid).try_normalize()?;
            let v = (V::from(p[2]) - mid).try_normalize()?;
            let mut y = u.cross(v).try_normalize()?.cross(u);
            if placement.arc_choice == ArcChoice::Major {
                y = -y
            }
            let radius = placement
                .radius_m
                .map(|v| v * 1000.)
                .unwrap_or_else(|| 0.55 * distance(p[0], p[1]).min(distance(p[0], p[2])));
            let pt = |t: f64| {
                let (s, c) = (mm[0].to_radians() * t).sin_cos();
                project((mid + (u * c + y * s) * radius).into())
            };
            let mut last = pt(0.)?;
            for i in 1..=48 {
                let next = pt(i as f64 / 48.)?;
                out.lines.push([last, next]);
                last = next;
            }
            out.lines.extend([[a, b], [a, c]]);
            out.labels.push((pt(placement.label_t)?, label))
        }
        Body::Radial {
            placement, display, ..
        } => {
            let center = V::from(p[0]);
            let end = project(
                (center
                    + V::from(placement.leader_direction).try_normalize()?
                        * placement.label_distance_m
                        * 1000.)
                    .into(),
            )?;
            let start = if *display == dimensions::Display::Diameter {
                project((2. * center - V::from(p[1])).into())?
            } else {
                a
            };
            out.lines.extend([[start, b], [b, end]]);
            out.labels.push((end, label));
        }
        _ => {
            let placement = body.placement()?;
            let axis = body.axis(&p).ok()?;
            let pos = |q: P| {
                let k = V::from(p[0]);
                project((k + axis * (V::from(q) - k).dot(axis)).into())
            };
            let last = pos(*p.last()?)?;
            let width = last.distance(a);
            if width < 0.5 {
                return None;
            }
            let length = (V::from(*p.last()?) - V::from(p[0])).dot(axis).abs();
            let offset = shift(last - a)
                * (placement.offset_m * 1000. * width as f64 / length) as f32
                * placement.side as f32;
            let projected: Vec<_> = p.iter().copied().map(pos).collect::<Option<_>>()?;
            for (i, &q) in projected.iter().enumerate() {
                out.lines.push([project(p[i])?, q + offset]);
            }
            for (i, &len) in mm.iter().enumerate() {
                let overall = i + 1 >= projected.len();
                let (x, y) = if overall {
                    (a, last)
                } else {
                    (projected[i], projected[i + 1])
                };
                let off = if overall {
                    offset
                        + shift(last - a)
                            * (200. * width as f64 / length) as f32
                            * placement.side as f32
                } else {
                    offset
                };
                let text = if mm.len() == 1 {
                    label.clone()
                } else {
                    format!(
                        "{}{}",
                        if body.approximate() { "≈ " } else { "" },
                        settings.length(len)
                    )
                };
                out.lines.push([x + off, y + off]);
                let tick = shift(y - x) * 4.;
                for at in [x + off, y + off] {
                    out.lines.push([at - tick, at + tick])
                }
                out.labels
                    .push((x + (y - x) * placement.label_t as f32 + off, text));
            }
        }
    }
    Some(out)
}
fn export_line(svg: &mut String, rect: Rect, c: Color32, p: [Pos2; 2]) {
    let [a, b] = p.map(|q| q - rect.min);
    let _ = write!(
        svg,
        r#"<line x1="{}" y1="{}" x2="{}" y2="{}" stroke="rgb({},{},{})" stroke-width="1.5"/>"#,
        a.x,
        a.y,
        b.x,
        b.y,
        c.r(),
        c.g(),
        c.b()
    );
}
pub(super) fn paint(
    ui: &mut Ui,
    response: &egui::Response,
    vm: &WorkbenchVm,
    rect: Rect,
    uv: Rect,
    t: &Tokens,
    d: Density,
    avoid: &[Rect],
    taken: &mut Vec<Rect>,
    cmds: &mut Vec<Cmd>,
) -> bool {
    let s = &vm.measurement;
    let ed = &s.dimensions;
    if !ed.visible() {
        return false;
    }
    let svg_index = cmds
        .iter()
        .position(|v| matches!(v, Cmd::Measure(Action::Dimension(C::Export(_)))));
    let mut svg = svg_index.map(|_| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {} {}">"#,
            rect.width(),
            rect.height()
        )
    });
    let project = |p| screen(vm, rect, uv, p);
    let painter = ui.painter().with_clip_rect(rect);
    let mut captured = false;
    let rows = ed.local.document.records.iter().map(|r| (Some(r), &r.body));
    let mut ghost = None;
    if let Some(Edit::Place { body, .. }) = &ed.edit {
        let mut draft = body.clone();
        if let Some(at) = response
            .hover_pos()
            .or_else(|| response.interact_pointer_pos())
            && rect.contains(at)
            && !avoid.iter().any(|r| r.contains(at))
            && let Some((t, mm)) = placement(body, at, project)
            && draft.position_label(t, mm).is_ok()
        {
            if response.clicked() {
                dispatch(cmds, C::PlaceAt(t, mm));
                captured = true
            }
        }
        ghost = Some(draft);
    }
    let preview = ghost.as_ref().map(|b| (None, b));
    if let Some(Edit::New { pins, .. }) = &ed.edit {
        for pin in pins {
            if let Some(p) = pin.point().and_then(project) {
                painter.circle_filled(p, d.px(4.), t.accent);
            }
        }
    }
    for (row, body) in rows.chain(preview) {
        if body
            .pins()
            .iter()
            .filter_map(|a| a.id())
            .any(|id| vm.room_range.scene.hit_hidden(id, None))
        {
            continue;
        }
        let Some(shape) = layout(body, &s.saved.settings, project) else {
            continue;
        };
        let active = row.is_none_or(|v| ed.selected.as_ref() == Some(&v.id));
        let color = if row.is_some_and(|v| v.validity == Validity::Invalid) || body.approximate() {
            t.warn
        } else if active {
            t.accent_strong
        } else {
            t.accent
        };
        for line in shape.lines {
            painter.line_segment(line, Stroke::new(d.px(1.5), color));
            if row.is_some()
                && let Some(buf) = &mut svg
            {
                export_line(buf, rect, color, line)
            }
        }
        for (i, (pos, mut text)) in shape.labels.into_iter().enumerate() {
            if row.is_some_and(|r| r.validity == Validity::Invalid) {
                text.insert_str(0, "待重绑 ")
            }
            let font = Font::meta_strong(d);
            let galley = painter.layout_no_wrap(text.clone(), font.clone(), color);
            let mut b = Rect::from_center_size(pos, galley.size() + vec2(10., 6.));
            if !row.is_some_and(|v| v.label_pinned) {
                for _ in 0..8 {
                    if !avoid.iter().chain(taken.iter()).any(|v| b.intersects(*v)) {
                        break;
                    }
                    b = b.translate(vec2(0., -b.height() - 2.));
                }
            }
            if !rect.intersects(b) {
                continue;
            }
            if let Some(r) = row
                && !s.active()
            {
                let h = ui.interact(
                    b,
                    ui.scope_id().with(("user-dim", &r.id, i)),
                    Sense::click_and_drag(),
                );
                captured |= h.hovered() || h.dragged() || h.clicked();
                if h.clicked() {
                    dispatch(cmds, C::Select(r.id.clone()));
                }
                if ed.editable(r) && h.dragged() {
                    b = b.translate(
                        h.interact_pointer_pos()
                            .map(|p| p - pos)
                            .unwrap_or_default(),
                    )
                }
                if ed.editable(r)
                    && h.drag_stopped()
                    && let Some(mouse) = h.interact_pointer_pos()
                    && let Some((t, offset)) = placement(body, mouse, project)
                {
                    dispatch(cmds, C::MoveLabel(r.id.clone(), t, offset));
                }
            }
            taken.push(b);
            painter.rect_filled(b, 3., t.bg_elevated);
            painter.text(
                b.center(),
                egui::Align2::CENTER_CENTER,
                &text,
                font.clone(),
                color,
            );
            if row.is_some()
                && let Some(buf) = &mut svg
            {
                let at = b.center() - rect.min;
                let txt = text
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                let _ = write!(
                    buf,
                    r#"<text x="{}" y="{}" text-anchor="middle" dominant-baseline="central" font-size="{}" fill="rgb({},{},{})">{txt}</text>"#,
                    at.x,
                    at.y,
                    font.size,
                    color.r(),
                    color.g(),
                    color.b()
                );
            }
        }
    }
    if let (Some(idx), Some(mut buf)) = (svg_index, svg) {
        buf.push_str("</svg>");
        cmds[idx] = Cmd::Measure(Action::Dimension(C::Export(buf)));
    }
    captured
}
