//! 标题栏右上角的元素搜索：输入名称或参考号，挑中一条就树定位过去。
//!
//! 两种查法在这里合流，**都跟着按键走**，下拉分成两段：
//!
//! - **名称前缀**落到库里 `pe.name` 的索引范围扫，全库范围，毫秒级。在上一段。
//! - **名称片段**查本地 ngram 索引（ADR-0023），范围是当前 MDB 的设计库，
//!   亚毫秒。在下一段，段首挂一行标注说明范围与上一段不同。
//!
//! 曾经有过一个两段式交互：前缀搜空了才由人按回车去做库内逐行包含匹配（要等
//! 几十秒）。那条路在 ADR-0023 里整个退役了——子串既然已经亚毫秒，就没有理由
//! 让人先撞一次空再按一次回车。
//!
//! 参考号根本不打库：`24381/100819` 这种一眼认得出来的直接交给树定位。

use egui::{
    Align, Align2, Color32, CornerRadius, Id, Key, Layout, Modifiers, PopupCloseBehavior, Rect,
    RichText, Sense, Stroke, TextEdit, Ui, UiBuilder, pos2, vec2,
};
use egui_phosphor::regular as ph;

use crate::settings::ReadFaceKind;
use crate::style::theme_tokens::Font;
use crate::style::tokens::{Density, Tokens, radius};
use crate::vm::{SearchHitVm, SubIndexVm, TreeVm, WorkbenchVm};
use crate::{Cmd, RefU64};

/// 搜索框的绘制状态：输入串与下拉的高亮行。不进 Vm——它们是界面自己的事，
/// 与查询结果无关。
#[derive(Default)]
pub struct State {
    input: String,
    /// 下拉里高亮的那一行；输入一变就回到第一行。
    cursor: usize,
    open: bool,
    /// 上一次交出去的查询串。绘制层每帧都在跑，没有它同一个串会每帧发一遍。
    sent: String,
    summon: bool,
}

impl State {
    pub(super) fn summon(&mut self, from_tree: Option<&str>) {
        self.input = from_tree.unwrap_or_default().trim().to_owned();
        self.cursor = 0;
        self.summon = true;
    }

    pub(super) fn close(&mut self) {
        self.summon = false;
        self.input.clear();
        self.sent.clear();
        self.cursor = 0;
        self.open = false;
    }
}

/// 输入框里这一串是什么。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Query {
    Empty,
    /// 长得像参考号：不打库，回车直接定位。
    Ref(RefU64),
    /// 按名称查（原样交给宿主，前导 `/` 与大小写由数据层补齐）。
    Name(String),
}

/// 名称与参考号的分界。
///
/// 带前导 `/` 的一律是名称——PDMS 的名字都带它，参考号不带。这一条必须排在
/// 参考号解析前面：`/1516/100` 这种名字在 `RefU64` 眼里是个合法参考号。
///
/// 剩下的交给 `RefU64` 解析，但**纯数字要大过 u32 才算参考号**：`24381` 既可能
/// 是打了一半的参考号，也可能是名字的一截，而 `24381/100819` 不会有第二种读法。
/// 这条口径与命令行 `looks_like_ref` 是同一条——同一串在两个入口不该有两种答案。
fn classify(input: &str) -> Query {
    let input = input.trim();
    if input.is_empty() {
        return Query::Empty;
    }
    if input.starts_with('/') {
        return Query::Name(input.to_owned());
    }
    let looks_like_ref = input.contains(['/', '_', '=', ':'])
        || input
            .parse::<u64>()
            .is_ok_and(|packed| packed > u32::MAX as u64);
    match input.parse::<RefU64>() {
        Ok(refno) if looks_like_ref => Query::Ref(refno),
        _ => Query::Name(input.to_owned()),
    }
}

/// 下拉里的一行。
enum Row<'a> {
    /// 「定位参考号 …」：输入自己就是答案，不必等库。
    Ref(RefU64),
    Hit(&'a SearchHitVm),
}

impl Row<'_> {
    fn refno(&self) -> RefU64 {
        match self {
            Row::Ref(refno) => *refno,
            Row::Hit(hit) => hit.refno,
        }
    }
}

enum Hotkey {
    Move(i8),
    Submit,
    Close,
}

/// 下拉的宽度（基准密度下的点数）。
///
/// 得由内容自己钉住一份，`Popup::width` 只管得着首帧：弹层此后的宽度取自内容的
/// `min_rect`，而每一行的宽度又取自弹层给的可用宽。这个环中间只要有一帧什么都
/// 没画就锁死在 0，此后每一行都是零宽的——参考号贴到框的左边、名字被挤成几个
/// 字、整片文字漏到弹层外面盖在三维视图上——而且自己长不回来。
const DROPDOWN_WIDTH: f32 = 420.0;

pub fn search_box(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    state: &mut State,
    cmds: &mut Vec<Cmd>,
) {
    let width = ui.available_width().min(d.px(320.0));
    if width < d.px(24.0) {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(width, d.px(26.0)), Sense::hover());
    let id = Id::unique("chrome-search-input");
    if ui.is_enabled()
        && ui
            .ctx()
            .data_mut(|data| data.remove_temp::<bool>(Id::unique("guide-search")))
            .unwrap_or_default()
    {
        state.summon(None);
    }
    let summoned = ui.is_enabled() && std::mem::take(&mut state.summon);
    if summoned {
        ui.memory_mut(|m| m.request_focus(id));
        let mut edit = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        edit.cursor
            .set_char_range(Some(egui::text::CCursorRange::select_all_str(&state.input)));
        TextEdit::store_state(ui.ctx(), id, edit);
    }
    let focused = ui.memory(|memory| memory.has_focus(id));

    // 键盘要抢在 TextEdit 前面处理：单行输入自己会吃掉上下键（移光标）与回车
    // （失焦提交），等它处理完再问就什么都不剩了。
    let mut hotkey = None;
    let composing = crate::settings::shortcuts::composing(ui.ctx());
    // egui surrenders focus at the start of the Esc frame. Consume it here
    // before the dock can interpret it as "clear tree filter".
    if ui.is_enabled()
        && ui.memory(|m| m.top_modal_layer().is_none())
        && !composing
        && !vm.shortcuts_blocked
        && (focused || state.open || ui.memory(|m| m.had_focus_last_frame(id)))
    {
        ui.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                hotkey = Some(Hotkey::Move(1));
            } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                hotkey = Some(Hotkey::Move(-1));
            } else if i.consume_key(Modifiers::NONE, Key::Enter) {
                hotkey = Some(Hotkey::Submit);
            } else if i.consume_key(Modifiers::NONE, Key::Escape) {
                hotkey = Some(Hotkey::Close);
            }
        });
    }
    let text_rect = frame_and_text_rect(
        ui,
        t,
        d,
        rect,
        focused,
        state.input.is_empty(),
        &vm.shortcuts,
    );
    let hint = if text_rect.width() >= d.px(104.0) {
        "搜索名称或参考号"
    } else {
        "搜索"
    };
    let mut field = ui.new_child(
        UiBuilder::new()
            .max_rect(text_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let response = field.add(
        TextEdit::singleline(&mut state.input)
            .align(egui::Align2::LEFT_CENTER)
            .id(id)
            // 框体由 `frame_and_text_rect` 自绘，这里只要一块透明的文字区。
            .frame(egui::Frame::NONE)
            .background_color(Color32::TRANSPARENT)
            .desired_width(text_rect.width())
            .font(Font::meta(d))
            .text_color(t.text_primary)
            .hint_text(RichText::new(hint).font(Font::meta(d)).color(t.text_muted)),
    );
    if response.changed() {
        state.cursor = 0;
    }
    if response.changed() || response.gained_focus() || summoned {
        state.open = !state.input.trim().is_empty();
    }

    // TextEdit 会暂时把输入法的预编辑串写入 input。候选词和参考号都要等
    // 组合结束再解析。提交或取消所在帧仍归输入法，下一帧按最终内容去重。
    if composing {
        if response.changed() {
            ui.ctx().request_repaint();
        }
        return;
    }

    // 输入一变就发一次查询，两路一起。
    let query = classify(&state.input);
    // A name lookup can work even when project discovery has failed. Never expose
    // those hits (or a direct reference) until the project is ready for attributes.
    let failed = !vm.data_source_ok && matches!(vm.tree, TreeVm::Failed(_));
    match &query {
        _ if !vm.data_source_ok => state.sent.clear(),
        Query::Name(name) if state.sent != *name => {
            state.sent.clone_from(name);
            cmds.push(Cmd::SearchElements {
                query: name.clone(),
            });
        }
        Query::Empty | Query::Ref(_) if !state.sent.is_empty() => {
            state.sent.clear();
            cmds.push(Cmd::CloseSearch);
        }
        _ => {}
    }

    let (rows, prefix_rows) = if vm.data_source_ok {
        rows_of(vm, &query)
    } else {
        (Vec::new(), 0)
    };
    state.cursor = state.cursor.min(rows.len().saturating_sub(1));

    let mut picked = None;
    let mut reconnect = false;
    match hotkey {
        Some(Hotkey::Submit) if failed && state.open => reconnect = true,
        Some(Hotkey::Move(step)) if !rows.is_empty() => {
            state.cursor = moved(state.cursor, step, rows.len());
            state.open = true;
        }
        // 没有可选的行时回车什么都不做：两段式退役之后它不再是任何东西的入口。
        Some(Hotkey::Submit) => {
            if let Some(row) = rows.get(state.cursor) {
                picked = Some(row.refno());
            }
        }
        Some(Hotkey::Close) => {
            state.close();
            cmds.push(Cmd::CloseSearch);
            ui.memory_mut(|memory| memory.surrender_focus(id));
        }
        Some(Hotkey::Move(_)) | None => {}
    }

    if state.open && ui.is_enabled() {
        let mut open = true;
        let cursor = state.cursor;
        let clicked = egui::Popup::from_response(&response)
            .id(Id::unique("chrome-search-popup"))
            .anchor(rect)
            .open_bool(&mut open)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .gap(d.px(4.0))
            .width(d.px(DROPDOWN_WIDTH))
            .frame(
                egui::Frame::new()
                    .fill(t.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, t.border))
                    .corner_radius(CornerRadius::same(radius::MD))
                    .inner_margin(egui::Margin::symmetric(0, d.px(4.0) as i8))
                    .shadow(ui.style().visuals.popup_shadow),
            )
            .show(|ui| {
                if vm.data_source_ok {
                    return dropdown(ui, t, d, vm, &query, &rows, prefix_rows, cursor);
                }
                ui.set_min_width(d.px(DROPDOWN_WIDTH));
                if failed {
                    note(ui, d, "数据源连接失败，按回车重试", t.danger);
                    ui.horizontal(|ui| {
                        ui.add_space(d.px(8.));
                        reconnect |= ui
                            .add(crate::style::widgets::button(t, d, "重新连接"))
                            .clicked();
                    });
                } else {
                    note(ui, d, "正在连接数据源，连接后继续搜索…", t.text_secondary);
                }
                None
            })
            .and_then(|inner| inner.inner);
        state.open = open;
        picked = picked.or(clicked);
    }

    if reconnect {
        cmds.push(Cmd::Reconnect);
        state.open = true;
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    if let Some(refno) = picked {
        // 定位走命令行 `/名称` 那条既有链路：选中、展开祖先、把行滚进视野。
        cmds.push(Cmd::LocateInTree(refno));
        state.close();
        cmds.push(Cmd::CloseSearch);
        ui.memory_mut(|memory| memory.surrender_focus(id));
    }
}

/// 画框体、放大镜与空框时的 Ctrl K，返回留给文字的那一段。
///
/// 都画在 TextEdit **之前**：同一层里后画的盖住先画的，反过来底色会把文字埋了。
/// 代价是聚焦描边慢一帧（`focused` 取自上一帧的记忆），交互中每帧都在重绘，看不出来。
fn frame_and_text_rect(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    rect: Rect,
    focused: bool,
    empty: bool,
    keys: &crate::settings::shortcuts::Bindings,
) -> Rect {
    let cr = CornerRadius::same(radius::MD);
    let painter = ui.painter();
    painter.rect_filled(rect, cr, t.bg_input);
    painter.rect_stroke(
        rect,
        cr,
        Stroke::new(1.0_f32, if focused { t.accent } else { t.border }),
        egui::StrokeKind::Inside,
    );
    if rect.width() < d.px(76.0) {
        return rect.shrink2(vec2(d.px(4.0), 0.0));
    }
    let pad = d.px(10.0);
    let icon = painter.layout_no_wrap(
        ph::MAGNIFYING_GLASS.to_owned(),
        egui::FontId::new(d.px(13.0), egui::FontFamily::Proportional),
        t.text_muted,
    );
    let icon_w = icon.size().x;
    painter.galley(
        pos2(rect.left() + pad, rect.center().y - icon.size().y / 2.0),
        icon,
        t.text_muted,
    );
    let mut right = rect.right() - pad;
    if empty && !focused && rect.width() >= d.px(196.0) {
        let key = painter.layout_no_wrap(
            keys.label(crate::settings::shortcuts::Action::Search),
            Font::mono_micro(d),
            t.text_muted,
        );
        let size = key.size();
        painter.galley(
            pos2(right - size.x, rect.center().y - size.y / 2.0),
            key,
            t.text_muted,
        );
        right -= size.x + d.px(8.0);
    }
    Rect::from_min_max(
        pos2(rect.left() + pad + icon_w + d.px(8.0), rect.top()),
        pos2(right, rect.bottom()),
    )
}

/// 手上这份结果确实是当前输入串的结果。
///
/// 结果总要晚一拍回来，那期间 `hits` 还是上一个串的；不对表就会把旧命中挂在
/// 新输入下面。
fn settled(vm: &WorkbenchVm, query: &Query) -> bool {
    matches!(query, Query::Name(name) if vm.search.query == *name)
}

/// 下拉里那些**可选**的行，以及前缀段占了其中前几行。
///
/// 两段拼成一串而不是两个列表：键盘上下要能从前缀段一路穿到子串段，光标那套
/// 环绕逻辑只认一个连续序号。段界只用来插那行标注，不参与选择。
fn rows_of<'a>(vm: &'a WorkbenchVm, query: &Query) -> (Vec<Row<'a>>, usize) {
    match query {
        Query::Ref(refno) => (vec![Row::Ref(*refno)], 1),
        Query::Name(_) if settled(vm, query) => {
            let mut rows: Vec<Row<'a>> = vm.search.hits.iter().map(Row::Hit).collect();
            let prefix_rows = rows.len();
            rows.extend(vm.search.sub_hits.iter().map(Row::Hit));
            (rows, prefix_rows)
        }
        _ => (Vec::new(), 0),
    }
}

/// 光标挪一格，两头环绕。`len` 保证不为 0 由调用方负责。
fn moved(cursor: usize, step: i8, len: usize) -> usize {
    let last = len - 1;
    match step {
        1 if cursor >= last => 0,
        1 => cursor + 1,
        _ if cursor == 0 => last,
        _ => cursor - 1,
    }
}

fn dropdown(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    vm: &WorkbenchVm,
    query: &Query,
    rows: &[Row<'_>],
    prefix_rows: usize,
    cursor: usize,
) -> Option<RefU64> {
    ui.set_min_width(d.px(DROPDOWN_WIDTH));
    ui.spacing_mut().item_spacing.y = 0.0;
    let name = match query {
        Query::Name(name) => Some(name.as_str()),
        _ => None,
    };
    let mut picked = None;
    for (index, row) in rows.iter().enumerate() {
        // 子串段的段首挂一行不可选的标注：这一段的范围与上一段不一样，
        // 不说清楚人会以为搜索框把别的库漏了。
        if let (true, Some(name)) = (index == prefix_rows, name) {
            note(ui, d, &substring_header(vm, name), t.text_muted);
        }
        if candidate_row(ui, t, d, row, index == cursor) {
            picked = Some(row.refno());
        }
    }
    let Some(name) = name else {
        if matches!(query, Query::Ref(_)) {
            note(ui, d, "回车定位到这个参考号", t.text_muted);
        }
        return picked;
    };
    // 名称查询下候选行与状态行不许同时为空：空内容会把弹层的宽度压成 0，而那是
    // 回不来的（见 `DROPDOWN_WIDTH`）。
    //
    // 所以「在途」认的是结果有没有对上表，而不是 `running` 立没立起来：查询这一
    // 帧才进 `cmds`，宿主下一帧才认领它，中间那一帧两个字段都还空着——照
    // `running` 判，正好就是一行都不画的那一帧。
    if let Some(error) = &vm.search.error {
        note(ui, d, error, t.danger);
    } else if !settled(vm, query) {
        note(ui, d, "搜索中…", t.text_muted);
    } else if rows.is_empty() {
        note(ui, d, &miss_text(vm, name), t.text_secondary);
    } else if vm.search.truncated {
        note(
            ui,
            d,
            "命中太多，只列前几条；多打几个字缩小范围",
            t.text_muted,
        );
    }
    // 子串那一路的近况与前缀有没有命中无关——「先看开头匹配的」正是要在
    // 前缀有命中时也说出来。
    match &vm.search.sub_state {
        SubIndexVm::Building { done, total } => note(
            ui,
            d,
            &format!("子串索引准备中（{done}/{total} 库）…先看开头匹配的"),
            t.text_muted,
        ),
        SubIndexVm::Failed(reason) => note(
            ui,
            d,
            &format!("子串搜索不可用：{reason}（命令行输入 reindex 重建）"),
            t.danger,
        ),
        // 浏览器端没有索引。只在前缀也一无所获时说，免得每次搜索都念一遍。
        //
        // 服务供数下不说：那一面本来就不建本地子串索引（`Off` 是这个意思），而前缀
        // 那一路吃的服务端快照索引自己就含子串——把它说成「仅桌面端提供」是假话。
        SubIndexVm::Off if store_coverage(vm) && rows.is_empty() && settled(vm, query) => {
            note(ui, d, "按中间片段搜索仅桌面端提供", t.text_muted)
        }
        SubIndexVm::Off | SubIndexVm::Ready => {}
    }
    picked
}

/// 命中来自库供数那一面吗。
fn store_coverage(vm: &WorkbenchVm) -> bool {
    vm.search.coverage == ReadFaceKind::Store
}

/// 命中范围的尾注。库供数的两路索引都只认已经进了 `pe` 的元素：说「没有」之前
/// 得先交代这个范围，不然听起来像整个工程里都没有（计划 §5.5）。
fn coverage_note(vm: &WorkbenchVm) -> &'static str {
    if store_coverage(vm) {
        "（只覆盖已入库元素）"
    } else {
        ""
    }
}

/// 子串那一段的段首标注：这一段的范围与上一段不一样，不说清楚人会以为搜索框把
/// 别的库漏了。
fn substring_header(vm: &WorkbenchVm, name: &str) -> String {
    format!(
        "名字中间含「{name}」——{} 个设计库（当前 MDB）{}",
        vm.search.scope_dbs,
        coverage_note(vm)
    )
}

/// 一行都没搜着时那句话。
fn miss_text(vm: &WorkbenchVm, name: &str) -> String {
    match vm.search.sub_state {
        // 子串这一路真的搜过了才敢替它说「也没有」。
        SubIndexVm::Ready => format!(
            "没有名字以「{name}」开头的元素；{} 个设计库里也没有名字含它的{}",
            vm.search.scope_dbs,
            coverage_note(vm)
        ),
        _ => format!("没有名字以「{name}」开头的元素{}", coverage_note(vm)),
    }
}

/// 一条候选。左起类型图标 + 类型 + 全名，右侧参考号；树外元素另挂一枚标。
fn candidate_row(ui: &mut Ui, t: &Tokens, d: Density, row: &Row<'_>, active: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), d.px(28.0)), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response.clicked();
    }
    let painter = ui.painter();
    if active || response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(radius::SM), t.bg_hover);
    }
    let pad = d.px(10.0);
    let cy = rect.center().y;
    let mut x = rect.left() + pad;
    painter.text(
        pos2(x, cy),
        Align2::LEFT_CENTER,
        match row {
            Row::Ref(_) => ph::CROSSHAIR,
            Row::Hit(hit) => super::noun_icon(&hit.noun),
        },
        egui::FontId::new(d.px(13.0), egui::FontFamily::Proportional),
        if active { t.accent } else { t.text_muted },
    );
    x += d.px(20.0);
    if let Row::Hit(hit) = row {
        let noun = painter.text(
            pos2(x, cy),
            Align2::LEFT_CENTER,
            &hit.noun,
            Font::mono_micro(d),
            t.text_muted,
        );
        x = noun.right() + d.px(8.0);
    }
    let refno = painter.text(
        pos2(rect.right() - pad, cy),
        Align2::RIGHT_CENTER,
        row.refno().to_pdms_str(),
        Font::mono_micro(d),
        t.text_muted,
    );
    let mut right = refno.left() - d.px(8.0);
    if matches!(row, Row::Hit(hit) if !hit.in_tree) {
        let tag = painter.text(
            pos2(right, cy),
            Align2::RIGHT_CENTER,
            "树外",
            Font::micro(d),
            t.warn,
        );
        right = tag.left() - d.px(6.0);
    }
    let label = match row {
        Row::Ref(_) => "定位参考号",
        Row::Hit(hit) => hit.name.as_str(),
    };
    painter.text(
        pos2(x, cy),
        Align2::LEFT_CENTER,
        elide_middle(label, (right - x).max(d.px(40.0)), d),
        Font::meta(d),
        if active {
            t.text_primary
        } else {
            t.text_secondary
        },
    );
    response.clicked()
}

fn note(ui: &mut Ui, d: Density, text: &str, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), d.px(22.0)), Sense::hover());
    ui.painter().text(
        pos2(rect.left() + d.px(10.0), rect.center().y),
        Align2::LEFT_CENTER,
        text,
        Font::micro(d),
        color,
    );
}

/// 名字长过给它的那一段就掐中间。**不掐尾巴**：两头都是分辨元素的关键，
/// 掐尾会把 `/C-CO-1RX-210-AB` 与 `/C-CO-1RX-210-CD` 变成同一行。
///
/// 宽度按字符数粗估：真正的排版结果要画完才知道，而候选行只求「看得出是哪一个」。
fn elide_middle(text: &str, width: f32, d: Density) -> String {
    let fits = (width / (d.meta() * 0.62)).floor().max(6.0) as usize;
    let chars = text.chars().count();
    if chars <= fits {
        return text.to_owned();
    }
    let keep = fits.saturating_sub(1);
    let head = keep.div_ceil(2);
    let front: String = text.chars().take(head).collect();
    let back: String = text.chars().skip(chars - (keep - head)).collect();
    format!("{front}…{back}")
}

#[cfg(test)]
mod tests {
    use super::{
        DROPDOWN_WIDTH, Query, ReadFaceKind, Row, classify, dropdown, elide_middle, miss_text,
        moved, rows_of, store_coverage, substring_header,
    };
    use crate::RefU64;
    use crate::style::tokens::{Density, Tokens};
    use crate::vm::{SearchHitVm, SearchVm, SubIndexVm, WorkbenchVm};

    fn hit(name: &str, packed: u64) -> SearchHitVm {
        SearchHitVm {
            refno: RefU64::from(packed),
            name: name.to_owned(),
            noun: "EQUI".to_owned(),
            in_tree: true,
            dbnum: 7997,
        }
    }

    fn vm_with(query: &str, prefix: &[&str], substring: &[&str]) -> WorkbenchVm {
        let mut vm = WorkbenchVm::default();
        vm.search = SearchVm {
            query: query.to_owned(),
            hits: prefix
                .iter()
                .enumerate()
                .map(|(i, name)| hit(name, 100 + i as u64))
                .collect(),
            sub_hits: substring
                .iter()
                .enumerate()
                .map(|(i, name)| hit(name, 200 + i as u64))
                .collect(),
            ..Default::default()
        };
        vm
    }

    fn draw_search(
        ctx: &egui::Context,
        state: &mut super::State,
        vm: &WorkbenchVm,
        events: Vec<egui::Event>,
    ) -> Vec<crate::Cmd> {
        draw_with_canvas_focus(ctx, state, vm, events, true)
    }

    fn draw_with_canvas_focus(
        ctx: &egui::Context,
        state: &mut super::State,
        vm: &WorkbenchVm,
        events: Vec<egui::Event>,
        focused: bool,
    ) -> Vec<crate::Cmd> {
        use super::{Id, search_box};
        let mut cmds = Vec::new();
        ctx.begin_pass(egui::RawInput {
            events,
            focused,
            ..Default::default()
        });
        egui::Area::new(Id::unique("search-test")).show(ctx, |ui| {
            ui.set_width(500.);
            search_box(
                ui,
                &Tokens::light(),
                Density::Standard,
                vm,
                state,
                &mut cmds,
            );
        });
        ctx.end_pass().textures_delta.clear();
        cmds
    }

    #[test]
    fn search_waits_for_ime_commit_and_discards_cancelled_preedit() {
        for focused in [true, false] {
            check_composition(focused);
        }
    }

    fn check_composition(focused: bool) {
        use egui::{Event, ImeEvent};
        use super::{Cmd, State};
        let ctx = egui::Context::default();
        let mut state = State::default();
        let vm = WorkbenchVm {
            data_source_ok: true,
            ..Default::default()
        };
        // Web 上焦点会从画布转到隐藏的 input，但同一个 egui 输入框仍在编辑。
        let run =
            |state: &mut State, events| draw_with_canvas_focus(&ctx, state, &vm, events, focused);
        let preedit = |text: &str| {
            Event::Ime(ImeEvent::Preedit {
                text: text.into(),
                active_range_chars: None,
            })
        };
        run(&mut state, vec![]);
        state.summon(None);
        run(&mut state, vec![]);
        for events in [
            vec![preedit("zhong")],
            vec![],
            vec![preedit("中")],
            vec![],
            vec![preedit("")],
            vec![],
        ] {
            assert!(run(&mut state, events).is_empty());
        }
        assert!(state.input.is_empty());
        assert!(run(&mut state, vec![preedit("管道")]).is_empty());
        let mut cmds = run(
            &mut state,
            vec![Event::Ime(ImeEvent::Commit("管道".into()))],
        );
        cmds.extend(run(&mut state, vec![]));
        assert!(matches!(&cmds[..], [Cmd::SearchElements { query }] if query == "管道"));
        assert_eq!(state.input, "管道");
        assert!(state.open);
    }

    #[test]
    fn tree_search_prefills_and_selects_text_then_esc_dismisses_only_search() {
        use super::{Cmd, Key, Modifiers, State};
        let ctx = egui::Context::default();
        let mut state = State::default();
        let vm = WorkbenchVm {
            data_source_ok: true,
            ..Default::default()
        };
        let run = |state: &mut State, events| draw_search(&ctx, state, &vm, events);
        run(&mut state, vec![]); // Area's sizing pass disables input.
        state.summon(Some(" FTUB "));
        let cmds = run(&mut state, vec![]);
        assert!(matches!(&cmds[..], [Cmd::SearchElements { query }] if query == "FTUB"));
        assert!(state.open);
        run(&mut state, vec![egui::Event::Text("LINE".into())]);
        assert_eq!(state.input, "LINE");
        let cmds = run(
            &mut state,
            vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
        );
        assert!(matches!(cmds.as_slice(), [Cmd::CloseSearch]));
        assert!(!state.open);
        state.summon(None);
        assert!(state.input.is_empty());
    }

    #[test]
    fn offline_search_preserves_input_and_retries_before_looking_up_names_or_references() {
        use super::{Cmd, Id, Key, Modifiers, State, TreeVm, search_box};
        for input in ["/1RX-345", "=24384/23225"] {
            let ctx = egui::Context::default();
            let mut state = State::default();
            let mut vm = vm_with(input, &[input], &[]);
            vm.data_source_ok = false;
            vm.tree = TreeVm::Failed("offline".into());
            let run = |state: &mut State, vm: &WorkbenchVm, enter| {
                let mut cmds = Vec::new();
                let events = if enter {
                    vec![egui::Event::Key {
                        key: Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    }]
                } else {
                    Vec::new()
                };
                ctx.begin_pass(egui::RawInput {
                    events,
                    ..Default::default()
                });
                egui::Area::new(Id::unique("offline-search")).show(&ctx, |ui| {
                    ui.set_width(500.);
                    search_box(ui, &Tokens::dark(), Density::Standard, vm, state, &mut cmds);
                });
                ctx.end_pass().textures_delta.clear();
                cmds
            };
            run(&mut state, &vm, false);
            state.summon(Some(input));
            assert!(run(&mut state, &vm, false).is_empty());
            assert!(matches!(&run(&mut state, &vm, true)[..], [Cmd::Reconnect]));
            vm.tree = TreeVm::Loading;
            assert!(run(&mut state, &vm, false).is_empty());
            assert_eq!(state.input, input);
            assert!(state.open);
            vm.data_source_ok = true;
            let cmds = run(&mut state, &vm, false);
            if input.starts_with('/') {
                assert!(matches!(&cmds[..], [Cmd::SearchElements { query }] if query == input));
            } else {
                assert!(cmds.is_empty());
            }
            assert!(run(&mut state, &vm, false).is_empty());
            assert!(matches!(
                run(&mut state, &vm, true).first(),
                Some(Cmd::LocateInTree(_))
            ));
        }
    }

    #[test]
    fn the_two_sections_join_into_one_selectable_run() {
        let vm = vm_with("rs", &["/rs-a", "/rs-b"], &["/x-rs-1"]);
        let (rows, prefix_rows) = rows_of(&vm, &Query::Name("rs".into()));
        assert_eq!(prefix_rows, 2);
        let names: Vec<&str> = rows
            .iter()
            .map(|row| match row {
                Row::Hit(hit) => hit.name.as_str(),
                Row::Ref(_) => "ref",
            })
            .collect();
        assert_eq!(names, vec!["/rs-a", "/rs-b", "/x-rs-1"]);

        // 只有子串命中时段界在 0：标注排在第一行，前缀段整个不出现。
        let vm = vm_with("rs", &[], &["/x-rs-1"]);
        assert_eq!(rows_of(&vm, &Query::Name("rs".into())).1, 0);

        // 结果还是上一个串的（没对上表）就一行都不给——旧命中不许挂在新输入下面。
        let vm = vm_with("rs", &["/rs-a"], &["/x-rs-1"]);
        assert!(rows_of(&vm, &Query::Name("rs-c".into())).0.is_empty());

        // 一行都没有时回车没有任何可发的东西：两段式退役之后它不再是入口。
        let empty = WorkbenchVm::default();
        assert!(rows_of(&empty, &Query::Name("rs".into())).0.is_empty());
    }

    /// 光标在两段拼起来的那一串上环绕，不在段界卡住。
    #[test]
    fn the_cursor_wraps_across_both_sections() {
        // 3 行：0 1 2 属于「前缀 2 条 + 子串 1 条」那一串。
        assert_eq!(moved(0, 1, 3), 1);
        assert_eq!(moved(1, 1, 3), 2, "跨段界照样往下走");
        assert_eq!(moved(2, 1, 3), 0, "末行往下回到头");
        assert_eq!(moved(0, -1, 3), 2, "首行往上绕到尾");
        assert_eq!(moved(2, -1, 3), 1);
        assert_eq!(moved(0, 1, 1), 0, "只有一行时怎么按都是它");
    }

    /// 参考号与名称分得开，是这个框能同时接两种输入的前提。
    #[test]
    fn refnos_and_names_take_different_roads() {
        assert_eq!(
            classify("24381/100819"),
            Query::Ref("24381/100819".parse().unwrap())
        );
        assert_eq!(
            classify("24381_100819"),
            Query::Ref("24381/100819".parse().unwrap())
        );
        assert_eq!(classify("  1RX-210 "), Query::Name("1RX-210".into()));
        assert_eq!(classify("/1RX-210"), Query::Name("/1RX-210".into()));
        // 名字里带斜杠也照样是名字：前导 `/` 那一条先判，不然它会被当成参考号。
        assert_eq!(classify("/1516/100"), Query::Name("/1516/100".into()));
        // 打了一半的参考号还是名字：`24381` 也可能是名字的一截。
        assert_eq!(classify("24381"), Query::Name("24381".into()));
        assert_eq!(classify("   "), Query::Empty);
    }

    /// 下拉自己撑开宽度，就算上一帧把它压成了零宽；名称查询下也总有一行东西。
    ///
    /// 这两件事是同一件：弹层的宽度取自内容的 `min_rect`，而每一行的宽度又取自
    /// 弹层给的可用宽。这个环空过一帧就锁死在 0，此后参考号贴在框的左边、名字
    /// 只剩几个字、整片文字漏到弹层外面盖住三维视图，而且自己长不回来。
    #[test]
    fn the_dropdown_holds_its_width_open_even_before_results_land() {
        let t = Tokens::dark();
        let d = Density::Standard;
        let query = Query::Name("rs".into());
        // 第一份是查询刚进 `cmds`、结果还没对上表的那一帧——正是它把宽度压没的。
        let states = [
            WorkbenchVm::default(),
            vm_with("rs", &["/rs-a"], &["/x-rs"]),
        ];

        for vm in states {
            let (rows, prefix_rows) = rows_of(&vm, &query);
            let mut size = egui::Vec2::ZERO;
            egui::__run_test_ui(|ui| {
                // 上一帧留下的零宽 max_rect：不自己钉宽度就照着它画每一行。
                let squeezed = egui::Rect::from_min_size(ui.max_rect().min, egui::Vec2::ZERO);
                let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(squeezed));
                dropdown(&mut ui, &t, d, &vm, &query, &rows, prefix_rows, 0);
                size = ui.min_rect().size();
            });
            assert_eq!(size.x, d.px(DROPDOWN_WIDTH), "宽度得由内容自己钉住");
            assert!(size.y > 0.0, "一行都不画的那一帧就是宽度归零的那一帧");
        }
    }

    /// 库供数那两路索引只认已经进了 `pe` 的元素，说「没有」之前先把这个范围交代
    /// 清楚；服务供数搜的是服务端快照索引，没这回事，那句尾注一个字都不许出现
    /// （计划 §5.5）。
    #[test]
    fn store_mode_search_names_its_coverage() {
        let mut vm = vm_with("rs", &[], &[]);
        vm.search.scope_dbs = 2;
        vm.search.sub_state = SubIndexVm::Ready;

        vm.search.coverage = ReadFaceKind::Service;
        assert!(!store_coverage(&vm));
        assert_eq!(
            miss_text(&vm, "rs"),
            "没有名字以「rs」开头的元素；2 个设计库里也没有名字含它的"
        );
        assert_eq!(
            substring_header(&vm, "rs"),
            "名字中间含「rs」——2 个设计库（当前 MDB）"
        );

        vm.search.coverage = ReadFaceKind::Store;
        assert!(store_coverage(&vm));
        assert_eq!(
            miss_text(&vm, "rs"),
            "没有名字以「rs」开头的元素；2 个设计库里也没有名字含它的（只覆盖已入库元素）"
        );
        assert_eq!(
            substring_header(&vm, "rs"),
            "名字中间含「rs」——2 个设计库（当前 MDB）（只覆盖已入库元素）"
        );
        // 子串那一路还没就绪时不替它说「也没有」，但范围照样得标。
        vm.search.sub_state = SubIndexVm::Building { done: 1, total: 2 };
        assert_eq!(
            miss_text(&vm, "rs"),
            "没有名字以「rs」开头的元素（只覆盖已入库元素）"
        );
    }

    /// 「按中间片段搜索仅桌面端提供」只在库供数下说。服务供数本来就不建本地子串
    /// 索引（`Off` 就是这个意思），而前缀那一路吃的服务端快照索引自己含子串——
    /// 那一面说这句话是假话，跟是不是浏览器端没有关系。源码钉那一臂的门。
    #[test]
    fn service_mode_never_claims_substring_search_is_desktop_only() {
        let source = include_str!("search.rs");
        let body = source
            .split_once("#[cfg(test)]")
            .map(|(body, _)| body)
            .unwrap_or(source);
        let guard = body
            .split_once("SubIndexVm::Off if ")
            .expect("「不提供」那一臂")
            .1
            .split_once("=>")
            .expect("臂体")
            .0;
        assert!(
            guard.contains("store_coverage(vm)"),
            "服务供数也会说这句：{guard}"
        );
    }

    #[test]
    fn long_names_lose_their_middle_not_their_tail() {
        let elided = elide_middle("/C-CO-1RX-210-AB", 40.0, Density::Standard);
        assert!(elided.contains('…'), "{elided}");
        assert!(elided.ends_with("AB"), "{elided}");
        assert_eq!(
            elide_middle("/1RX-210", 400.0, Density::Standard),
            "/1RX-210"
        );
    }
}
