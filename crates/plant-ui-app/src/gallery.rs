//! M0-6 组件画廊（`--gallery` 启动参数进入）。
//! 保留它：在真数据面板出问题时，这里是零风险验证组件观感的地方。
//!
//! `--gallery=<场景名>` 不画组件，改把某一扇任务窗的某个形态直接摆出来（不接后端、不用点），对着画板看；
//! 场景名后缀 `@dark` 换深色主题。目前有新入口「三维数据提资」的一组，场景名见 `gallery_handover.rs`。

use eframe::egui;
use plant_ui::style::theme_tokens;
use plant_ui::style::tokens::{Density, Status, Tokens};
use egui_phosphor::regular as ph;

const EXAMPLES: [&str; 10] = [
    "C01  按钮与操作",
    "C02  输入与校验",
    "C03  模型树与多选",
    "C04  属性与混合值",
    "C05  菜单与命令",
    "C06  面板与页签",
    "C07  任务通知",
    "C08  对话框",
    "C09  空态与异常",
    "C10  三维标注与测距",
];
const STATES: [&str; 7] = [
    "首次使用",
    "加载中",
    "无匹配",
    "未连接",
    "无权限",
    "数据过期",
    "部分失败",
];

use plant_ui::style::widgets::{self, Eye, RowIcon, RowTag, TreeRow};

/// 「三维数据提资」的场景（`--gallery=s15…`）。
#[path = "gallery_handover.rs"]
mod handover;

pub struct GalleryApp {
    example: usize,
    pub(super) density: Density,
    width: f32,
    query: String,
    number: String,
    invalid: bool,
    state: usize,
    tab: usize,
    dialog: bool,
    status: &'static str,
    primary: usize,
    eyes: [Eye; 5],
    open: [bool; 5],
    chip_on: bool,
    toggle_on: bool,
    /// `Some` = 不画组件，画这个场景。
    handover: Option<handover::Demo>,
}

impl Default for GalleryApp {
    fn default() -> Self {
        Self {
            example: 0,
            density: Density::Standard,
            width: 520.,
            query: String::new(),
            number: "001.50".into(),
            invalid: false,
            state: 6,
            tab: 0,
            dialog: false,
            status: "",
            primary: 4,
            eyes: [
                Eye::Hidden,
                Eye::Shown,
                Eye::Unloaded,
                Eye::Partial,
                Eye::Hidden,
            ],
            open: [false, true, true, false, false],
            chip_on: true,
            toggle_on: true,
            handover: None,
        }
    }
}

impl GalleryApp {
    /// `--gallery=<场景名>`。空名就是组件画廊；认不出的场景名也回到组件画廊，并在终端说一声有哪些。
    pub fn with_scene(name: &str) -> Self {
        let handover = handover::Scene::parse(name);
        let compact = name.ends_with("-compact");
        let key = name.strip_suffix("-compact").unwrap_or(name);
        let example = EXAMPLES
            .iter()
            .position(|label| label[..3].eq_ignore_ascii_case(key));
        if handover.is_none() && !name.is_empty() && example.is_none() {
            eprintln!(
                "没有叫 {name} 的画廊场景，已回到组件画廊。可用的场景包括 C01–C10、C01-compact 和 {}（后缀 @dark 换深色主题）",
                handover::Scene::NAMES.join("、")
            );
        }
        Self {
            handover: handover.map(handover::Demo::new),
            example: example.unwrap_or(0),
            density: if compact {
                Density::Compact
            } else {
                Density::Standard
            },
            ..Self::default()
        }
    }
}

impl eframe::App for GalleryApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let t = theme_tokens::current();
        let d = self.density;
        if let Some(demo) = self.handover.as_mut() {
            // 垫一层底色，窗口摆在上面。
            egui::CentralPanel::default().show(ui, |_| {});
            demo.show(ui.ctx(), &t, d);
            return;
        }
        let mut dark = t.dark;
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("组件画廊");
                ui.label("离线示例");
                ui.separator();
                widgets::segmented(ui, &t, d, &mut dark, &[(false, "亮色"), (true, "暗色")]);
                widgets::segmented(
                    ui,
                    &t,
                    d,
                    &mut self.density,
                    &Density::ALL.map(|v| (v, v.label())),
                );
                ui.add(
                    egui::Slider::new(&mut self.width, 160.0..=1100.0)
                        .text("容器宽度")
                        .integer(),
                );
                if ui.button("复位").clicked() {
                    *self = Self::with_scene(&EXAMPLES[self.example][..3]);
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                for (index, name) in EXAMPLES.iter().enumerate() {
                    if ui.selectable_label(self.example == index, *name).clicked() {
                        self.example = index;
                        self.status = "";
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(("gallery", self.example))
                .show(ui, |ui| {
                    ui.set_width(self.width.min(ui.available_width()));
                    ui.add_space(d.px(8.));
                    ui.strong(EXAMPLES[self.example]);
                    ui.add_space(d.px(6.));
                    widgets::form_frame(&t, d).show(ui, |ui| {
                        ui.set_width(ui.available_width().max(1.));
                        self.sample(ui, &t, d);
                    });
                    if !self.status.is_empty() {
                        ui.colored_label(t.accent, self.status);
                    }
                    ui.weak(format!(
                        "{}-{}-{}-w{:.0}",
                        &EXAMPLES[self.example][..3],
                        if dark { "dark" } else { "light" },
                        match d {
                            Density::Compact => "compact",
                            Density::Standard => "standard",
                            Density::Relaxed => "relaxed",
                        },
                        ui.available_width()
                    ));
                });
        });
        if dark != t.dark || d != self.density {
            theme_tokens::apply(ui.ctx(), &Tokens::of(dark), self.density);
            ui.ctx().request_repaint();
        }
        if self.dialog {
            let result = egui::Modal::new(egui::Id::unique("gallery-reset")).show(ui.ctx(), |ui| {
                ui.set_max_width(d.px(320.));
                ui.heading("恢复示例布局");
                ui.label("这会还原画廊中的栏宽，无需连接项目。");
                ui.horizontal_wrapped(|ui| {
                    let cancel = ui.button("取消");
                    if !ui.memory(|m| m.focused().is_some()) {
                        cancel.request_focus();
                    }
                    if cancel.clicked() {
                        self.dialog = false;
                    }
                    if ui.button("恢复布局").clicked() {
                        self.width = 520.;
                        self.dialog = false;
                        self.status = "示例布局已恢复";
                    }
                });
            });
            if result.should_close() {
                self.dialog = false;
            }
        }
    }
}

impl GalleryApp {
    fn sample(&mut self, ui: &mut egui::Ui, t: &Tokens, d: Density) {
        match self.example {
            0 => {
                ui.horizontal_wrapped(|ui| {
                    if ui.add(widgets::button(t, d, "应用").primary()).clicked() {
                        self.status = "已应用示例";
                    }
                    if ui.add(widgets::button(t, d, "取消")).clicked() {
                        self.status = "已取消";
                    }
                    if ui
                        .add(widgets::chip(t, d, "只看异常", self.chip_on))
                        .clicked()
                    {
                        self.chip_on = !self.chip_on;
                    }
                    let _ = ui.add(widgets::status_tag(t, d, "已连接", Status::Success));
                    let _ = ui.add(widgets::status_tag(t, d, "3 个错误", Status::Error));
                    let _ = ui.add(widgets::toggle(t, d, &mut self.toggle_on));
                });

                // 工具按钮的三态并排：常态 / 激活 / 禁用。视口工具栏没选中元素时靠
                // 禁用态说话，画廊里不摆一份就没人看得出它和常态到底有没有分别。
                //
                // 后两枚是视口工具栏上「隐藏全部 / 显示全部」那一对，摆在一起才看得出
                // 闭眼与复数眼这一对读不读得成「全部」——单看任何一枚都判断不了。
                ui.add_space(d.px(12.));
                ui.horizontal_wrapped(|ui| {
                    let _ = ui.add(widgets::tool_btn(t, d, egui_phosphor::regular::EYE, false));
                    let _ = ui.add(widgets::tool_btn(
                        t,
                        d,
                        egui_phosphor::regular::EYE_SLASH,
                        true,
                    ));
                    let _ = ui.add_enabled(
                        false,
                        widgets::tool_btn(t, d, egui_phosphor::regular::CROSSHAIR_SIMPLE, false),
                    );
                    ui.add_space(d.px(12.));
                    let _ = ui.add(widgets::tool_btn(
                        t,
                        d,
                        egui_phosphor::regular::EYE_CLOSED,
                        false,
                    ));
                    let _ = ui.add(widgets::tool_btn(t, d, egui_phosphor::regular::EYES, false));
                });

                ui.add_space(d.px(12.));

                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled(false, widgets::button(t, d, "定位"))
                        .on_disabled_hover_text("先选择一个构件");
                    ui.add_enabled(false, widgets::button(t, d, "正在加载").loading(true));
                    ui.menu_button("更多", |ui| {
                        if ui.button("恢复默认").clicked() {
                            self.toggle_on = true;
                            self.chip_on = true;
                            ui.close();
                        }
                    });
                });
            }
            1 => {
                let w = ui.available_width();
                widgets::text_input(
                    ui,
                    t,
                    d,
                    ui.make_persistent_id("gallery-filter"),
                    &mut self.query,
                    "筛选已加载的管线",
                    w,
                );
                if ui.button("清空").clicked() {
                    self.query.clear();
                }
                if !"/1rx-345".contains(&self.query.trim().to_lowercase()) {
                    ui.label("没有匹配的管线");
                } else {
                    ui.label("/1RX-345");
                }
                ui.separator();
                ui.label("长度（mm）");
                let edit = widgets::text_input(
                    ui,
                    t,
                    d,
                    ui.make_persistent_id("gallery-number"),
                    &mut self.number,
                    "输入非负数",
                    w,
                );
                let check = ui.button("校验");
                if edit.lost_focus() || check.clicked() {
                    self.invalid = !self
                        .number
                        .trim()
                        .parse::<f64>()
                        .is_ok_and(|v| v.is_finite() && v >= 0.);
                }
                if self.invalid {
                    ui.colored_label(t.danger, "请输入有效的非负数");
                }
            }
            2 => {
                let rows: [(usize, &str, Option<bool>, bool); 5] = [
                    (0, "SITE /-RX-CSV-OLD", Some(false), false),
                    (0, "SITE /-RX-CSV", Some(true), false),
                    (1, "ZONE /-RX-CSV-S4009", Some(true), true),
                    (1, "ZONE /-RX-CSV-S4010", Some(false), false),
                    (
                        2,
                        "STRU /-RX-CSV-S4009-V1 一段很长的中文名称用来验证截断",
                        Some(false),
                        true,
                    ),
                ];
                for (id, (depth, label, expandable, selected)) in rows.into_iter().enumerate() {
                    if (depth > 0 && !self.open[1]) || (depth > 1 && !self.open[2]) {
                        continue;
                    }
                    let primary = self.primary == id;
                    let eye = self.eyes[id];
                    let row = ui
                        .push_id(("demo-tree", id), |ui| {
                            widgets::tree_row_ui(
                                ui,
                                t,
                                d,
                                TreeRow {
                                    depth,
                                    icon: RowIcon::Glyph(egui_phosphor::regular::CUBE),
                                    label,
                                    meta: "24381/100060",
                                    selected: selected || primary,
                                    primary,
                                    expandable: expandable.map(|_| self.open[id]),
                                    eye: Some(eye),
                                    tone: Status::Neutral,
                                    tags: &[RowTag {
                                        icon: None,
                                        text: "DESI",
                                        tone: Status::Info,
                                    }],
                                },
                            )
                        })
                        .inner;
                    if row.response.clicked() {
                        let hit = |bounds: Option<egui::Rect>| {
                            bounds
                                .zip(row.response.interact_pointer_pos())
                                .is_some_and(|(r, p)| r.contains(p))
                        };
                        if hit(row.caret_rect) {
                            self.open[id] = !self.open[id];
                        } else if hit(row.eye_rect) {
                            self.eyes[id] = if eye == Eye::Shown {
                                Eye::Hidden
                            } else {
                                Eye::Shown
                            };
                        } else {
                            self.primary = id;
                        }
                    }
                }
            }
            3 => {
                for (idx, (key, value)) in [
                    ("名称", "给水总管至循环泵出口的高压蒸汽回流支管"),
                    ("编号", "000024384/000023225"),
                    ("公称直径", "多个值 · 2/3"),
                    ("长度", "1 500 mm"),
                    ("材质", "未设置"),
                    ("备注", "无权限"),
                    ("压力", "读取失败"),
                ]
                .into_iter()
                .enumerate()
                {
                    widgets::prop_row_ui(
                        ui,
                        t,
                        d,
                        widgets::PropRow {
                            key,
                            value,
                            mono: idx == 1 || idx == 3,
                            zebra: idx % 2 == 1,
                            muted: idx >= 4,
                        },
                    )
                    .on_hover_text(value);
                }
            }
            4 => {
                let compact = ui.available_width() < d.px(340.);
                ui.horizontal_wrapped(|ui| {
                    for (label, icon) in [
                        ("定位主项", ph::CROSSHAIR_SIMPLE),
                        ("隔离 2 项", ph::CUBE),
                        ("隐藏 2 项", ph::EYE_SLASH),
                    ] {
                        let response = if compact {
                            ui.add(widgets::tool_btn(t, d, icon, false))
                                .on_hover_text(label)
                        } else {
                            ui.add(widgets::button(t, d, label))
                        };
                        if response.clicked() {
                            self.status = label;
                        }
                    }
                    ui.menu_button("更多", |ui| {
                        for name in ["属性", "复制参考号", "在模型树中显示"] {
                            if ui.button(name).clicked() {
                                self.status = name;
                                ui.close();
                            }
                        }
                    });
                });
            }
            5 => {
                ui.horizontal_wrapped(|ui| {
                    for (i, name) in ["模型树", "房间树", "管段"].into_iter().enumerate() {
                        if ui
                            .add(widgets::tab(t, d, name, None, self.tab == i))
                            .clicked()
                        {
                            self.tab = i;
                        }
                    }
                });
                ui.separator();
                ui.label(["/1RX-345", "R266", "BRAN 1"][self.tab]);
                if ui.button("恢复栏宽").clicked() {
                    self.width = 520.;
                }
            }
            6 => {
                widgets::notice(
                    ui,
                    t,
                    d,
                    Status::Warn,
                    "模型更新 · 2/3 项完成",
                    "剩余 1 项正在准备数据",
                );
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.label("正在等待服务返回");
                });
                widgets::notice(
                    ui,
                    t,
                    d,
                    Status::Error,
                    "任务 024 读取失败",
                    "连接中断。请检查连接后重试。",
                );
                if ui.button("重试示例").clicked() {
                    self.status = "已提交示例请求";
                }
            }
            7 => {
                if ui.add(widgets::button(t, d, "恢复示例布局")).clicked() {
                    self.dialog = true;
                }
            }
            8 => {
                egui::ComboBox::from_id_salt("fixture-state")
                    .selected_text(STATES[self.state])
                    .show_ui(ui, |ui| {
                        for (i, label) in STATES.into_iter().enumerate() {
                            ui.selectable_value(&mut self.state, i, label);
                        }
                    });
                let (tone, detail) = [
                    (Status::Info, "请选择一个构件查看属性"),
                    (Status::Info, "正在加载模型树"),
                    (Status::Neutral, "清空筛选或更换关键词"),
                    (Status::Error, "请检查项目连接"),
                    (Status::Warn, "请联系项目管理员"),
                    (Status::Warn, "刷新后查看最新数据"),
                    (Status::Error, "3 个对象中 1 个读取失败，可单独重试"),
                ][self.state];
                if self.state == 1 {
                    ui.spinner();
                }
                widgets::notice(ui, t, d, tone, STATES[self.state], detail);
                if matches!(self.state, 3 | 5 | 6) && ui.button("重试示例").clicked() {
                    self.state = 1;
                }
            }
            9 => {
                ui.horizontal_wrapped(|ui| {
                    for (i, label) in ["已完成", "离屏", "已失效"].into_iter().enumerate() {
                        ui.selectable_value(&mut self.tab, i, label);
                    }
                });
                let (r, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), d.px(160.)),
                    egui::Sense::hover(),
                );
                let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                painter.rect_filled(r, 0., t.viewport_top);
                if self.tab == 0 {
                    let a = r.min + r.size() * egui::vec2(0.18, 0.72);
                    let b = r.min + r.size() * egui::vec2(0.82, 0.28);
                    painter.line_segment([a, b], egui::Stroke::new(d.px(2.), t.accent));
                    for (p, l) in [(a, "A"), (b, "B")] {
                        painter.circle_filled(p, d.px(5.), t.accent);
                        painter.text(
                            p - egui::vec2(0., d.px(16.)),
                            egui::Align2::CENTER_CENTER,
                            l,
                            theme_tokens::Font::meta_strong(d),
                            t.text_primary,
                        );
                    }
                }
                ui.label(
                    [
                        "A 到 B  ·  5 000.00 mm",
                        "端点在画面外",
                        "目标已卸载，请重新测量",
                    ][self.tab],
                );
            }
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_component_example_supports_standard_and_compact_entry() {
        for (i, label) in EXAMPLES.iter().enumerate() {
            let key = &label[..3];
            assert_eq!(GalleryApp::with_scene(key).example, i);
            let g = GalleryApp::with_scene(&format!("{key}-compact"));
            assert_eq!((g.example, g.density), (i, Density::Compact));
            assert!(g.handover.is_none());
        }
    }
}
