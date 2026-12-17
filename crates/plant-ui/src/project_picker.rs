//! S5 项目选择。条目由宿主从真实项目配置生成。

use egui::{RichText, ScrollArea};

use crate::Cmd;
use crate::style::tokens::{Density, Tokens};
use crate::style::widgets;

#[derive(Debug, Clone)]
pub struct Entry {
    pub asset_path: String,
    pub project: String,
    pub code: String,
    pub mdb: String,
}

/// 开机直接进的那份项目配置。
pub const DEFAULT_ASSET_PATH: &str = "config/e3d.project.ron";

/// 默认项目在条目表里的位置：认 [`DEFAULT_ASSET_PATH`]，找不着就取第一个。
///
/// 宿主开机加载谁、选择框默认选中哪一行，都得问它。两处各挑各的，就会出现
/// 「打开选择框看到的选中项不是正在用的项目」。
pub fn default_index(entries: &[Entry]) -> usize {
    entries
        .iter()
        .position(|entry| entry.asset_path == DEFAULT_ASSET_PATH)
        .unwrap_or(0)
}

pub struct State {
    pub open: bool,
    pub entries: Vec<Entry>,
    selected: usize,
}

impl State {
    pub fn new(entries: Vec<Entry>, open: bool) -> Self {
        let selected = default_index(&entries);
        Self {
            open,
            entries,
            selected,
        }
    }

    pub fn open(&mut self) {
        self.selected = default_index(&self.entries);
        self.open = true;
    }
}

pub fn show(
    ctx: &egui::Context,
    t: &Tokens,
    d: Density,
    state: &mut State,
    vm: &crate::vm::WorkbenchVm,
) -> Vec<Cmd> {
    if !state.open {
        return Vec::new();
    }
    let fixed = state.entries.is_empty();
    let mut close = false;
    let mut confirm = false;
    let size = ctx.content_rect().size();
    let frame = widgets::form_frame(t, d);
    let response = egui::Modal::new(egui::Id::unique("plant-project-picker"))
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(
                (size.x - d.px(60.)).clamp(d.px(136.), d.px(if fixed { 404. } else { 620. })),
            );
            ui.spacing_mut().item_spacing.y = d.px(8.);
            ui.horizontal(|ui| {
                widgets::panel_title(
                    ui,
                    t,
                    d,
                    egui_phosphor::regular::FOLDER_OPEN,
                    if fixed {
                        "当前项目"
                    } else {
                        "选择项目"
                    },
                    if fixed {
                        "当前工作台的数据范围"
                    } else {
                        "切换后重新加载项目数据"
                    },
                    42.,
                    crate::style::tokens::Status::Info,
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close |= ui
                        .add(widgets::tool_btn(t, d, egui_phosphor::regular::X, false))
                        .on_hover_text("关闭  Esc")
                        .clicked();
                });
            });
            ui.separator();
            ScrollArea::vertical()
                .max_height((size.y - d.px(158.)).clamp(d.px(52.), d.px(418.)))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if fixed {
                        egui::Grid::new("current-project-info")
                            .num_columns(2)
                            .spacing(egui::vec2(d.px(18.), d.px(8.)))
                            .max_col_width((ui.available_width() - d.px(82.)).max(d.px(60.)))
                            .show(ui, |ui| {
                                for (label, value) in [
                                    ("项目", &vm.project),
                                    ("项目号", &vm.project_code),
                                    ("MDB", &vm.access_point.mdb),
                                ] {
                                    ui.colored_label(t.text_muted, label);
                                    ui.add(
                                        egui::Label::new(if value.is_empty() {
                                            "暂无信息"
                                        } else {
                                            value.as_str()
                                        })
                                        .selectable(true)
                                        .wrap(),
                                    );
                                    ui.end_row();
                                }
                            });
                        ui.add_space(d.px(6.));
                        ui.label(
                            RichText::new(
                                "当前部署由服务端指定项目。需要切换时，请在部署配置中更改项目。",
                            )
                            .color(t.text_secondary),
                        );
                    } else {
                        for (index, entry) in state.entries.iter().enumerate() {
                            let row = format!(
                                "{}    ·    {}    ·    {}",
                                entry.project, entry.code, entry.mdb
                            );
                            if ui
                                .add_sized(
                                    [ui.available_width(), d.px(36.)],
                                    egui::Button::selectable(state.selected == index, row),
                                )
                                .on_hover_text(&entry.asset_path)
                                .clicked()
                            {
                                state.selected = index;
                            }
                        }
                    }
                });
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !fixed {
                    confirm = ui
                        .add_enabled(
                            state.entries.get(state.selected).is_some(),
                            widgets::button(t, d, "进入项目").primary(),
                        )
                        .clicked();
                }
                close |= ui
                    .add(widgets::button(t, d, if fixed { "关闭" } else { "取消" }))
                    .clicked();
            });
        });
    if close || response.should_close() {
        state.open = false;
    } else if confirm && let Some(entry) = state.entries.get(state.selected) {
        state.open = false;
        return vec![Cmd::LoadProject(entry.asset_path.clone())];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escape_closes_without_dispatch_for_fixed_or_selectable_projects() {
        let ctx = egui::Context::default();
        for entries in [
            vec![],
            vec![Entry {
                project: "test".into(),
                asset_path: DEFAULT_ASSET_PATH.into(),
                code: "42".into(),
                mdb: "/ALL".into(),
            }],
        ] {
            let mut state = State::new(entries, true);
            for escape in [false, false, true] {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(360., 345.),
                    )),
                    ..Default::default()
                };
                if escape {
                    input.events.push(egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                ctx.begin_pass(input);
                assert!(
                    show(
                        &ctx,
                        &Tokens::light(),
                        Density::Standard,
                        &mut state,
                        &Default::default()
                    )
                    .is_empty()
                );
                ctx.end_pass().textures_delta.clear();
                assert_eq!(state.open, !escape);
            }
        }
    }
}
