//! 日志视图：分级 + 计数芯片筛选 + 错误行处置入口 + 文本可选中复制。
//!
//! 旧壳这一屏有过一次两难：换成组件层的绘制型 `log_row` 就丢了文本可选中复制，
//! 留着 `TextEdit` 就丢了分级配色，最后选了后者。新项目里 `log_row_ui` 的时间 /
//! 分级 / 正文都是 selectable 的 `Label`，两样可以同时要——见组件层那段说明。
//!
//! 分级也不再靠关键词猜。旧壳的 `PrintConsoleLine` 只带一个字符串，词表照真实
//! 语料校准过仍会错判；这里发日志的就是 App 自己，级别在发的那一刻定死。

use egui::{Align, Layout, Margin, ScrollArea, Ui};
use egui_phosphor::regular as ph;

use crate::Cmd;
use crate::style::theme_tokens::Font;
use crate::style::tokens::{Density, Tokens, space};
use crate::style::widgets::{self, LogRow};
use crate::vm::{LogLevel, LogLineVm, WorkbenchVm};

fn task_id() -> egui::Id {
    egui::Id::unique("logs-task-filter")
}

pub(super) fn filter_task(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|m| {
        m.insert_temp(task_id(), id.to_owned());
        m.insert_temp(egui::Id::unique("logs-filter"), None::<LogLevel>);
    });
}

fn mentions_task(line: &LogLineVm, id: &str) -> bool {
    !id.is_empty()
        && [Some(line.message.as_str()), line.detail.as_deref()]
            .into_iter()
            .flatten()
            .any(|text| {
                text.match_indices(id).any(|(at, _)| {
                    let part = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
                    !text[..at].ends_with(part) && !text[at + id.len()..].starts_with(part)
                })
            })
}

pub fn show(ui: &mut Ui, t: &Tokens, d: Density, vm: &WorkbenchVm, cmds: &mut Vec<Cmd>) {
    // 筛选是界面自己的状态而非数据，跟属性面板的分组折叠一样存在 egui 的临时数据里，
    // 这样 show 的签名仍是 &Vm 进、Vec<Cmd> 出。
    let filter_id = egui::Id::unique("logs-filter");
    let mut filter = ui.data_mut(|s| *s.get_temp_mut_or::<Option<LogLevel>>(filter_id, None));

    egui::Frame::new().fill(t.bg_panel).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        // 工具条、hairline、列表之间不能有间距，否则边框会被推离工具条。
        ui.spacing_mut().item_spacing.y = 0.0;
        if toolbar(ui, t, d, vm, &mut filter, cmds) {
            ui.data_mut(|s| s.insert_temp(filter_id, filter));
        }
        super::chrome::hairline(ui, t);
        let mut task = ui.data(|m| m.get_temp::<String>(task_id()));
        if let Some(id) = task.as_deref() {
            let clear = ui
                .horizontal(|ui| {
                    ui.add_space(d.px(6.));
                    let clear = ui.small_button("显示全部任务").clicked();
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("任务 {id}"))
                                .font(Font::meta(d))
                                .color(t.accent),
                        )
                        .truncate(),
                    );
                    clear
                })
                .inner;
            if clear {
                ui.data_mut(|m| m.remove_temp::<String>(task_id()));
                task = None;
            }
        }
        list(ui, t, d, vm, filter, task.as_deref(), cmds);
    });
}

/// 工具条：分级计数芯片（点一下筛选，再点一下取消）+ 清空。
fn toolbar(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    filter: &mut Option<LogLevel>,
    cmds: &mut Vec<Cmd>,
) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(t.bg_header)
        .inner_margin(Margin::symmetric(space::S2 as i8, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(d.px(32.0));
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = space::S1;
                let counts = vm.logs.counts;
                let all = format!("全部 {}", counts.total());
                if ui
                    .add(widgets::chip(t, d, &all, filter.is_none()))
                    .clicked()
                {
                    *filter = None;
                    changed = true;
                }
                for level in LogLevel::ALL {
                    let label = format!("{} {}", level.label(), counts.of(level));
                    let on = *filter == Some(level);
                    if ui.add(widgets::chip(t, d, &label, on)).clicked() {
                        *filter = (!on).then_some(level);
                        changed = true;
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(widgets::tool_btn(t, d, ph::TRASH, false))
                        .on_hover_text("清空日志")
                        .clicked()
                    {
                        cmds.push(Cmd::ClearLogs);
                    }
                });
            });
        });
    changed
}

fn list(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    filter: Option<LogLevel>,
    task: Option<&str>,
    cmds: &mut Vec<Cmd>,
) {
    // show_rows 要按下标取行，筛选后必须先落成一张可索引的表。缓冲是限长的，
    // 这张表也就是有界的。
    let lines: Vec<&LogLineVm> = vm
        .logs
        .lines
        .iter()
        .filter(|l| {
            filter.is_none_or(|f| l.level == f) && task.is_none_or(|id| mentions_task(l, id))
        })
        .collect();

    if lines.is_empty() {
        // 两种空不是一回事：缓冲真的空是「空态」，筛掉之后才空得给用户指条路
        // ——不然他会以为是这一屏坏了。日志没有加载中与错误态：内容是 App
        // 自己往里写的，既不查库也不会失败。
        let (text, detail) = if task.is_some() {
            (
                "当前分级中没有这项任务的日志",
                Some("可在任务队列中查看任务详情"),
            )
        } else if vm.logs.lines.is_empty() {
            ("暂无日志", None)
        } else {
            ("当前分级没有输出", Some("点上面的「全部」看其余分级"))
        };
        widgets::pane_note(
            ui,
            t,
            d,
            widgets::PaneNote {
                state: widgets::PaneState::Empty,
                icon: ph::TERMINAL_WINDOW,
                text,
                detail,
                retry: false,
            },
        );
        return;
    }

    // show_rows 是拿**外层** ui 的 item_spacing.y 去折算每行占位的，设在闭包里就晚了：
    // 行按 24 画、位子却按 24+6 留，滚动条会比内容长出一截。
    ui.spacing_mut().item_spacing.y = 0.0;
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for line in lines {
                row(ui, t, d, line, cmds);
            }
        });
}

fn row(ui: &mut Ui, t: &Tokens, d: Density, line: &LogLineVm, cmds: &mut Vec<Cmd>) {
    let out = widgets::log_row_ui(
        ui,
        t,
        d,
        LogRow {
            time: &line.time,
            level: line.level.status(),
            level_text: line.level.label(),
            element: line.element.as_ref().map(|e| e.label.as_str()),
            message: &line.message,
        },
        |ui| {
            // 处置入口只给错误行：其余行没有可重来的操作，摆上去只是噪音。
            if line.level != LogLevel::Error {
                return;
            }
            if line.retryable && ui.add(widgets::chip(t, d, "重试", false)).clicked() {
                cmds.push(Cmd::RetryLog(line.id));
            }
            if ui.add(widgets::chip(t, d, "复制", false)).clicked() {
                ui.ctx().copy_text(full_text(line));
            }
        },
    );
    // 正文按行宽截断，完整错误链挂 hover；要抄走的话行尾有「复制」，
    // 或者直接在行上拖选（时间 / 分级 / 正文都可选中）。
    if let Some(detail) = &line.detail {
        let _ = out.message.on_hover_text(detail);
    }
    if let (Some(resp), Some(el)) = (out.element, &line.element) {
        if resp.clicked() {
            cmds.push(Cmd::LocateElement(el.refno));
        }
        resp.on_hover_text(format!("定位到 {}", el.label));
    }
}

fn full_text(line: &LogLineVm) -> String {
    let head = format!("{} {} {}", line.time, line.level.label(), line.message);
    match &line.detail {
        Some(detail) if detail != &line.message => format!("{head}\n{detail}"),
        _ => head,
    }
}

#[test]
fn task_log_filter_matches_whole_ids_in_messages_or_details() {
    let mut line = LogLineVm {
        id: 1,
        time: String::new(),
        level: LogLevel::Error,
        element: None,
        message: "task-1000 failed".into(),
        detail: None,
        retryable: false,
    };
    assert!(!mentions_task(&line, "task-100"));
    assert!(!mentions_task(&line, "1000"));
    assert!(mentions_task(&line, "task-1000"));
    line.detail = Some("task_id=task-100，正在检查".into());
    assert!(mentions_task(&line, "task-100"));
}
