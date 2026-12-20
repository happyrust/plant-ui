//! 基于设计令牌的 egui 样式装配。
//!
//! 这是全局唯一装配 `Visuals` 的地方。业务代码不要再用 `ui.style_mut()` 做局部覆盖——
//! 现在散落各处的覆盖正是视觉不一致的来源，改到这里来。
//!
//! 设计源文件：`design/rs-plant3d-ui.pen`，落地说明：`design/DESIGN-SYSTEM.md`。

use std::sync::atomic::{AtomicBool, Ordering};

use egui::class::HasClasses as _;
use egui::style::{ScrollStyle, Selection, WidgetVisuals, Widgets};
use egui::theme::{DefaultStyle, StyleProvider};
use egui::widget_style::{ButtonStyle, StyleArgs, TextEditStyle, WidgetState};
use egui::{
    Color32, Context, CornerRadius, FontFamily, FontId, Margin, Stroke, Style, TextStyle, Vec2,
    Visuals, epaint::Shadow,
};

use crate::style::tokens::{Density, Tokens, radius};

/// 桌面端的独立字重和 Web 可变字体共用同一组家族名。
pub use crate::fonts::{MEDIUM as FAMILY_MEDIUM, SEMIBOLD as FAMILY_SEMIBOLD};

pub fn medium() -> FontFamily {
    FontFamily::Name(FAMILY_MEDIUM.into())
}

pub fn semibold() -> FontFamily {
    FontFamily::Name(FAMILY_SEMIBOLD.into())
}

/// 最近一次装配的主题。
///
/// 大量调用点（`RSStyle::default()`、各种 `set_*_style`）拿不到 `Context`，
/// 却仍要取色。让它们读这里，才能和全局装配保持一致，而不是各自写死一份。
static DARK: AtomicBool = AtomicBool::new(true);

/// 字重家族是否已经注册进 egui。
///
/// egui 可能在下一帧才应用新字体。在此之前用常规家族，避免引用未绑定的字重。
static WEIGHTS_READY: AtomicBool = AtomicBool::new(false);

/// 由宿主在字体装配完成时调用。
pub fn set_weight_families_ready(ready: bool) {
    WEIGHTS_READY.store(ready, Ordering::Relaxed);
}

fn weighted(size: f32, family: FontFamily) -> FontId {
    if WEIGHTS_READY.load(Ordering::Relaxed) {
        FontId::new(size, family)
    } else {
        FontId::new(size, FontFamily::Proportional)
    }
}

/// 当前生效的令牌。没有 `Context` 的调用点用它取色。
pub fn current() -> Tokens {
    Tokens::of(DARK.load(Ordering::Relaxed))
}

pub fn apply(ctx: &Context, t: &Tokens, d: Density) {
    DARK.store(t.dark, Ordering::Relaxed);
    let mut style = Style {
        visuals: visuals(t),
        text_styles: text_styles(d),
        ..Default::default()
    };
    style.spacing.item_spacing = Vec2::new(d.px(8.0), d.px(6.0));
    style.spacing.button_padding = Vec2::new(d.px(10.0), d.px(4.0));
    style.spacing.menu_margin = Margin::same(d.px(6.0) as i8);
    style.spacing.indent = d.px(14.0);
    style.spacing.interact_size = Vec2::new(d.px(28.0), d.px(24.0));
    style.spacing.scroll = ScrollStyle::thin();
    style.animation_time = 0.08;
    // egui 0.35 的 warn_if_rect_changes_id（debug 构建默认开）对虚拟滚动列表必然
    // 误报：折叠、或展开把行挤出视口时，消失行的矩形被别的行占据，egui 便给那些
    // 矩形逐行描红框闪一帧——行 id 再稳也躲不掉。id 稳定性契约由 tree_id_clash /
    // queue_row_id 两个测试守着（它们各自的 Context 不经过这里，检查仍然默认开）。
    #[cfg(debug_assertions)]
    {
        style.debug.warn_if_rect_changes_id = false;
    }
    // egui 0.32+ 默认跟随系统主题，存在 dark/light 两个样式槽；全部覆盖，
    // 避免系统亮色主题时 egui 自身部件与令牌配色错位。
    ctx.all_styles_mut(|s| *s = style.clone());
    ctx.add_widget_theme::<TextEditStyle>(TextEditMetrics);
    ctx.add_widget_theme::<ButtonStyle>(ButtonMetrics);
}

/// 文本框的内边距。egui 0.35 及以前写死在控件里，界面上每个输入框都是按它排的版。
const TEXT_EDIT_MARGIN: Margin = Margin::symmetric(4, 2);

/// 把文本框的尺寸钉在 egui 0.35 的口径上。
///
/// 0.37 起这两个量归主题管：内边距跟 `button_padding` 走，高度不低于 `interact_size.y`。
/// 照单全收的话，带框的输入框会变高、文字右移；自绘外框的那几个（`widgets::text_input`、
/// 标题栏搜索框）靠「文本框只有一行字那么高」在行里垂直居中，高度一垫，字就贴到了框顶。
///
/// `DragValue` 进键盘编辑时借的也是文本框，它一直按按钮的尺寸来，不动它。
struct TextEditMetrics;

impl StyleProvider<TextEditStyle> for TextEditMetrics {
    fn style(&mut self, args: &StyleArgs<'_>) -> TextEditStyle {
        let mut style: TextEditStyle = DefaultStyle.style(args);
        if !args.classes.has_class(&egui::DragValue::CLASS) {
            let layout = &mut style.atom_layout;
            layout.min_size = Vec2::ZERO;
            // 缺省主题给的是「button_padding 减去描边宽度」，描边那一份留着，只换掉前一项。
            layout.frame.inner_margin = layout.frame.inner_margin
                - Margin::from(args.style.spacing.button_padding)
                + TEXT_EDIT_MARGIN;
        }
        style
    }
}

/// 「闲着不画框」的按钮（下拉列表里没选中的行、`selectable_label` 一类）闲着时的尺寸，钉在
/// egui 0.35 的口径上。
///
/// 0.35 里它闲着时不给描边留位置，比悬停或选中时窄 2 个点、矮 2 个点；0.37 改成一直留着，
/// 尺寸不再随悬停变。这里照旧不留，界面上每一行的位置与升级前相同。想跟上游（悬停时不再
/// 长大那 2 个点），删掉这个 provider 和 `apply` 里注册它的那一行即可。
struct ButtonMetrics;

impl StyleProvider<ButtonStyle> for ButtonMetrics {
    fn style(&mut self, args: &StyleArgs<'_>) -> ButtonStyle {
        let mut style: ButtonStyle = DefaultStyle.style(args);
        if args.state == WidgetState::Inactive
            && args
                .classes
                .has_class(&egui::Button::CLASS_HIDE_FRAME_WHEN_INACTIVE)
        {
            style.atom_layout.frame.stroke = Stroke::NONE;
        }
        style
    }
}

fn widget(bg: Color32, weak_bg: Color32, stroke: Color32, fg: Color32, r: u8) -> WidgetVisuals {
    WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: weak_bg,
        bg_stroke: Stroke::new(1.0_f32, stroke),
        fg_stroke: Stroke::new(1.0_f32, fg),
        corner_radius: CornerRadius::same(r),
        expansion: 0.0,
    }
}

fn visuals(t: &Tokens) -> Visuals {
    let mut v = if t.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };

    v.dark_mode = t.dark;
    v.panel_fill = t.bg_panel;
    v.window_fill = t.bg_elevated;
    v.faint_bg_color = t.bg_header;
    v.extreme_bg_color = t.bg_input;
    v.code_bg_color = t.bg_input;

    v.window_stroke = Stroke::new(1.0_f32, t.border_strong);
    v.window_corner_radius = CornerRadius::same(radius::LG);
    v.menu_corner_radius = CornerRadius::same(radius::MD);

    v.override_text_color = None;
    // 结果数量、空状态使用不透明的次级文字。禁用态仍由控件自身处理。
    v.weak_text_color = Some(t.text_secondary);
    v.warn_fg_color = t.warn;
    v.error_fg_color = t.danger;
    v.hyperlink_color = t.accent;

    v.selection = Selection {
        bg_fill: t.accent_bg,
        stroke: Stroke::new(1.0_f32, t.accent_strong),
    };

    v.widgets = Widgets {
        noninteractive: widget(
            t.bg_panel,
            t.bg_panel,
            t.border,
            t.text_secondary,
            radius::MD,
        ),
        inactive: widget(
            t.bg_elevated,
            t.bg_elevated,
            t.border,
            t.text_primary,
            radius::MD,
        ),
        hovered: widget(
            t.bg_hover,
            t.bg_hover,
            t.border_strong,
            t.text_primary,
            radius::MD,
        ),
        active: widget(
            t.accent_bg,
            t.accent_bg,
            t.accent,
            t.accent_strong,
            radius::MD,
        ),
        open: widget(
            t.bg_header,
            t.bg_header,
            t.border_strong,
            t.text_primary,
            radius::MD,
        ),
    };

    let shadow_color = if t.dark {
        Color32::from_black_alpha(140)
    } else {
        Color32::from_black_alpha(36)
    };
    v.window_shadow = Shadow {
        offset: [0, 6],
        blur: 24,
        spread: 0,
        color: shadow_color,
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: shadow_color,
    };

    v
}

pub fn text_styles(d: Density) -> std::collections::BTreeMap<TextStyle, FontId> {
    use FontFamily::{Monospace, Proportional};
    let mut m = std::collections::BTreeMap::new();
    m.insert(TextStyle::Small, FontId::new(d.meta(), Proportional));
    m.insert(TextStyle::Body, FontId::new(d.label_size(), Proportional));
    m.insert(TextStyle::Button, FontId::new(d.label_size(), Proportional));
    m.insert(TextStyle::Heading, FontId::new(d.title(), Proportional));
    m.insert(TextStyle::Monospace, FontId::new(d.body(), Monospace));
    m
}

/// 常用字体规格，避免调用点到处手写 FontId。
pub struct Font;

impl Font {
    pub fn icon(d: Density, points: f32) -> FontId {
        FontId::new(d.px(points), FontFamily::Proportional)
    }

    /// 三维标注的字高由投影决定，调用方已换算成屏幕逻辑点。
    pub fn annotation(points: f32) -> FontId {
        FontId::proportional(points)
    }
    pub fn micro(d: Density) -> FontId {
        FontId::new(d.micro(), FontFamily::Proportional)
    }
    pub fn meta(d: Density) -> FontId {
        FontId::new(d.meta(), FontFamily::Proportional)
    }
    pub fn meta_strong(d: Density) -> FontId {
        weighted(d.meta(), semibold())
    }
    pub fn body(d: Density) -> FontId {
        FontId::new(d.body(), FontFamily::Proportional)
    }
    pub fn label(d: Density) -> FontId {
        FontId::new(d.label_size(), FontFamily::Proportional)
    }
    pub fn title(d: Density) -> FontId {
        weighted(d.title(), semibold())
    }
    pub fn page(d: Density) -> FontId {
        weighted(d.page(), semibold())
    }
    pub fn strong(d: Density) -> FontId {
        weighted(d.label_size(), medium())
    }
    pub fn mono_micro(d: Density) -> FontId {
        FontId::new(d.micro(), FontFamily::Monospace)
    }
    pub fn mono_meta(d: Density) -> FontId {
        FontId::new(d.meta(), FontFamily::Monospace)
    }
    pub fn mono(d: Density) -> FontId {
        FontId::new(d.body(), FontFamily::Monospace)
    }
}

#[cfg(test)]
mod status_contrast {
    use super::*;
    fn luminance(c: Color32) -> f32 {
        let [r, g, b, _] = c.to_array().map(|x| x as f32 / 255.);
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    #[test]
    fn result_text_has_body_contrast_on_both_surfaces() {
        for t in [Tokens::light(), Tokens::dark()] {
            let fg = visuals(&t).weak_text_color();
            assert_eq!(fg.a(), 255);
            let a = luminance(fg);
            for bg in [t.bg_panel, t.bg_elevated, t.bg_input] {
                let b = luminance(bg);
                assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5);
            }
        }
    }
}
