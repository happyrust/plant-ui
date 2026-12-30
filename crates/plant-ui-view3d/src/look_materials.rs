//! 「这一刻该用哪枚材质」的唯一出处（E3D 外观移植计划 §决策「实体着色」「选中」）。
//!
//! 实体使用 SGL 着色，退化管段的辅助线使用无光照材质。
//! 句柄按最终配色与显示状态缓存，供实例共享。
//!
//! 模型网格出生时**不带材质**：`load_models`、房间截断补出来的兄弟段都只挂 `ModelMesh`，材质由
//! `apply_materials` 同帧按 `Added<ModelMesh>` 补上；虚拟孔洞的 `apply_hole_materials` 也从这里取。
//!
//! 选中配色（填色 + 描边色）也在这儿定：[`SelectionPalette`]。选中 / 悬停**只换颜色**——明暗照算、透明度还是元素
//! 自己的，选中轮廓由 selection_outline 绘制。
//! 房间壳例外：它的类型色不透明，选中 / 悬停时压到 [`ROOM_SHELL_SELECTED_ALPHA`]（ADR-0032 修订 2026-11-19）。

use std::collections::HashMap;

use bevy::color::ColorToPacked;
use bevy::prelude::*;
use plant_ui::settings::engineering_selection as engineering;
use plant_ui::{ColourScheme, ViewportLook};

use crate::e3d_look::colour_table::{
    E3D_ACTIVE_COLOUR, E3D_CE_COLOUR, E3D_DEFAULT_ELEMENT_COLOUR, E3D_HIGHLIGHT_COLOUR, rgb_bytes,
};
use crate::e3d_look::material::{EFFECT_ALL, SglLookMaterial};
use crate::e3d_look::presets::preset_light;
use crate::{
    MaterialState, ModelMesh, SELECT_COLOR, XRAY_COLOR, fallback_line_material,
};

/// `XraySelected` 的 alpha 字节：比房间 X-Ray 的 64 实得多（穿透还看得见，但一眼能认出点中了谁），
/// 又没到不透明（不透明会把房间体内部挡死，那正是 X-Ray 存在的理由）。
const XRAY_SELECTED_ALPHA: u8 = 160;

/// 房间壳（`ROOM` / `PANE`）选中、悬停与 X-Ray 叠选中时的 alpha 字节上限。房间壳的类型色不透明，只换颜色的话
/// 一选中（甚至鼠标划过）整间房就成了一块实心色，里面全挡死。真实库里一块 PANE 往往就是整间房，房间 X-Ray
/// 开着时被选中的也正是它，所以 X-Ray 叠选中也落这一档而不是 [`XRAY_SELECTED_ALPHA`]：X-Ray 回包落地那一下不跳，
/// 也不会反而变实。比房间 X-Ray 的 64 实一点；「点中了谁」由选中色与选中描边交代，不靠不透明度。
const ROOM_SHELL_SELECTED_ALPHA: u8 = 96;

/// plant3d-web 默认外观的选中色（`ViewerPanel.vue` 的 `WEB_SELECTION_COLOR` / `WEB_HOVER_COLOR` 与
/// `outlineStyle.edgeColor`）：品红填色、橙色悬停、粉色描边。只在 [`SelectionPalette::Web`] 下用。
const WEB_SELECTION_COLOUR: u32 = 0xff4fd8;
const WEB_HOVER_COLOUR: u32 = 0xffaa44;
const WEB_OUTLINE_COLOUR: u32 = 0xff9ae8;

/// 选中配色统一控制实体填色和描边色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum SelectionPalette {
    Engineering,
    /// 经典配色：主选 CE 黄，其它选中白，悬停橙，描边橙红。
    #[default]
    Native,
    /// plant3d-web 的口径（`PLANT_UI_SELECTION_PALETTE=web`）：主选中与其它选中都是品红、悬停橙、描边粉。
    /// 品红与剖面封口色（`room_clip` 的 `SECTION_COLOR`）几乎同色，所以不是缺省。
    Web,
    /// 双层蓝色描边，主选和追加选择使用不同深浅的蓝色。
    Blue,
    /// 保留构件本身的颜色，遮罩仍然由原始选择状态创建。
    OutlineOnly,
}

impl SelectionPalette {
    pub(crate) fn from_env() -> Self {
        Self::parse(std::env::var("PLANT_UI_SELECTION_PALETTE").ok().as_deref())
    }

    /// 只认 `web`；没写、写错都是本项目口径。
    fn parse(value: Option<&str>) -> Self {
        match value
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("web") => Self::Web,
            _ => Self::Native,
        }
    }

    /// E3D 外观：主选中（CE）的填色，PDMS `0xRRGGBB`。
    fn e3d_ce(self) -> u32 {
        match self {
            Self::Engineering => engineering::PRIMARY,
            Self::Native => E3D_CE_COLOUR,
            Self::Web => WEB_SELECTION_COLOUR,
            Self::Blue | Self::OutlineOnly => 0x6eaaeb,
        }
    }

    /// E3D 外观：其它选中的填色。
    fn e3d_highlight(self) -> u32 {
        match self {
            Self::Engineering => engineering::SECONDARY,
            Self::Native => E3D_HIGHLIGHT_COLOUR,
            Self::Web => WEB_SELECTION_COLOUR,
            Self::Blue | Self::OutlineOnly => 0x4c7fcb,
        }
    }

    /// 悬停预选的填色，缺省是 E3D 的 active 橙，plant3d-web 口径是它自己的悬停橙。
    fn hover(self) -> u32 {
        match self {
            Self::Engineering => engineering::HOVER,
            Self::Native => E3D_ACTIVE_COLOUR,
            Self::Web => WEB_HOVER_COLOUR,
            Self::Blue | Self::OutlineOnly => 0xff9029,
        }
    }

    /// 蓝色主线的浅色外沿。经典和 Web 方案只绘制主线。
    pub(crate) fn rim(self) -> Color {
        match self {
            Self::Engineering => rgb_colour(engineering::RIM),
            Self::Blue | Self::OutlineOnly => rgb_colour(engineering::BLUE_RIM),
            Self::Web | Self::Native => Color::NONE,
        }
    }

    pub(crate) fn outline(self) -> Color {
        match self {
            Self::Engineering => rgb_colour(engineering::OUTLINE),
            Self::Native => SELECT_COLOR,
            Self::Web => rgb_colour(WEB_OUTLINE_COLOUR),
            Self::Blue | Self::OutlineOnly => rgb_colour(0x007fff),
        }
    }
}

/// 一枚挑好的模型材质。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ModelMaterial {
    Line(Handle<StandardMaterial>),
    Sgl(Handle<SglLookMaterial>),
}

impl ModelMaterial {
    /// 挂到实体上：同类组件就地改句柄（没变就不碰，免得白触发变更检测与重提取），
    /// 辅助线和实体使用互斥的材质组件。
    pub(crate) fn attach(
        self,
        entity: Entity,
        line: Option<Mut<'_, MeshMaterial3d<StandardMaterial>>>,
        sgl: Option<Mut<'_, MeshMaterial3d<SglLookMaterial>>>,
        commands: &mut Commands,
    ) {
        match self {
            Self::Line(handle) => {
                if sgl.is_some() {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<SglLookMaterial>>();
                }
                match line {
                    Some(mut current) => {
                        if current.0 != handle {
                            current.0 = handle;
                        }
                    }
                    None => {
                        commands.entity(entity).insert(MeshMaterial3d(handle));
                    }
                }
            }
            Self::Sgl(handle) => {
                if line.is_some() {
                    commands
                        .entity(entity)
                        .remove::<MeshMaterial3d<StandardMaterial>>();
                }
                match sgl {
                    Some(mut current) => {
                        if current.0 != handle {
                            current.0 = handle;
                        }
                    }
                    None => {
                        commands.entity(entity).insert(MeshMaterial3d(handle));
                    }
                }
            }
        }
    }
}

/// 建材质要用到的资产与共享句柄。
pub(crate) struct MaterialAssets<'a> {
    pub(crate) standard: &'a mut Assets<StandardMaterial>,
    pub(crate) sgl: &'a mut Assets<SglLookMaterial>,
    /// 环境立方体贴图；`None` 走天地两段灰度兜底。
    pub(crate) env: Option<Handle<Image>>,
    /// 仅供辅助线穿透显示。
    pub(crate) xray: Handle<StandardMaterial>,
}

/// 缓存键 = **解析后**的颜色（sRGB 字节）+ 画法 + 状态。键里放的是算出来的颜色而不是类型色：
/// E3D 出厂配色下所有类型都是 lightgrey，一色就该一枚，几千个构件才合得成一批。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct MaterialKey {
    edges: bool,
    colour: [u8; 4],
    state: MaterialState,
}

/// 按外观缓存的模型材质句柄表。
#[derive(Resource, Default)]
pub(crate) struct LookMaterials {
    merge_equivalent: bool,
    /// 表是按哪份外观建的；外观一变整表作废——光照常量、配色都可能变了，旧句柄没人引用就随资产回收。
    look: Option<ViewportLook>,
    /// 选中配色可以随偏好修改。缓存键包含最终颜色与材质状态，切换时沿用缓存。
    palette: SelectionPalette,
    states: [Option<u32>;3],
    standard: HashMap<MaterialKey, Handle<StandardMaterial>>,
    // 仅描边时可见颜色和基础材质一样，prepass 仍须区分是否选中。
    sgl: HashMap<(MaterialKey, bool), Handle<SglLookMaterial>>,
}

impl LookMaterials {
    pub(crate) fn enable_reuse(mut self, enabled: bool) -> Self {
        self.merge_equivalent = enabled;
        self
    }
    pub(crate) fn len(&self) -> usize {
        self.standard.len() + self.sgl.len()
    }
    pub(crate) fn duplicate_count(&self) -> usize {
        let standard = self
            .standard
            .keys()
            .map(|k| k.colour)
            .collect::<std::collections::HashSet<_>>();
        let sgl = self
            .sgl
            .keys()
            .map(|(k, sel)| (k.colour, k.edges, *sel, Self::sgl_state(k.state)))
            .collect::<std::collections::HashSet<_>>();
        self.len() - standard.len() - sgl.len()
    }
    fn sgl_state(state: MaterialState) -> MaterialState {
        match state {
            MaterialState::Ce | MaterialState::Highlight | MaterialState::Hover => {
                MaterialState::Highlight
            }
            MaterialState::XRay | MaterialState::XraySelected => MaterialState::XRay,
            MaterialState::Base => MaterialState::Base,
        }
    }
    pub(crate) fn with_palette(palette: SelectionPalette) -> Self {
        Self {
            palette,
            ..default()
        }
    }

    pub(crate) fn set_selection_style(&mut self, style: plant_ui::settings::SelectionStyle) {
        use plant_ui::settings::SelectionStyle;
        // 显式指定的 Web 对照色板优先。材质缓存按最终 RGBA 和状态寻址。
        if self.palette != SelectionPalette::Web {
            self.palette = match style {
                SelectionStyle::Engineering => SelectionPalette::Engineering,
                SelectionStyle::Blue => SelectionPalette::Blue,
                SelectionStyle::OutlineOnly => SelectionPalette::OutlineOnly,
                SelectionStyle::Classic => SelectionPalette::Native,
            };
        }
    }

    pub(crate) fn set_profile_states(&mut self,states:[Option<u32>;3]) {
        self.states=if self.palette==SelectionPalette::Engineering {states}else{[None;3]};
    }

    pub(crate) fn palette(&self) -> SelectionPalette {
        self.palette
    }

    /// 这块网格在这份外观、这个状态下该用的材质。
    pub(crate) fn resolve(
        &mut self,
        look: ViewportLook,
        mesh: &ModelMesh,
        state: MaterialState,
        assets: &mut MaterialAssets<'_>,
    ) -> ModelMaterial {
        if self.sgl.len()+self.standard.len()>2048 || self.look.is_none_or(|old| {
            old.preset != look.preset || old.colour_scheme != look.colour_scheme
        }) {
            self.standard.clear();
            self.sgl.clear();
            self.look = Some(look);
        }
        // 仅描边时沿用原材质。房间壳继续限透明度，X-Ray 继续按穿透状态绘制。
        let outlined = state.outlined();
        let state = if self.palette == SelectionPalette::OutlineOnly && !mesh.room_shell {
            match state {
                MaterialState::Ce | MaterialState::Highlight => MaterialState::Base,
                MaterialState::XraySelected => MaterialState::XRay,
                other => other,
            }
        } else {
            state
        };
        let (base_rgb, alpha) = e3d_colour(look, self.palette, mesh, state);
        let rgb = match state {
            MaterialState::Ce | MaterialState::XraySelected => self.states[0],
            MaterialState::Highlight => self.states[1],
            MaterialState::Hover => self.states[2],
            _ => None,
        }.unwrap_or(base_rgb);
        if !mesh.line {
            return ModelMaterial::Sgl(self.sgl(
                look, rgb, alpha, state, outlined && alpha == 255, mesh.edges, assets,
            ));
        }
        // 无效管段必须使用 LineList，不能进入实体法线预处理。
        if matches!(state, MaterialState::XRay | MaterialState::XraySelected) {
            return ModelMaterial::Line(assets.xray.clone());
        }
        let [r, g, b] = rgb_bytes(rgb);
        let key = MaterialKey {
            edges: false,
            colour: [r, g, b, alpha],
            state: if self.merge_equivalent { MaterialState::Base } else { state },
        };
        let handle = self.standard.entry(key).or_insert_with(|| {
            assets.standard.add(fallback_line_material(Color::srgba_u8(r, g, b, alpha)))
        });
        ModelMaterial::Line(handle.clone())
    }
    /// `SglLookMaterial` 那一半：E3D 外观的实体。
    fn sgl(
        &mut self,
        look: ViewportLook,
        rgb: u32,
        alpha: u8,
        state: MaterialState,
        selected: bool,
        edges: bool,
        assets: &mut MaterialAssets<'_>,
    ) -> Handle<SglLookMaterial> {
        let [r, g, b] = rgb_bytes(rgb);
        let key = MaterialKey {
            edges,
            colour: [r, g, b, alpha],
            state: if self.merge_equivalent {
                Self::sgl_state(state)
            } else {
                state
            },
        };
        self.sgl
            .entry((key, selected))
            .or_insert_with(|| {
                let mut material = SglLookMaterial::new(
                    rgb,
                    alpha as f32 / 255.0,
                    &preset_light(look.preset),
                    assets.env.clone(),
                    if edges {EFFECT_ALL} else {crate::e3d_look::material::EFFECT_SHADOWS},
                );
                material.params.flags.w = u32::from(selected);
                let material = match state {
                    // 房间 X-Ray 直出颜色：那是一层蒙版，不是实体。
                    MaterialState::XRay | MaterialState::XraySelected => material.flat(),
                    // 选中 / 悬停是染色：选中色不该被环境反射洗淡（出厂预设 Kr 0.8，照原公式 CE 黄会变成
                    // (255,255,79)、highlight 白与常态灰只差几十个灰阶），但也不该没有明暗——直出的选中件是一块
                    // 看不出形状的纯色（2026-10-29 → 2026-11-18）。染色只拿光照缩放颜色、不加白。
                    MaterialState::Ce | MaterialState::Highlight | MaterialState::Hover => {
                        material.tint()
                    }
                    MaterialState::Base => material,
                };
                assets.sgl.add(material)
            })
            .clone()
    }
}

/// E3D 外观下一个状态的颜色（PDMS `0xRRGGBB`）与 alpha 字节：X-Ray 用房间 X-Ray 的半透明蓝；
/// 选中 / 悬停取 [`SelectionPalette`]（工程紫主选、蓝色次选、橙色悬停；经典方案保留黄、白、橙）；
/// 常态按工程角色、原厂单灰或旧类型配色。
///
/// 半透明跟着元素自己，**选中 / 悬停也一样**：半透明是显示属性，选中只换颜色（plant3d-web 的选中覆盖色
/// 也只换 RGB）。2026-10-29 曾把选中态一律归一成不透明，为的是半透明件「选了像没选」；代价是房间体
/// 一类的大半透明件一选中（甚至鼠标只是划过）就成了一整块不透明纯色，把里面全挡死。现在「选了谁」
/// 由选中描边交代，这一条撤回。房间壳另压一档（[`selected_alpha`]）。
fn e3d_colour(
    look: ViewportLook,
    palette: SelectionPalette,
    mesh: &ModelMesh,
    state: MaterialState,
) -> (u32, u8) {
    let [r, g, b, a] = mesh.colour;
    let selected = selected_alpha(mesh);
    let base = || match look.colour_scheme {
        ColourScheme::Engineering => mesh.engineering.rgb(pack_rgb(r, g, b)),
        ColourScheme::E3dFactory => E3D_DEFAULT_ELEMENT_COLOUR,
        ColourScheme::ByType | ColourScheme::E3dDesign => pack_rgb(r, g, b),
    };
    if state.outlined() && palette == SelectionPalette::OutlineOnly && mesh.room_shell {
        return (base(), selected);
    }
    match state {
        MaterialState::XRay => {
            let [xr, xg, xb, xa] = XRAY_COLOR.to_srgba().to_u8_array();
            (pack_rgb(xr, xg, xb), xa)
        }
        MaterialState::Ce => (palette.e3d_ce(), selected),
        MaterialState::Highlight => (palette.e3d_highlight(), selected),
        // 悬停预选：E3D 的 active orange。
        MaterialState::Hover => (palette.hover(), selected),
        // X-Ray 命中且同时在选中集里：保留穿透（仍是 Blend），但颜色换成主选中色、alpha 抬到
        // `XRAY_SELECTED_ALPHA`——否则房间视图里点中什么都只是那片淡蓝，「点了谁」看不出来。房间壳与它不开
        // X-Ray 时的选中同一档。
        MaterialState::XraySelected if mesh.room_shell => (palette.e3d_ce(), selected),
        MaterialState::XraySelected => (palette.e3d_ce(), XRAY_SELECTED_ALPHA),
        MaterialState::Base => (base(), a),
    }
}

/// 选中 / 悬停态的 alpha 字节：元素自己的；房间壳压到 [`ROOM_SHELL_SELECTED_ALPHA`]，本来就更透的（演示厂的
/// 房间体）不动。
fn selected_alpha(mesh: &ModelMesh) -> u8 {
    let own = mesh.colour[3];
    if mesh.room_shell {
        own.min(ROOM_SHELL_SELECTED_ALPHA)
    } else {
        own
    }
}

fn pack_rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

fn rgb_colour(rgb: u32) -> Color {
    let [r, g, b] = rgb_bytes(rgb);
    Color::srgb_u8(r, g, b)
}

#[cfg(test)]
mod tests {
    use plant_ui::LookPreset;

    use super::*;
    use crate::e3d_look::material::{SHADING_FLAT, SHADING_TINT};
    use crate::{is_room_shell, type_color};

    struct Bench {
        standard: Assets<StandardMaterial>,
        sgl: Assets<SglLookMaterial>,
        xray: Handle<StandardMaterial>,
        table: LookMaterials,
    }

    impl Bench {
        fn new() -> Self {
            let mut standard = Assets::<StandardMaterial>::default();
            let xray = standard.add(crate::xray_material());
            Self {
                standard,
                sgl: Assets::default(),
                xray,
                table: LookMaterials::default(),
            }
        }

        fn resolve(
            &mut self,
            look: ViewportLook,
            mesh: &ModelMesh,
            state: MaterialState,
        ) -> ModelMaterial {
            let mut assets = MaterialAssets {
                standard: &mut self.standard,
                sgl: &mut self.sgl,
                env: None,
                xray: self.xray.clone(),
            };
            self.table.resolve(look, mesh, state, &mut assets)
        }

        fn standard_material(&self, material: &ModelMaterial) -> &StandardMaterial {
            let ModelMaterial::Line(handle) = material else {
                panic!("期望 StandardMaterial，拿到 {material:?}");
            };
            self.standard.get(handle).unwrap()
        }

        fn standard_colour(&self, material: &ModelMaterial) -> [u8; 4] {
            self.standard_material(material)
                .base_color
                .to_srgba()
                .to_u8_array()
        }

        fn sgl_colour(&self, material: &ModelMaterial) -> ([u8; 3], f32) {
            let ModelMaterial::Sgl(handle) = material else {
                panic!("期望 SglLookMaterial，拿到 {material:?}");
            };
            let material = self.sgl.get(handle).unwrap();
            let c = material.params.colour;
            (
                [
                    (c.x * 255.0).round() as u8,
                    (c.y * 255.0).round() as u8,
                    (c.z * 255.0).round() as u8,
                ],
                material.opacity(),
            )
        }
    }

    fn mesh(generic: &str, line: bool) -> ModelMesh {
        ModelMesh {
            edges: true,
            refno: aios_core::RefU64(1),
            owner: aios_core::RefU64(1),
            engineering: crate::model_colours(generic).1,
            colour: type_color(generic).to_srgba().to_u8_array(),
            line,
            room_shell: is_room_shell(generic),
        }
    }

    #[test]
    fn outline_only_marks_visible_opaque_faces_without_changing_their_colour() {
        let mut bench = Bench::new();
        let look = ViewportLook::default();
        let mut part = mesh("PIPE", false);
        part.colour[3] = 255;
        bench
            .table
            .set_selection_style(plant_ui::settings::SelectionStyle::OutlineOnly);
        let original = bench.resolve(look, &part, MaterialState::Base);
        let selected = bench.resolve(look, &part, MaterialState::Ce);
        assert_eq!(bench.sgl_colour(&original), bench.sgl_colour(&selected));
        assert_ne!(original, selected);
        assert_eq!(
            selected,
            bench.resolve(look, &part, MaterialState::Highlight)
        );
        assert_eq!(original, bench.resolve(look, &part, MaterialState::Base));
        for (material, flag) in [(original, 0), (selected, 1)] {
            let ModelMaterial::Sgl(handle) = material else {
                panic!()
            };
            let flags = bench.sgl.get(&handle).unwrap().params.flags;
            assert_eq!(flags.w, flag);
            assert_eq!(flags.z, crate::e3d_look::material::SHADING_LIT);
        }
    }

    #[test]
    fn selection_styles_keep_type_and_transparency_without_tinting_the_whole_scene() {
        use plant_ui::settings::SelectionStyle;
        let mut bench = Bench::new();
        let mut part = mesh("PIPE", false);
        part.colour = [63, 105, 157, 128];
        for look in [ViewportLook::default(), ViewportLook::for_preset(LookPreset::SglMachine)] {
            let base = bench.resolve(look, &part, MaterialState::Base);
            bench.table.set_selection_style(SelectionStyle::Blue);
            let main = bench.resolve(look, &part, MaterialState::Ce);
            let other = bench.resolve(look, &part, MaterialState::Highlight);
            assert_ne!(base, main);
            assert_ne!(main, other);
            assert_eq!(bench.sgl_colour(&main).0, [110, 170, 235]);
            assert_eq!(bench.sgl_colour(&other).0, [76, 127, 203]);
            assert!((bench.sgl_colour(&main).1 - 128. / 255.).abs() < 0.001);
            bench.table.set_selection_style(SelectionStyle::OutlineOnly);
            assert_eq!(base, bench.resolve(look, &part, MaterialState::Ce));
            assert_eq!(base, bench.resolve(look, &part, MaterialState::Highlight));
            let xray = bench.resolve(look, &part, MaterialState::XRay);
            assert_eq!(
                xray,
                bench.resolve(look, &part, MaterialState::XraySelected)
            );
            let room = mesh("PANE", false);
            let selected_room = bench.resolve(look, &room, MaterialState::Ce);
            assert!(bench.sgl_colour(&selected_room).1 <= 96. / 255. + 0.001);
            bench.table.set_selection_style(SelectionStyle::Classic);
            assert_eq!(bench.table.palette(), SelectionPalette::Native);
        }
        bench.table = LookMaterials::with_palette(SelectionPalette::Web);
        bench.table.set_selection_style(SelectionStyle::Blue);
        assert_eq!(bench.table.palette(), SelectionPalette::Web);
    }

    #[test]
    fn solid_states_never_allocate_line_materials() {
        let mut bench = Bench::new();
        let look = ViewportLook::default();
        let pipe = mesh("PIPE", false);
        let initial = bench.standard.len();
        for state in [
            MaterialState::Base, MaterialState::Hover, MaterialState::Ce,
            MaterialState::Highlight, MaterialState::XRay, MaterialState::XraySelected,
        ] {
            let value = bench.resolve(look, &pipe, state);
            assert!(matches!(value, ModelMaterial::Sgl(_)));
            assert_eq!(value, bench.resolve(look, &pipe, state));
        }
        assert_eq!(bench.standard.len(), initial);
    }
    /// 选中配色：缺省是本项目口径；`PLANT_UI_SELECTION_PALETTE=web` 换成 plant3d-web 的品红 / 橙 / 粉，
    /// 别的值都当没写。填色与描边色一起换。
    #[test]
    fn the_selection_palette_switches_fill_and_outline_together() {
        assert_eq!(SelectionPalette::parse(None), SelectionPalette::Native);
        assert_eq!(SelectionPalette::parse(Some("")), SelectionPalette::Native);
        assert_eq!(
            SelectionPalette::parse(Some("magenta")),
            SelectionPalette::Native
        );
        assert_eq!(
            SelectionPalette::parse(Some(" Web ")),
            SelectionPalette::Web
        );
        assert_eq!(
            SelectionPalette::Native.outline().to_srgba().to_u8_array(),
            SELECT_COLOR.to_srgba().to_u8_array()
        );
        assert_eq!(
            SelectionPalette::Web.outline().to_srgba().to_u8_array(),
            [0xff, 0x9a, 0xe8, 0xff]
        );

        let mut bench = Bench::new();
        assert_eq!(bench.table.palette(), SelectionPalette::Native);
        bench.table = LookMaterials::with_palette(SelectionPalette::Web);
        assert_eq!(bench.table.palette(), SelectionPalette::Web);
        let pipe = mesh("PIPE", false);
        let look = ViewportLook::default();
        for state in [MaterialState::Ce, MaterialState::Highlight] {
            let material = bench.resolve(look, &pipe, state);
            assert_eq!(
                bench.sgl_colour(&material),
                ([0xff, 0x4f, 0xd8], 1.0),
                "{state:?}"
            );
        }
        let hover = bench.resolve(look, &pipe, MaterialState::Hover);
        assert_eq!(bench.sgl_colour(&hover), ([0xff, 0xaa, 0x44], 1.0));
        // X-Ray 叠选中跟着主选中色走。
        let xray_selected = bench.resolve(look, &pipe, MaterialState::XraySelected);
        assert_eq!(bench.sgl_colour(&xray_selected).0, [0xff, 0x4f, 0xd8]);
    }

    /// E3D 外观：实体是 `SglLookMaterial`，出厂配色一色 lightgrey（不同类型共用一枚）、CE 黄、其它选中白；
    /// 半透明跟着元素自己（选中 / 悬停也一样），选中 / 悬停是染色、X-Ray 是直出；按类型配色才回到类型色。
    #[test]
    fn engineering_hover_selection_and_xray_leave_non_selected_colours_intact() {
        use plant_ui::settings::SelectionStyle;
        let mut bench = Bench::new();
        bench.table.set_selection_style(SelectionStyle::Engineering);
        let look = ViewportLook { colour_scheme: ColourScheme::Engineering, ..default() };
        for (noun, base) in [("PCLA", [188, 141, 125]), ("CTSTRA", [0, 188, 0]), ("TUBI", [189; 3])] {
            let part = mesh(noun, false);
            let original = bench.resolve(look, &part, MaterialState::Base);
            for (state, expected) in [
                (MaterialState::Base, base),
                (MaterialState::Hover, [255, 144, 41]),
                (MaterialState::Ce, [255, 80, 255]),
                (MaterialState::Highlight, [76, 127, 203]),
                (MaterialState::XraySelected, [255, 80, 255]),
            ] {
                let handle = bench.resolve(look, &part, state);
                let (rgb, alpha) = bench.sgl_colour(&handle);
                assert_eq!(rgb, expected, "{noun} {state:?}");
                let byte = if state == MaterialState::XraySelected { 160 } else { 255 };
                assert!((alpha * 255.0 - byte as f32).abs() < 0.001);
            }
            assert_eq!(bench.sgl_colour(&original).0, base);
            assert_eq!(bench.resolve(look, &part, MaterialState::Base), original);
        }
        let mut look2 = look;
        let part = mesh("PCLA", false);
        let before = bench.resolve(look, &part, MaterialState::Base);
        look2.gradient = false;
        assert_eq!(bench.resolve(look2, &part, MaterialState::Base), before);
    }

    #[test]
    fn engineering_pipes_are_silver_and_clamps_share_support_colour() {
        let look = ViewportLook { colour_scheme: ColourScheme::Engineering, ..default() };
        let base = |generic: &str| {
            e3d_colour(look, SelectionPalette::Native, &mesh(generic, false), MaterialState::Base)
        };
        for noun in "PIPE BRAN TUBI FTUB ELBO BEND TEE TEES CROS REDU CAP COUP OLET WELD PCOM VALV FLAN GASK".split_whitespace() {
            assert_eq!(base(noun), (0xbdbdbd, 255), "{noun}");
        }
        for noun in ["CTRAY", "TRAY", " ctstra "] {
            assert_eq!(base(noun), (0x00bc00, 255));
        }
        for noun in [" pCla ", "SUPPO", "SUPP", "GENSEC", "SCTN"] {
            assert_eq!(base(noun), (0xbc8d7d, 255));
        }
        assert_eq!(base(" inst "), (0xe6b942, 255));
        for noun in ["STRT", "ATTA", "INSTR", "UNKNOWN", "PANE", "CE", "HROD"] {
            let [r, g, b, a] = mesh(noun, false).colour;
            assert_eq!(base(noun), (pack_rgb(r, g, b), a));
        }
        let mut pipe = mesh(" flan ", false);
        pipe.colour[3] = 97;
        assert_eq!(e3d_colour(look, SelectionPalette::Native, &pipe, MaterialState::Base), (0xbdbdbd, 97));
    }

    #[test]
    fn e3d_look_paints_lightgrey_ce_yellow_highlight_white() {
        let mut bench = Bench::new();
        let look = ViewportLook::for_preset(LookPreset::E3d31Factory);
        assert_eq!(look.colour_scheme, ColourScheme::E3dFactory);
        let pipe = mesh("PIPE", false);
        let equi = mesh("EQUI", false);
        let base = bench.resolve(look, &pipe, MaterialState::Base);
        assert_eq!(bench.sgl_colour(&base), ([189, 189, 189], 1.0));
        assert_eq!(
            bench.resolve(look, &equi, MaterialState::Base),
            base,
            "一色 = 一枚"
        );
        let ce = bench.resolve(look, &pipe, MaterialState::Ce);
        assert_eq!(bench.sgl_colour(&ce), ([255, 255, 0], 1.0));
        let highlight = bench.resolve(look, &pipe, MaterialState::Highlight);
        assert_eq!(bench.sgl_colour(&highlight), ([255, 255, 255], 1.0));
        // 选中态是染色：明暗照算、不加白（不被 Kr 0.8 洗淡），也不再是没有明暗的直出色块。
        for material in [&ce, &highlight] {
            let ModelMaterial::Sgl(handle) = material else {
                unreachable!()
            };
            assert_eq!(
                bench.sgl.get(handle).unwrap().params.flags.z,
                SHADING_TINT,
                "选中态染色"
            );
        }
        // 半透明元素（类型色 alpha 200）：选中 / 悬停只换颜色，透明度还是元素自己的——不然房间体一类的
        // 大半透明件一选中就成了一整块不透明色，把里面全挡死。
        let ce_type = mesh("CE", false);
        let translucent = bench.resolve(look, &ce_type, MaterialState::Base);
        let (_, opacity) = bench.sgl_colour(&translucent);
        assert!((opacity - 200.0 / 255.0).abs() < 1e-6, "常态保留半透明");
        for (state, colour) in [
            (MaterialState::Ce, [255, 255, 0]),
            (MaterialState::Highlight, [255, 255, 255]),
            (MaterialState::Hover, [255, 190, 0]),
        ] {
            let material = bench.resolve(look, &ce_type, state);
            let (rgb, opacity) = bench.sgl_colour(&material);
            assert_eq!(rgb, colour, "{state:?}");
            assert!(
                (opacity - 200.0 / 255.0).abs() < 1e-6,
                "{state:?} 的透明度跟元素自己"
            );
        }
        // X-Ray：半透明蓝、不打光。
        let xray = bench.resolve(look, &pipe, MaterialState::XRay);
        let ([r, g, b], opacity) = bench.sgl_colour(&xray);
        assert_eq!([r, g, b], [89, 169, 255]);
        assert!((opacity - 64.0 / 255.0).abs() < 1e-6);
        let ModelMaterial::Sgl(handle) = &xray else {
            unreachable!()
        };
        assert_eq!(bench.sgl.get(handle).unwrap().params.flags.z, SHADING_FLAT);
        // X-Ray 叠选中：仍是半透明（穿透保留），但换成 CE 黄、alpha 抬到 160。
        let xray_selected = bench.resolve(look, &pipe, MaterialState::XraySelected);
        let ([r, g, b], opacity) = bench.sgl_colour(&xray_selected);
        assert_eq!([r, g, b], [255, 255, 0], "X-Ray 命中且选中 = CE 黄");
        assert!((opacity - 160.0 / 255.0).abs() < 1e-6, "比纯 X-Ray 实得多");
        assert_ne!(xray_selected, xray, "与纯 X-Ray 不是同一枚");
        let ModelMaterial::Sgl(handle) = &xray_selected else {
            unreachable!()
        };
        assert_eq!(bench.sgl.get(handle).unwrap().params.flags.z, SHADING_FLAT);
        // 悬停预选：E3D 的 active orange，同样是染色。
        let hover = bench.resolve(look, &pipe, MaterialState::Hover);
        assert_eq!(bench.sgl_colour(&hover), ([255, 190, 0], 1.0));
        let ModelMaterial::Sgl(handle) = &hover else {
            unreachable!()
        };
        assert_eq!(
            bench.sgl.get(handle).unwrap().params.flags.z,
            SHADING_TINT,
            "悬停态染色"
        );

        let by_type = ViewportLook::default();
        let typed_pipe = bench.resolve(by_type, &pipe, MaterialState::Base);
        assert_eq!(bench.sgl_colour(&typed_pipe), ([0, 188, 0], 1.0));
        let typed_equi = bench.resolve(by_type, &equi, MaterialState::Base);
        assert_ne!(typed_pipe, typed_equi);
    }

    /// 房间壳（PANE / ROOM）的类型色不透明：常态照旧，选中 / 悬停（E3D 外观连 X-Ray 叠选中）压到
    /// ROOM_SHELL_SELECTED_ALPHA。原来更透明的房间体（alpha 64）
    /// 选中后不变实。别的构件不受影响，见 `e3d_look_paints_lightgrey_ce_yellow_highlight_white`。
    #[test]
    fn room_shells_turn_see_through_when_selected_or_hovered() {
        let mut bench = Bench::new();
        let look = ViewportLook::default();
        let shell_opacity = ROOM_SHELL_SELECTED_ALPHA as f32 / 255.0;
        for generic in ["PANE", "ROOM"] {
            let shell = mesh(generic, false);
            assert!(shell.room_shell, "{generic}");
            assert_eq!(shell.colour[3], 255, "{generic} 的类型色不透明");
            let base = bench.resolve(look, &shell, MaterialState::Base);
            assert_eq!(bench.sgl_colour(&base).1, 1.0, "{generic} 常态不透明");
            for state in [
                MaterialState::Ce,
                MaterialState::Highlight,
                MaterialState::Hover,
                MaterialState::XraySelected,
            ] {
                let material = bench.resolve(look, &shell, state);
                let (_, opacity) = bench.sgl_colour(&material);
                assert!(
                    (opacity - shell_opacity).abs() < 1e-6,
                    "{generic} {state:?}"
                );
            }
        }

        assert!(!mesh("PIPE", false).room_shell && !mesh("CE", false).room_shell);

        let thin = ModelMesh {
            colour: [213, 191, 169, 64],
            ..mesh("PANE", false)
        };
        let selected = bench.resolve(look, &thin, MaterialState::Ce);
        let (_, opacity) = bench.sgl_colour(&selected);
        assert!((opacity - 64.0 / 255.0).abs() < 1e-6, "更透的不变实");
    }

    /// 无效管段使用无光照线材质，按当前 E3D 色板填色。
    #[test]
    fn lines_stay_unlit_in_base_hover_selection_and_xray() {
        let mut bench = Bench::new();
        let line = mesh("TUBI", true);
        let typed = bench.resolve(ViewportLook::default(), &line, MaterialState::Base);
        assert_eq!(bench.standard_colour(&typed), type_color("TUBI").to_srgba().to_u8_array());
        let engineering = ViewportLook { colour_scheme: ColourScheme::Engineering, ..default() };
        let e3d = bench.resolve(engineering, &line, MaterialState::Base);
        assert_eq!(bench.standard_colour(&e3d), [189, 189, 189, 255]);
        let ce = bench.resolve(ViewportLook::default(), &line, MaterialState::Ce);
        assert_eq!(bench.standard_colour(&ce), [255, 255, 0, 255]);
        let hover = bench.resolve(ViewportLook::default(), &line, MaterialState::Hover);
        assert_eq!(bench.standard_colour(&hover), [255, 190, 0, 255]);
        for material in [&typed, &e3d, &ce, &hover] {
            let ModelMaterial::Line(handle) = material else {
                unreachable!()
            };
            assert!(bench.standard.get(handle).unwrap().unlit);
        }
        assert_eq!(
            bench.resolve(ViewportLook::default(), &line, MaterialState::XRay),
            ModelMaterial::Line(bench.xray.clone())
        );
        assert_eq!(
            bench.resolve(ViewportLook::default(), &line, MaterialState::XraySelected),
            ModelMaterial::Line(bench.xray.clone())
        );
    }

    /// 外观一变（预设换光照）整表作废：同键换新句柄；外观不变就一直是同一枚。
    #[test]
    fn changing_the_look_rebuilds_the_table() {
        let mut bench = Bench::new();
        let pipe = mesh("PIPE", false);
        let factory = ViewportLook::default();
        let first = bench.resolve(factory, &pipe, MaterialState::Base);
        assert_eq!(bench.resolve(factory, &pipe, MaterialState::Base), first);
        let mut machine = factory;
        machine.apply_preset(LookPreset::SglMachine);
        let second = bench.resolve(machine, &pipe, MaterialState::Base);
        assert_ne!(second, first);
        let ModelMaterial::Sgl(handle) = &second else {
            unreachable!()
        };
        let light = preset_light(LookPreset::SglMachine);
        assert_eq!(
            bench.sgl.get(handle).unwrap().params.coefficients.x,
            light.ambient
        );
        assert_ne!(
            bench.resolve(factory, &pipe, MaterialState::Base),
            first,
            "切回来也是重建，不缓存旧表"
        );
    }
}
#[cfg(test)]
mod reuse_tests {
    use super::*;
    #[test]
    fn equivalent_shading_keeps_flat_and_tinted_groups_distinct() {
        use MaterialState::*;
        assert_eq!(
            LookMaterials::sgl_state(Ce),
            LookMaterials::sgl_state(Highlight)
        );
        assert_eq!(
            LookMaterials::sgl_state(XRay),
            LookMaterials::sgl_state(XraySelected)
        );
        assert_ne!(
            LookMaterials::sgl_state(Base),
            LookMaterials::sgl_state(Hover)
        );
        assert_ne!(
            LookMaterials::sgl_state(Hover),
            LookMaterials::sgl_state(XRay)
        );
    }
}
