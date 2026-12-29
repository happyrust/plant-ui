//! 设计令牌：颜色、密度、圆角、间距。
//!
//! 工作台使用独立色板。业务任务窗口继续使用原始主题和原有语义色。

use egui::Color32;

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub dark: bool,

    pub bg_app: Color32,
    pub bg_chrome: Color32,
    pub bg_panel: Color32,
    pub bg_header: Color32,
    pub bg_elevated: Color32,
    pub bg_input: Color32,
    pub bg_hover: Color32,

    pub border: Color32,
    pub border_strong: Color32,

    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,

    pub accent: Color32,
    pub accent_strong: Color32,
    pub accent_ink: Color32,
    pub accent_bg: Color32,

    pub danger: Color32,
    pub danger_bg: Color32,
    pub warn: Color32,
    pub warn_bg: Color32,
    pub success: Color32,
    pub success_bg: Color32,

    pub viewport_top: Color32,
    pub viewport_bottom: Color32,
    /// 三维视口地面网格线。底色是 `viewport_top/bottom` 渐变，网格要在两套主题的
    /// 渐变上都退得够远、又不至于消失，所以是独立令牌而不是 `border` 一物两用。
    pub viewport_grid: Color32,
}

impl Tokens {
    /// 视口的 sRGB 字节值由渲染预设提供，不参与亮暗主题变换。
    pub const fn viewport_rgb([r, g, b]: [u8; 3]) -> Color32 {
        rgb(r, g, b)
    }

    pub const fn selection_swatch(value: u32) -> Color32 {
        let [_, r, g, b] = value.to_be_bytes();
        Self::viewport_rgb([r, g, b])
    }

    pub const fn dark() -> Self {
        Self {
            dark: true,
            bg_app: rgb(0x14, 0x18, 0x1C),
            bg_chrome: rgb(0x0F, 0x13, 0x17),
            bg_panel: rgb(0x1A, 0x20, 0x26),
            bg_header: rgb(0x1F, 0x26, 0x2D),
            bg_elevated: rgb(0x24, 0x2D, 0x35),
            bg_input: rgb(0x10, 0x15, 0x1A),
            bg_hover: rgb(0x23, 0x2C, 0x34),
            border: rgb(0x2A, 0x33, 0x3B),
            border_strong: rgb(0x3A, 0x45, 0x4F),
            text_primary: rgb(0xE8, 0xED, 0xF2),
            text_secondary: rgb(0xA9, 0xB7, 0xC3),
            text_muted: rgb(0x84, 0x94, 0xA1),
            accent: rgb(0x74, 0xA7, 0xCC),
            accent_strong: rgb(0x9A, 0xC4, 0xE2),
            accent_ink: rgb(0x0B, 0x11, 0x16),
            accent_bg: rgb(0x1E, 0x32, 0x3F),
            danger: rgb(0xF0, 0x88, 0x8A),
            danger_bg: rgb(0x3A, 0x21, 0x24),
            warn: rgb(0xE9, 0xB4, 0x4C),
            warn_bg: rgb(0x33, 0x2A, 0x18),
            success: rgb(0x5C, 0xBF, 0x82),
            success_bg: rgb(0x16, 0x30, 0x1F),
            viewport_top: rgb(0x23, 0x2F, 0x3A),
            viewport_bottom: rgb(0x0E, 0x13, 0x18),
            viewport_grid: rgb(0x46, 0x58, 0x6A),
        }
    }

    pub const fn light() -> Self {
        Self {
            dark: false,
            bg_app: rgb(0xE9, 0xEC, 0xF0),
            bg_chrome: rgb(0xFF, 0xFF, 0xFF),
            bg_panel: rgb(0xFF, 0xFF, 0xFF),
            bg_header: rgb(0xF3, 0xF5, 0xF8),
            bg_elevated: rgb(0xFF, 0xFF, 0xFF),
            bg_input: rgb(0xF3, 0xF5, 0xF8),
            bg_hover: rgb(0xED, 0xF1, 0xF5),
            border: rgb(0xDD, 0xE3, 0xE9),
            border_strong: rgb(0xC4, 0xCD, 0xD6),
            text_primary: rgb(0x16, 0x20, 0x2A),
            text_secondary: rgb(0x4C, 0x5A, 0x67),
            text_muted: rgb(0x64, 0x70, 0x7C),
            accent: rgb(0x4C, 0x73, 0x92),
            accent_strong: rgb(0x3A, 0x5E, 0x7B),
            accent_ink: rgb(0xFF, 0xFF, 0xFF),
            accent_bg: rgb(0xE1, 0xEB, 0xF3),
            danger: rgb(0xC4, 0x2B, 0x2B),
            danger_bg: rgb(0xFB, 0xE6, 0xE6),
            warn: rgb(0x9A, 0x62, 0x06),
            warn_bg: rgb(0xFB, 0xF0, 0xDA),
            success: rgb(0x1B, 0x7A, 0x44),
            success_bg: rgb(0xE1, 0xF2, 0xE7),
            viewport_top: rgb(0xDC, 0xE7, 0xF2),
            viewport_bottom: rgb(0xF4, 0xF7, 0xFA),
            viewport_grid: rgb(0x7E, 0x93, 0xA6),
        }
    }

    /// 保留视口背景和业务状态色。工作台面板只替换控件、文字与边界。
    pub const fn workbench(self) -> Self {
        if self.dark {
            Self {
                bg_app: rgb(0x19, 0x21, 0x2b),
                bg_panel: rgb(0x20, 0x2b, 0x38),
                bg_elevated: rgb(0x26, 0x33, 0x42),
                bg_header: rgb(0x25, 0x32, 0x42),
                bg_input: rgb(0x17, 0x23, 0x32),
                bg_hover: rgb(0x2e, 0x42, 0x59),
                text_primary: rgb(0xe9, 0xf1, 0xfb),
                text_secondary: rgb(0xc1, 0xd1, 0xe3),
                text_muted: rgb(0xaa, 0xbd, 0xd2),
                accent: rgb(0x96, 0xcb, 0xff),
                accent_strong: rgb(0xbd, 0xdf, 0xff),
                accent_bg: rgb(0x22, 0x47, 0x69),
                border: rgb(0x3c, 0x4e, 0x63),
                border_strong: rgb(0x60, 0x78, 0x94),
                ..self
            }
        } else {
            Self {
                bg_app: rgb(0xed, 0xf2, 0xf8),
                bg_panel: rgb(0xfe, 0xfe, 0xff),
                bg_header: rgb(0xf1, 0xf5, 0xfa),
                bg_input: rgb(0xfa, 0xfc, 0xff),
                bg_hover: rgb(0xed, 0xf5, 0xff),
                text_primary: rgb(0x26, 0x39, 0x51),
                text_secondary: rgb(0x4a, 0x5f, 0x76),
                text_muted: rgb(0x59, 0x70, 0x89),
                accent: rgb(0x10, 0x66, 0xbc),
                accent_strong: rgb(0x0a, 0x50, 0x94),
                accent_bg: rgb(0xd9, 0xeb, 0xff),
                border: rgb(0xce, 0xd8, 0xe3),
                border_strong: rgb(0x97, 0xb1, 0xcf),
                ..self
            }
        }
    }

    pub const fn history(self) -> Self {
        if self.dark {
            return self.workbench();
        }
        Self {
            bg_panel: rgb(255, 255, 255),
            bg_header: rgb(244, 247, 250),
            bg_hover: rgb(245, 249, 253),
            bg_input: rgb(245, 247, 250),
            accent_bg: rgb(239, 246, 255),
            accent: rgb(18, 105, 191),
            text_primary: rgb(27, 48, 73),
            text_secondary: rgb(71, 95, 121),
            text_muted: rgb(94, 117, 144),
            border: rgb(218, 228, 238),
            border_strong: rgb(190, 208, 226),
            viewport_top: rgb(229, 237, 246),
            viewport_grid: rgb(193, 215, 235),
            success: rgb(0, 128, 99),
            success_bg: rgb(218, 247, 238),
            warn: rgb(172, 84, 4),
            warn_bg: rgb(255, 239, 215),
            danger: rgb(200, 45, 67),
            danger_bg: rgb(255, 230, 234),
            ..self.workbench()
        }
    }

    pub fn room_shadow(self) -> egui::epaint::Shadow {
        egui::epaint::Shadow {
            offset: [0, 5],
            blur: 18,
            spread: 0,
            color: Color32::from_black_alpha(if self.dark { 76 } else { 26 }),
        }
    }
    pub fn room_backdrop(self) -> Color32 {
        Color32::from_black_alpha(if self.dark { 86 } else { 32 })
    }

    /// 工程属性窗口与房间表单沿用工作台的色彩语义。浅色与深色的表面、边线、
    /// 主按钮和选中状态按 SolidCraft 的 form / dialog / selected 配色对齐。
    pub const fn room_form(self) -> Self {
        if self.dark {
            Self {
                bg_panel: rgb(0x24, 0x28, 0x31),
                bg_header: rgb(0x2f, 0x34, 0x3e),
                bg_input: rgb(0x1c, 0x1f, 0x26),
                bg_elevated: rgb(0x24, 0x28, 0x31),
                bg_hover: rgb(0x32, 0x3d, 0x4b),
                border: rgb(0x3f, 0x45, 0x52),
                border_strong: rgb(0x53, 0x5c, 0x70),
                text_primary: rgb(0xde, 0xe2, 0xe8),
                text_secondary: rgb(0xb4, 0xbb, 0xc8),
                text_muted: rgb(0xab, 0xb5, 0xc4),
                accent: rgb(0x8c, 0xbe, 0xf5),
                accent_ink: rgb(0x12, 0x20, 0x32),
                accent_bg: rgb(0x2a, 0x46, 0x6e),
                accent_strong: rgb(0xb3, 0xd5, 0xfc),
                ..self
            }
        } else {
            Self {
                bg_panel: rgb(255, 255, 255),
                bg_header: rgb(0xf4, 0xf6, 0xf9),
                bg_input: rgb(255, 255, 255),
                bg_elevated: rgb(255, 255, 255),
                bg_hover: rgb(0xf0, 0xf5, 0xfa),
                border: rgb(0xd5, 0xdb, 0xe3),
                border_strong: rgb(0xc3, 0xcb, 0xd6),
                text_primary: rgb(0x1b, 0x24, 0x30),
                text_secondary: rgb(0x4a, 0x58, 0x68),
                text_muted: rgb(0x5a, 0x69, 0x79),
                accent: rgb(0x23, 0x6e, 0xad),
                accent_ink: rgb(255, 255, 255),
                accent_bg: rgb(0xe8, 0xf1, 0xfa),
                accent_strong: rgb(0x1a, 0x50, 0x7f),
                ..self
            }
        }
    }

    /// 顶栏在两种主题下都使用深底。弹出的菜单仍取当前工作台主题。
    pub const fn app_bar(self) -> Self {
        Self {
            bg_chrome: if self.dark {
                rgb(0x13, 0x1b, 0x25)
            } else {
                rgb(0x2c, 0x34, 0x3f)
            },
            bg_header: rgb(0x3d, 0x47, 0x56),
            bg_hover: rgb(0x49, 0x5d, 0x73),
            text_primary: rgb(0xfa, 0xfc, 0xff),
            text_secondary: rgb(0xdd, 0xe8, 0xf5),
            text_muted: rgb(0xab, 0xbd, 0xd2),
            border: rgb(0x54, 0x65, 0x78),
            accent: rgb(0x9c, 0xd4, 0xff),
            accent_bg: rgb(0x33, 0x51, 0x6f),
            accent_ink: rgb(0x18, 0x39, 0x5e),
            ..self
        }
    }

    /// 图层图例沿用模型的工程色，保持勾选前后与场景一致。
    pub(crate) fn layer_swatch(kind: crate::LineKind) -> Color32 {
        let [red, green, blue, _] = kind.rgba();
        rgb(red, green, blue)
    }

    pub const fn of(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    /// 状态色与其底色成对出现，避免调用点自己配对配错。
    pub const fn status(&self, s: Status) -> (Color32, Color32) {
        match s {
            Status::Info => (self.accent, self.accent_bg),
            Status::Warn => (self.warn, self.warn_bg),
            Status::Error => (self.danger, self.danger_bg),
            Status::Success => (self.success, self.success_bg),
            Status::Neutral => (self.text_muted, self.bg_hover),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Info,
    Warn,
    Error,
    Success,
    Neutral,
}

/// 界面密度。基准字号同时决定所有控件高度，改这一个值整套界面跟着缩放。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Density {
    Compact,
    Standard,
    Relaxed,
}

impl Density {
    pub const ALL: [Density; 3] = [Density::Compact, Density::Standard, Density::Relaxed];

    pub const fn base(self) -> f32 {
        match self {
            Density::Compact => 12.0,
            Density::Standard => 13.0,
            Density::Relaxed => 15.0,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Density::Compact => "紧凑",
            Density::Standard => "标准",
            Density::Relaxed => "宽松",
        }
    }

    /// 设计稿按基准 13 排版，其余尺寸都是相对它缩放出来的。
    pub fn scale(self) -> f32 {
        self.base() / 13.0
    }

    /// 把设计稿上以 13 为基准量得的像素值换算到当前密度。
    pub fn px(self, at_base_13: f32) -> f32 {
        (at_base_13 * self.scale()).round()
    }

    pub fn micro(self) -> f32 {
        self.px(10.0)
    }
    pub fn meta(self) -> f32 {
        self.px(11.0)
    }
    pub fn body(self) -> f32 {
        self.px(12.0)
    }
    pub fn label_size(self) -> f32 {
        self.base()
    }
    pub fn title(self) -> f32 {
        self.px(14.0)
    }
    pub fn page(self) -> f32 {
        self.px(18.0)
    }

    pub fn row_h(self) -> f32 {
        self.px(26.0)
    }
    pub fn tab_h(self) -> f32 {
        self.px(32.0)
    }
    /// 顶栏和底栏另由宿主各分配 1 点分隔线。
    pub fn title_bar_h(self) -> f32 {
        self.px(36.0) - 1.
    }
    pub fn status_bar_h(self) -> f32 {
        self.px(28.0) - 1.
    }
    pub fn btn_h(self) -> f32 {
        self.px(30.0)
    }
    pub fn input_h(self) -> f32 {
        self.px(28.0)
    }
}

pub mod radius {
    pub const SM: u8 = 3;
    pub const MD: u8 = 6;
    pub const LG: u8 = 10;
}

pub mod space {
    pub const S1: f32 = 4.0;
    pub const S2: f32 = 8.0;
    pub const S3: f32 = 12.0;
    pub const S4: f32 = 16.0;
}
