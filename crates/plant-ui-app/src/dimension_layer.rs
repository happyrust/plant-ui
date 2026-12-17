//! MBD V2 → 单分支只读标注。保留源毫米，所有视角使用同一份求解结果。
//! 原位几何与三维参数一起交给覆盖层，场景变换只在投影时应用一次。

use bevy::math::Vec3;
use plant_mbd::contract::Vec3V2;
use plant_mbd::{MbdPrimitive, MbdV2LineSegment, MbdV2PipeData};
use plant_ui::mbd::{
    Drawing, IsolineInfo, Kind, Label as DimensionLabel, Line as DimensionLine, Presentation,
    Record, Running, TagStyle,
};
use std::collections::{HashMap, HashSet};

use crate::mbd_api::parse_refno as member_refno;

/// 弧采样的角步长（度）。整圆 72 段肉眼看不出棱，再细只会让大 BRAN 的顶点数白翻倍（计划 R2）。
const ARC_STEP_DEG: f32 = 5.0;
/// 虚线的真实长度节距（毫米），与无效 TUBI 诊断线同一量级。
const DASH_MM: f32 = 80.0;
const GAP_MM: f32 = 50.0;
/// 契约没给字高时的兜底：PML 校准值 `cheight = 25`（plant-mbd 箭头比例就锚在它上）。
const DEFAULT_CHEIGHT_MM: f32 = 25.0;
/// 小十字（`aid_point` / `weld_mark`）半长与字高的比。
const MARK_HALF_PER_CHEIGHT: f32 = 0.3;

pub fn prepare(
    refno: aios_core::RefU64,
    data: &MbdV2PipeData,
) -> Result<plant_ui::vm::DimensionsDataVm, crate::mbd_api::MbdError> {
    let drawing = map(data)?;
    let mut diagnostics = Vec::new();
    if drawing.records.is_empty() {
        diagnostics.push("本分支没有可显示的标注".into());
    }
    if let Some(kinds) = &data.meta.coverage {
        let missing: Vec<_> = [
            ("linear_dim", "长度"),
            ("angle_dim", "安装角"),
            ("label", "标签"),
            ("leader_line", "引线"),
            ("aid_line", "辅助线"),
            ("aid_text", "辅助文字"),
            ("weld_mark", "焊缝"),
            ("slope_mark", "坡度"),
        ]
        .into_iter()
        .filter(|(k, _)| !kinds.iter().any(|kind| kind == k))
        .map(|(_, name)| name)
        .collect();
        if !missing.is_empty() {
            diagnostics.push(format!("服务声明未覆盖：{}", missing.join("、")));
        }
    }
    diagnostics.extend(
        data.meta
            .notes
            .iter()
            .filter(|s| s.contains("/pipe"))
            .cloned(),
    );
    diagnostics.extend(data.issues.iter().map(crate::mbd_api::issue_text));
    Ok(plant_ui::vm::DimensionsDataVm {
        refno,
        primitives: data.primitives.len(),
        issues: data.issues.len(),
        layout_mode: data.meta.layout_mode.clone(),
        drawing: std::sync::Arc::new(drawing),
        diagnostics,
    })
}

/// 保留原位几何，另算出随相机变化的三维布局所需参数。只在所有图元
/// 都通过校验后发布 Drawing，避免只画出一部分尺寸。
pub fn map(data: &MbdV2PipeData) -> Result<Drawing, crate::mbd_api::MbdError> {
    let invalid = |msg: String| crate::mbd_api::MbdError::Contract { message: msg };
    let mut seen = HashSet::new();
    let mut members = HashSet::new();
    let mut drawing = Drawing::default();
    let mut lengths = vec![];
    if data.meta.cheight_mm.is_some_and(|h| !positive(h)) {
        return Err(invalid("标注包字高无效".into()));
    }
    for iso in data.meta.isolines.iter().flatten() {
        if !positive(iso.cheight_mm)
            || !iso.od_mm.is_finite()
            || iso.od_mm < 0.
            || drawing
                .isolines
                .insert(
                    iso.index,
                    IsolineInfo {
                        members: iso.members.len(),
                        height_mm: iso.cheight_mm,
                        od_mm: iso.od_mm,
                    },
                )
                .is_some()
        {
            return Err(invalid(format!("直段 {} 的参数或编号无效", iso.index)));
        }
        for member in &iso.members {
            if let Some(r) = member_refno(member) {
                members.insert(r);
            }
        }
    }
    for p in &data.primitives {
        if let MbdPrimitive::LinearDim {
            extension_lines, ..
        } = p
            && !extension_lines.is_empty()
        {
            let len = extension_lines
                .iter()
                .map(|l| Vec3::from(l.to).distance(Vec3::from(l.from)))
                .sum::<f32>()
                / extension_lines.len() as f32;
            if positive(len) {
                lengths.push(len);
            }
        }
    }
    lengths.sort_by(f32::total_cmp);
    let quartile = lengths.get(lengths.len() / 4).copied();
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for p in &data.primitives {
        use MbdPrimitive::*;
        let (kind, id, isoline, subject, function) = match p {
            LinearDim {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Linear, id, *isoline_idx, object_refno, function),
            AngleDim {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Angle, id, *isoline_idx, object_refno, function),
            Label {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Tag, id, *isoline_idx, object_refno, function),
            LeaderLine {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Leader, id, *isoline_idx, object_refno, function),
            SlopeMark {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Slope, id, *isoline_idx, object_refno, function),
            WeldMark {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Weld, id, *isoline_idx, object_refno, function),
            AidPoint {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Point, id, *isoline_idx, object_refno, function),
            AidLine {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Line, id, *isoline_idx, object_refno, function),
            AidArc {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Arc, id, *isoline_idx, object_refno, function),
            AidCircle {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Circle, id, *isoline_idx, object_refno, function),
            AidText {
                id,
                isoline_idx,
                object_refno,
                function,
                ..
            } => (Kind::Text, id, *isoline_idx, object_refno, function),
        };
        let mut function = function.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if id.trim().is_empty() || !seen.insert(id.as_str()) {
            return Err(invalid(format!("图元编号为空或重复：{id}")));
        }
        if let LinearDim {
            node_refnos: Some(nodes),
            ..
        } = p
        {
            members.extend(nodes.iter().filter_map(|n| member_refno(n)));
        }
        let object = match subject {
            Some(raw) => member_refno(raw),
            None => legacy_member(kind, id),
        };
        if let Some(r) = object {
            members.insert(r);
        }
        let iso = isoline.and_then(|i| drawing.isolines.get(&i));
        let group = iso.map(|i| i.height_mm).or(data.meta.cheight_mm);
        let (height, text_dir, text_up) = match p {
            Label {
                text_height_mm,
                text_dir,
                text_up,
                ..
            }
            | AngleDim {
                text_height_mm,
                text_dir,
                text_up,
                ..
            }
            | AidText {
                text_height_mm,
                text_dir,
                text_up,
                ..
            }
            | SlopeMark {
                text_height_mm,
                text_dir,
                text_up,
                ..
            } => (*text_height_mm, *text_dir, *text_up),
            LinearDim {
                text_height_mm,
                text_up,
                ..
            } => (*text_height_mm, None, *text_up),
            _ => (None, None, None),
        };
        let bad = || invalid(format!("图元 {id} 几何或文字参数无效，未显示本分支标注"));
        if height.is_some_and(|h| !positive(h))
            || [text_dir, text_up]
                .into_iter()
                .flatten()
                .any(|d| !Vec3::from(d).is_finite())
        {
            return Err(bad());
        }
        let Pieces { lines, mut labels } =
            pieces_of(p, group.unwrap_or(DEFAULT_CHEIGHT_MM)).ok_or_else(bad)?;
        let label = labels.pop();
        for v in lines
            .iter()
            .flat_map(|l| [l.from, l.to])
            .chain(label.iter().map(|l| l.anchor))
        {
            let v = Vec3::from(v);
            if !v.is_finite() {
                return Err(bad());
            }
            min = min.min(v);
            max = max.max(v);
        }
        let presentation = match p {
            AngleDim {
                center, leg_lines, ..
            } => Presentation::Angle {
                center: *center,
                arc_segments: lines.len() - leg_lines.len(),
            },
            LinearDim {
                sub_kind,
                start,
                end,
                extension_lines,
                arrow_lines,
                ..
            } => {
                if start == end {
                    return Err(bad());
                }
                let surface = iso.map(|i| i.od_mm).filter(|v| positive(*v)).or(quartile);
                let running = group
                    .zip(surface)
                    .and_then(|(h, od)| running(*start, extension_lines, h, od));
                Presentation::Linear {
                    running,
                    arrow_count: arrow_lines.len(),
                    small: sub_kind.as_deref() == Some("small"),
                    secondary: sub_kind.as_deref() == Some("atta"),
                }
            }
            Label { text, .. } => {
                let (style, legacy) = tag_info(id, text);
                function = function.or(legacy);
                Presentation::Tag {
                    style,
                    target: None,
                    away: None,
                    weld_point: None,
                }
            }
            WeldMark {
                position,
                weld_type,
                ..
            } => Presentation::Mark {
                position: *position,
                field: weld_type.as_deref() == Some("field"),
            },
            AidPoint { position, .. } => Presentation::Mark {
                position: *position,
                field: false,
            },
            AidLine { .. } if flow_id(id).is_some() => {
                function = function.or(Some(plant_mbd::flow::FUNCTION_FLOW));
                Presentation::Plain
            }
            _ => Presentation::Plain,
        };
        let detail = matches!(kind, Kind::Slope | Kind::Angle)
            || id.contains(":tag:branch-name")
            || id.contains(":skew:")
            || id.contains(":slope:")
            || angle_note_parent(id).is_some();
        let category = match kind {
            Kind::Tag if id.contains(":weld:number:") || function == Some("焊点") => Kind::Weld,
            Kind::Line | Kind::Text if id.contains(":slope:") => Kind::Slope,
            Kind::Text if angle_note_parent(id).is_some() => Kind::Angle,
            _ => kind,
        };
        drawing.records.push(Record {
            id: id.clone(),
            kind,
            category,
            function: function.map(str::to_owned),
            isoline,
            object,
            lines,
            label,
            presentation,
            text_dir,
            text_up,
            detail,
            height_mm: height.or(group),
            companion_of: None,
        });
    }
    if min.is_finite() && max.is_finite() {
        drawing.bounds_mm = Some([min.to_array(), max.to_array()]);
    }
    drawing.members = members.into_iter().collect();
    drawing.members.sort_unstable();
    pair_records(&mut drawing.records, &data.primitives);
    Ok(drawing)
}

// Web 的标签样式与旧包的 FUNCTION 兜底共用同一份图元类型判定。
fn tag_info(id: &str, text: &str) -> (TagStyle, Option<&'static str>) {
    use plant_mbd::tag::{FUNCTION_NAME_FRAME, FUNCTION_PIPE_NAME, tag_category};
    let kind = id
        .rsplit_once(":tag:")
        .and_then(|(_, tail)| tail.split(':').next());
    let by_text = || {
        if text
            .lines()
            .any(|s| s.starts_with("X ") || s.starts_with("Y ") || s.starts_with("PE "))
        {
            TagStyle::Card
        } else {
            TagStyle::Frame
        }
    };
    match kind {
        Some("connection") => (TagStyle::Card, Some(tag_category("ConnectionTag"))),
        Some("name") => (TagStyle::Frame, Some(FUNCTION_NAME_FRAME)),
        Some("elbo") => (TagStyle::Pill, Some(tag_category("ElboInformation"))),
        Some("bend") => (TagStyle::Pill, Some(tag_category("BendInformation"))),
        Some("elevation" | "tee") => (TagStyle::Pill, Some(tag_category("ElevationTag"))),
        Some("branch-name") => (TagStyle::Pill, Some(FUNCTION_PIPE_NAME)),
        Some("atta") => (by_text(), Some(tag_category("AttaTag"))),
        Some("atta-info") => (by_text(), Some(plant_mbd::FUNCTION_ATTA_INFO)),
        Some("cut-pipe") => (by_text(), Some(plant_mbd::cutpipe::FUNCTION_CUT_PIPE)),
        _ => (by_text(), None),
    }
}

// 旧包没有 object_refno。标签末段是构件号，自动焊点和焊号还会附带 #序号。
fn legacy_member(kind: Kind, id: &str) -> Option<aios_core::RefU64> {
    let suffix = match kind {
        Kind::Weld => id.rsplit_once(":weld:mark:")?.1,
        Kind::Tag => {
            if let Some((_, tag)) = id.rsplit_once(":tag:") {
                let (_, member) = tag.split_once(':').filter(|(name, _)| !name.is_empty())?;
                return member_refno(member);
            }
            id.rsplit_once(":weld:number:")?.1
        }
        _ => return None,
    };
    let member = match suffix.split_once('#') {
        Some((member, index)) if !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()) => {
            member
        }
        Some(_) => return None,
        None => suffix,
    };
    member_refno(member)
}

fn positive(n: f32) -> bool {
    n.is_finite() && n > 0.
}

fn running(
    start: Vec3V2,
    legs: &[MbdV2LineSegment],
    height_mm: f32,
    surface_mm: f32,
) -> Option<Running> {
    let [a, b] = legs else { return None };
    let start = Vec3::from(start);
    let (a, b) = if start.distance_squared(a.to.into()) <= start.distance_squared(b.to.into()) {
        (a, b)
    } else {
        (b, a)
    };
    let offset = Vec3::from(a.to) - Vec3::from(a.from);
    let length = (offset.length() + Vec3::from(b.to).distance(b.from.into())) * 0.5;
    let row = ((length - surface_mm) / (1.2 * height_mm)).round().max(0.);
    if a.from == b.from || !row.is_finite() {
        return None;
    }
    Some(Running {
        roots: [a.from, b.from],
        direction: offset.try_normalize()?.to_array(),
        surface_mm,
        row,
        height_mm,
    })
}

fn angle_note_parent(id: &str) -> Option<&str> {
    let (parent, n) = id.rsplit_once(":dirtext")?;
    n.parse::<usize>().ok().map(|_| parent)
}

// 与 Web 一致，根点相距不超过 0.1 mm 视作同一点。两个尺寸共用的连接点没有唯一外向。
const SAME_POINT_MM: f32 = 0.1;

fn away_from_pipe(target: Vec3V2, primitives: &[MbdPrimitive]) -> Option<Vec3V2> {
    let point = Vec3::from(target);
    let mut touching = primitives.iter().filter_map(|p| {
        let MbdPrimitive::LinearDim {
            extension_lines, ..
        } = p
        else {
            return None;
        };
        let i = extension_lines
            .iter()
            .position(|l| point.distance(l.from.into()) <= SAME_POINT_MM)?;
        Some((extension_lines, i))
    });
    let (lines, i) = touching.next()?;
    if touching.next().is_some() {
        return None;
    }
    let other = lines.get(if i == 0 { 1 } else { 0 })?;
    Some((point - Vec3::from(other.from)).try_normalize()?.to_array())
}

fn flow_id(id: &str) -> Option<(&str, usize)> {
    let (prefix, number) = id.rsplit_once(":flow:")?;
    Some((prefix, number.parse().ok()?))
}

// plant_mbd::flow::arrow_lines 依次输出杆、头部两翼、可选的尾部两翼。
// 用编号找相邻图元，再验证公共端点。缺翼、乱序或同段第二支箭头不能串组。
fn pair_flow(records: &mut [Record], ids: &HashMap<String, usize>, index: usize) {
    let r = &records[index];
    let Some((prefix, number)) = flow_id(&r.id) else {
        return;
    };
    let [shaft] = r.lines.as_slice() else { return };
    let shaft = *shaft;
    if shaft.from == shaft.to {
        return;
    }
    let pair = |n, tip| {
        let wing = |offset| {
            let i = *ids.get(&format!("{prefix}:flow:{}", number.checked_add(offset)?))?;
            let other = &records[i];
            let [line] = other.lines.as_slice() else {
                return None;
            };
            (other.kind == Kind::Line
                && other.function == r.function
                && other.isoline == r.isoline
                && line.from == tip
                && line.to != tip)
                .then_some(i)
        };
        Some([wing(n)?, wing(n + 1)?])
    };
    let Some(head) = pair(1, shaft.to) else {
        return;
    };
    let tail = pair(3, shaft.from);
    let part = |wing| Presentation::Flow {
        arrow: index,
        shaft,
        wing,
    };
    records[index].presentation = part(None);
    for [left, right] in std::iter::once(head).chain(tail) {
        records[left].presentation = part(Some(true));
        records[right].presentation = part(Some(false));
    }
}

fn pair_records(records: &mut Vec<Record>, primitives: &[MbdPrimitive]) {
    let mut consumed = HashSet::new();
    let ids: HashMap<_, _> = records
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.clone(), i))
        .collect();
    // 同一锚点可有多个标签。显式归属优先，避免前面的标签按距离抢走后面的引线。
    let fallback_leaders: Vec<_> = records
        .iter()
        .enumerate()
        .filter(|(_, r)| r.kind == Kind::Leader)
        .filter(|(_, r)| {
            !r.id
                .strip_suffix(":leader")
                .and_then(|id| ids.get(id))
                .is_some_and(|&i| records[i].kind == Kind::Tag && records[i].label.is_some())
        })
        .map(|(i, _)| i)
        .collect();
    for i in 0..records.len() {
        let r = &records[i];
        if r.kind == Kind::Line && r.function.as_deref() == Some(plant_mbd::flow::FUNCTION_FLOW) {
            pair_flow(records, &ids, i);
            continue;
        }
        if r.kind == Kind::Line
            && let Some((name, n)) = r.id.rsplit_once(":frame:")
            && n.parse::<usize>().is_ok()
            && let Some(&host) = ids.get(name)
            && records[host].kind == Kind::Tag
        {
            let frame = std::mem::take(&mut records[i].lines);
            records[host].lines.extend(frame);
            consumed.insert(i);
            continue;
        }
        let Some(label) = &r.label else { continue };
        if r.kind == Kind::Tag {
            let leader = ids
                .get(&format!("{}:leader", r.id))
                .copied()
                .filter(|j| records[*j].kind == Kind::Leader && !consumed.contains(j))
                .or_else(|| {
                    fallback_leaders.iter().copied().find(|j| {
                        !consumed.contains(j)
                            && Vec3::from(records[*j].lines[0].from).distance(label.anchor.into())
                                <= SAME_POINT_MM
                    })
                });
            if let Some(j) = leader {
                let target = records[j].lines[0].to;
                if let Presentation::Tag {
                    style,
                    target: t,
                    away,
                    ..
                } = &mut records[i].presentation
                {
                    *t = Some(target);
                    if *style == TagStyle::Card {
                        *away = away_from_pipe(target, primitives);
                    }
                }
                consumed.insert(j);
            } else if let Some((prefix, suffix)) = r.id.rsplit_once(":weld:number:")
                && let Some(&mark) = ids.get(&format!("{prefix}:weld:mark:{suffix}"))
                && records[mark].kind == Kind::Weld
                && let Presentation::Mark { position, .. } = records[mark].presentation
                && let Presentation::Tag { weld_point, .. } = &mut records[i].presentation
            {
                *weld_point = Some(position);
            }
        } else if r.kind == Kind::Text {
            let mut parent =
                r.id.strip_suffix(":dirtext")
                    .and_then(|id| ids.get(id).copied())
                    .filter(|j| records[*j].kind == Kind::Linear);
            if let Some(angle) = angle_note_parent(&r.id).and_then(|id| ids.get(id))
                && records[*angle].kind == Kind::Angle
            {
                parent = Some(*angle);
            }
            if r.id.contains(":adjustweld:") || r.function.as_deref() == Some("调整焊附加长度")
            {
                let distance =
                    |l: &DimensionLabel| Vec3::from(l.anchor).distance_squared(label.anchor.into());
                parent = records
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| d.kind == Kind::Linear && d.label.is_some())
                    .min_by(|(_, a), (_, b)| {
                        (a.isoline != r.isoline)
                            .cmp(&(b.isoline != r.isoline))
                            .then_with(|| {
                                distance(a.label.as_ref().unwrap())
                                    .total_cmp(&distance(b.label.as_ref().unwrap()))
                            })
                    })
                    .map(|(index, _)| index);
            }
            records[i].companion_of = parent.map(|j| records[j].id.clone());
        }
    }
    let mut index = 0;
    records.retain(|_| {
        let keep = !consumed.contains(&index);
        index += 1;
        keep
    });
}

/// 一个图元翻出来的线与字。
#[derive(Default)]
struct Pieces {
    lines: Vec<DimensionLine>,
    labels: Vec<DimensionLabel>,
}

impl Pieces {
    /// 记一条文字；空字符串不出字，锚点非有限回 None（整个图元丢弃）。
    fn label(&mut self, anchor: Vec3, text: &str) -> Option<()> {
        if !anchor.is_finite() {
            return None;
        }
        if !text.is_empty() {
            self.labels.push(DimensionLabel {
                anchor: anchor.to_array(),
                text: text.to_owned(),
            });
        }
        Some(())
    }
}

/// 一个图元的全部线段与文字；几何不合法回 None（整个图元丢弃）。
fn pieces_of(primitive: &MbdPrimitive, cheight: f32) -> Option<Pieces> {
    let mut pieces = Pieces::default();
    let out = &mut pieces.lines;
    match primitive {
        MbdPrimitive::LinearDim {
            start,
            end,
            text,
            extension_lines,
            arrow_lines,
            label_anchor,
            ..
        } => {
            push_line(out, *start, *end)?;
            push_segments(out, extension_lines)?;
            push_segments(out, arrow_lines)?;
            pieces.label(Vec3::from_array(*label_anchor), text)?;
        }
        MbdPrimitive::AngleDim {
            text,
            center,
            x_axis,
            normal,
            radius,
            start_angle_deg,
            sweep_angle_deg,
            leg_lines,
            label_anchor,
            ..
        } => {
            let frame = ArcFrame::new(*center, *x_axis, *normal, *radius)?;
            push_polyline(out, &frame.sample(*start_angle_deg, *sweep_angle_deg)?);
            push_segments(out, leg_lines)?;
            pieces.label(Vec3::from_array(*label_anchor), text)?;
        }
        MbdPrimitive::LeaderLine { start, end, .. } => {
            push_line(out, *start, *end)?;
        }
        // 坡度符号的字没有自己的锚点：PML 把它贴在符号旁边，这里取线段中点。
        MbdPrimitive::SlopeMark {
            start, end, text, ..
        } => {
            let (from, to) = finite_pair(*start, *end)?;
            out.push(line(from, to));
            pieces.label((from + to) * 0.5, text)?;
        }
        MbdPrimitive::AidLine {
            start, end, style, ..
        } => {
            let (from, to) = finite_pair(*start, *end)?;
            if is_dashed(style.as_deref()) {
                if from.distance(to) / (DASH_MM + GAP_MM) > 100_000. {
                    return None;
                }
                push_dashed(out, from, to);
            } else {
                out.push(line(from, to));
            }
        }
        MbdPrimitive::AidArc {
            center,
            x_axis,
            normal,
            radius,
            start_angle_deg,
            sweep_angle_deg,
            ..
        } => {
            let frame = ArcFrame::new(*center, *x_axis, *normal, *radius)?;
            push_polyline(out, &frame.sample(*start_angle_deg, *sweep_angle_deg)?);
        }
        MbdPrimitive::AidCircle {
            center,
            normal,
            radius,
            ..
        } => {
            let frame = ArcFrame::circle(*center, *normal, *radius)?;
            push_polyline(out, &frame.sample(0.0, 360.0)?);
        }
        MbdPrimitive::AidPoint { position, .. } | MbdPrimitive::WeldMark { position, .. } => {
            push_mark(out, *position, cheight * MARK_HALF_PER_CHEIGHT)?;
        }
        MbdPrimitive::Label { text, position, .. }
        | MbdPrimitive::AidText { text, position, .. } => {
            pieces.label(Vec3::from_array(*position), text)?;
        }
    }
    Some(pieces)
}

fn line(from: Vec3, to: Vec3) -> DimensionLine {
    DimensionLine {
        from: from.to_array(),
        to: to.to_array(),
    }
}

/// 两端都有限才算一条线。
fn finite_pair(from: Vec3V2, to: Vec3V2) -> Option<(Vec3, Vec3)> {
    let from = Vec3::from_array(from);
    let to = Vec3::from_array(to);
    (from.is_finite() && to.is_finite()).then_some((from, to))
}

fn push_line(out: &mut Vec<DimensionLine>, from: Vec3V2, to: Vec3V2) -> Option<()> {
    let (from, to) = finite_pair(from, to)?;
    out.push(line(from, to));
    Some(())
}

fn push_segments(out: &mut Vec<DimensionLine>, segments: &[MbdV2LineSegment]) -> Option<()> {
    for segment in segments {
        push_line(out, segment.from, segment.to)?;
    }
    Some(())
}

fn push_polyline(out: &mut Vec<DimensionLine>, points: &[Vec3]) {
    out.extend(points.windows(2).map(|pair| line(pair[0], pair[1])));
}

/// 真实长度虚线：与无效 TUBI 诊断线同一套切法——两端都落在线段端点上，短于一个节距的
/// 线退化成一整条，不会彻底消失。
fn push_dashed(out: &mut Vec<DimensionLine>, from: Vec3, to: Vec3) {
    let length = from.distance(to);
    if !length.is_finite() || length <= DASH_MM + GAP_MM {
        out.push(line(from, to));
        return;
    }
    let count = ((length + GAP_MM) / (DASH_MM + GAP_MM)).ceil().max(2.0) as usize;
    let dash = (length - GAP_MM * (count - 1) as f32) / count as f32;
    let dir = (to - from) / length;
    for index in 0..count {
        let start = index as f32 * (dash + GAP_MM);
        out.push(line(from + dir * start, from + dir * (start + dash)));
    }
}

fn is_dashed(style: Option<&str>) -> bool {
    matches!(style, Some("dashed" | "dash_dot"))
}

/// 位置上的小十字：三轴各一段，半长 `half`。
fn push_mark(out: &mut Vec<DimensionLine>, position: Vec3V2, half: f32) -> Option<()> {
    let center = Vec3::from_array(position);
    if !center.is_finite() || !half.is_finite() || half <= 0.0 {
        return None;
    }
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        out.push(line(center - axis * half, center + axis * half));
    }
    Some(())
}

/// ADR-0011 的弧框架：`center` 弧心，`x` 0° 方向，`y = normal × x`，正扫角从 `x` 转向 `y`。
struct ArcFrame {
    center: Vec3,
    x: Vec3,
    y: Vec3,
    radius: f32,
}

impl ArcFrame {
    /// 契约要求 `x_axis ⟂ normal` 且都是单位向量，但前端仍自己保证：对 `normal` 归一、对
    /// `x_axis` 做一次 Gram-Schmidt——产出方哪天差了千分之一，弧也不该歪成椭圆。
    fn new(center: Vec3V2, x_axis: Vec3V2, normal: Vec3V2, radius: f32) -> Option<Self> {
        let center = Vec3::from_array(center);
        if !center.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return None;
        }
        let normal = Vec3::from_array(normal);
        let x_axis = Vec3::from_array(x_axis);
        if !normal.is_finite() || !x_axis.is_finite() {
            return None;
        }
        let n = normal.try_normalize()?;
        let x = (x_axis - n * x_axis.dot(n)).try_normalize()?;
        Some(Self {
            center,
            x,
            y: n.cross(x),
            radius,
        })
    }

    /// 整圆没有面内参考轴：随便取一个与法向不平行的轴叉出来当 0° 方向，反正从哪儿起画都是同一个圆。
    fn circle(center: Vec3V2, normal: Vec3V2, radius: f32) -> Option<Self> {
        let n = Vec3::from_array(normal);
        if !n.is_finite() {
            return None;
        }
        let n = n.try_normalize()?;
        let helper = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
        Self::new(center, n.cross(helper).to_array(), n.to_array(), radius)
    }

    /// 从 `start_deg` 起、扫 `sweep_deg`（度，正向 `x → y`）采样成折线顶点。扫角非正或非有限
    /// 回 None；超过 360 按整圆封顶，整圆的收尾顶点直接取首顶点，闭合处不留浮点缝。
    fn sample(&self, start_deg: f32, sweep_deg: f32) -> Option<Vec<Vec3>> {
        if !start_deg.is_finite() || !sweep_deg.is_finite() || sweep_deg <= 0.0 {
            return None;
        }
        let sweep = sweep_deg.min(360.0);
        let segments = ((sweep / ARC_STEP_DEG).ceil() as usize).max(1);
        let mut points: Vec<Vec3> = (0..=segments)
            .map(|index| {
                let angle = (start_deg + sweep * index as f32 / segments as f32).to_radians();
                self.center + (self.x * angle.cos() + self.y * angle.sin()) * self.radius
            })
            .collect();
        if sweep >= 360.0 {
            points[segments] = points[0];
        }
        Some(points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plant_mbd::MbdV2Meta;
    // 单图元测试刻意不经整包校验，以便独立检查无效图元不会留下半截几何。
    #[derive(Default)]
    struct Mapped {
        batch: Pieces,
        skipped: usize,
    }

    fn batch_of(data: &MbdV2PipeData) -> Mapped {
        let mut mapped = Mapped::default();
        for primitive in &data.primitives {
            if let Some(pieces) = pieces_of(
                primitive,
                data.meta.cheight_mm.unwrap_or(DEFAULT_CHEIGHT_MM),
            ) {
                mapped.batch.lines.extend(pieces.lines);
                mapped.batch.labels.extend(pieces.labels);
            } else {
                mapped.skipped += 1;
            }
        }
        mapped
    }

    #[test]
    fn web_pipe_fixture_keeps_its_solver_values_and_pairs_all_fourteen_leaders() {
        // plant3d-web 12a36841, src/fixtures/mbd-v2/live-isodim-24381-145018.json
        let data: MbdV2PipeData =
            serde_json::from_str(include_str!("../tests/fixtures/mbd-24381-145018.json")).unwrap();
        let ready = prepare("24381/145018".parse().unwrap(), &data).unwrap();
        assert_eq!(ready.primitives, 77);
        let records = &ready.drawing.records;
        assert_eq!(records.len(), 63);
        assert_eq!(
            records
                .iter()
                .filter(|r| matches!(
                    r.presentation,
                    Presentation::Tag {
                        target: Some(_),
                        ..
                    }
                ))
                .count(),
            14
        );
        assert_eq!(records.iter().filter(|r| r.kind == Kind::Leader).count(), 0);
        assert_eq!(
            records.iter().filter(|r| r.kind == Kind::Linear).count(),
            18
        );
        let first = records
            .iter()
            .find(|r| r.id.ends_with(":main:Head--24381_145019"))
            .unwrap();
        assert_eq!(first.label.as_ref().unwrap().text, "1834.19");
        assert!(matches!(
            first.presentation,
            Presentation::Linear {
                running: Some(_),
                ..
            }
        ));
        assert!(ready.drawing.bounds_mm.is_some());
    }

    #[test]
    fn functions_come_from_the_solver_or_a_recognized_legacy_tag() {
        let raw = serde_json::json!([
            {"kind":"label","id":"p:tag:elbo:1","function":"  自定义说明  ","position":[1,1,0],"text":"90°"},
            {"kind":"label","id":"p:tag:connection:Head","function":"   ","position":[1,1,0],"text":"X 20"},
            {"kind":"label","id":"p:tag:elbo:2","position":[1,1,0],"text":"89°"},
            {"kind":"label","id":"p:tag:name:3","position":[1,1,0],"text":"V1"},
            {"kind":"label","id":"p:tag:bend:4","position":[1,1,0],"text":"90°"},
            {"kind":"label","id":"p:tag:tee:5","position":[1,1,0],"text":"PE 1"},
            {"kind":"label","id":"p:tag:elevation:6","position":[1,1,0],"text":"PE 2"},
            {"kind":"label","id":"p:tag:branch-name","position":[1,1,0],"text":"Copy"},
            {"kind":"label","id":"p:tag:other:7","position":[1,1,0],"text":"unknown"},
            {"kind":"aid_line","id":"p:flow:1","function":"流向","start":[1,2,0],"end":[3,2,0]}
        ]);
        let drawing = map(&data(serde_json::from_value(raw).unwrap(), None)).unwrap();
        assert_eq!(
            drawing
                .records
                .iter()
                .map(|r| r.function.as_deref())
                .collect::<Vec<_>>(),
            [
                Some("自定义说明"),
                Some("连接信息"),
                Some("弯头信息"),
                Some("位号"),
                Some("弯管信息"),
                Some("标高"),
                Some("标高"),
                Some("管道名称"),
                None,
                Some("流向")
            ]
        );
    }

    #[test]
    fn flow_lines_keep_their_ids_and_group_only_complete_arrowheads() {
        let line = |n: usize, a: i32, b: i32, side: i32| {
            serde_json::json!({
                "kind":"aid_line", "id":format!("pipe:isoline:1:flow:{n}"), "isoline_idx":1,
                "start":[a,0,0], "end":[b,side,0]
            })
        };
        let raw = serde_json::json!([
            line(1, 24, 19, 3),
            line(2, 24, 19, -3),
            line(0, 0, 24, 0),
            line(3, 0, 5, 3),
            line(4, 0, 5, -3),
            line(5, 100, 124, 0),
            line(6, 124, 119, 3),
            line(7, 124, 119, -3),
            line(8, 200, 224, 0),
            line(9, 224, 219, 3),
            line(10, 234, 219, -3)
        ]);
        let drawing = map(&data(serde_json::from_value(raw).unwrap(), Some(8.))).unwrap();
        assert_eq!(drawing.records.len(), 11);
        let group = |i: usize| {
            let r = &drawing.records[i];
            assert_eq!(r.function.as_deref(), Some("流向"));
            match r.presentation {
                Presentation::Flow { arrow, wing, .. } => Some((arrow, wing)),
                Presentation::Plain => None,
                _ => panic!(),
            }
        };
        assert_eq!(group(2), Some((2, None)));
        for i in [0, 3] {
            assert_eq!(group(i), Some((2, Some(true))));
            assert_eq!(group(i + 1), Some((2, Some(false))));
        }
        assert_eq!(group(5), Some((5, None)));
        assert_eq!(group(6), Some((5, Some(true))));
        assert_eq!(group(7), Some((5, Some(false))));
        for i in 8..11 {
            assert_eq!(group(i), None)
        }
    }

    #[test]
    fn tree_links_use_real_objects_and_unambiguous_legacy_tag_ids() {
        let raw = serde_json::json!([
            {"kind":"label","id":"a:tag:name:24381_7","position":[1,1,0],"text":"V-01"},
            {"kind":"label","id":"b:tag:tee:24381_8","object_refno":"Head~24381_8","position":[1,1,0],"text":"T-01"},
            {"kind":"label","id":"c","object_refno":"=24381/9","position":[1,1,0],"text":"X 100"},
        ]);
        let drawing = map(&data(serde_json::from_value(raw).unwrap(), None)).unwrap();
        assert_eq!(
            drawing.records.iter().map(|r| r.object).collect::<Vec<_>>(),
            [member_refno("24381/7"), None, member_refno("24381/9")]
        );
        assert_eq!(drawing.members.len(), 2);
    }

    #[test]
    fn legacy_weld_links_use_the_member_without_the_weld_index() {
        let raw = serde_json::json!([
            {"kind":"weld_mark","id":"p:weld:mark:24381_146980","position":[1,2,3]},
            {"kind":"weld_mark","id":"p:weld:mark:24381_145032#17","position":[3,2,1]},
            {"kind":"label","id":"p:weld:number:24381_145032#17","position":[5,5,5],"text":"A18"},
            {"kind":"weld_mark","id":"p:weld:mark:24381_1","object_refno":"24381/2","position":[1,2,3]},
            {"kind":"label","id":"p:weld:number:Head#0","position":[1,1,0],"text":"M1"},
            {"kind":"weld_mark","id":"p:weld:mark:Tail#1","position":[1,1,0]},
            {"kind":"weld_mark","id":"p:weld:mark:Head~24381_3#0","position":[1,1,0]},
            {"kind":"weld_mark","id":"p:weld:mark:24381_4#bad","position":[1,1,0]},
            {"kind":"label","id":"p:tag:name:extra:24381_5","position":[1,1,0],"text":"V-01"}
        ]);
        let drawing = map(&data(serde_json::from_value(raw).unwrap(), None)).unwrap();
        assert_eq!(
            drawing.records.iter().map(|r| r.object).collect::<Vec<_>>(),
            [
                member_refno("24381/146980"),
                member_refno("24381/145032"),
                member_refno("24381/145032"),
                member_refno("24381/2"),
                None,
                None,
                None,
                None,
                None,
            ]
        );
        assert_eq!(drawing.members.len(), 3);
    }

    #[test]
    fn named_frame_and_geometric_leader_are_attached_only_once() {
        let raw = serde_json::json!([
            {"kind":"aid_line","id":"n:frame:0","start":[1,2,0],"end":[3,2,0]},
            {"kind":"leader_line","id":"line","start":[1,1.03,0],"end":[8,9,0]},
            {"kind":"label","id":"n","position":[1,1,0],"text":"V-01"},
            {"kind":"label","id":"other","position":[1,1,0],"text":"V-02"},
            {"kind":"aid_line","id":"loose","start":[1,1,0],"end":[1,2,0]}
        ]);
        let drawing = map(&data(serde_json::from_value(raw).unwrap(), None)).unwrap();
        assert_eq!(drawing.records.len(), 3);
        assert_eq!(drawing.records[0].lines.len(), 1);
        assert!(matches!(
            drawing.records[0].presentation,
            Presentation::Tag {
                style: TagStyle::Frame,
                target: Some([8., 9., 0.]),
                ..
            }
        ));
        assert!(matches!(
            drawing.records[1].presentation,
            Presentation::Tag { target: None, .. }
        ));
        assert_eq!(drawing.records[2].kind, Kind::Line);
    }

    #[test]
    fn only_open_connection_cards_have_an_outward_pipe_direction() {
        let main = linear(
            [0., 5., 0.],
            [100., 5., 0.],
            vec![
                seg([0., 0., 0.], [0., 5., 0.]),
                seg([100., 0., 0.], [100., 5., 0.]),
            ],
            vec![],
        );
        let mut items = vec![main.clone()];
        items.extend(serde_json::from_value::<Vec<MbdPrimitive>>(serde_json::json!([
            {"id":"p:tag:connection:Head","kind":"label","position":[80,10,0],"text":"X 0"},
            {"id":"p:tag:connection:Head:leader","kind":"leader_line","start":[80,10,0],"end":[0,0,0]}
        ])).unwrap());
        let drawing = map(&data(items, None)).unwrap();
        assert!(matches!(
            drawing.records[1].presentation,
            Presentation::Tag {
                away: Some([-1., 0., 0.]),
                ..
            }
        ));
        assert_eq!(
            away_from_pipe([100.05, 0., 0.], &[main.clone()]),
            Some([1., 0., 0.])
        );
        assert_eq!(away_from_pipe([100.2, 0., 0.], &[main.clone()]), None);
        assert_eq!(away_from_pipe([0.; 3], &[main.clone(), main]), None);
    }

    #[test]
    fn shared_anchor_reserves_the_named_leader_for_its_own_label() {
        let raw = serde_json::json!([
            {"kind":"label","id":"first","position":[1,1,0],"text":"A1"},
            {"kind":"leader_line","id":"second:leader","start":[1,1,0],"end":[8,9,0]},
            {"kind":"label","id":"second","position":[1,1,0],"text":"A2"},
            {"kind":"leader_line","id":"fallback","start":[1,1,0],"end":[3,4,0]}
        ]);
        let drawing = map(&data(serde_json::from_value(raw).unwrap(), None)).unwrap();
        assert_eq!(drawing.records.len(), 2);
        for (record, expected) in drawing.records.iter().zip([[3., 4., 0.], [8., 9., 0.]]) {
            assert!(
                matches!(
                    record.presentation,
                    Presentation::Tag { target: Some(t), .. } if t == expected
                ),
                "{}",
                record.id
            );
        }
    }

    #[test]
    fn adjusted_weld_and_direction_notes_keep_their_parent() {
        let mut items = vec![linear([0., 0., 0.], [1000., 0., 0.], vec![], vec![])];
        items.extend(serde_json::from_value::<Vec<MbdPrimitive>>(serde_json::json!([
            {"kind":"aid_text","id":"d1:dirtext","position":[525,0,0],"text":"E"},
            {"kind":"aid_text","id":"add","function":"调整焊附加长度","position":[510,0,0],"text":"+50"},
            {"kind":"angle_dim","id":"tilt","center":[0,0,0],"normal":[0,0,1],"x_axis":[1,0,0],"radius":5,"text":"45°","start_angle_deg":0,"sweep_angle_deg":45,"label_anchor":[0,6,0],"leg_lines":[]},
            {"kind":"aid_text","id":"tilt:dirtext1","position":[0,7,0],"text":"-X"}
        ])).unwrap());
        let drawing = map(&data(items, Some(25.))).unwrap();
        assert_eq!(drawing.records[1].companion_of.as_deref(), Some("d1"));
        assert_eq!(drawing.records[2].companion_of.as_deref(), Some("d1"));
        assert_eq!(drawing.records[4].companion_of.as_deref(), Some("tilt"));
        assert!(matches!(
            drawing.records[3].presentation,
            Presentation::Angle {
                arc_segments: 9,
                ..
            }
        ));
        assert!(drawing.records[4].detail);
        assert_eq!(drawing.records[4].category, Kind::Angle);
    }

    #[test]
    fn weld_numbers_use_the_matching_mark_only_in_3d_and_slope_lines_follow_the_slope() {
        let raw = serde_json::json!([
            {"kind":"label","id":"p:weld:number:Head#0","position":[5,5,5],"text":"M1"},
            {"kind":"weld_mark","id":"p:weld:mark:Head#0","position":[1,2,3]},
            {"kind":"aid_line","id":"p:slope:rise:H","start":[0,0,0],"end":[0,2,0]},
            {"kind":"label","id":"p:weld:number:Tail#1","position":[8,8,8],"text":"A2"},
            {"kind":"leader_line","id":"p:weld:number:Tail#1:leader","start":[8,8,8],"end":[0,1,2]}
        ]);
        let drawing = map(&data(serde_json::from_value(raw).unwrap(), None)).unwrap();
        let records = &drawing.records;
        assert_eq!(records.len(), 4);
        assert_eq!(records[0].category, Kind::Weld);
        assert_eq!(records[1].category, Kind::Weld);
        assert_eq!(records[2].category, Kind::Slope);
        assert!(matches!(
            records[0].presentation,
            Presentation::Tag {
                target: None,
                weld_point: Some([1., 2., 3.]),
                ..
            }
        ));
        assert!(matches!(
            records[3].presentation,
            Presentation::Tag {
                target: Some([0., 1., 2.]),
                weld_point: None,
                ..
            }
        ));
    }

    #[test]
    fn mapping_fails_atomically_and_empty_is_not_a_failure() {
        let line = linear([0.; 3], [1., 0., 0.], vec![], vec![]);
        let bad = linear([1.; 3], [f32::NAN, 0., 0.], vec![], vec![]);
        assert!(map(&data(vec![bad], None)).is_err());
        assert!(map(&data(vec![line.clone(), line], None)).is_err());
        let blank = prepare(aios_core::RefU64(1), &data(vec![], None)).unwrap();
        assert!(blank.drawing.records.is_empty());
        assert!(blank.drawing.bounds_mm.is_none());
        assert!(!blank.diagnostics.is_empty());
    }

    #[test]
    fn reversed_extension_order_and_isoline_metadata_determine_the_row() {
        let mut dim = linear(
            [0., 130., 0.],
            [1000., 130., 0.],
            vec![
                seg([1000., 0., 0.], [1000., 130., 0.]),
                seg([0.; 3], [0., 130., 0.]),
            ],
            vec![],
        );
        if let MbdPrimitive::LinearDim {
            isoline_idx,
            text_height_mm,
            ..
        } = &mut dim
        {
            *isoline_idx = Some(7);
            *text_height_mm = Some(35.);
        }
        let mut package = data(vec![dim], Some(50.));
        package.meta.isolines = Some(
            serde_json::from_value(serde_json::json!([
                {"index":7,"members":["24381_145019"],"cheight_mm":25,"od_mm":100}
            ]))
            .unwrap(),
        );
        let drawing = map(&package).unwrap();
        assert_eq!(
            drawing.isolines.get(&7),
            Some(&IsolineInfo {
                members: 1,
                height_mm: 25.,
                od_mm: 100.,
            })
        );
        let r = &drawing.records[0];
        let Presentation::Linear {
            running: Some(run), ..
        } = r.presentation
        else {
            panic!("expected 3D")
        };
        assert_eq!(run.roots[0], [0.; 3]);
        assert_eq!(run.direction, [0., 1., 0.]);
        assert_eq!(
            (run.row, run.surface_mm, run.height_mm, r.height_mm),
            (1., 100., 25., Some(35.))
        );
    }

    fn data(primitives: Vec<MbdPrimitive>, cheight_mm: Option<f32>) -> MbdV2PipeData {
        MbdV2PipeData {
            primitives,
            meta: MbdV2Meta {
                cheight_mm,
                ..Default::default()
            },
            ..MbdV2PipeData::empty("1_1", "1_1")
        }
    }

    fn seg(from: Vec3V2, to: Vec3V2) -> MbdV2LineSegment {
        MbdV2LineSegment { from, to }
    }

    fn linear(
        start: Vec3V2,
        end: Vec3V2,
        extension_lines: Vec<MbdV2LineSegment>,
        arrow_lines: Vec<MbdV2LineSegment>,
    ) -> MbdPrimitive {
        MbdPrimitive::LinearDim {
            id: "d1".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            start,
            end,
            text: "1000".into(),
            sub_kind: None,
            extension_lines,
            arrow_lines,
            label_anchor: [500.0, 0.0, 0.0],
            reference: None,
            text_height_mm: None,
            text_up: None,
        }
    }

    /// 尺寸线 = 主线 + 延长线 + 箭头，按这个顺序全进批次；文字不出线。
    #[test]
    fn a_linear_dim_becomes_its_line_extension_and_arrow_segments() {
        let dim = linear(
            [0.0, 0.0, 0.0],
            [1000.0, 0.0, 0.0],
            vec![seg([0.0, 0.0, 0.0], [0.0, 0.0, 200.0])],
            vec![
                seg([0.0, 0.0, 0.0], [24.0, 7.0, 0.0]),
                seg([0.0, 0.0, 0.0], [24.0, -7.0, 0.0]),
            ],
        );
        let mapped = batch_of(&data(vec![dim], Some(25.0)));
        assert_eq!(mapped.skipped, 0);
        let lines = &mapped.batch.lines;
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].from, [0.0, 0.0, 0.0]);
        assert_eq!(lines[0].to, [1000.0, 0.0, 0.0]);
        assert_eq!(lines[1].to, [0.0, 0.0, 200.0]);
        assert_eq!(lines[2].to, [24.0, 7.0, 0.0]);
        assert_eq!(lines[3].to, [24.0, -7.0, 0.0]);
        // 尺寸数值落在求解器给的 label_anchor 上，不自己算中点。
        assert_eq!(
            mapped.batch.labels,
            vec![DimensionLabel {
                anchor: [500.0, 0.0, 0.0],
                text: "1000".into(),
            }]
        );
    }

    /// 文字的锚点：`label` / `aid_text` 用自己的 `position`，`slope_mark` 取线段中点，
    /// `angle_dim` 用 `label_anchor`；空字符串不出字；锚点非有限整个图元丢掉并计数。
    #[test]
    fn labels_sit_on_their_anchors_and_bad_anchors_drop_the_primitive() {
        let mapped = batch_of(&data(
            vec![
                MbdPrimitive::Label {
                    id: "lb".into(),
                    object_refno: None,
                    isoline_idx: None,
                    function: None,
                    node_refnos: None,
                    chain_id: None,
                    chain_seq: None,
                    text: "/PIPE-1".into(),
                    position: [1.0, 2.0, 3.0],
                    text_height_mm: None,
                    text_dir: None,
                    text_up: None,
                },
                MbdPrimitive::AidText {
                    id: "t".into(),
                    object_refno: None,
                    isoline_idx: None,
                    function: None,
                    node_refnos: None,
                    chain_id: None,
                    chain_seq: None,
                    text: "N".into(),
                    position: [4.0, 5.0, 6.0],
                    text_height_mm: None,
                    text_dir: None,
                    text_up: None,
                },
                MbdPrimitive::SlopeMark {
                    id: "s".into(),
                    object_refno: None,
                    isoline_idx: None,
                    function: None,
                    node_refnos: None,
                    chain_id: None,
                    chain_seq: None,
                    text: "1:100".into(),
                    start: [0.0, 0.0, 0.0],
                    end: [200.0, 0.0, 100.0],
                    text_height_mm: None,
                    text_dir: None,
                    text_up: None,
                },
                MbdPrimitive::AidText {
                    id: "empty".into(),
                    object_refno: None,
                    isoline_idx: None,
                    function: None,
                    node_refnos: None,
                    chain_id: None,
                    chain_seq: None,
                    text: String::new(),
                    position: [0.0; 3],
                    text_height_mm: None,
                    text_dir: None,
                    text_up: None,
                },
                MbdPrimitive::Label {
                    id: "bad".into(),
                    object_refno: None,
                    isoline_idx: None,
                    function: None,
                    node_refnos: None,
                    chain_id: None,
                    chain_seq: None,
                    text: "x".into(),
                    position: [f32::NAN, 0.0, 0.0],
                    text_height_mm: None,
                    text_dir: None,
                    text_up: None,
                },
                linear([0.0; 3], [10.0, 0.0, 0.0], vec![], vec![]),
            ],
            None,
        ));
        assert_eq!(mapped.skipped, 1, "只有 NaN 锚点那条 label 被丢");
        let texts: Vec<(&str, [f32; 3])> = mapped
            .batch
            .labels
            .iter()
            .map(|l| (l.text.as_str(), l.anchor))
            .collect();
        assert_eq!(
            texts,
            vec![
                ("/PIPE-1", [1.0, 2.0, 3.0]),
                ("N", [4.0, 5.0, 6.0]),
                ("1:100", [100.0, 0.0, 50.0]),
                ("1000", [500.0, 0.0, 0.0]),
            ]
        );
        // 坡度符号自己那条线照出。
        assert_eq!(mapped.batch.lines.len(), 2);

        // 尺寸线的锚点坏了：线也不画，整个图元丢。
        let bad_anchor = MbdPrimitive::LinearDim {
            id: "d".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            start: [0.0; 3],
            end: [10.0, 0.0, 0.0],
            text: "10".into(),
            sub_kind: None,
            extension_lines: vec![],
            arrow_lines: vec![],
            label_anchor: [0.0, f32::INFINITY, 0.0],
            reference: None,
            text_height_mm: None,
            text_up: None,
        };
        let mapped = batch_of(&data(vec![bad_anchor], None));
        assert_eq!(mapped.skipped, 1);
        assert!(mapped.batch.lines.is_empty() && mapped.batch.labels.is_empty());
    }

    /// 少一条箭头的尺寸线看着像量到了别处：任何一段不合法，整个图元丢掉并计数。
    #[test]
    fn a_dimension_with_one_bad_piece_is_dropped_whole() {
        let bad_arrow = linear(
            [0.0; 3],
            [1000.0, 0.0, 0.0],
            vec![],
            vec![seg([0.0; 3], [f32::NAN, 7.0, 0.0])],
        );
        let good = MbdPrimitive::LeaderLine {
            id: "l".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            start: [0.0; 3],
            end: [0.0, 0.0, 300.0],
        };
        let mapped = batch_of(&data(vec![bad_arrow, good], None));
        assert_eq!(mapped.skipped, 1);
        assert_eq!(mapped.batch.lines.len(), 1);
        assert_eq!(mapped.batch.lines[0].to, [0.0, 0.0, 300.0]);
    }

    /// 虚线切成真实长度的段：两端落在原线段端点上，段与段之间有缝；实线与短线保持一条。
    #[test]
    fn dashed_aid_lines_are_cut_into_real_length_dashes() {
        let aid = |style: Option<&str>, length: f32| MbdPrimitive::AidLine {
            id: "a".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            start: [0.0; 3],
            end: [length, 0.0, 0.0],
            style: style.map(str::to_owned),
        };
        let dashed = batch_of(&data(vec![aid(Some("dashed"), 1000.0)], None))
            .batch
            .lines;
        assert!(dashed.len() > 2, "{dashed:?}");
        assert_eq!(dashed.first().unwrap().from, [0.0; 3]);
        assert!((dashed.last().unwrap().to[0] - 1000.0).abs() < 1e-3);
        for pair in dashed.windows(2) {
            assert!(pair[1].from[0] > pair[0].to[0], "段间要有缝：{pair:?}");
        }
        assert_eq!(
            batch_of(&data(vec![aid(Some("dash_dot"), 1000.0)], None))
                .batch
                .lines
                .len(),
            dashed.len(),
            "dash_dot 首版按 dashed 画"
        );
        assert_eq!(
            batch_of(&data(vec![aid(Some("solid"), 1000.0)], None))
                .batch
                .lines
                .len(),
            1
        );
        assert_eq!(
            batch_of(&data(vec![aid(None, 1000.0)], None))
                .batch
                .lines
                .len(),
            1
        );
        // 短于一个节距：退化成一整条，不会彻底消失。
        assert_eq!(
            batch_of(&data(vec![aid(Some("dashed"), 100.0)], None))
                .batch
                .lines
                .len(),
            1
        );
    }

    /// 弧按框架采样：起终点落在 `start` / `start + sweep` 的方向上，半径处处相等，正扫角从
    /// `x_axis` 转向 `normal × x_axis`；整圆首尾闭合；`angle_dim` 的两条腿跟在弧后面。
    #[test]
    fn arcs_are_sampled_on_the_adr_0011_frame() {
        let arc = MbdPrimitive::AidArc {
            id: "arc".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            center: [100.0, 200.0, 300.0],
            x_axis: [1.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            radius: 50.0,
            start_angle_deg: 0.0,
            sweep_angle_deg: 90.0,
            style: None,
        };
        let lines = batch_of(&data(vec![arc], None)).batch.lines;
        assert_eq!(lines.len(), 18, "90° / 5° = 18 段");
        assert_eq!(lines[0].from, [150.0, 200.0, 300.0]);
        let end = Vec3::from_array(lines.last().unwrap().to);
        assert!(
            end.abs_diff_eq(Vec3::new(100.0, 250.0, 300.0), 1e-3),
            "{end}"
        );
        for l in &lines {
            let r = Vec3::from_array(l.to).distance(Vec3::new(100.0, 200.0, 300.0));
            assert!((r - 50.0).abs() < 1e-3, "{r}");
        }

        let circle = MbdPrimitive::AidCircle {
            id: "c".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            center: [0.0; 3],
            normal: [0.0, 1.0, 0.0],
            radius: 10.0,
            style: None,
        };
        let lines = batch_of(&data(vec![circle], None)).batch.lines;
        assert_eq!(lines.len(), 72);
        assert_eq!(lines.first().unwrap().from, lines.last().unwrap().to);
        for l in &lines {
            assert!(l.to[1].abs() < 1e-4, "整圆要躺在法向的垂面里：{l:?}");
        }

        let angle = MbdPrimitive::AngleDim {
            id: "ang".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            text: "45°".into(),
            center: [0.0; 3],
            // 故意给一个不正交、不归一的 x 轴：Gram-Schmidt 要把它扶正。
            x_axis: [2.0, 0.0, 0.5],
            normal: [0.0, 0.0, 2.0],
            radius: 100.0,
            start_angle_deg: 0.0,
            sweep_angle_deg: 45.0,
            leg_lines: vec![seg([0.0; 3], [150.0, 0.0, 0.0])],
            label_anchor: [0.0; 3],
            sub_kind: None,
            text_height_mm: None,
            text_dir: None,
            text_up: None,
        };
        let lines = batch_of(&data(vec![angle], None)).batch.lines;
        assert_eq!(lines.len(), 9 + 1);
        assert_eq!(lines[0].from, [100.0, 0.0, 0.0], "x 轴扶正后 0° 落在 +X 上");
        assert_eq!(lines[9].to, [150.0, 0.0, 0.0]);
    }

    /// 半径非正、法向退化、扫角非正：整个弧丢掉并计数，不画一个点或一条乱线。
    #[test]
    fn degenerate_arcs_are_dropped_and_counted() {
        let arc = |radius: f32, normal: Vec3V2, sweep: f32| MbdPrimitive::AidArc {
            id: "arc".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            center: [0.0; 3],
            x_axis: [1.0, 0.0, 0.0],
            normal,
            radius,
            start_angle_deg: 0.0,
            sweep_angle_deg: sweep,
            style: None,
        };
        let mapped = batch_of(&data(
            vec![
                arc(0.0, [0.0, 0.0, 1.0], 90.0),
                arc(10.0, [0.0, 0.0, 0.0], 90.0),
                arc(10.0, [0.0, 0.0, 1.0], 0.0),
                // x 轴与法向平行：Gram-Schmidt 后没有面内方向。
                MbdPrimitive::AidArc {
                    id: "p".into(),
                    object_refno: None,
                    isoline_idx: None,
                    function: None,
                    node_refnos: None,
                    chain_id: None,
                    chain_seq: None,
                    center: [0.0; 3],
                    x_axis: [0.0, 0.0, 3.0],
                    normal: [0.0, 0.0, 1.0],
                    radius: 10.0,
                    start_angle_deg: 0.0,
                    sweep_angle_deg: 90.0,
                    style: None,
                },
            ],
            None,
        ));
        assert_eq!(mapped.skipped, 4);
        assert!(mapped.batch.lines.is_empty());
    }

    /// 焊缝 / 辅助点是一枚小十字，半长跟字高走（没给字高按 PML 校准值 25 兜底）；
    /// 文字图元不出线也不算丢。
    #[test]
    fn marks_are_small_crosses_and_text_draws_no_lines() {
        let mark = MbdPrimitive::WeldMark {
            id: "w".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            position: [10.0, 20.0, 30.0],
            weld_type: None,
        };
        let point = MbdPrimitive::AidPoint {
            id: "p".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            position: [0.0; 3],
        };
        let text = MbdPrimitive::AidText {
            id: "t".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            text: "N".into(),
            position: [0.0; 3],
            text_height_mm: None,
            text_dir: None,
            text_up: None,
        };
        let label = MbdPrimitive::Label {
            id: "lb".into(),
            object_refno: None,
            isoline_idx: None,
            function: None,
            node_refnos: None,
            chain_id: None,
            chain_seq: None,
            text: "/PIPE-1".into(),
            position: [0.0; 3],
            text_height_mm: None,
            text_dir: None,
            text_up: None,
        };
        let mapped = batch_of(&data(vec![mark, point, text, label], Some(50.0)));
        assert_eq!(mapped.skipped, 0);
        assert_eq!(mapped.batch.lines.len(), 6);
        let near = |actual: [f32; 3], expected: [f32; 3]| {
            assert!(
                Vec3::from_array(actual).abs_diff_eq(Vec3::from_array(expected), 1e-3),
                "{actual:?} vs {expected:?}"
            );
        };
        near(mapped.batch.lines[0].from, [-5.0, 20.0, 30.0]);
        near(mapped.batch.lines[0].to, [25.0, 20.0, 30.0]);
        near(mapped.batch.lines[2].from, [10.0, 20.0, 15.0]);

        let fallback = batch_of(&data(
            vec![MbdPrimitive::AidPoint {
                id: "p".into(),
                object_refno: None,
                isoline_idx: None,
                function: None,
                node_refnos: None,
                chain_id: None,
                chain_seq: None,
                position: [0.0; 3],
            }],
            None,
        ));
        // 25 × 0.3
        near(fallback.batch.lines[0].to, [7.5, 0.0, 0.0]);
    }
}
