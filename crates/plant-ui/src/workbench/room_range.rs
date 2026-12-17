use crate::{
    Cmd,
    room_range::{Origin, Query},
    room_tree::{RoomTreeAction, RoomTreeNode},
    style::tokens::Tokens,
    vm::WorkbenchVm,
};
use aios_core::RefU64;
use egui::{RichText, Ui};
#[derive(Default)]
pub(super) struct Form {
    mode: u8,
    point: [String; 3],
    id: String,
    line: bool,
    metres: Option<f64>,
    cube: bool,
    intersections: bool,
    search: String,
    empty: bool,
}
impl Form {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        t: &Tokens,
        vm: &WorkbenchVm,
        cmds: &mut Vec<Cmd>,
    ) -> bool {
        ui.horizontal_wrapped(|ui| {
            for (i, label) in ["房间浏览", "查看范围", "查看周边物项"]
                .into_iter()
                .enumerate()
            {
                ui.selectable_value(&mut self.mode, i as u8, label);
            }
        });
        if self.mode == 0 {
            return false;
        }
        ui.separator();
        let origin = if self.mode == 1 {
            ui.weak("中心坐标（毫米）");
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 18.) / 3.;
                for (s, l) in self.point.iter_mut().zip(["X", "Y", "Z"]) {
                    ui.add(egui::TextEdit::singleline(s).desired_width(w).hint_text(l));
                }
            });
            Some(Origin::Point(
                self.point
                    .clone()
                    .map(|s| s.trim().parse().unwrap_or(f64::NAN)),
            ))
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.id)
                        .desired_width(130.)
                        .hint_text("编号，如 7997_320"),
                );
                if let Some(r) = vm.selection.primary() {
                    if ui.button("使用选中项").clicked() {
                        self.id = r.to_string()
                    }
                }
            });
            ui.checkbox(&mut self.line, "沿管道中心线查询");
            self.id
                .trim()
                .parse::<RefU64>()
                .ok()
                .map(|r| Origin::Object(r, self.line))
        };
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.cube, false, "球形");
            ui.selectable_value(&mut self.cube, true, "立方体");
            ui.label(if self.cube { "半边长" } else { "半径" });
            ui.add(
                egui::DragValue::new(self.metres.get_or_insert(5.))
                    .range(0.001..=100.)
                    .speed(0.01)
                    .fixed_decimals(3)
                    .suffix(" 米"),
            );
        });
        ui.checkbox(&mut self.intersections, "包含范围经过但未命中构件的房间");
        let q = origin.map(|origin| Query {
            origin,
            metres: self.metres.unwrap_or(5.),
            cube: self.cube,
            intersections: self.intersections,
        });
        let valid = q.as_ref().is_some_and(|q| q.validate().is_ok());
        let r = &vm.room_range;
        if ui
            .add_enabled(
                valid && !r.loading,
                egui::Button::new(RichText::new("查询范围").color(t.accent_ink))
                    .fill(t.accent)
                    .min_size(egui::vec2(ui.available_width(), 28.)),
            )
            .clicked()
        {
            self.empty = false;
            self.search.clear();
            cmds.push(Cmd::RoomTree(RoomTreeAction::Range(
                q.clone().unwrap(),
                None,
            )));
        }
        if !valid {
            ui.weak(if self.mode == 1 {
                "请填写三个坐标值"
            } else {
                "请选择构件或输入编号"
            });
        }
        if r.loading {
            ui.spinner();
        }
        if let Some(e) = &r.error {
            ui.colored_label(t.danger, e);
        }
        let (Some(query), Some(tree)) = (&r.query, &r.tree) else {
            return true;
        };
        ui.separator();
        if Some(query) != q.as_ref() {
            ui.colored_label(t.warn, "条件已更改，以下仍为上次查询结果");
        }
        ui.strong(&r.summary);
        if query.intersections {
            match tree.room_intersections.as_deref() {
                Some("complete") => {}
                Some("partial") => {
                    ui.colored_label(t.warn, "部分房间无法判断");
                }
                Some("unavailable") => {
                    ui.colored_label(t.warn, "房间相交检测不可用");
                }
                _ => {
                    ui.colored_label(t.warn, "服务未返回相交检测状态");
                }
            }
            ui.checkbox(&mut self.empty, "只看仅范围相交的房间");
        }
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("搜索房间号、名称、编号"));
        let key = self.search.trim().to_lowercase();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for warning in &tree.warnings {
                ui.colored_label(t.warn, warning);
            }
            if tree.tubes_truncated {
                ui.colored_label(t.warn, "直管结果已截断");
            }
            let mut any = false;
            for node in &r.nodes {
                if self.empty && node.meta != "仅范围相交"
                    || !node.hover.to_lowercase().contains(&key)
                {
                    continue;
                }
                any = true;
                ui.push_id((format!("{query:?}"), &node.id), |ui| {
                    row(ui, node, query, cmds)
                });
            }
            if !any {
                ui.weak("没有符合当前条件的结果");
            }
        });
        true
    }
}
fn row(ui: &mut Ui, n: &RoomTreeNode, q: &Query, cmds: &mut Vec<Cmd>) {
    let label = format!("{}  {}", n.label, n.meta);
    let select = |cmds: &mut Vec<Cmd>| {
        if let Some(r) = n.refno {
            cmds.push(Cmd::RoomTree(RoomTreeAction::RangeSelect(r)))
        }
    };
    if n.children.is_empty() {
        if ui
            .selectable_label(false, label)
            .on_hover_text(&n.hover)
            .clicked()
        {
            select(cmds)
        }
        if !n.leaves_inline
            && let Some(s) = &n.leaf_selector
            && ui.small_button("展开明细").clicked()
        {
            cmds.push(Cmd::RoomTree(RoomTreeAction::Range(
                q.clone(),
                Some(s.clone()),
            )))
        }
    } else {
        let response = egui::CollapsingHeader::new(label)
            .id_salt(&n.id)
            .show(ui, |ui| {
                for c in &n.children {
                    row(ui, c, q, cmds)
                }
            });
        if response.header_response.on_hover_text(&n.hover).clicked() {
            select(cmds)
        }
    }
}
