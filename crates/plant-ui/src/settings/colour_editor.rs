//! Custom colours are edited on the settings draft, never on the built-in pack.
use super::{Density, State, Tokens};
use crate::{ColourScheme, colours::*};
use egui::{RichText, Ui};

#[derive(Default)]
pub(super) struct Editor {
    index: usize,
    query: String,
    modified: bool,
    missing_only: bool,
    advanced: bool,
    exchange: bool,
    json: String,
    message: String,
    pub invalid: Option<String>,
    input: Option<(String, String)>,
    types_input: Option<(String, String)>,
    confirm: bool,
    reset_requested: bool,
}

fn colour_edit(ui: &mut Ui, key: &str, raw: &mut String, ed: &mut Editor) -> bool {
    let old = raw.clone();
    let [_, r, g, b] = parse_colour(raw).unwrap_or_default().to_be_bytes();
    let mut rgb = [r, g, b];
    ui.horizontal_wrapped(|ui| {
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            *raw = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
            ed.input = None;
            ed.invalid = None;
        }
        let mut text = ed
            .input
            .as_ref()
            .filter(|(id, _)| id == key)
            .map_or_else(|| raw.clone(), |(_, s)| s.clone());
        if ui
            .add(
                egui::TextEdit::singleline(&mut text)
                    .id_salt(("colour-value", key))
                    .desired_width(112.)
                    .char_limit(48),
            )
            .changed()
        {
            if parse_colour(&text).is_some() {
                *raw = text;
                ed.input = None;
                ed.invalid = None;
            } else {
                ed.input = Some((key.into(), text));
                ed.invalid = Some("请输入 PDMS 色名、有效色号或 #RRGGBB".into());
            }
        }
        egui::ComboBox::from_id_salt(("pdms", key))
            .selected_text("PDMS 色板")
            .width(110.)
            .show_ui(ui, |ui| {
                for &(name, c) in &crate::colour_table::PDMS_COLOUR_DICTIONARY {
                    if ui
                        .selectable_label(raw == name, format!("{}   {}", name, rgb_text(c)))
                        .clicked()
                    {
                        *raw = name.into();
                        ed.input = None;
                        ed.invalid = None;
                    }
                }
            });
    });
    ui.horizontal_wrapped(|ui| {
        let mut changed = false;
        for (label, val) in ["R", "G", "B"].iter().zip(rgb.iter_mut()) {
            changed |= ui
                .add(egui::DragValue::new(val).prefix(*label).range(0..=255))
                .changed();
        }
        if changed {
            *raw = format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]);
            ed.invalid = None;
            ed.input = None;
        }
    });
    *raw != old
}

fn rule_details(
    ui: &mut Ui,
    ed: &mut Editor,
    p: &mut Profile,
    r: &Rule,
    idx: usize,
    ids: &[String],
    is_personal: bool,
) -> bool {
    let mut next = r.clone();
    let mut edited = false;
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("{:02}   {}", idx + 1, r.name));
        if ui
            .add_enabled(is_personal, egui::Button::new("恢复本条"))
            .clicked()
        {
            p.changes.retain(|x| x.id != r.id);
            if r.id.starts_with("user.") {
                p.order.retain(|id| id != &r.id);
                ed.index = 0
            }
            ed.input = None;
            ed.types_input = None;
            ed.invalid = None;
            edited = is_personal;
        }
        if !ed.query.is_empty() || ed.modified || ed.missing_only {
            ui.weak("筛选时不可重排");
        } else if ed.advanced {
            for (label, dest) in [
                ("上移", idx.checked_sub(1)),
                ("下移", (idx + 1 < ids.len()).then_some(idx + 1)),
            ] {
                if ui
                    .add_enabled(dest.is_some(), egui::Button::new(label))
                    .clicked()
                    && let Some(to) = dest
                {
                    p.order = ids.to_vec();
                    p.order.swap(idx, to);
                    ed.index = to;
                    edited = true;
                }
            }
        }
    });
    ui.add(egui::Label::new(next.types.join(" · ")).truncate())
        .on_hover_text(next.types.join(" · "));
    if !r.when.is_empty() {
        ui.weak(
            r.when
                .iter()
                .map(|g| {
                    g.iter()
                        .map(|[f, o, v]| format!("{f} {o} '{v}'"))
                        .collect::<Vec<_>>()
                        .join(" 且 ")
                })
                .collect::<Vec<_>>()
                .join(" 或 "),
        );
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(original) = defaults(p.base).iter().find(|t| t.id == r.id) {
            ui.label(format!("原色  {}", original.colour));
        }
        ui.label(format!(
            "当前  {}",
            rgb_text(parse_colour(&r.colour).unwrap_or_default())
        ));
        if let Some((code, alias)) = match (p.base, r.colour.to_ascii_lowercase().as_str()) {
            (ColourScheme::E3dDesign, "lightgrey") => Some((194, "#454568")),
            (ColourScheme::E3dDesign, "magenta") => Some((11, "#BC7D8D")),
            (ColourScheme::E3dDesign, "brightred") => Some((2, "#BC0000")),
            _ => None,
        } {
            ui.weak(format!("按名显示；本机 PML 别名 {code} 号为 {alias}"));
        }
    });
    colour_edit(ui, &r.id, &mut next.colour, ed);
    ui.horizontal_wrapped(|ui| {
        ui.label("透明度");
        ui.add(egui::Slider::new(&mut next.translucency, 0..=100).suffix("%"));
        ui.checkbox(&mut next.edges, "单项边线");
    });
    if ed.advanced {
        let mut enabled = !next.disabled;
        ui.checkbox(&mut enabled, "启用本条");
        next.disabled = !enabled;
        ui.horizontal_wrapped(|ui| {
            ui.label("名称");
            ui.add(egui::TextEdit::singleline(&mut next.name).char_limit(64));
        });
        let mut types = ed
            .types_input
            .as_ref()
            .filter(|(id, _)| id == &r.id)
            .map_or_else(|| next.types.join(" "), |(_, s)| s.clone());
        ui.horizontal_wrapped(|ui| {
            ui.label("类型");
            let resp = ui.add(egui::TextEdit::singleline(&mut types).hint_text("如 PIPE BRAN"));
            if resp.changed() {
                next.types = types
                    .to_ascii_uppercase()
                    .split_whitespace()
                    .map(str::to_string)
                    .collect();
                ed.types_input = Some((r.id.clone(), types.clone()));
                if let Err(e) = next.valid() {
                    ed.invalid = Some(e)
                } else {
                    ed.invalid = None;
                }
            }
            if resp.lost_focus() && !types.trim().is_empty() && next.valid().is_ok() {
                ed.types_input = None;
            }
        });
        let mut remove_group = None;
        for (g, group) in next.when.iter_mut().enumerate() {
            if g > 0 {
                ui.strong("或");
            }
            let mut remove = None;
            for (j, [f, op, val]) in group.iter_mut().enumerate() {
                ui.push_id((g, j), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        egui::ComboBox::from_id_salt("field")
                            .selected_text(f.as_str())
                            .show_ui(ui, |ui| {
                                for &field in FIELDS {
                                    ui.selectable_value(f, field.into(), field);
                                }
                            });
                        egui::ComboBox::from_id_salt("op")
                            .width(65.)
                            .selected_text(match op.as_str() {
                                "eq" => "等于",
                                "ne" => "不等于",
                                _ => "包含",
                            })
                            .show_ui(ui, |ui| {
                                for (k, label) in
                                    [("eq", "等于"), ("ne", "不等于"), ("contains", "包含")]
                                {
                                    ui.selectable_value(op, k.into(), label);
                                }
                            });
                        ui.add(
                            egui::TextEdit::singleline(val)
                                .char_limit(128)
                                .desired_width(94.),
                        );
                        if ui.small_button("移除").clicked() {
                            remove = Some(j);
                        }
                    })
                });
            }
            if let Some(j) = remove {
                group.remove(j);
                if group.is_empty() {
                    remove_group = Some(g);
                }
            }
            if group.len() < 8 && ui.small_button("且 · 添加条件").clicked() {
                group.push(["owner_type".into(), "eq".into(), "".into()]);
            }
        }
        if let Some(g) = remove_group {
            next.when.remove(g);
        }
        if next.when.len() < 16
            && ui
                .button(if next.when.is_empty() {
                    "添加条件"
                } else {
                    "或 · 添加条件组"
                })
                .clicked()
        {
            next.when
                .push(vec![["owner_type".into(), "eq".into(), "".into()]]);
        }
    }
    if next != *r {
        if let Err(error) = next.valid() {
            ed.message = error;
        } else {
            p.put(next);
            edited = true;
        }
    }
    edited
}
fn display_coverage(ui: &mut Ui, counts: Option<&Counts>, can_retry: bool) -> bool {
    if let Some(stats) = counts {
        ui.weak(format!(
            "已加载 {} · 直接命中 {} · 继承 {} · 显式色 {} · 确定回退 {}",
            stats.total, stats.direct, stats.inherited, stats.explicit, stats.fallback
        ));
        ui.weak(format!(
            "缺条件 {} · 父项待确认 {} · 冲突 {} · 其中版本未核实 {}",
            stats.missing, stats.parent_unknown, stats.conflicts, stats.unverified
        ));
        if stats.missing + stats.parent_unknown + stats.conflicts > 0
            && can_retry
            && ui
                .small_button("重试缺失属性")
                .on_hover_text("只补齐缺失的配色属性，不重新加载几何")
                .clicked()
        {
            return true;
        }
    }
    false
}

pub(super) fn show(ui: &mut Ui, t: &Tokens, _d: Density, state: &mut State) {
    let draft = &mut state.draft;
    let ed = &mut state.editor;
    if let Some(msg) = &state.colour_notice {
        ui.label(msg);
    }
    if let Some(msg) = &state.save_warning {
        ui.label(msg);
    }
    if state.scheme_lock {
        state.colour_retry |= display_coverage(
            ui, state.colour_counts.as_deref(), state.colour_retry_available,
        );
        if let Some(h) = &state.colour_hint {
            ui.label(format!("主选 {} · {}", h.noun, h.description));
        }
        ui.label(
            "地址栏临时指定了配色。移除 look_colours / look_colors 后刷新，即可编辑个人方案。",
        );
        return;
    }
    let base = draft.look.colour_scheme;
    let mut active = draft.profiles.active;
    let mut selected = base;
    let old = draft.profiles.selected(base);
    let label = old
        .map(|p| p.name.clone())
        .unwrap_or_else(|| scheme_name(base).to_owned());
    let mut p = old.cloned().unwrap_or_else(|| Profile::builtin(base));
    let personal = old.is_some();
    let mut follow = false;
    let mut duplicate = false;
    let mut delete = false;
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("colour-profiles")
            .selected_text(label)
            .width(186.)
            .show_ui(ui, |ui| {
                for (id, _) in SCHEMES {
                    if ui.selectable_label(!personal && id == base, scheme_name(id)).clicked() {
                        selected = id;
                        active = None;
                    }
                }
                for it in &draft.profiles.items {
                    if ui
                        .selectable_label(active == Some(it.id), &it.name)
                        .clicked()
                    {
                        selected = it.base;
                        active = Some(it.id)
                    }
                }
            });
        if ui.button("采用工程银灰").clicked() {
            selected = ColourScheme::Engineering;
            active = None;
            state.follow_site = false;
            state.palette_requested = true;
        }
        if ui.button("采用 Design 配色").clicked() {
            selected = ColourScheme::E3dDesign;
            active = None;
            state.follow_site = false;
            state.palette_requested = true;
        }
        if let Some(site) = state.site_scheme
            && ui.button("跟随站点").clicked()
        {
            active = None;
            selected = site;
            follow = true;
        }
        ui.toggle_value(&mut ed.exchange, "导入 / 导出");
    });
    if follow || selected != base || active != draft.profiles.active {
        state.follow_site = follow;
        state.palette_requested = !follow;
        draft.look.colour_scheme = selected;
        draft.profiles.active = active;
        *ed = Default::default();
        return;
    }
    let mut imported = None;
    if ed.exchange {
        ui.label("粘贴方案 JSON 导入，或复制下方文本导出。导入只会新增个人方案。");
        ui.add(
            egui::TextEdit::multiline(&mut ed.json)
                .desired_width(f32::INFINITY)
                .desired_rows(4)
                .char_limit(1024 * 1024 + 1),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    matches!(base, ColourScheme::Engineering | ColourScheme::E3dDesign),
                    egui::Button::new("复制当前方案 JSON"),
                )
                .clicked()
            {
                if let Ok(s) = serde_json::to_string_pretty(&p) {
                    ui.ctx().copy_text(s.clone());
                    ed.json = s;
                    ed.message = "已生成方案，可复制到另一台设备".into();
                }
            }
            if let Ok(proposed) = Profile::import(&ed.json) {
                ui.label(format!(
                    "待导入：{} · {} · {} 条规则 · {} 项修改",
                    proposed.name,
                    scheme_name(proposed.base),
                    proposed.rules().len(),
                    proposed.changes.len()
                ));
            }
            if ui.button("导入为副本").clicked() {
                match Profile::import(&ed.json) {
                    Ok(new) => {
                        imported = Some(new);
                    }
                    Err(e) => ed.message = e,
                }
            }
        });
    }
    if let Some(new) = imported {
        state.follow_site = false;
        state.palette_requested = true;
        draft.look.colour_scheme = new.base;
        draft.profiles.insert(new);
        *ed = Default::default();
        return;
    }
    if !ed.message.is_empty() {
        ui.label(&ed.message);
    }
    if !matches!(base, ColourScheme::Engineering | ColourScheme::E3dDesign) {
        ui.weak("此方案使用固定配色。如需编辑，请选择工程银灰或 Design。");
        return;
    }
    ui.horizontal_wrapped(|ui| {
        if ui.button("复制为新方案").clicked() {
            duplicate = true;
        }
        if personal {
            ui.label("名称");
            ui.add(
                egui::TextEdit::singleline(&mut p.name)
                    .char_limit(64)
                    .desired_width(148.),
            );
            if ui.button("删除副本").clicked() {
                ed.confirm = true
            }
            if ed.confirm {
                if ui.button("确认删除").clicked() {
                    delete = true
                }
                if ui.button("保留").clicked() {
                    ed.confirm = false
                }
            }
        } else {
            ui.weak("内置方案只读，修改时自动建立个人副本。");
        }
    });
    if personal {
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("恢复本方案")
                .on_hover_text("仅清除当前副本的自定义规则与状态色")
                .clicked()
            {
                ed.reset_requested = true;
            }
            if ed.reset_requested {
                ui.label("清除当前副本的修改？");
                if ui.button("确认恢复").clicked() {
                    p.changes.clear();
                    p.order.clear();
                    p.states = Default::default();
                    *ed = Default::default();
                    changed = true;
                }
                if ui.button("不恢复").clicked() {
                    ed.reset_requested = false;
                }
            }
        });
    }
    if delete {
        draft.profiles.items.retain(|item| item.id != p.id);
        draft.profiles.active = None;
        *ed = Default::default();
        return;
    }
    if duplicate {
        state.follow_site = false;
        draft.profiles.insert(p);
        *ed = Default::default();
        return;
    }
    state.colour_retry |= display_coverage(
        ui, state.colour_counts.as_deref(), state.colour_retry_available,
    );
    if let Some(h) = &state.colour_hint {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("主选 {} · {}", h.noun, h.description));
            if let Some(id) = &h.rule_id
                && ui.small_button("定位规则").clicked()
            {
                ed.index = p.rules().iter().position(|r| r.id == *id).unwrap_or(0);
                ed.query.clear();
                ed.modified = false;
                ed.missing_only = false;
                ed.invalid = None;
                ed.input = None;
            }
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut ed.query)
                .hint_text("类型、名称、色值、条件")
                .desired_width(195.),
        );
        ui.checkbox(&mut ed.modified, "仅已修改");
        ui.checkbox(&mut ed.missing_only, "仅缺属性");
        ui.checkbox(&mut ed.advanced, "高级规则");
        if ed.advanced
            && ui
                .add_enabled(p.rules().len() < MAX_RULES, egui::Button::new("新增规则"))
                .clicked()
        {
            let id = (1..)
                .map(|i| format!("user.{i}"))
                .find(|id| !p.changes.iter().any(|r| &r.id == id))
                .unwrap();
            let mut order: Vec<_> = p.rules().iter().map(|r| r.id.clone()).collect();
            order.insert(0, id.clone());
            let mut r = Rule::simple(&id, "新规则", "PIPE", "lightgrey");
            r.disabled = true;
            p.put(r);
            p.order = order;
            ed.query.clear();
            ed.modified = false;
            ed.missing_only = false;
            ed.index = 0;
            changed = true;
        }
    });
    let wide = ui.available_width() >= 605.;
    let mut render_panels = |list: &mut Ui, details: Option<&mut Ui>| {
        let ui = &mut *list;
        let mut shadow = false;
        let (ids, r, idx) = {
            let rules = p.rules();
            let q = ed.query.trim().to_lowercase();
            let visible: Vec<_> = rules
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    (!ed.missing_only
                        || state
                            .colour_counts
                            .as_ref()
                            .is_some_and(|c| c.pending.contains(&r.id)))
                        && (!ed.modified || p.changes.iter().any(|x| x.id == r.id))
                        && (q.is_empty()
                            || format!(
                                "{} {} {} {} {:?} {}",
                                r.name,
                                r.types.join(" "),
                                r.colour,
                                r.id,
                                r.when,
                                rgb_text(parse_colour(&r.colour).unwrap_or(0))
                            )
                            .to_lowercase()
                            .contains(&q))
                })
                .collect();
            if !visible.iter().any(|(i, _)| *i == ed.index)
                && let Some((i, _)) = visible.first()
            {
                ed.index = *i;
            }
            ui.label(format!(
                "{} / {} 条规则  ·  按序匹配",
                visible.len(),
                rules.len()
            ));
            egui::ScrollArea::vertical()
                .id_salt("colour-rows")
                .max_height(if wide { 223. } else { 123. })
                .auto_shrink([false, true])
                .show_rows(ui, 28., visible.len(), |ui, range| {
                    for row in range {
                        let (i, rule) = visible[row];
                        let [_, red, green, blue] =
                            parse_colour(&rule.colour).unwrap_or_default().to_be_bytes();
                        ui.horizontal(|ui| {
                            let (r, _) =
                                ui.allocate_exact_size(egui::vec2(20., 18.), egui::Sense::hover());
                            ui.painter().rect_filled(
                                r,
                                3.,
                                Tokens::viewport_rgb([red, green, blue]),
                            );
                            let marked = if rule.disabled {
                                "停用"
                            } else if p.changes.iter().any(|e| e.id == rule.id) {
                                "*"
                            } else {
                                ""
                            };
                            let label = format!(
                                "{:02}  {}  ·  {}  {}%  {}",
                                i + 1,
                                rule.name,
                                rule.colour,
                                rule.translucency,
                                marked
                            );
                            if ui
                                .add(egui::Button::selectable(ed.index == i, label).truncate())
                                .on_hover_text(rule.types.join(" "))
                                .clicked()
                            {
                                ed.index = i;
                                ed.input = None;
                                ed.invalid = None;
                            }
                        });
                    }
                });
            let r = visible
                .iter()
                .find(|(i, _)| *i == ed.index)
                .map(|(_, r)| (**r).clone());
            if let Some(rule) = &r {
                shadow = rules[..ed.index].iter().any(|prev| {
                    !prev.disabled
                        && prev.when.is_empty()
                        && rule.types.iter().any(|t| prev.types.contains(t))
                })
            }
            (
                rules.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
                r,
                ed.index,
            )
        };
        let ui = details.unwrap_or(list);
        if let Some(r) = r {
            if !wide {
                ui.separator();
            }
            if let Some(counts) = &state.colour_counts {
                ui.label(format!(
                    "当前规则命中 {} 个网格",
                    counts.rules.get(&r.id).copied().unwrap_or_default()
                ));
            }
            if shadow {
                ui.label("前方有相同类型的通用规则，当前规则可能不会命中。");
            }
            changed |= rule_details(ui, ed, &mut p, &r, idx, &ids, personal);
        } else {
            ui.weak("没有匹配的规则。");
        }
    };
    if wide {
        ui.columns(2, |cols| {
            let (l, r) = cols.split_at_mut(1);
            render_panels(&mut l[0], Some(&mut r[0]));
        });
    } else {
        render_panels(ui, None);
    }
    ui.separator();
    ui.collapsing("选择与悬停颜色", |ui| {
        ui.weak("选择高亮页选用工程紫时生效。仅描边、经典、蓝色和 Web 对照不覆盖。");
        for (i, title) in ROLES.iter().enumerate() {
            ui.push_id(i, |ui| {
                ui.strong(*title);
                let fallback = if base == ColourScheme::E3dDesign {
                    DESIGN_ROLES[i]
                } else {
                    use super::engineering_selection as e;
                    [e::PRIMARY, e::SECONDARY, e::HOVER][i]
                };
                let mut val = p.states[i].clone().unwrap_or_else(|| rgb_text(fallback));
                if colour_edit(ui, title, &mut val, ed) {
                    p.states[i] = Some(val);
                    changed = true;
                }
                if p.states[i].is_some() && ui.small_button("恢复状态色").clicked() {
                    p.states[i] = None;
                    changed = true;
                }
            });
        }
    });
    if personal {
        if let Some(stored) = draft.profiles.items.iter_mut().find(|it| it.id == p.id)
            && *stored != p
        {
            *stored = p;
        }
    } else if changed {
        state.follow_site = false;
        draft.profiles.insert(p);
    }
    if let Some(error) = ed
        .invalid
        .clone()
        .or_else(|| draft.profiles.validate().err())
    {
        ui.label(RichText::new(error).color(t.text_primary));
        if ui.button("放弃无效输入").clicked() {
            ed.input = None;
            ed.types_input = None;
            ed.invalid = None;
        }
    } else {
        ui.weak("应用保存；取消恢复到最近一次应用的颜色。");
    }
}

#[cfg(test)]
mod behaviour {
    use super::*;
    use crate::settings::{Page, SettingsAction};
    use crate::style::tokens::{Density, Tokens};

    #[test]
    fn every_palette_paints_in_the_settings_dialog() {
        for width in [480., 1280.] {
            let ctx = egui::Context::default();
            let mut s = State::default();
            s.open();
            s.page = Page::Colours;
            for (base, _) in SCHEMES {
                s.draft.look.colour_scheme = base;
                for advanced in [false, true] {
                    s.editor.advanced = advanced;
                    for _ in 0..3 {
                        ctx.begin_pass(egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 720.),
                            )),
                            ..Default::default()
                        });
                        let result = crate::settings::show(
                            &ctx,
                            &Tokens::light(),
                            Density::Standard,
                            &mut s,
                        );
                        assert!(result.is_none());
                        let mut frame = ctx.end_pass();
                        assert!(!frame.shapes.is_empty());
                        frame.textures_delta.clear();
                    }
                }
            }
            assert!(s.finish(SettingsAction::Cancel).is_none());
            assert_eq!(s.saved.look.colour_scheme, ColourScheme::ByType);
        }
    }
}
