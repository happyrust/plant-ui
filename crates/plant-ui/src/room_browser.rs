//! 房间浏览器只对已收到的清单做本地检索、筛选与排序。
//! 聚焦复用房间视图，查看房间树不会隐式加载模型。
use crate::style::{
    theme_tokens::Font,
    tokens::{Density, Tokens},
    widgets,
};
use crate::{Cmd, RefU64};
use egui::{
    Align2, Button, Id, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use egui_phosphor::regular as ph;

#[path = "room_browser_filter.rs"]
mod scope;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct List {
    pub rows: Vec<Row>,
    pub service: bool,
    pub legacy: bool,
    pub counting: bool,
    pub degraded: bool,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Vm {
    #[default]
    Idle,
    Loading(Option<List>),
    Ready(List),
    Failed(String),
}
impl Vm {
    pub fn begin_query(&mut self) {
        let previous = match std::mem::take(self) {
            Self::Ready(mut l) | Self::Loading(Some(mut l)) => {
                l.error = None;
                l.counting = false;
                Some(l)
            }
            _ => None,
        };
        *self = Self::Loading(previous);
    }
    pub fn loading(&self) -> bool {
        matches!(self, Self::Loading(_))
    }
    pub fn fail(&mut self, message: String) {
        *self = match std::mem::take(self) {
            Self::Loading(Some(mut list)) => {
                list.error = Some(format!("刷新失败，保留上次结果 · {message}"));
                Self::Ready(list)
            }
            _ => Self::Failed(message),
        };
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub room: RefU64,
    pub site: Option<RefU64>,
    pub site_name: String,
    pub dbnum: Option<u32>,
    pub name: String,
    pub room_num: String,
    pub room_code: Option<String>,
    pub valid_name: bool,
    pub panel_count: usize,
    pub member_count: Option<usize>,
    pub pending_recalc: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowState {
    Ok,
    Pending,
    Empty,
    Invalid,
    Unknown,
    NoPanels,
}
impl Row {
    pub fn site_label(&self) -> String {
        match self.site {
            None => "未知 SITE".into(),
            Some(site) if self.site_name.trim().is_empty() => site.to_e3d_id(),
            Some(_) => self.site_name.clone(),
        }
    }
    fn site_caption(&self) -> String {
        match self.site {
            Some(site) if !self.site_name.trim().is_empty() => {
                format!("{} · {}", self.site_name, site.to_e3d_id())
            }
            _ => self.site_label(),
        }
    }
    pub fn status_label(&self) -> &'static str {
        match self.state() {
            RowState::Invalid => "命名不合规",
            RowState::Pending => "待重算",
            RowState::Empty => "空房间",
            RowState::NoPanels => "无面板",
            RowState::Unknown => "成员数未知",
            RowState::Ok => "已就绪",
        }
    }
    fn state(&self) -> RowState {
        if !self.valid_name {
            RowState::Invalid
        } else if self.pending_recalc {
            RowState::Pending
        } else if self.panel_count == 0 {
            RowState::NoPanels
        } else {
            match self.member_count {
                None => RowState::Unknown,
                Some(0) => RowState::Empty,
                Some(_) => RowState::Ok,
            }
        }
    }
    fn focusable(&self) -> bool {
        self.panel_count > 0 || self.member_count.is_some_and(|n| n > 0)
    }
    fn matches(&self, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        let hit = |v: &str| v.to_lowercase().contains(needle);
        hit(&self.room_num)
            || hit(&self.name)
            || self.room_code.as_deref().is_some_and(hit)
            || self.room.to_e3d_id().contains(needle)
            || self.room.to_string().contains(needle)
    }
    fn number(&self) -> String {
        if self.room_num.trim().is_empty() {
            self.room.to_e3d_id()
        } else {
            self.room_num.clone()
        }
    }
    fn count(&self) -> String {
        self.member_count
            .map_or_else(|| "—".into(), |n| n.to_string())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    WithPanels,
    NoPanels,
    Pending,
    Empty,
    Invalid,
}
impl Filter {
    fn admits(self, r: &Row) -> bool {
        match self {
            Self::All => true,
            Self::WithPanels => r.panel_count > 0,
            Self::NoPanels => r.panel_count == 0,
            Self::Pending => r.pending_recalc,
            Self::Empty => r.state() == RowState::Empty,
            Self::Invalid => !r.valid_name,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::WithPanels => "有面板",
            Self::NoPanels => "无面板",
            Self::Pending => "待重算",
            Self::Empty => "空房间",
            Self::Invalid => "命名异常",
        }
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Order {
    #[default]
    Number,
    Name,
    Panels,
    Members,
}
#[derive(Default)]
pub struct State {
    pub open: bool,
    sites: scope::Picker,
    rooms: scope::Picker,
    exporting: bool,
    export_message: Option<String>,
    search: String,
    filter: Filter,
    order: Order,
    reverse: bool,
    selected: Option<RefU64>,
    scroll: bool,
    first: bool,
}
impl State {
    pub fn export_finished(&mut self, message: String) {
        self.exporting = false;
        self.export_message = Some(message);
    }
    pub fn clear_query(&mut self) {
        *self = Self {
            open: self.open,
            exporting: self.exporting,
            ..Default::default()
        }
    }
    fn reset_results(&mut self) {
        self.selected = None;
        self.scroll = true
    }
    fn sort_by(&mut self, sort: Order) {
        self.reverse = if self.order == sort {
            !self.reverse
        } else {
            matches!(sort, Order::Panels | Order::Members)
        };
        self.order = sort;
        self.scroll = true;
    }
    fn visible<'a>(&self, rows: &'a [Row]) -> Vec<&'a Row> {
        let needle = self.search.trim().to_lowercase();
        let mut result: Vec<_> = rows
            .iter()
            .filter(|r| {
                self.sites.admits(r.site)
                    && self.rooms.admits(Some(r.room))
                    && self.filter.admits(r)
                    && r.matches(&needle)
            })
            .collect();
        if self.order != Order::Number || self.reverse {
            result.sort_by(|a, b| {
                let cmp = match self.order {
                    Order::Number => a.room_num.cmp(&b.room_num),
                    Order::Name => a.name.cmp(&b.name),
                    Order::Panels => a.panel_count.cmp(&b.panel_count),
                    Order::Members => match (a.member_count, b.member_count) {
                        (None, Some(_)) => return std::cmp::Ordering::Greater,
                        (Some(_), None) => return std::cmp::Ordering::Less,
                        (a, b) => a.cmp(&b),
                    },
                };
                if self.reverse { cmp.reverse() } else { cmp }
            });
        }
        result
    }
}

fn paint(
    ui: &Ui,
    rect: Rect,
    anchor: Align2,
    label: impl ToString,
    font: egui::FontId,
    ink: egui::Color32,
) {
    if rect.is_positive() {
        let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
        let at = match anchor {
            Align2::RIGHT_CENTER => rect.right_center(),
            Align2::CENTER_CENTER => rect.center(),
            _ => rect.left_center(),
        };
        p.text(at, anchor, label, font, ink);
    }
}
fn block(ui: &mut Ui, h: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover())
        .0
}
fn span(r: Rect, x: f32, w: f32) -> Rect {
    Rect::from_min_size(pos2(r.left() + x, r.top()), vec2(w.max(0.), r.height()))
}
fn line(ui: &Ui, r: Rect, t: &Tokens) {
    ui.painter()
        .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1., t.border));
}
fn button(
    ui: &mut Ui,
    r: Rect,
    t: &Tokens,
    d: Density,
    label: &str,
    primary: bool,
    enabled: bool,
) -> egui::Response {
    let (bg, fg, border) = if primary {
        (t.accent, t.accent_ink, t.accent)
    } else {
        (t.bg_panel, t.text_primary, t.border_strong)
    };
    let btn = Button::new(RichText::new(label).font(Font::label(d)).color(fg))
        .fill(bg)
        .stroke(Stroke::new(1., border))
        .truncate();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
    if !enabled {
        child.disable();
    }
    child.place(r, btn)
}

pub fn show(ctx: &egui::Context, t: &Tokens, d: Density, vm: &Vm, state: &mut State) -> Vec<Cmd> {
    let mut cmds = Vec::new();
    if !state.open {
        state.first = false;
        return cmds;
    }
    let t = &t.workbench();
    let bounds = widgets::panel_bounds(ctx, d);
    let size = vec2(d.px(1020.), d.px(650.)).min(bounds);
    let search_id = Id::unique("room-browser-search");
    if !egui::Popup::is_any_open(ctx)
        && !crate::settings::shortcuts::composing(ctx)
        && ctx.memory(|m| m.top_modal_layer().is_none())
        && (ctx.memory(|m| m.has_focus(search_id)) || !ctx.text_edit_focused())
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        if !state.search.is_empty()
            || state.filter != Filter::All
            || !state.rooms.selected.is_empty()
            || !state.sites.selected.is_empty()
        {
            state.clear_query();
            state.reset_results();
        } else {
            state.open = false;
            state.first = false;
            return cmds;
        }
    }
    egui::Window::new("房间浏览器")
        .id(Id::unique("room-browser-window"))
        .title_bar(false)
        .collapsible(false)
        .resizable(true)
        .default_size(size)
        .min_size(vec2(d.px(340.), d.px(285.)).min(bounds))
        .max_size(bounds)
        .default_pos(ctx.content_rect().center() - size * 0.5)
        .constrain(true)
        .frame(widgets::panel_frame(t))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let short = ui.available_height() < d.px(380.);
            let narrow = ui.available_width() < d.px(600.);
            let header = block(ui, d.px(if short { 42. } else { 54. }));
            let pad = d.px(if narrow { 10. } else { 16. });
            let inner = header.shrink2(vec2(pad, 0.));
            let title_w = d.px(143.);
            paint(
                ui,
                span(inner, 0., title_w),
                Align2::LEFT_CENTER,
                format!("{}  房间浏览器", ph::DOOR_OPEN),
                Font::title(d),
                t.text_primary,
            );
            let close_w = d.px(32.);
            let close = span(inner, inner.width() - close_w, close_w)
                .shrink2(vec2(0., (inner.height() - d.px(30.)).max(0.) * 0.5));
            if button(ui, close, t, d, ph::X, false, true)
                .on_hover_text("关闭房间浏览器  Esc")
                .clicked()
            {
                state.open = false;
            }
            let rw = d.px(if narrow { 56. } else { 84. });
            let refresh = close.translate(vec2(-rw - d.px(8.), 0.));
            let refresh = span(refresh, 0., rw);
            if button(
                ui,
                refresh,
                t,
                d,
                if narrow { "刷新" } else { "刷新清单" },
                false,
                !vm.loading(),
            )
            .clicked()
            {
                cmds.push(Cmd::OpenRoomBrowser);
            }
            let list = match vm {
                Vm::Ready(list) | Vm::Loading(Some(list)) => Some(list),
                _ => None,
            };
            if !narrow && let Some(list) = list {
                let desc = if vm.loading() {
                    "正在刷新…".into()
                } else {
                    format!(
                        "{} 间房  ·  {} 块边界面板",
                        list.rows.len(),
                        list.rows.iter().map(|r| r.panel_count).sum::<usize>()
                    )
                };
                paint(
                    ui,
                    span(
                        inner,
                        title_w,
                        inner.width() - title_w - rw - close_w - d.px(12.),
                    ),
                    Align2::LEFT_CENTER,
                    desc,
                    Font::label(d),
                    t.text_secondary,
                );
            }
            line(ui, header, t);
            match vm {
                Vm::Idle | Vm::Loading(None) => {
                    notice(ui, t, d, "正在读取房间清单…", None, false, &mut cmds)
                }
                Vm::Failed(reason) => {
                    notice(ui, t, d, "房间清单暂不可用", Some(reason), true, &mut cmds)
                }
                Vm::Ready(l) | Vm::Loading(Some(l)) if l.rows.is_empty() && l.error.is_none() => {
                    notice(
                        ui,
                        t,
                        d,
                        "当前项目还没有在册房间",
                        Some("确认项目范围和房间定义后，再刷新清单。"),
                        false,
                        &mut cmds,
                    )
                }
                Vm::Ready(l) | Vm::Loading(Some(l)) => {
                    table(ui, t, d, l, state, vm.loading(), &mut cmds)
                }
            }
        });
    if !state.open {
        state.first = false
    }
    cmds
}

fn notice(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    title: &str,
    reason: Option<&str>,
    retry: bool,
    cmds: &mut Vec<Cmd>,
) {
    let r = ui.available_rect_before_wrap();
    ui.allocate_space(r.size());
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(r.shrink(d.px(12.)))
            .layout(egui::Layout::top_down(egui::Align::Center)),
    );
    child.add_space(((r.height() - d.px(162.)) * 0.32).max(0.));
    child.spacing_mut().item_spacing.y = d.px(10.);
    if retry {
        child.label(RichText::new(ph::WARNING).font(Font::page(d)).color(t.warn));
    } else if reason.is_none() {
        child.spinner();
    }
    child.label(
        RichText::new(title)
            .font(Font::strong(d))
            .color(t.text_primary),
    );
    if let Some(reason) = reason {
        child.label(
            RichText::new(reason)
                .font(Font::label(d))
                .color(t.text_secondary),
        );
    }
    if retry {
        child.horizontal_centered(|ui| {
            ui.add_space(((ui.available_width() - d.px(220.)) * 0.5).max(0.));
            ui.spacing_mut().item_spacing.x = d.px(8.);
            if ui
                .add_sized(
                    vec2(d.px(100.), d.px(34.)),
                    Button::new(RichText::new("重新加载").color(t.accent_ink)).fill(t.accent),
                )
                .clicked()
            {
                cmds.push(Cmd::OpenRoomBrowser);
            }
            if ui
                .add_sized(vec2(d.px(100.), d.px(34.)), Button::new("查看日志"))
                .clicked()
            {
                cmds.push(Cmd::FocusPane(crate::workbench::Pane::Logs));
            }
        });
    }
}

fn table(
    ui: &mut Ui,
    t: &Tokens,
    d: Density,
    list: &List,
    state: &mut State,
    refreshing: bool,
    cmds: &mut Vec<Cmd>,
) {
    let search_id = Id::unique("room-browser-search");
    let compact = ui.available_width() < d.px(720.);
    let wide = ui.available_width() >= d.px(870.) && ui.available_height() > d.px(555.);
    let short = ui.available_height() < d.px(315.);
    let pad = d.px(if compact { 10. } else { 16. });
    let toolbar = block(ui, d.px(if short { 42. } else { 54. }));
    let inner = toolbar.shrink2(vec2(pad, 0.));
    let mut filters = vec![Filter::All, Filter::WithPanels, Filter::NoPanels];
    if !list.service || list.rows.iter().any(|r| r.pending_recalc) {
        filters.push(Filter::Pending)
    }
    if !list.service || list.rows.iter().any(|r| r.member_count.is_some()) {
        filters.push(Filter::Empty)
    }
    if !list.service || list.rows.iter().any(|r| !r.valid_name) {
        filters.push(Filter::Invalid)
    }
    if !filters.contains(&state.filter) {
        filters.push(state.filter);
    }
    let options: Vec<_> = filters
        .iter()
        .map(|f| {
            (
                *f,
                format!(
                    "{} {}",
                    f.label(),
                    list.rows.iter().filter(|r| f.admits(r)).count()
                ),
            )
        })
        .collect();
    let tabs = inner.width() > d.px(308. + options.len() as f32 * 102.);
    let filter_w = d.px(if inner.width() < d.px(386.) {
        106.
    } else {
        145.
    });
    let width = if tabs {
        d.px(314.)
            .min(inner.width() - d.px(108.) * options.len() as f32)
    } else {
        (inner.width() - filter_w - d.px(8.)).max(d.px(48.))
    };
    let mut controls = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    controls.spacing_mut().item_spacing.x = d.px(6.);
    let search_width = width
        - if state.search.is_empty() {
            0.
        } else {
            d.px(32.)
        };
    let edit = widgets::text_input(
        &mut controls,
        t,
        d,
        search_id,
        &mut state.search,
        if width < d.px(235.) {
            "搜索房间"
        } else {
            "房号、房间码、名称或参考号"
        },
        search_width.max(d.px(36.)),
    );
    if !state.first {
        state.first = true;
        edit.request_focus();
    }
    if edit.changed() {
        state.reset_results();
    }
    if !state.search.is_empty()
        && controls
            .add(widgets::tool_btn(t, d, ph::X, false))
            .on_hover_text("清空搜索")
            .clicked()
    {
        state.search.clear();
        state.reset_results();
        edit.request_focus();
    }
    let old = state.filter;
    if tabs {
        controls.add_space(d.px(10.));
        for (filter, label) in &options {
            if controls
                .selectable_label(
                    *filter == state.filter,
                    RichText::new(label).font(Font::label(d)),
                )
                .clicked()
            {
                state.filter = *filter;
            }
        }
    } else {
        let active = options.iter().find(|(f, _)| *f == state.filter).unwrap();
        egui::ComboBox::from_id_salt("room-browser-filter")
            .width(controls.available_width().min(filter_w))
            .selected_text(&active.1)
            .show_ui(&mut controls, |ui| {
                for (filter, label) in &options {
                    ui.selectable_value(&mut state.filter, *filter, label);
                }
            });
    }
    if old != state.filter {
        state.reset_results();
    }
    let rows = scope::scope_bar(ui, state, list, d, pad, refreshing, cmds);
    if let Some(error) = &list.error {
        let row = block(ui, d.px(30.));
        ui.painter().rect_filled(row, 0, t.warn_bg);
        paint(
            ui,
            row.shrink2(vec2(pad, 0.)),
            Align2::LEFT_CENTER,
            error,
            Font::label(d),
            t.text_primary,
        );
    }
    let avail = ui.available_rect_before_wrap();
    let footer_h = d.px(if wide {
        34.
    } else if short {
        40.
    } else {
        54.
    });
    let body = Rect::from_min_max(
        avail.min,
        pos2(
            avail.right(),
            (avail.bottom() - footer_h).max(avail.top() + 1.),
        ),
    );
    let table = span(
        body,
        0.,
        if wide {
            body.width() - d.px(264.)
        } else {
            body.width()
        },
    );
    ui.allocate_space(avail.size());
    if rows.is_empty() {
        let mut note = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(body)
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        note.add_space(((body.height() - d.px(72.)) * 0.4).max(0.));
        note.label(
            RichText::new("没有匹配的房间")
                .font(Font::strong(d))
                .color(t.text_primary),
        );
        note.add_space(d.px(8.));
        if note.add(widgets::button(t, d, "清空筛选")).clicked() {
            state.clear_query();
        }
        return;
    }
    let mut index = rows
        .iter()
        .position(|r| Some(r.room) == state.selected)
        .unwrap_or(0);
    let mut activate = false;
    if !egui::Popup::is_any_open(ui.ctx())
        && !crate::settings::shortcuts::composing(ui.ctx())
        && ui.memory(|m| m.top_modal_layer().is_none())
    {
        let keyboard = edit.has_focus() || edit.lost_focus() || !ui.ctx().text_edit_focused();
        if keyboard {
            let delta = ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) as isize
                    - i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) as isize
            });
            if delta != 0 {
                index = index.saturating_add_signed(delta).min(rows.len() - 1);
                state.scroll = true;
            }
            activate = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        }
    }
    state.selected = Some(rows[index].room);
    let head_h = d.px(if short { 26. } else { 34. });
    let head = Rect::from_min_size(table.min, vec2(table.width(), head_h));
    ui.painter().rect_filled(head, 0, t.bg_header);
    line(ui, head, t);
    let tiny = table.width() < d.px(460.);
    let cols = |r: Rect| {
        let r = r.shrink2(vec2(pad, d.px(1.)));
        let first = d.px(if tiny { 64. } else { 94. });
        let last = d.px(if tiny { 0. } else { 78. });
        let nums = d.px(if tiny { 58. } else { 80. });
        let name = (r.width() - first - last - nums).max(1.);
        [
            span(r, 0., first),
            span(r, first, name),
            span(r, first + name, nums),
            span(r, first + name + nums, last),
        ]
    };
    let headers = cols(head);
    for (i, (caption, sort)) in [
        ("房号", Order::Number),
        ("房间名称 / SITE", Order::Name),
        ("面板", Order::Panels),
        ("构件", Order::Members),
    ]
    .into_iter()
    .enumerate()
    {
        if tiny && i == 3 {
            continue;
        }
        let r = headers[i];
        let active = state.order == sort;
        let label = if active {
            format!(
                "{} {}",
                caption,
                if state.reverse {
                    ph::CARET_DOWN
                } else {
                    ph::CARET_UP
                }
            )
        } else {
            caption.into()
        };
        let hit = ui.interact(r, ui.scope_id().with(("room-sort", i)), Sense::click());
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, caption));
        if hit.clicked() {
            state.sort_by(sort);
        }
        let ink = if active || hit.hovered() || hit.has_focus() {
            t.accent_strong
        } else {
            t.text_secondary
        };
        paint(
            ui,
            r,
            if i >= 2 {
                Align2::RIGHT_CENTER
            } else {
                Align2::LEFT_CENTER
            },
            label,
            Font::meta_strong(d),
            ink,
        );
    }
    let region = Rect::from_min_max(head.left_bottom(), table.max);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(region)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(region));
    let h = d.px(if short { 42. } else { 50. });
    let mut scroll = ScrollArea::vertical()
        .id_salt("room-rows")
        .auto_shrink([false, false]);
    if std::mem::take(&mut state.scroll) {
        scroll = scroll.vertical_scroll_offset(
            (index as f32 * h - (region.height() - h).max(0.) * 0.5).max(0.),
        );
    }
    scroll.show_rows(&mut child, h, rows.len(), |ui, range| {
        for row_index in range {
            let row = rows[row_index];
            let r = block(ui, h);
            let response = ui.interact(
                r,
                ui.scope_id().with(("room-entry", row.room)),
                Sense::click(),
            );
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::Role::Button,
                    true,
                    index == row_index,
                    format!("{} {} {}", row.room_num, row.name, row.room.to_e3d_id()),
                )
            });
            if response.clicked() {
                index = row_index;
                state.selected = Some(row.room);
            }
            if response.double_clicked() {
                activate = true;
            }
            let selected = row_index == index;
            if selected || response.hovered() || response.has_focus() {
                ui.painter()
                    .rect_filled(r, 0, if selected { t.accent_bg } else { t.bg_hover });
            }
            if response.has_focus() {
                ui.painter()
                    .rect_stroke(r, 0, Stroke::new(1., t.accent), StrokeKind::Inside);
            }
            let a = cols(r);
            let ink = if selected {
                t.accent_strong
            } else {
                t.text_primary
            };
            let title = if tiny {
                row.number()
            } else {
                format!("{}  {}", ph::DOOR_OPEN, row.number())
            };
            paint(ui, a[0], Align2::LEFT_CENTER, title, Font::strong(d), ink);
            let (name, detail) = {
                (
                    Rect::from_min_max(a[1].min, a[1].right_center()),
                    Rect::from_min_max(a[1].left_center(), a[1].max),
                )
            };
            paint(
                ui,
                name,
                Align2::LEFT_CENTER,
                &row.name,
                Font::label(d),
                ink,
            );
            {
                paint(
                    ui,
                    detail,
                    Align2::LEFT_CENTER,
                    if tiny {
                        format!("{}  ·  构件 {}", row.site_label(), row.count())
                    } else {
                        format!("{}  ·  {}", row.site_caption(), row.status_label())
                    },
                    Font::meta(d),
                    t.text_secondary,
                );
            }
            let panel_ink = if row.panel_count == 0 {
                t.text_muted
            } else {
                ink
            };
            paint(
                ui,
                a[2],
                Align2::RIGHT_CENTER,
                row.panel_count,
                Font::mono(d),
                panel_ink,
            );
            if !tiny {
                paint(
                    ui,
                    a[3],
                    Align2::RIGHT_CENTER,
                    row.count(),
                    Font::mono(d),
                    if row.member_count.is_some() {
                        ink
                    } else {
                        t.text_muted
                    },
                );
            }
            line(ui, r, t);
            response.on_hover_text(format!(
                "{}  {}\n{}\n{}",
                row.name,
                row.room.to_e3d_id(),
                row.site_caption(),
                state_text(row, list.counting)
            ));
        }
    });
    let row = rows[index];
    let foot = Rect::from_min_max(body.left_bottom(), avail.max);
    line(ui, body, t);
    if wide {
        let side = Rect::from_min_max(table.right_top(), body.max);
        ui.painter()
            .vline(side.left(), side.y_range(), Stroke::new(1., t.border));
        let side = side.shrink(d.px(18.));
        let mut y = side.top();
        let mut part = |height: f32| {
            let h = d.px(height);
            let r = Rect::from_min_size(pos2(side.left(), y), vec2(side.width(), h));
            y += h;
            r
        };
        paint(
            ui,
            part(23.),
            Align2::LEFT_CENTER,
            "当前房间",
            Font::label(d),
            t.text_secondary,
        );
        paint(
            ui,
            part(33.),
            Align2::LEFT_CENTER,
            row.number(),
            Font::page(d),
            t.text_primary,
        );
        let name = part(26.);
        paint(
            ui,
            name,
            Align2::LEFT_CENTER,
            &row.name,
            Font::label(d),
            t.text_secondary,
        );
        ui.interact(name, ui.scope_id().with("room-name"), Sense::hover())
            .on_hover_text(&row.name);
        for (label, value) in [
            ("SITE", row.site_label()),
            ("房间码", row.room_code.as_deref().unwrap_or("—").to_owned()),
            ("参考号", row.room.to_e3d_id()),
            ("边界面板", row.panel_count.to_string()),
            ("构件数", row.count()),
        ] {
            let r = part(29.);
            paint(
                ui,
                r,
                Align2::LEFT_CENTER,
                label,
                Font::label(d),
                t.text_secondary,
            );
            paint(
                ui,
                span(r, d.px(66.), r.width() - d.px(66.)),
                Align2::RIGHT_CENTER,
                value,
                Font::mono(d),
                t.text_primary,
            );
            line(ui, r, t);
        }
        paint(
            ui,
            part(36.),
            Align2::LEFT_CENTER,
            state_text(row, list.counting),
            Font::label(d),
            t.text_secondary,
        );
        let primary = part(36.);
        part(8.);
        let secondary = part(34.);
        let press = button(ui, primary, t, d, "聚焦房间", true, row.focusable())
            .on_disabled_hover_text("没有可取景的面板或构件");
        activate |= press.clicked();
        if list.service && button(ui, secondary, t, d, "在房间树中查看", false, true).clicked()
        {
            cmds.push(Cmd::RevealRoomInTree(row.room));
            state.open = false;
        }
        let msg = if list.error.is_some() {
            "刷新失败，当前保留上次的清单"
        } else if list.legacy {
            "旧服务只提供在册房间，升级后可按 SITE 筛选"
        } else if list.degraded {
            "部分房间数据尚未就绪"
        } else if list.counting {
            "正在统计构件，仍可查找和聚焦"
        } else if list.rows.iter().any(|r| r.member_count.is_none()) {
            "— 表示构件数暂不可用"
        } else {
            "双击房间可直接聚焦"
        };
        paint(
            ui,
            foot.shrink2(vec2(pad, 0.)),
            Align2::LEFT_CENTER,
            format!("{} / {} 间    ·    {msg}", rows.len(), list.rows.len()),
            Font::meta(d),
            t.text_secondary,
        );
    } else {
        let inner = foot.shrink2(vec2(pad, d.px(if short { 4. } else { 9. })));
        let w = d.px(if tiny { 70. } else { 104. });
        let primary = span(inner, inner.width() - w, w);
        let secondary = span(inner, inner.width() - w * 2. - d.px(6.), w);
        let info = span(
            inner,
            0.,
            if list.service {
                secondary.left()
            } else {
                primary.left()
            } - inner.left()
                - d.px(6.),
        );
        paint(
            ui,
            info,
            Align2::LEFT_CENTER,
            format!("{} · {} 间", row.number(), rows.len()),
            Font::label(d),
            t.text_primary,
        );
        activate |= button(ui, primary, t, d, "聚焦", true, row.focusable()).clicked();
        if list.service && button(ui, secondary, t, d, "房间树", false, true).clicked() {
            cmds.push(Cmd::RevealRoomInTree(row.room));
            state.open = false;
        }
    }
    if activate && row.focusable() {
        cmds.push(Cmd::FocusRoom(row.room));
        state.open = false;
    }
}
fn state_text(row: &Row, counting: bool) -> &'static str {
    match row.state() {
        RowState::Invalid => "房号命名不合规",
        RowState::Pending => "等待重新计算归属",
        RowState::Empty => "没有归属构件，可查看边界",
        RowState::NoPanels => "没有可用的边界面板",
        RowState::Unknown if counting => "正在统计构件…",
        RowState::Unknown => "构件数暂不可用",
        RowState::Ok => "可查看房间与归属构件",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(num: &str, valid: bool, members: usize, pending: bool) -> Row {
        Row {
            room: RefU64(1),
            site: None,
            site_name: String::new(),
            dbnum: None,
            name: format!("/1RX-RM03-{num}"),
            room_num: num.to_owned(),
            room_code: valid.then(|| format!("1RX-{num}")),
            valid_name: valid,
            panel_count: if valid { 4 } else { 0 },
            member_count: Some(members),
            pending_recalc: pending,
        }
    }

    /// 四档筛选各认各的行，口径钉死：待重算看队列标记、空房间只含可确认的空房、
    /// 不合规看命名校验，互不越界。
    #[test]
    fn filters_admit_the_right_rows() {
        let ok = row("R301", true, 128, false);
        let pending = row("R302", true, 86, true);
        let empty = row("R305", true, 0, false);
        let invalid = row("RM12", false, 0, false);
        let all = [&ok, &pending, &empty, &invalid];

        let admitted = |f: Filter| -> Vec<&str> {
            all.iter()
                .filter(|r| f.admits(r))
                .map(|r| r.room_num.as_str())
                .collect()
        };
        assert_eq!(admitted(Filter::All).len(), 4);
        assert_eq!(admitted(Filter::Pending), ["R302"]);
        assert_eq!(admitted(Filter::Empty), ["R305"]);
        assert_eq!(admitted(Filter::Invalid), ["RM12"]);
    }

    /// 检索大小写不敏感，房号 / 房间码 / 全名三路都认。
    #[test]
    fn search_matches_num_code_and_name() {
        let r = row("R301", true, 12, false);
        assert!(r.matches("r301"));
        assert!(r.matches("1rx-r301"));
        assert!(r.matches("rm03"));
        assert!(!r.matches("b666"));
        assert!(r.matches(""));
    }

    /// 状态列一行只说最要紧的一件事：不合规 > 待重算 > 空 > 就绪。
    #[test]
    fn row_state_reports_the_most_urgent_fact() {
        assert_eq!(row("R301", true, 12, false).state(), RowState::Ok);
        assert_eq!(row("R301", true, 12, true).state(), RowState::Pending);
        assert_eq!(row("R301", true, 0, false).state(), RowState::Empty);
        // 不合规压过待重算：前者是「这行根本不参与」，后者只是晚点。
        assert_eq!(row("RM12", false, 0, true).state(), RowState::Invalid);
    }

    #[test]
    fn unavailable_counts_do_not_imply_empty_rooms() {
        let mut r = row("R301", true, 0, false);
        r.member_count = None;
        assert_eq!(r.state(), RowState::Unknown);
        assert!(!Filter::Empty.admits(&r));
        assert!(r.focusable());
        assert!(r.matches(&r.room.to_e3d_id()));
        r.panel_count = 0;
        assert_eq!(r.state(), RowState::NoPanels);
        assert!(!r.focusable());
    }
    #[test]
    fn zero_members_do_not_override_unavailable_geometry_or_pending_counts() {
        let mut r = row("R111", true, 0, false);
        assert!(Filter::Empty.admits(&r));
        r.panel_count = 0;
        for count in [Some(0), None] {
            r.member_count = count;
            assert_eq!(r.status_label(), "无面板");
            assert!(Filter::NoPanels.admits(&r));
            assert!(!Filter::Empty.admits(&r));
        }
        assert!(!Filter::Empty.admits(&row("R301", true, 0, true)));
    }
    #[test]
    fn unknown_counts_sort_last_in_both_directions() {
        let mut state = State::default();
        let mut unknown = row("R305", true, 1, false);
        unknown.member_count = None;
        let rows = [
            unknown,
            row("R302", true, 5, false),
            row("R303", true, 0, false),
        ];
        for expected in [Some(5), Some(0)] {
            state.sort_by(Order::Members);
            let visible = state.visible(&rows);
            assert_eq!(visible[0].member_count, expected);
            assert!(visible[2].member_count.is_none());
        }
    }

    #[test]
    fn exact_picks_are_intersected_without_expanding_stale_selections() {
        let mut rows = vec![row("R010", true, 4, false); 4];
        for (i, r) in rows.iter_mut().enumerate() {
            r.room = RefU64(i as u64 + 1);
            r.site = [Some(RefU64(21)), Some(RefU64(22)), Some(RefU64(21)), None][i];
        }
        let mut state = State::default();
        state
            .rooms
            .selected
            .extend([Some(RefU64(1)), Some(RefU64(2))]);
        assert_eq!(state.visible(&rows).len(), 2);
        state.sites.selected.insert(Some(RefU64(21)));
        assert_eq!(state.visible(&rows), vec![&rows[0]]);
        assert!(state.visible(&rows[1..]).is_empty());
        state.sites.selected.insert(Some(RefU64(22)));
        state.search = "R010".into();
        state.filter = Filter::WithPanels;
        assert_eq!(state.visible(&rows).len(), 2);
        state.filter = Filter::Empty;
        assert!(state.visible(&rows).is_empty());
        state.clear_query();
        state.sites.selected.insert(None);
        assert_eq!(state.visible(&rows), vec![&rows[3]]);
        state.clear_query();
        assert_eq!(state.visible(&rows).len(), 4);
    }
}
