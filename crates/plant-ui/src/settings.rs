//! 工作台偏好、当前编辑的草稿和设置分类。

mod colour_editor;
mod window;
pub mod shortcuts;

pub use window::show;

use egui_phosphor::regular as ph;

use crate::{ViewportBackground, ViewportLook};
use crate::style::tokens::{Density, Tokens};

/// 模型服务地址的出厂默认。
///
/// 8020 的回环侧被另一个 SurrealDB 实例占着，gen-model 因此让到了 8021
/// （见 gen-model/DbOption.toml 的注释）。指向 8020 不会干净地连不上，
/// 而是打进那个实例、拿回一个看着像模像样的 HTTP 错误。
pub const DEFAULT_MODEL_API_URL: &str = "http://127.0.0.1:8021";
/// 数据中心服务地址。它与模型更新服务是两个独立进程，不能复用 8021。
pub const DEFAULT_DATA_API_URL: &str = "http://127.0.0.1:9099";

/// 浏览器端那一行为什么是灰的。按住不放才看得到，所以话要说全。
const WEB_MESH_DIR_HINT: &str = "浏览器端的网格与字体贴图一样由站点供给，不读本地目录";

/// E3D 外观的边线 / 伪阴影（计划阶段二）与抗锯齿（阶段三）都已落地。开关留着：哪一样在某个端（如阶段四的
/// WebGL2 降级）还不可用，翻成 false 就把那格灰掉并悬停说明；设置里的值照存照发。
const POST_EFFECTS_AVAILABLE: bool = true;
const ANTI_ALIAS_AVAILABLE: bool = true;
const PENDING_HINT: &str = "这一格在这个端还没落地，落地前不生效";
/// 设备跑不了后处理时「抗锯齿」那一行的悬停说明：超采样与 FXAA 都跟着边线 / 伪阴影那条链走
///（`render_scale_for` / `sync_camera_look` 看的是同一个能力位），那台设备上留的是 MSAA 4×。
const AA_LOCK_HINT: &str = "这台设备没有半浮点颜色附件，超采样与 FXAA 在这里不生效，抗锯齿走默认的 MSAA 4×；设置照存，换台机器就有";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Theme {
    Light,
    Dark,
}

/// 网格目录的校验结果。
///
/// 绘制层不碰文件系统——两端共用一份代码，浏览器那边压根没有目录可查——所以这一项
/// 由宿主算好填进来，这里只负责把它画出来。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum MeshDirStatus {
    /// 还没校验过，或者这一侧不适用。
    #[default]
    Unknown,
    /// 目录在，里面确实有网格文件。
    Ok,
    /// 目录在，但一个 `.mesh` 都没有。最常见的成因是选错一层——指到了资产根，
    /// 而网格在它底下的 `meshes` 里。
    NoMeshFiles,
    /// 路径不存在、不是目录，或者读不动。
    Unreachable(String),
}

impl Theme {
    pub const fn tokens(self) -> Tokens {
        match self {
            Self::Light => Tokens::light(),
            Self::Dark => Tokens::dark(),
        }
    }
}

/// 供数模式（ADR-0026）：模型树 / 属性 / 搜索 / 三维实例从哪儿读。整个接入点只认一种，
/// 不按读面混；命令面（生成 / 更新 / 队列）与它无关，永远走模型服务。
///
/// 落盘字面是 `service` / `store`。它住在这个 crate 里是因为设置窗要画它、接入点面板要
/// 报它；真正按它选读面的是宿主（`plant-ui-app` 的 `read_face`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadFaceKind {
    /// 服务供数：经模型服务的 HTTP 接口读，底下是 e3d-io（数据）与 e3d-model（几何）。出厂默认。
    #[default]
    Service,
    /// 库供数：直连 SurrealDB 的 `pe` / `pe_owner` / `ATT_*` / `inst_relate` 读。保留档：
    /// 给已落盘的 rocksdb 部署、老版本模型服务与对拍用。
    Store,
}

impl ReadFaceKind {
    /// 下拉里的两项，按出厂默认在前的顺序。
    pub const ALL: [Self; 2] = [Self::Service, Self::Store];

    /// 界面上的名字。设置窗的下拉与接入点面板那一行共用，两处不各写一份。
    pub const fn label(self) -> &'static str {
        match self {
            Self::Service => "服务供数",
            Self::Store => "库供数",
        }
    }

    /// 落盘与环境变量里的字面，与 serde 的 `rename_all = "lowercase"` 是同一份。
    /// 宿主拿它拼「由 PLANT_READ_FACE=store 压过」那句话。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Store => "store",
        }
    }
}

/// 服务供数模式下模型树（`/api/v1/tree/*` 与 `/api/v1/search`）使用的数据源。
///
/// 落盘字面是 `direct` / `db`：
/// - `Direct`（默认）：由 gen-model 经 `e3d-io` 直接读取 E3D 项目数据文件；
/// - `Db`：由 gen-model 直接查询 SurrealDB 中的 `MDB` / `pe` / `pe_owner` 表。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TreeSourceKind {
    #[default]
    Direct,
    Db,
}

impl TreeSourceKind {
    pub const ALL: [Self; 2] = [Self::Direct, Self::Db];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Direct => "E3D 项目数据",
            Self::Db => "数据库查询接口",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Db => "db",
        }
    }
}

/// 选择反馈独立于视口光照预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SelectionStyle {
    #[default]
    Engineering,
    Blue,
    OutlineOnly,
    Classic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum OutlineWeight {
    #[default]
    Fine,
    Regular,
    Bold,
}

impl OutlineWeight {
    pub fn points(self) -> f32 {
        match self {
            Self::Fine => 1.25,
            Self::Regular => 2.0,
            Self::Bold => 2.75,
        }
    }
}

impl SelectionStyle {
}

/// 工程选择的 sRGB 色值，视口与设置预览共用。
pub mod engineering_selection {
    pub const PRIMARY: u32 = 0xff50ff;
    pub const SECONDARY: u32 = 0x4c7fcb;
    pub const HOVER: u32 = 0xff9029;
    pub const OUTLINE: u32 = 0x55205d;
    pub const RIM: u32 = 0xffe4fc;
    pub const BLUE_RIM: u32 = 0x7fbfff;
}

/// 选中对象被其他不透明几何挡住时，怎样显示轮廓。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum HiddenEdges {
    #[default]
    Hidden,
    Faded,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SelectionAppearance {
    pub style: SelectionStyle,
    pub weight: OutlineWeight,
    pub hidden_edges: HiddenEdges,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub shortcuts: shortcuts::Bindings,
    pub selection_toolbar: bool,
    pub follow_selection: bool,
    pub theme: Theme,
    pub viewport_background: ViewportBackground,
    pub selection_appearance: SelectionAppearance,
    pub tools: crate::workbench::ribbon::Preferences,
    /// Opt in only. Browsing an empty scope is read-only by default.
    pub generate_on_display: bool,
    pub density: Density,
    pub model_api_url: String,
    pub data_api_url: String,
    /// 供数模式。老 `settings.ron` 没这一格就是服务供数（`serde(default)`）。
    /// 它描述的是这台机器能不能碰到库，随 `model_api_url` 一起按机器落盘，不进项目 bundle。
    pub read_face: ReadFaceKind,
    /// 服务供数模式下模型树的数据源（`direct` = E3D 项目数据直读，默认；`db` = SurrealDB 查询接口）。
    pub tree_source: TreeSourceKind,
    /// 网格文件所在的目录。**空串是明确的「我没指定」**，那一格让给环境变量，
    /// 再退到出厂默认 `<资产根>/meshes`；解出来的实际路径由宿主放进
    /// [`State::mesh_dir_hint`] 当占位提示显示。
    ///
    /// 绘制层不知道资产根在哪，所以这里存不了一个「默认的绝对路径」——存了也是把
    /// 宿主那一层知识抄进绘制层，换一种部署方式就对不上。
    pub mesh_dir: String,
    /// 模型树里无名元素显示 E3D 默认全名的整条（`ZONE 4 of SITE 2`）还是短名（`ZONE 4`）。
    /// 出厂 `false`：E3D 自己的模型树显示的就是短名。老 `settings.ron` 没这一格按出厂值。
    pub tree_full_names: bool,
    /// 房间视图里「截断直段」开没开（`CONTEXT.md`「直段截断」）。出厂 `true`；老 `settings.ron`
    /// 没这一格按出厂值。开关只在房间视图的 HUD 上，设置窗不另摆一行；「恢复默认值」会把它一起
    /// 恢复。
    pub room_view_truncate_tubes: bool,
    /// 房间视图里只显示这间房的模型，还是连同一装载范围里的其它模型一起显示（`CONTEXT.md`
    /// 「房间视图」）。出厂 `false`：别的管线照常显示，只有这间房的分支在墙上截断。老 `settings.ron`
    /// 没这一格按出厂值。开关只在房间视图的 HUD 上。
    pub room_view_only_room: bool,
    pub room_appearance: crate::room_space::RoomAppearance,
    /// 个人配色方案与 E3D 视口外观分别保存。
    pub profiles: crate::colours::Profiles,
    pub look: ViewportLook,
    /// 三维视口的渲染统计（显卡 / 帧率 / 三角形 / 网格实例，[`crate::viewport_stats`]）展开没有。出厂 `false`：
    /// 它是查性能时才看的读数，不该默认压在模型上，收着时宿主也不量；老 `settings.ron` 没这一格按出厂值。
    /// 开关只在视口 HUD 上（「统计」），设置窗不另摆一行；「恢复默认值」会把它一起恢复。
    pub viewport_stats: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shortcuts: Default::default(),
            selection_toolbar: true,
            follow_selection: true,
            theme: Theme::Light,
            viewport_background: ViewportBackground::default(),
            selection_appearance: SelectionAppearance::default(),
            tools: Default::default(),
            generate_on_display: false,
            density: Density::Standard,
            model_api_url: DEFAULT_MODEL_API_URL.to_owned(),
            data_api_url: DEFAULT_DATA_API_URL.to_owned(),
            read_face: ReadFaceKind::Service,
            tree_source: TreeSourceKind::Direct,
            mesh_dir: String::new(),
            tree_full_names: false,
            room_view_truncate_tubes: true,
            room_view_only_room: false,
            room_appearance: Default::default(),
            profiles: Default::default(),
            look: ViewportLook::default(),
            viewport_stats: false,
        }
    }
}

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub saved: Settings,
    /// 「跟随资产根」时网格实际会去哪个目录取。宿主算好放进来，只作占位提示。
    pub mesh_dir_hint: String,
    /// 供数模式那一格为什么改不了。`Some` = 环境变量压过了设置（`PLANT_READ_FACE` 在场，
    /// 计划 D11）：下拉灰掉、悬停与右下小字都说这一句。宿主填，绘制层不读环境变量。
    pub read_face_lock: Option<String>,
    /// 模型树数据源那一格为什么改不了（`PLANT_TREE_SOURCE` 在场）。
    pub tree_source_lock: Option<String>,
    /// 边线 / 伪阴影在这台设备上为什么不可用（E3D 外观移植计划阶段四）。`Some` = 渲染器说没有半浮点颜色附件
    /// （WebGL2 缺 `EXT_color_buffer_float`）：两格灰掉、悬停说这一句；设置里的值照存照发，换台机器就生效。宿主填。
    pub post_effects_lock: Option<String>,
    draft: Settings,
    editor: colour_editor::Editor,
    pub colour_hint: Option<crate::colours::Hint>,
    pub colour_notice: Option<String>,
    pub colour_retry: bool,
    pub colour_retry_available: bool,
    pub colour_counts: Option<std::sync::Arc<crate::colours::Counts>>,
    pub save_warning: Option<String>,
    pub scheme_lock:bool,
    pub site_scheme:Option<crate::ColourScheme>,
    palette_requested:bool,
    palette_applied:bool,
    follow_site:bool,
    followed_site:bool,
    recorder: shortcuts::Recorder,
    page: Page,
    query: String,
    last_query: String,
    mesh_dir_status: MeshDirStatus,
    browse_requested: bool,
    reference_requested: bool,
    reference_applied: bool,
}

impl State {
    /// Only appearance fields of this draft are used for live preview.
    pub fn preview(&self) -> &Settings {
        if self.open { &self.draft } else { &self.saved }
    }

    pub fn set_tools(&mut self, tools: crate::workbench::ribbon::Preferences) {
        self.saved.tools = tools.clone();
        self.draft.tools = tools;
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.saved.theme = theme;
        self.draft.theme = theme;
    }

    pub fn take_palette_applied(&mut self)->bool {std::mem::take(&mut self.palette_applied)}
    pub fn take_follow_site(&mut self)->bool{std::mem::take(&mut self.followed_site)}
    pub fn open(&mut self) {
        self.follow_site=false;self.palette_requested=false;
        self.editor = Default::default();
        self.reference_requested = false;
        self.recorder = Default::default();
        self.draft = self.saved.clone();
        self.query.clear();
        self.last_query.clear();
        self.open = true;
    }

    /// 用宿主解析出来的值顶掉出厂默认。环境变量这类来源只有宿主认得，
    /// 绘制层不去读它。
    pub fn adopt(&mut self, mut settings: Settings) {
        settings.shortcuts.repair();
        self.draft = settings.clone();
        self.saved = settings;
    }

    pub fn set_room_appearance(&mut self, style: crate::room_space::RoomAppearance) {
        if style != crate::room_space::RoomAppearance::HIDDEN {
            self.saved.room_appearance = style.normalized();
            self.draft.room_appearance = self.saved.room_appearance;
        }
    }

    /// 房间视图 HUD 上拨了「截断直段」。已存与草稿一起改：设置窗正开着时，别的没存的改动留着，
    /// 这一格也不会在按「保存」时被草稿里的旧值盖回去。落盘归宿主。
    pub fn set_room_view_truncate_tubes(&mut self, on: bool) {
        self.saved.room_view_truncate_tubes = on;
        self.draft.room_view_truncate_tubes = on;
    }

    /// 房间视图 HUD 上拨了「只显示本房间」。与 [`Self::set_room_view_truncate_tubes`] 同一条规矩：已存与草稿
    /// 一起改，落盘归宿主。
    pub fn set_room_view_only_room(&mut self, on: bool) {
        self.saved.room_view_only_room = on;
        self.draft.room_view_only_room = on;
    }

    /// 视口 HUD 上拨了「统计」。与 [`Self::set_room_view_truncate_tubes`] 同一条规矩：已存与草稿一起改，落盘归宿主。
    pub fn set_viewport_stats(&mut self, on: bool) {
        self.saved.viewport_stats = on;
        self.draft.viewport_stats = on;
    }

    /// 草稿里此刻的网格目录。宿主拿它去校验。
    pub fn mesh_dir_draft(&self) -> &str {
        &self.draft.mesh_dir
    }

    /// 宿主选完目录之后填回草稿。
    pub fn set_mesh_dir_draft(&mut self, dir: impl Into<String>) {
        self.draft.mesh_dir = dir.into();
    }

    /// 宿主校验完把结论交回来。
    pub fn set_mesh_dir_status(&mut self, status: MeshDirStatus) {
        self.mesh_dir_status = status;
    }

    /// 「浏览…」被点过没有。绘制层不开系统对话框，只把这个意图挂在这儿等宿主取走。
    pub fn take_browse_request(&mut self) -> bool {
        std::mem::take(&mut self.browse_requested)
    }
}

/// Returns the saved settings when the user confirms the dialog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Page {
    #[default]
    Appearance,
    Selection,
    Graphics,
    Colours,
    Model,
    Services,
    Shortcuts,
}

impl Page {
    const ALL: [Self; 7] = [
        Self::Appearance,
        Self::Selection,
        Self::Graphics,
        Self::Colours,
        Self::Model,
        Self::Services,
        Self::Shortcuts,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Appearance => "外观",
            Self::Selection => "选择高亮",
            Self::Graphics => "渲染外观",
            Self::Colours => "模型配色",
            Self::Model => "模型与资产",
            Self::Services => "服务与数据",
            Self::Shortcuts => "快捷键",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Appearance => ph::PALETTE,
            Self::Selection => ph::CURSOR_CLICK,
            Self::Graphics => ph::CUBE,
            Self::Colours => ph::PALETTE,
            Self::Model => ph::FOLDERS,
            Self::Services => ph::DATABASE,
            Self::Shortcuts => ph::TERMINAL_WINDOW,
        }
    }
}

// 每项声明一次，分类、搜索、控件顺序和恢复默认值使用同一份清单。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Field {
    Theme,
    Density,
    Background,
    Selection,
    Weight,
    HiddenEdges,
    Preset,
    EditColours,
    Colour,
    Edges,
    Ambient,
    Gradient,
    AntiAlias,
    MeshLod,
    Stats,
    SelectionToolbar,
    FollowSelection,
    FullNames,
    Generate,
    MeshDir,
    ModelUrl,
    DataUrl,
    ReadFace,
    TreeSource,
    Shortcuts,
}

impl Field {
    const ALL: [Self; 25] = [
        Self::Theme,
        Self::Density,
        Self::SelectionToolbar,
        Self::FollowSelection,
        Self::Selection,
        Self::Weight,
        Self::HiddenEdges,
        Self::Preset,
        Self::EditColours,
        Self::Colour,
        Self::Background,
        Self::Edges,
        Self::Ambient,
        Self::Gradient,
        Self::AntiAlias,
        Self::MeshLod,
        Self::Stats,
        Self::FullNames,
        Self::Generate,
        Self::MeshDir,
        Self::ModelUrl,
        Self::DataUrl,
        Self::ReadFace,
        Self::TreeSource,
        Self::Shortcuts,
    ];

    fn page(self) -> Page {
        match self {
            Self::EditColours => Page::Colours,
            Self::Shortcuts => Page::Shortcuts,
            Self::Theme | Self::Density | Self::SelectionToolbar => {
                Page::Appearance
            }
            Self::Selection | Self::Weight | Self::HiddenEdges => Page::Selection,
            Self::Preset
            | Self::Colour
            | Self::Background
            | Self::Edges
            | Self::Ambient
            | Self::Gradient
            | Self::AntiAlias
            | Self::MeshLod
            | Self::Stats => Page::Graphics,
            Self::FollowSelection | Self::FullNames | Self::Generate | Self::MeshDir => Page::Model,
            Self::ModelUrl | Self::DataUrl | Self::ReadFace | Self::TreeSource => Page::Services,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Shortcuts => "自定义快捷键",
            Self::Theme => "界面主题",
            Self::Density => "界面密度",
            Self::Background => "视口背景",
            Self::Selection => "选中样式",
            Self::Weight => "描边粗细",
            Self::HiddenEdges => "被遮挡的轮廓",
            Self::Preset => "E3D 预设",
            Self::EditColours => "编辑配色",
            Self::Colour => "元素配色",
            Self::Edges => "边线",
            Self::Ambient => "伪阴影",
            Self::Gradient => "背景渐变",
            Self::AntiAlias => "抗锯齿",
            Self::MeshLod => "远景粗网格",
            Self::Stats => "渲染统计",
            Self::SelectionToolbar => "选中浮动工具栏",
            Self::FollowSelection => "模型树跟随选择",
            Self::FullNames => "无名元素显示全称",
            Self::Generate => "显示时自动补齐模型",
            Self::MeshDir => "网格目录",
            Self::ModelUrl => "模型服务地址",
            Self::DataUrl => "数据服务地址",
            Self::ReadFace => "供数模式",
            Self::TreeSource => "模型树数据源",
        }
    }

    fn keywords(self) -> &'static str {
        match self {
            Self::Shortcuts => "键盘 按键 冲突 键位 命令 快捷键 shortcut keyboard",
            Self::Theme => "深色 亮色 暗色 浅色 颜色 theme light dark",
            Self::Density => "行高 字号 紧凑 标准 宽松 缩放 density",
            Self::Background => "工程灰 E3D 灰色 跟随 视口 主题 background",
            Self::Selection => "选择 选中 描边 高亮 工程紫 经典 颜色 蓝色 填充 轮廓 selection outline",
            Self::Weight => "线宽 选中 高亮 粗细 轮廓 描边 outline width",
            Self::HiddenEdges => "遮挡 隐藏线 选中 描边 淡显 穿透 完整 hidden edges occlusion",
            Self::EditColours => "银灰 配色 自定义 颜色 透明度 规则 Design",
            Self::Preset => "E3D SGL 出厂 光照 预设",
            Self::Colour => "工程彩色 银灰 管夹 管道 按类型 出厂 颜色 灰色",
            Self::Edges => "轮廓线 HLR EnhancedEdges",
            Self::Ambient => "遮蔽 AO HBAO",
            Self::Gradient => "灰色 视口",
            Self::AntiAlias => "超采样 FXAA SSAA",
            Self::MeshLod => "LOD 远景 三维 性能 精度",
            Self::Stats => "性能 帧率 FPS 视口",
            Self::SelectionToolbar => "就近 浮条 toolbar",
            Self::FollowSelection => "自动定位 展开 跟随 follow",
            Self::FullNames => "树 完整 名称 路径",
            Self::Generate => "自动生成 补齐 模型 缺失",
            Self::MeshDir => "本地 路径 文件 目录 mesh",
            Self::ModelUrl => "gen-model REST WebSocket URL 接口 连接",
            Self::DataUrl => "提资 数据中心 房间 URL 接口 连接",
            Self::ReadFace => "供数 服务 库 数据库 store",
            Self::TreeSource => "E3D 查询 数据库 SurrealDB 项目",
        }
    }

    fn matches(self, query: &str) -> bool {
        let words = format!(
            "{} {} {}",
            self.page().title(),
            self.label(),
            self.keywords()
        )
        .to_lowercase();
        query
            .split_whitespace()
            .all(|term| words.contains(&term.to_lowercase()))
    }
}

impl State {
    fn use_default_look(&mut self) {
        self.adopt_reference(
            ViewportLook::default().colour_scheme,
            ViewportBackground::EngineeringGrey,
        );
    }

    fn use_design_reference(&mut self) {
        self.adopt_reference(crate::ColourScheme::E3dDesign, ViewportBackground::E3dGrey);
    }

    fn adopt_reference(
        &mut self,
        colour_scheme: crate::ColourScheme,
        background: ViewportBackground,
    ) {
        if self.scheme_lock {
            return;
        }
        self.draft.look = ViewportLook {
            mesh_lod: self.draft.look.mesh_lod,
            colour_scheme,
            ..ViewportLook::for_preset(crate::LookPreset::E3d31Factory)
        };
        self.draft.profiles.active = None;
        self.editor = Default::default();
        self.draft.viewport_background = background;
        self.draft.selection_appearance = SelectionAppearance::default();
        self.reference_requested = true;
        self.follow_site = false;
    }

    /// 显式采用默认方案，即使碰巧与 URL 覆盖相同，也要能保存。
    pub fn take_reference_applied(&mut self) -> bool {
        std::mem::take(&mut self.reference_applied)
    }

    fn reset_page(&mut self) {
        let defaults = Settings::default();
        let value = &mut self.draft;
        match self.page {
            Page::Shortcuts => {
                value.shortcuts = defaults.shortcuts;
                self.recorder = Default::default();
            }
            Page::Appearance => {
                value.theme = defaults.theme;
                value.density = defaults.density;
                value.selection_toolbar = defaults.selection_toolbar;
            }
            Page::Selection => value.selection_appearance = defaults.selection_appearance,
            Page::Colours => {
                if self.scheme_lock{return;}
                self.palette_requested=true;self.follow_site=false;
                value.profiles.active = None;
                value.look.colour_scheme = defaults.look.colour_scheme;
                self.editor = Default::default();
            }
            Page::Graphics => {
                if self.scheme_lock{return;}
                self.palette_requested=true;self.follow_site=false;
                value.profiles.active = None;
                self.editor = Default::default();
                value.look = defaults.look;
                value.viewport_background = defaults.viewport_background;
                value.viewport_stats = defaults.viewport_stats;
            }
            Page::Model => {
                value.tree_full_names = defaults.tree_full_names;
                value.follow_selection = defaults.follow_selection;
                value.generate_on_display = defaults.generate_on_display;
                if !cfg!(target_arch = "wasm32") {
                    value.mesh_dir = defaults.mesh_dir;
                }
            }
            Page::Services => {
                value.model_api_url = defaults.model_api_url;
                value.data_api_url = defaults.data_api_url;
                if self.read_face_lock.is_none() {
                    value.read_face = defaults.read_face;
                }
                if self.tree_source_lock.is_none() && value.read_face != ReadFaceKind::Store {
                    value.tree_source = defaults.tree_source;
                }
            }
        }
    }

    fn finish(&mut self, action: SettingsAction) -> Option<Settings> {
        if matches!(action, SettingsAction::Apply | SettingsAction::Ok)
            && (!self.draft.shortcuts.valid() || self.editor.invalid.is_some() || self.draft.profiles.validate().is_err())
        {
            return None;
        }
        match action {
            SettingsAction::None => return None,
            SettingsAction::Cancel => {
                self.reference_requested = false;
                self.draft = self.saved.clone();
                self.open = false;
                return None;
            }
            SettingsAction::Ok => self.open = false,
            SettingsAction::Apply => {}
        }
        // 只规范化实际编辑过的值，避免应用外观时把站点派发的相对地址改回本机默认值。
        if self.draft.model_api_url != self.saved.model_api_url {
            self.draft.model_api_url = normalize_api_url(&self.draft.model_api_url);
        }
        if self.draft.data_api_url != self.saved.data_api_url {
            self.draft.data_api_url = normalize_data_api_url(&self.draft.data_api_url);
        }
        if self.draft.mesh_dir != self.saved.mesh_dir {
            self.draft.mesh_dir = normalize_mesh_dir(&self.draft.mesh_dir);
        }
        self.palette_applied=std::mem::take(&mut self.palette_requested);
        self.followed_site=std::mem::take(&mut self.follow_site);
        self.reference_applied = std::mem::take(&mut self.reference_requested);
        if self.draft == self.saved && !self.reference_applied && !self.palette_applied && !self.followed_site && self.save_warning.is_none() {
            return None;
        }
        self.saved = self.draft.clone();
        Some(self.saved.clone())
    }
}

#[derive(Default, PartialEq)]
enum SettingsAction {
    #[default]
    None,
    Ok,
    Apply,
    Cancel,
}

/// 资源管理器的「复制文件地址」给的是带引号的路径，直接粘进来会多一对引号，
/// 而带引号的路径在任何一层都打不开。顺手剥掉，省得人对着一个看不出错在哪的
/// 「目录不存在」发呆。
fn normalize_mesh_dir(raw: &str) -> String {
    raw.trim().trim_matches('"').trim().to_owned()
}

/// 地址拼接是 `{base}{path}`，尾斜杠会拼出 `//api/v1`；清空则退回出厂默认，
/// 免得存下一个连不上任何东西的空串。
fn normalize_api_url(raw: &str) -> String {
    let url = raw.trim().trim_end_matches('/');
    if url.is_empty() {
        DEFAULT_MODEL_API_URL.to_owned()
    } else {
        url.to_owned()
    }
}

fn normalize_data_api_url(raw: &str) -> String {
    let url = raw.trim().trim_end_matches('/');
    if url.is_empty() {
        DEFAULT_DATA_API_URL.to_owned()
    } else {
        url.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::window::{mesh_dir_notice, tree_source_widget};
    use super::*;

    #[test]
    fn reference_preview_is_cancelable_preserves_lod_and_scheme_lock() {
        use crate::{ColourScheme, LookPreset};
        let mut state = State::default();
        state.saved.look.mesh_lod = true;
        state.saved.look.apply_preset(LookPreset::SglMachine);
        state.saved.viewport_background = ViewportBackground::Theme;
        state.saved.selection_appearance.style = SelectionStyle::Classic;
        let saved = state.saved.clone();
        state.open();
        state.use_design_reference();
        assert_eq!(state.preview().look.colour_scheme, ColourScheme::E3dDesign);
        assert_eq!(state.preview().look.preset, LookPreset::E3d31Factory);
        assert!(state.preview().look.gradient && state.preview().look.mesh_lod);
        assert_eq!(
            state.preview().viewport_background,
            ViewportBackground::E3dGrey
        );
        state.finish(SettingsAction::Cancel);
        assert_eq!(*state.preview(), saved);
        state.open();
        state.scheme_lock = true;
        state.use_design_reference();
        assert_eq!(*state.preview(), saved);
        state.scheme_lock = false;
        state.use_design_reference();
        assert!(state.finish(SettingsAction::Apply).is_some());
        assert!(state.take_reference_applied());
        state.use_default_look();
        assert_eq!(
            state.preview().look.colour_scheme,
            ColourScheme::ByType
        );
        assert_eq!(
            state.preview().viewport_background,
            ViewportBackground::EngineeringGrey
        );
    }

    #[test]
    fn search_finds_individual_fields_and_page_titles() {
        let matching = |q: &str| {
            Field::ALL
                .into_iter()
                .filter(|f| f.matches(q))
                .collect::<Vec<_>>()
        };
        assert_eq!(matching("选中   线宽"), [Field::Weight]);
        assert!(matching("pBr").is_empty());
        assert_eq!(matching("服务地址"), [Field::ModelUrl, Field::DataUrl]);
        assert_eq!(
            matching("选择高亮"),
            [Field::Selection, Field::Weight, Field::HiddenEdges]
        );
        assert_eq!(matching("隐藏线"), [Field::HiddenEdges]);
        assert_eq!(matching("遮挡 轮廓"), [Field::HiddenEdges]);
        assert!(matching("没有这个命令").is_empty());
        for page in Page::ALL {
            assert!(Field::ALL.iter().any(|f| f.page() == page));
        }
    }

    #[test]
    fn engineering_defaults_preview_cancel_and_apply_preserve_unrelated_preferences() {
        let mut state = State::default();
        state.saved.look.preset = crate::LookPreset::SglMachine;
        state.saved.look.colour_scheme = crate::ColourScheme::Engineering;
        state.saved.look.mesh_lod = true;
        state.saved.theme = Theme::Dark;
        state.saved.viewport_background = ViewportBackground::Theme;
        state.saved.selection_appearance.style = SelectionStyle::Classic;
        state.saved.viewport_stats = true;
        let initial = state.saved.clone();
        state.open();
        state.use_default_look();
        assert_eq!(state.preview().look.mode, crate::LookMode::E3d);
        assert_eq!(state.preview().viewport_background, ViewportBackground::EngineeringGrey);
        assert_eq!(state.preview().selection_appearance.style, SelectionStyle::Engineering);
        assert_eq!(state.preview().selection_appearance.weight, OutlineWeight::Fine);
        assert_eq!(state.preview().look.preset, crate::LookPreset::E3d31Factory);
        state.finish(SettingsAction::Cancel);
        assert_eq!(state.preview(), &initial);
        assert!(!state.take_reference_applied());
        state.open();
        state.use_default_look();
        let saved = state.finish(SettingsAction::Apply).unwrap();
        assert!(state.take_reference_applied());
        assert!(!state.take_reference_applied());
        assert!(saved.look.mesh_lod && saved.viewport_stats);
        assert_eq!(saved.look.colour_scheme, crate::ColourScheme::ByType);
        assert_eq!(saved.theme, Theme::Dark);
        assert_eq!(saved.room_appearance, initial.room_appearance);
        assert_eq!(saved.model_api_url, initial.model_api_url);
        state.use_default_look();
        assert!(state.finish(SettingsAction::Ok).is_some());
    }

    #[test]
    fn apply_then_cancel_preserves_applied_preferences_and_site_urls() {
        let mut state = State::default();
        state.saved.model_api_url = String::new();
        state.saved.data_api_url = "/data/".into();
        state.open();
        state.draft.selection_appearance.style = SelectionStyle::OutlineOnly;
        let saved = state.finish(SettingsAction::Apply).unwrap();
        assert!(state.open);
        assert!(saved.model_api_url.is_empty());
        assert_eq!(saved.data_api_url, "/data/");
        state.draft.selection_appearance.style = SelectionStyle::Classic;
        assert!(state.finish(SettingsAction::Cancel).is_none());
        assert!(!state.open);
        assert_eq!(state.draft, saved);
        state.open();
        assert!(state.finish(SettingsAction::Ok).is_none());
        assert!(!state.open);
    }

    #[test]
    fn reset_only_affects_the_active_page_and_respects_locks() {
        let mut state = State::default();
        state.open();
        state.draft.theme = Theme::Dark;
        state.draft.generate_on_display = true;
        state.draft.model_api_url = "/test".to_owned();
        state.draft.selection_appearance.weight = OutlineWeight::Fine;
        state.draft.read_face = ReadFaceKind::Store;
        state.read_face_lock = Some("环境指定".into());
        let before = state.draft.clone();
        state.page = Page::Selection;
        state.reset_page();
        assert_eq!(
            state.draft,
            Settings {
                selection_appearance: SelectionAppearance::default(),
                ..before
            }
        );
        state.page = Page::Services;
        state.reset_page();
        assert_eq!(state.draft.read_face, ReadFaceKind::Store);
        assert_eq!(state.draft.model_api_url, DEFAULT_MODEL_API_URL);
        assert_eq!(state.draft.theme, Theme::Dark);
        assert!(state.draft.generate_on_display);
    }

    #[test]
    fn default_theme_is_light() {
        assert_eq!(Settings::default().theme, Theme::Light);
    }

    #[test]
    fn default_api_url_avoids_the_surreal_port() {
        assert_eq!(Settings::default().model_api_url, DEFAULT_MODEL_API_URL);
        assert!(!DEFAULT_MODEL_API_URL.ends_with(":8020"));
        assert_eq!(Settings::default().data_api_url, DEFAULT_DATA_API_URL);
    }

    #[test]
    fn normalizing_strips_trailing_slash_and_refuses_empty() {
        assert_eq!(
            normalize_api_url("  http://10.0.0.9:8021/  "),
            "http://10.0.0.9:8021"
        );
        assert_eq!(normalize_api_url("   "), DEFAULT_MODEL_API_URL);
        assert_eq!(
            normalize_data_api_url("  http://10.0.0.9:9099/  "),
            "http://10.0.0.9:9099"
        );
    }

    #[test]
    fn mesh_dir_defaults_to_following_the_asset_root() {
        assert_eq!(Settings::default().mesh_dir, "");
    }

    /// 出厂是服务供数（ADR-0026 / 计划 D1）：库供数是保留档，得有人明确选它。
    #[test]
    fn the_default_read_face_is_service() {
        assert_eq!(Settings::default().read_face, ReadFaceKind::Service);
        assert_eq!(ReadFaceKind::default(), ReadFaceKind::Service);
    }

    /// 落盘字面是小写单词，与计划 D11 写的一致；两个方向都要对得上，
    /// 不然手改过的 `settings.ron` 读回来就是整份解析失败。（RON 那一层的往返在
    /// 宿主的 `settings_store` 测试里，这里只钉 serde 的改名。）
    #[test]
    fn read_face_kind_round_trips_as_lowercase_words() {
        assert_eq!(
            serde_json::to_string(&ReadFaceKind::Service).unwrap(),
            "\"service\""
        );
        assert_eq!(
            serde_json::to_string(&ReadFaceKind::Store).unwrap(),
            "\"store\""
        );
        assert_eq!(
            serde_json::from_str::<ReadFaceKind>("\"store\"").unwrap(),
            ReadFaceKind::Store
        );
        assert_eq!(ReadFaceKind::Service.label(), "服务供数");
        assert_eq!(ReadFaceKind::Store.label(), "库供数");
        // `key()` 与 serde 字面必须是同一份：宿主拿它拼「由 PLANT_READ_FACE=store 压过」，
        // 对不上的话那句话教人照着设的环境变量就认不出来。
        for kind in ReadFaceKind::ALL {
            assert_eq!(
                serde_json::to_string(&kind).unwrap(),
                format!("\"{}\"", kind.key())
            );
        }
    }

    #[test]
    fn normalizing_strips_the_quotes_explorer_pastes() {
        assert_eq!(
            normalize_mesh_dir("  \"D:\\models\\meshes\"  "),
            "D:\\models\\meshes"
        );
        assert_eq!(normalize_mesh_dir("   "), "");
    }

    /// 出厂开着截断；HUD 上拨一下，已存与草稿一起改：设置窗开着时按「保存」不会把它盖回去，
    /// 草稿里别的没存的改动也还在。
    #[test]
    fn the_hud_truncation_switch_updates_saved_and_draft_together() {
        assert!(Settings::default().room_view_truncate_tubes);
        let mut state = State::default();
        state.open();
        state.draft.tree_full_names = true;
        state.set_room_view_truncate_tubes(false);
        assert!(!state.saved.room_view_truncate_tubes);
        assert!(!state.draft.room_view_truncate_tubes);
        // 「只显示本房间」出厂关着，拨一下同样已存与草稿一起改。
        assert!(!Settings::default().room_view_only_room);
        state.set_room_view_only_room(true);
        assert!(state.saved.room_view_only_room && state.draft.room_view_only_room);
        assert!(state.draft.tree_full_names, "草稿里别的改动留着");
        assert!(!state.saved.tree_full_names, "没存的改动不跟着落盘");
    }

    /// 出厂收着渲染统计；视口 HUD 上拨一下，同样是已存与草稿一起改。
    #[test]
    fn the_hud_stats_switch_updates_saved_and_draft_together() {
        assert!(!Settings::default().viewport_stats);
        let mut state = State::default();
        state.open();
        state.draft.tree_full_names = true;
        state.set_viewport_stats(true);
        assert!(state.saved.viewport_stats);
        assert!(state.draft.viewport_stats);
        assert!(state.draft.tree_full_names, "草稿里别的改动留着");
        assert!(!state.saved.tree_full_names, "没存的改动不跟着落盘");
    }

    #[test]
    fn browse_request_is_taken_once() {
        let mut state = State::default();
        assert!(!state.take_browse_request());
        state.browse_requested = true;
        assert!(state.take_browse_request());
        assert!(!state.take_browse_request());
    }

    #[test]
    fn only_a_checked_mesh_dir_says_anything() {
        let t = Tokens::light();
        assert!(mesh_dir_notice(&t, &MeshDirStatus::Unknown).is_none());
        assert_eq!(
            mesh_dir_notice(&t, &MeshDirStatus::Ok).map(|(_, color)| color),
            Some(t.success)
        );
        assert_eq!(
            mesh_dir_notice(&t, &MeshDirStatus::NoMeshFiles).map(|(_, color)| color),
            Some(t.warn)
        );
        assert_eq!(
            mesh_dir_notice(&t, &MeshDirStatus::Unreachable("读不动".into())),
            Some(("读不动".to_owned(), t.danger))
        );
    }

    #[test]
    fn adopt_syncs_draft_so_the_dialog_opens_on_the_host_value() {
        let mut state = State::default();
        state.adopt(Settings {
            model_api_url: "http://10.0.0.9:8021".into(),
            data_api_url: "http://10.0.0.9:9099".into(),
            ..Settings::default()
        });
        state.open();
        assert_eq!(state.saved.model_api_url, "http://10.0.0.9:8021");
        assert_eq!(state.saved.data_api_url, "http://10.0.0.9:9099");
    }

    const WINDOW_ID: &str = "plant-settings-window";
    const READ_FACE_LOCK: &str = "由 PLANT_READ_FACE=store 压过，改这一格这次不会生效";

    /// 开着设置窗画一帧。
    fn one_frame(ctx: &egui::Context, state: &mut State) {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        ctx.begin_pass(input);
        show(ctx, &Tokens::light(), Density::Standard, state);
        // 这一帧不上屏，纹理增量没人应用；不清掉，egui 在 debug 构建里丢弃它时会断言。
        ctx.end_pass().textures_delta.clear();
    }

    /// 开着设置窗转 8 帧，逐帧记下窗口高度。
    #[test]
    fn segmented_settings_fit_narrow_and_right_aligned_rows() {
        let ctx = egui::Context::default();
        for density in Density::ALL {
            for layout in [
                egui::Layout::top_down(egui::Align::Min),
                egui::Layout::right_to_left(egui::Align::Center),
            ] {
                ctx.begin_pass(egui::RawInput::default());
                let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., 370.));
                let mut ui = egui::Ui::new(
                    ctx.clone(),
                    egui::Id::unique("settings-segments"),
                    egui::UiBuilder::new().max_rect(bounds).layout(layout),
                );
                let mut weight = OutlineWeight::Regular;
                crate::style::widgets::segmented(
                    &mut ui,
                    &Tokens::light(),
                    density,
                    &mut weight,
                    &[
                        (OutlineWeight::Fine, "细"),
                        (OutlineWeight::Regular, "标准"),
                        (OutlineWeight::Bold, "粗"),
                    ],
                );
                let row = ui.min_rect();
                if layout.is_vertical() {
                    assert!(row.height() <= density.px(24.) + 5., "{row:?}");
                }
                assert!(row.width() < 240., "{row:?}");
                let mut output = ctx.end_pass();
                output.textures_delta.clear();
                let background = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect) if rect.fill == Tokens::light().bg_input => {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .expect("分段控件底色");
                assert!(
                    background.height() <= density.px(24.) + 5.,
                    "{background:?}"
                );
                assert!(background.width() < 240., "{background:?}");
            }
        }
    }

    fn window_heights(status: MeshDirStatus, read_face_lock: Option<&str>) -> Vec<f32> {
        let ctx = egui::Context::default();
        let window_id = egui::Id::unique(WINDOW_ID);
        let mut state = State::default();
        state.read_face_lock = read_face_lock.map(str::to_owned);
        state.open();
        state.page = Page::Services;
        state.set_mesh_dir_status(status);

        (0..8)
            .map(|_| {
                one_frame(&ctx, &mut state);
                ctx.memory(|memory| memory.area_rect(window_id).unwrap().height())
            })
            .collect()
    }

    /// 挂着校验提示的那一档也要测：这一行是条件出现的，多一个分支就多一次
    /// 布局嵌套出错的机会。供数模式被环境变量锁上的那一行同理。
    #[test]
    fn settings_window_height_stays_stable_after_opening() {
        let cases = [
            (MeshDirStatus::Unknown, None),
            (MeshDirStatus::Ok, None),
            (MeshDirStatus::NoMeshFiles, None),
            (MeshDirStatus::Unreachable("目录不存在".into()), None),
            (MeshDirStatus::Ok, Some(READ_FACE_LOCK)),
        ];
        for (status, lock) in cases {
            let heights = window_heights(status.clone(), lock);
            assert!(
                heights[2..]
                    .windows(2)
                    .all(|pair| (pair[1] - pair[0]).abs() < f32::EPSILON),
                "{status:?} / 锁 {lock:?} 下设置窗口高度逐帧增长：{heights:?}"
            );
        }
    }

    /// 这一帧设置窗那一层里有几个灰掉的控件。
    fn disabled_widgets(ctx: &egui::Context) -> usize {
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique(WINDOW_ID));
        ctx.viewport(|viewport| {
            viewport
                .prev_pass
                .widgets
                .get_layer(layer)
                .filter(|widget| !widget.enabled)
                .count()
        })
    }

    /// `PLANT_READ_FACE` 在场时下拉灰掉（计划 D11）：改了也不生效的格子不能看着像能改。
    /// 没锁时这一行不贡献灰控件——网格目录那一行只在浏览器端灰，本机测试不在那一侧；「渲染外观」里
    /// 还没落地的格子有自己的灰（见 `pending_look_widgets_are_the_only_grey_ones`），所以这里比的是增量。
    ///
    /// 每一态都多转几帧再数：窗口头一帧是量尺寸的那一遍，egui 把整窗控件都标成灰的，
    /// 那一帧数出来的不是设置窗的意思。
    #[test]
    fn an_overridden_read_face_disables_the_dropdown() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        state.open();
        state.page = Page::Services;
        for _ in 0..3 {
            one_frame(&ctx, &mut state);
        }
        let baseline = disabled_widgets(&ctx);

        state.read_face_lock = Some(READ_FACE_LOCK.to_owned());
        for _ in 0..3 {
            one_frame(&ctx, &mut state);
        }
        assert!(
            disabled_widgets(&ctx) > baseline,
            "被压过时供数模式下拉该是灰的"
        );

        state.read_face_lock = None;
        for _ in 0..3 {
            one_frame(&ctx, &mut state);
        }
        assert_eq!(disabled_widgets(&ctx), baseline, "锁一撤，下拉就该能改");
    }

    /// 「渲染外观」里还没落地的格子（边线 / 伪阴影 / 抗锯齿）是默认态下**仅有**的灰控件；两个
    /// `*_AVAILABLE` 常量都翻成 true 那天，这里就该是 0——没有别的东西有资格在这张窗里灰着。
    #[test]
    fn pending_look_widgets_are_the_only_grey_ones() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        state.open();
        state.page = Page::Graphics;
        for _ in 0..3 {
            one_frame(&ctx, &mut state);
        }
        let pending = disabled_widgets(&ctx);
        if POST_EFFECTS_AVAILABLE && ANTI_ALIAS_AVAILABLE {
            // 出厂位上唯一有资格灰着的是「恢复预设出厂位」（没什么可恢复）；把外观拨离出厂位它就亮了，
            // 这张窗里再没有别的东西该灰。
            assert_eq!(pending, 2, "出厂位上「应用」和「恢复预设出厂位」均不可用");
            state.draft.look.hlr = false;
            for _ in 0..3 {
                one_frame(&ctx, &mut state);
            }
            assert_eq!(disabled_widgets(&ctx), 0, "全部落地后不该有灰控件");
            state.draft.look.hlr = true;
        } else {
            assert!(pending > 0, "还没落地的格子该灰着，而不是看着像能改");
        }
    }

    /// 渲染器说这台设备没有半浮点颜色附件：边线 / 伪阴影两格连同「抗锯齿」那一行灰掉（超采样 / FXAA 在那台设备上
    /// 同样不生效），其它格照旧；锁撤了就亮回来。抗锯齿是分段控件，egui 给它登记几个控件矩形是实现细节，
    /// 用解锁前后的数量差校验，不依赖分段控件内部实现。
    #[test]
    fn a_device_without_float_targets_greys_the_effect_rows_and_anti_alias() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        state.open();
        state.page = Page::Graphics;
        state.draft.look.hlr = false;
        for _ in 0..3 {
            one_frame(&ctx, &mut state);
        }
        let baseline = disabled_widgets(&ctx);

        state.post_effects_lock = Some("这台设备没有半浮点颜色附件".to_owned());
        for _ in 0..3 {
            one_frame(&ctx, &mut state);
        }
        let locked = disabled_widgets(&ctx);
        assert!(
            locked > baseline + 2,
            "边线、伪阴影两格之外抗锯齿那一行也该灰：{locked} ≤ {baseline} + 2"
        );

        state.post_effects_lock = None;
        for _ in 0..3 {
            one_frame(&ctx, &mut state);
        }
        assert_eq!(disabled_widgets(&ctx), baseline, "锁一撤全亮回来");
    }

    #[test]
    fn tree_source_defaults_to_direct_and_round_trips() {
        assert_eq!(Settings::default().tree_source, TreeSourceKind::Direct);
        assert_eq!(TreeSourceKind::default(), TreeSourceKind::Direct);
        assert_eq!(TreeSourceKind::Direct.label(), "E3D 项目数据");
        assert_eq!(TreeSourceKind::Db.label(), "数据库查询接口");
        for kind in TreeSourceKind::ALL {
            assert_eq!(
                serde_json::to_string(&kind).unwrap(),
                format!("\"{}\"", kind.key())
            );
        }
    }

    #[test]
    fn tree_source_lock_and_store_face_disable_the_dropdown() {
        let ctx = egui::Context::default();
        let mut draft = Settings::default();
        for (face, locked, expected) in [
            (ReadFaceKind::Service, false, true),
            (ReadFaceKind::Service, true, false),
            (ReadFaceKind::Store, false, false),
            (ReadFaceKind::Store, true, false),
            (ReadFaceKind::Service, false, true),
        ] {
            draft.read_face = face;
            ctx.begin_pass(egui::RawInput::default());
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("tree-source-test"),
                egui::UiBuilder::new(),
            );
            let response = tree_source_widget(&mut ui, Density::Standard, &mut draft, locked);
            assert_eq!(
                response.enabled(),
                expected,
                "供数模式 {face:?}，锁定 {locked}"
            );
            ctx.end_pass().textures_delta.clear();
        }
    }

    #[test]
    fn tree_source_lock_keeps_settings_window_height_stable() {
        let ctx = egui::Context::default();
        let window_id = egui::Id::unique(WINDOW_ID);
        let mut state = State::default();
        state.tree_source_lock = Some("由 PLANT_TREE_SOURCE=db 压过".to_owned());
        state.open();
        state.page = Page::Services;
        let heights: Vec<f32> = (0..8)
            .map(|_| {
                one_frame(&ctx, &mut state);
                ctx.memory(|memory| memory.area_rect(window_id).unwrap().height())
            })
            .collect();
        assert!(
            heights[2..]
                .windows(2)
                .all(|pair| (pair[1] - pair[0]).abs() < f32::EPSILON),
            "tree_source_lock 下设置窗口高度逐帧增长：{heights:?}"
        );
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;
    use crate::{ColourScheme, colours::*};
    #[test]
    fn palette_apply_then_cancel_keeps_the_applied_copy() {
        let mut state=State::default();
        state.open();
        assert_eq!(state.preview().look.colour_scheme, ColourScheme::ByType);
        state.draft.look.colour_scheme = ColourScheme::Engineering;
        let mut p=Profile::builtin(ColourScheme::Engineering);
        p.name = "E3D 按类型".into();
        let mut support=p.rules()[1].clone();support.colour="#314159".into();p.put(support);
        state.draft.profiles.insert(p);
        let saved=state.finish(SettingsAction::Apply).unwrap();
        assert_eq!(saved.profiles.items.len(),1);
        assert_eq!(saved.profiles.items[0].name, "E3D 按类型");
        state.draft.profiles.items[0].changes[0].colour="blue".into();
        state.finish(SettingsAction::Cancel);
        assert_eq!(state.saved,saved);
        state.open();
        state.page=Page::Colours;
        state.reset_page();
        assert_eq!(state.preview().look.colour_scheme, ColourScheme::ByType);
        assert!(state.draft.profiles.active.is_none());
        assert_eq!(state.draft.profiles.items.len(),1);
        state.finish(SettingsAction::Cancel);
        assert_eq!(state.saved,saved);
    }
    #[test]
    fn imported_scheme_and_profile_keep_ron_and_json_contracts(){
        let mut state=State::default();
        state.open();
        state.draft.look.colour_scheme=ColourScheme::E3dDesign;
        let mut p=Profile::builtin(ColourScheme::E3dDesign);
        let mut r=p.rules()[6].clone();r.colour="42".into();p.put(r);
        state.draft.profiles.insert(p);
        let data=state.finish(SettingsAction::Ok).unwrap();
        let s=serde_json::to_string(&data).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&s).unwrap(),data);
        state.open();
        state.draft.profiles.items[0].changes[0].colour="bogus".into();
        assert!(state.finish(SettingsAction::Ok).is_none());
        assert!(state.open);
        assert_eq!(state.saved,data);
    }
}
