//! 设置落盘：生产默认 `<exe 旁>/config/settings.ron`；测试可用
//! `PLANT_UI_SETTINGS_FILE=<absolute path>` 完全隔离。
//!
//! 位置沿用 `DbOption.toml` 那条房规——配置跟着发行包走，一份发行包一份设置。开发
//! 构建落在 `target/debug/config/` 下，`cargo clean` 会一并带走；那是可接受的，
//! 它本来就是那次构建的配套。
//!
//! **这份文件出现之前，ADR-0008 写的「设置项 > 环境变量 > 出厂默认」只兑现了一半**：
//! 一行都不落盘，所以每次启动实际总是环境变量赢。从现在起才真按那条优先级走——
//! 启动脚本里的 `PLANT_MODEL_API_URL` 会被上一次在界面里存下的地址顶掉。

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use plant_ui::settings::{ReadFaceKind, Settings, TreeSourceKind};

const DIR_NAME: &str = "config";
const FILE_NAME: &str = "settings.ron";

const SETTINGS_FILE_ENV: &str = "PLANT_UI_SETTINGS_FILE";

/// 开发期压过供数模式的环境变量（计划 D11）。认 `service` / `store`；**不认** v0.1.9 那个
/// 只管树的 `PLANT_TREE_DATA_MODE`——两个开关管一件事就是两处会漂的口径。
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub const READ_FACE_ENV: &str = "PLANT_READ_FACE";
/// 开发期压过服务供数模式下模型树数据源的环境变量。认 `direct` / `e3d` 与 `db` / `database`。
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub const TREE_SOURCE_ENV: &str = "PLANT_TREE_SOURCE";

fn resolve_path(override_path: Option<OsString>, fallback: PathBuf) -> Result<PathBuf> {
    let Some(raw) = override_path.filter(|value| !value.to_string_lossy().trim().is_empty()) else {
        return Ok(fallback);
    };
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        bail!("{SETTINGS_FILE_ENV} 必须是绝对路径：{}", path.display());
    }
    Ok(path)
}

/// 设置文件的位置。读不到可执行文件路径时退回当前工作目录。测试覆盖只接受绝对路径，
/// 避免 UI 工作目录变化时悄悄读写另一份开发者设置。
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn path() -> Result<PathBuf> {
    let fallback = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default()
        .join(DIR_NAME)
        .join(FILE_NAME);
    resolve_path(std::env::var_os(SETTINGS_FILE_ENV), fallback)
}

/// 读一次设置。
///
/// 文件不在就是 `None`——头一回启动本来就没有，那不是错。文件在却读不动（手改坏了、
/// 权限不够）则带着原因报错：把它当成「没有设置」会让人对着一个悄悄回到默认值的
/// 界面找半天。
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn load() -> Result<Option<Settings>> {
    let path = path()?;
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("读取设置失败：{}", path.display()))?;
    let settings = ron::from_str::<Settings>(&text)
        .with_context(|| format!("设置文件解析失败：{}", path.display()))?;
    Ok(Some(settings))
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn save(settings: &Settings) -> Result<()> {
    let path = path()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("创建设置目录失败：{}", dir.display()))?;
    }
    let text = ron::ser::to_string_pretty(settings, ron::ser::PrettyConfig::default())
        .context("设置序列化失败")?;
    std::fs::write(&path, text).with_context(|| format!("写入设置失败：{}", path.display()))
}

/// 解出这次启动实际要用的网格目录。
///
/// 与 [`crate::startup::resolve_asset_root`] 同一副骨架，也是同一条优先级：设置项 >
/// 环境变量 > 出厂默认。设置项留空是**明确的「我没指定」**，不是「指定为空」——
/// 那一格让给环境变量。
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn resolve_mesh_dir(configured: &str, env: Option<OsString>, asset_root: &Path) -> PathBuf {
    if !configured.trim().is_empty() {
        return PathBuf::from(configured.trim());
    }
    if let Some(env) = env.filter(|value| !value.to_string_lossy().trim().is_empty()) {
        return PathBuf::from(env);
    }
    asset_root.join("meshes")
}

/// 这次启动实际生效的供数模式，以及它是怎么定下来的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedReadFace {
    pub kind: ReadFaceKind,
    /// 环境变量在场并认得出：设置窗那一格要禁用并标「由 PLANT_READ_FACE 压过」，
    /// 不让人改了也不生效还不知道为什么。
    pub overridden: bool,
    /// 环境变量在场却认不出来。出声一次，然后按未设置处理。
    pub warning: Option<String>,
}

impl ResolvedReadFace {
    /// 设置窗那一格锁上时的说明（悬停与右下小字同一句）。没被压过就没有。
    pub fn lock_notice(&self) -> Option<String> {
        self.overridden.then(|| {
            format!(
                "由 {READ_FACE_ENV}={} 压过，改这一格这次不会生效；撤掉环境变量再启动才按设置走",
                self.kind.key()
            )
        })
    }
}

/// 解出这次启动实际要用的供数模式。
///
/// 与网格目录那条**相反**的优先级——环境变量压过设置项。理由：这一格是开发期给人
/// 临时切面用的（对拍、复现旧部署），进程一起就该说了算；设置项是这台机器的长期口径，
/// 环境变量一撤自然回到它。压过时界面会说明，不会悄悄发生。
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn resolve_read_face(configured: ReadFaceKind, env: Option<OsString>) -> ResolvedReadFace {
    let Some(raw) = env.filter(|value| !value.to_string_lossy().trim().is_empty()) else {
        return ResolvedReadFace {
            kind: configured,
            ..Default::default()
        };
    };
    let raw = raw.to_string_lossy();
    match raw.trim().to_ascii_lowercase().as_str() {
        "service" => ResolvedReadFace {
            kind: ReadFaceKind::Service,
            overridden: true,
            warning: None,
        },
        "store" => ResolvedReadFace {
            kind: ReadFaceKind::Store,
            overridden: true,
            warning: None,
        },
        other => ResolvedReadFace {
            kind: configured,
            overridden: false,
            warning: Some(format!(
                "{READ_FACE_ENV}={other:?} 认不出来（只认 service / store），这次按设置里的「{}」",
                configured.label()
            )),
        },
    }
}

/// 校验一个网格目录，给设置窗那一行结论。
///
/// 只问「有没有网格文件」，不数有几个：要抓的是选错一层——指到了资产根而不是它底下
/// 的 `meshes`。那种情况第一个条目就见分晓，而真实的网格目录动辄几万个文件。
#[cfg(not(target_arch = "wasm32"))]
pub fn check_mesh_dir(dir: &str) -> plant_ui::settings::MeshDirStatus {
    use plant_ui::settings::MeshDirStatus;

    let dir = dir.trim();
    if dir.is_empty() {
        // 留空是合法的「用默认目录」，没什么可报的。
        return MeshDirStatus::Unknown;
    }
    let path = Path::new(dir);
    if !path.is_dir() {
        return MeshDirStatus::Unreachable(format!("目录不存在：{dir}"));
    }
    match plant_ui_view3d::mesh_source::contains_mesh_file(path) {
        Ok(true) => MeshDirStatus::Ok,
        Ok(false) => MeshDirStatus::NoMeshFiles,
        Err(error) => MeshDirStatus::Unreachable(format!("目录读不动：{error}")),
    }
}

/// 这次启动实际生效的模型树数据源（仅服务供数下生效），以及是否被环境变量压过。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedTreeSource {
    pub kind: TreeSourceKind,
    pub overridden: bool,
    pub warning: Option<String>,
}

impl ResolvedTreeSource {
    pub fn lock_notice(&self) -> Option<String> {
        self.overridden.then(|| {
            format!(
                "由 {TREE_SOURCE_ENV}={} 压过，改这一格这次不会生效；撤掉环境变量再启动才按设置走",
                self.kind.key()
            )
        })
    }
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn resolve_tree_source(
    configured: TreeSourceKind,
    env: Option<OsString>,
) -> ResolvedTreeSource {
    let Some(raw) = env.filter(|value| !value.to_string_lossy().trim().is_empty()) else {
        return ResolvedTreeSource {
            kind: configured,
            ..Default::default()
        };
    };
    let raw = raw.to_string_lossy();
    match raw.trim().to_ascii_lowercase().as_str() {
        "direct" | "e3d" => ResolvedTreeSource {
            kind: TreeSourceKind::Direct,
            overridden: true,
            warning: None,
        },
        "db" | "database" | "surreal" => ResolvedTreeSource {
            kind: TreeSourceKind::Db,
            overridden: true,
            warning: None,
        },
        other => ResolvedTreeSource {
            kind: configured,
            overridden: false,
            warning: Some(format!(
                "{TREE_SOURCE_ENV}={other:?} 认不出来（只认 direct / db），这次按设置里的「{}」",
                configured.label()
            )),
        },
    }
}

/// 启动时解析一次的设置与网格目录。
///
/// 宿主在起 Bevy 之前算好放这儿，`App::new` 从这里取——两处各解一遍优先级迟早会
/// 漂移。与 `model_update_api` 的服务地址同一套路：一个进程只有一份。
#[derive(Default)]
pub struct Startup {
    pub settings: Settings,
    /// 设置项留空时网格实际会去哪个目录取。设置窗拿它当占位提示。
    pub default_mesh_dir: String,
    /// 这次启动实际生效的供数模式（设置项被 `PLANT_READ_FACE` 压过时与 `settings.read_face`
    /// 不同）。数据线程按它造读面，设置窗按它决定那一格能不能改。
    pub read_face: ResolvedReadFace,
    /// 这次启动实际生效的模型树数据源（仅服务供数下生效；被 `PLANT_TREE_SOURCE` 压过时锁定）。
    pub tree_source: ResolvedTreeSource,
    /// 读设置时出的岔子，进日志面板。
    pub warnings: Vec<String>,
}

static STARTUP: std::sync::OnceLock<Startup> = std::sync::OnceLock::new();

/// 浏览器端没人调它，那一侧取到的就是出厂默认。
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn set_startup(startup: Startup) {
    let _ = STARTUP.set(startup);
}

/// `None` = 宿主没交底。浏览器端就是这一支：那里的服务地址由宿主页面注入，
/// 网格由站点供给，本地设置文件无从谈起。
pub fn startup() -> Option<&'static Startup> {
    STARTUP.get()
}

/// 浏览器端的三维外观：站点 `config.json` 的 `look` 段打底、地址栏 `?look=…` 压一层，由 wasm 的 `start()`
/// 算好交底；那一侧没有 `settings.ron`，`App::new` 拿它代替出厂位。原生端没人调它。
static BROWSER_LOOK: std::sync::OnceLock<plant_ui::ViewportLook> = std::sync::OnceLock::new();

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn set_browser_look(look: plant_ui::ViewportLook) {
    let _ = BROWSER_LOOK.set(look);
}

pub fn browser_look() -> Option<plant_ui::ViewportLook> {
    BROWSER_LOOK.get().copied()
}

// Never put endpoint overrides, local paths or credentials into localStorage.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
struct BrowserPreferences {
    #[serde(default)]
    room_appearance: plant_ui::room_space::RoomAppearance,
    #[serde(default)]
    shortcuts: plant_ui::settings::shortcuts::Bindings,
    theme: plant_ui::settings::Theme,
    #[serde(default)]
    e3d_background: bool,
    #[serde(default)]
    selection_appearance: plant_ui::settings::SelectionAppearance,
    density: plant_ui::style::tokens::Density,
    #[serde(default)]
    tree_full_names: bool,
    #[serde(default)]
    selection_toolbar: Option<bool>,
    #[serde(default = "default_tree_follow")]
    follow_selection: bool,
    #[serde(default)]
    tools: plant_ui::workbench::ribbon::Preferences,
}

#[cfg(any(target_arch = "wasm32", test))]
fn default_tree_follow() -> bool { Settings::default().follow_selection }

#[cfg(any(target_arch = "wasm32", test))]
impl From<&Settings> for BrowserPreferences {
    fn from(s: &Settings) -> Self {
        Self {
            shortcuts: s.shortcuts.clone(),
            room_appearance: s.room_appearance.restored(),
            theme: s.theme,
            e3d_background: s.e3d_background,
            selection_appearance: s.selection_appearance,
            density: s.density,
            tree_full_names: s.tree_full_names,
            selection_toolbar: Some(s.selection_toolbar),
            follow_selection: s.follow_selection,
            tools: s.tools.clone(),
        }
    }
}

#[cfg(target_arch = "wasm32")]
const APPEARANCE: &str = "plant-ui.appearance.v1";

#[cfg(target_arch = "wasm32")]
fn browser_store() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

#[cfg(target_arch = "wasm32")]
pub fn restore_browser_preferences(s: &mut Settings) {
    if let Some(store) = browser_store()
        && let Ok(Some(text)) = store.get_item(APPEARANCE)
        && let Ok(prefs) = serde_json::from_str::<BrowserPreferences>(&text)
    {
        s.shortcuts = prefs.shortcuts;
        s.room_appearance = prefs.room_appearance.restored();
        s.theme = prefs.theme;
        s.e3d_background = prefs.e3d_background;
        s.selection_appearance = prefs.selection_appearance;
        s.density = prefs.density;
        s.tree_full_names = prefs.tree_full_names;
        s.selection_toolbar = prefs.selection_toolbar.unwrap_or(true);
        s.follow_selection = prefs.follow_selection;
        s.tools = prefs.tools;
    }
}

#[cfg(target_arch = "wasm32")]
pub fn save_browser_preferences(s: &Settings) -> bool {
    browser_store().is_some_and(|store| {
        serde_json::to_string(&BrowserPreferences::from(s))
            .is_ok_and(|value| store.set_item(APPEARANCE, &value).is_ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_dir_prefers_the_setting_then_the_environment() {
        let asset_root = Path::new("D:/release/backend/assets");

        assert_eq!(
            resolve_mesh_dir("D:/models/meshes", Some("D:/env/meshes".into()), asset_root),
            PathBuf::from("D:/models/meshes")
        );
        assert_eq!(
            resolve_mesh_dir("  ", Some("D:/env/meshes".into()), asset_root),
            PathBuf::from("D:/env/meshes")
        );
        assert_eq!(
            resolve_mesh_dir("", Some("   ".into()), asset_root),
            asset_root.join("meshes")
        );
        assert_eq!(
            resolve_mesh_dir("", None, asset_root),
            asset_root.join("meshes")
        );
    }

    #[test]
    fn web_preferences_only_store_display_options() {
        let s = Settings {
            theme: plant_ui::settings::Theme::Dark,
            model_api_url: "do-not-copy".into(),
            mesh_dir: "do-not-copy".into(),
            ..Default::default()
        };
        let prefs = super::BrowserPreferences::from(&s);
        let text = serde_json::to_string(&prefs).unwrap();
        assert!(!text.contains("do-not-copy"));
        assert_eq!(
            serde_json::from_str::<super::BrowserPreferences>(&text).unwrap(),
            prefs
        );
    }

    #[test]
    fn web_selection_preferences_are_backwards_compatible() {
        use plant_ui::settings::{OutlineWeight, SelectionAppearance, SelectionStyle};
        let mut payload =
            serde_json::to_value(super::BrowserPreferences::from(&Settings::default())).unwrap();
        payload["selection_appearance"]
            .as_object_mut()
            .unwrap()
            .remove("hidden_edges");
        let older: super::BrowserPreferences = serde_json::from_value(payload.clone()).unwrap();
        assert_eq!(
            older.selection_appearance.hidden_edges,
            plant_ui::settings::HiddenEdges::Hidden
        );
        let map = payload.as_object_mut().unwrap();
        map.remove("selection_appearance");
        map.remove("shortcuts");
        map.remove("selection_toolbar");
        map.remove("follow_selection");
        map.remove("tree_full_names");
        map.insert("density".into(), serde_json::json!("Compact"));
        map.insert("theme".into(), serde_json::json!("Dark"));
        let previous: super::BrowserPreferences = serde_json::from_value(payload).unwrap();
        assert_eq!(
            previous.selection_appearance,
            SelectionAppearance::default()
        );
        assert!(!previous.tree_full_names);
        assert_eq!(previous.theme, plant_ui::settings::Theme::Dark);
        assert_eq!(previous.density, plant_ui::style::tokens::Density::Compact);
        assert!(previous.selection_toolbar.unwrap_or(true));
        assert!(previous.follow_selection);
        let settings = Settings {
            selection_appearance: SelectionAppearance {
                style: SelectionStyle::OutlineOnly,
                weight: OutlineWeight::Fine,
                hidden_edges: plant_ui::settings::HiddenEdges::Faded,
            },
            ..Default::default()
        };
        let text = serde_json::to_string(&super::BrowserPreferences::from(&settings)).unwrap();
        let restored: super::BrowserPreferences = serde_json::from_str(&text).unwrap();
        assert_eq!(restored.selection_appearance, settings.selection_appearance);
    }

    #[test]
    fn room_preferences_restore_without_persisting_hide() {
        use plant_ui::room_space::RoomAppearance as Style;
        let mut saved = Settings::default();
        saved.room_appearance = Style::OUTLINE;
        let mut json = serde_json::to_value(BrowserPreferences::from(&saved)).unwrap();
        let roundtrip: BrowserPreferences = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(roundtrip.room_appearance, Style::OUTLINE);
        json.as_object_mut().unwrap().remove("room_appearance");
        let legacy: BrowserPreferences = serde_json::from_value(json).unwrap();
        assert_eq!(legacy.room_appearance, Style::RECOMMENDED);
        saved.room_appearance = Style::HIDDEN;
        assert_eq!(BrowserPreferences::from(&saved).room_appearance, Style::RECOMMENDED);
    }

    #[test]
    fn settings_survive_a_round_trip_through_ron() {
        let settings = Settings {
            theme: plant_ui::settings::Theme::Dark,
            density: plant_ui::style::tokens::Density::Compact,
            model_api_url: "http://10.0.0.9:8021".into(),
            data_api_url: "http://10.0.0.9:9099".into(),
            read_face: ReadFaceKind::Store,
            tree_source: TreeSourceKind::Db,
            mesh_dir: "D:/models/meshes".into(),
            shortcuts: Default::default(),
            selection_toolbar: false,
            follow_selection: true,
            tree_full_names: true,
            generate_on_display: false,
            e3d_background: true,
            selection_appearance: plant_ui::settings::SelectionAppearance {
                style: plant_ui::settings::SelectionStyle::OutlineOnly,
                weight: plant_ui::settings::OutlineWeight::Bold,
                hidden_edges: plant_ui::settings::HiddenEdges::Full,
            },
            tools: Default::default(),
            room_view_truncate_tubes: false,
            room_view_only_room: true,
            room_appearance: plant_ui::room_space::RoomAppearance::OUTLINE,
            look: {
                // 故意每一格都离开出厂位：枚举字面要是 RON 认得出的标识符（下划线，不是连字符）。
                let mut look = plant_ui::ViewportLook::default();
                look.apply_preset(plant_ui::LookPreset::SglMachine);
                look.colour_scheme = plant_ui::ColourScheme::ByType;
                look.aa = plant_ui::AntiAlias::Fxaa;
                look.hlr = true;
                look
            },
            viewport_stats: true,
        };
        let text =
            ron::ser::to_string_pretty(&settings, ron::ser::PrettyConfig::default()).unwrap();
        // 落盘字面是计划 D11 写的那两个小写单词，手改文件的人照着写就行。
        assert!(text.contains("read_face: store"), "{text}");
        assert!(text.contains("tree_source: db"), "{text}");
        assert!(text.contains("preset: sgl_machine"), "{text}");
        assert!(text.contains("colour_scheme: by_type"), "{text}");
        assert!(text.contains("aa: fxaa"), "{text}");
        assert!(text.contains("viewport_stats: true"), "{text}");
        assert_eq!(ron::from_str::<Settings>(&text).unwrap(), settings);
    }

    /// 环境变量在场且认得出 → 用它并说明被压过；认不出 → 出声、按设置；不在场 → 设置。
    /// 三态之外没有第四种：尤其不会因为「认不出」就悄悄退回出厂默认。
    #[test]
    fn resolve_read_face_prefers_the_environment_then_the_setting() {
        assert_eq!(
            resolve_read_face(ReadFaceKind::Service, Some(" Store ".into())),
            ResolvedReadFace {
                kind: ReadFaceKind::Store,
                overridden: true,
                warning: None,
            }
        );
        assert_eq!(
            resolve_read_face(ReadFaceKind::Store, Some("service".into())),
            ResolvedReadFace {
                kind: ReadFaceKind::Service,
                overridden: true,
                warning: None,
            }
        );
        assert_eq!(
            resolve_read_face(ReadFaceKind::Store, None),
            ResolvedReadFace {
                kind: ReadFaceKind::Store,
                ..Default::default()
            }
        );
        assert_eq!(
            resolve_read_face(ReadFaceKind::Store, Some("   ".into())),
            ResolvedReadFace {
                kind: ReadFaceKind::Store,
                ..Default::default()
            }
        );
        let garbled = resolve_read_face(ReadFaceKind::Store, Some("db".into()));
        assert_eq!(garbled.kind, ReadFaceKind::Store);
        assert!(!garbled.overridden);
        let warning = garbled.warning.expect("认不出的值要出声");
        assert!(warning.contains("PLANT_READ_FACE"), "{warning}");
        assert!(warning.contains("库供数"), "{warning}");
    }

    /// 只有真被压过才锁设置窗那一格，锁上的话要把「设的是哪个值」说出来——人照着
    /// 这句话就知道去撤哪个环境变量。认不出的值不算压过，不锁。
    #[test]
    fn only_an_effective_override_locks_the_dropdown() {
        let pinned = resolve_read_face(ReadFaceKind::Service, Some("store".into()));
        let notice = pinned.lock_notice().expect("压过了就要锁");
        assert!(notice.contains("PLANT_READ_FACE=store"), "{notice}");

        assert_eq!(
            resolve_read_face(ReadFaceKind::Store, None).lock_notice(),
            None
        );
        assert_eq!(
            resolve_read_face(ReadFaceKind::Store, Some("db".into())).lock_notice(),
            None
        );
    }

    /// 存量文件里没有 `read_face` 的要按服务供数读出来（计划 D11：老 `settings.ron`
    /// 没这格就是服务供数），不能整份读失败、也不能落到别的面上。
    #[test]
    fn old_settings_without_read_face_are_service() {
        let text = r#"(
            theme: Dark,
            density: Relaxed,
            model_api_url: "http://10.0.0.9:8021",
            data_api_url: "http://10.0.0.9:9099",
            mesh_dir: "D:/models/meshes",
        )"#;
        let settings = ron::from_str::<Settings>(text).unwrap();
        assert_eq!(settings.read_face, ReadFaceKind::Service);
        assert_eq!(settings.tree_source, TreeSourceKind::Direct);
        assert_eq!(settings.mesh_dir, "D:/models/meshes");
        // 「截断直段」是后加的一格：老文件没有它就按出厂值开着。
        assert!(settings.room_view_truncate_tubes);
        // 渲染统计同理是后加的：老文件没有它就按出厂值收着。
        assert!(!settings.viewport_stats);
    }

    #[test]
    fn settings_file_override_is_absolute_and_isolated() {
        let fallback = std::env::temp_dir().join("release/config/settings.ron");
        let isolated = std::env::temp_dir().join("l3/run/settings.ron");
        assert_eq!(
            resolve_path(Some(isolated.clone().into_os_string()), fallback.clone()).unwrap(),
            isolated
        );
        assert_eq!(resolve_path(None, fallback.clone()).unwrap(), fallback);
        assert!(resolve_path(Some("run/settings.ron".into()), PathBuf::new()).is_err());
    }

    /// 存量文件里没有的字段要能补上默认值，不能整份读失败——否则一次升级就把
    /// 用户上次存的主题和地址一起丢了。
    #[test]
    fn an_older_file_without_the_mesh_dir_still_loads() {
        let text = r#"(
            theme: Dark,
            density: Relaxed,
            model_api_url: "http://10.0.0.9:8021",
            data_api_url: "http://10.0.0.9:9099",
        )"#;
        let settings = ron::from_str::<Settings>(text).unwrap();
        assert_eq!(settings.theme, plant_ui::settings::Theme::Dark);
        assert_eq!(settings.mesh_dir, "");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_empty_mesh_dir_is_not_worth_a_verdict() {
        assert_eq!(
            check_mesh_dir("   "),
            plant_ui::settings::MeshDirStatus::Unknown
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_missing_mesh_dir_says_so() {
        let missing = std::env::temp_dir().join("plant-ui-no-such-mesh-dir-9d8f7921");
        let status = check_mesh_dir(&missing.to_string_lossy());
        assert!(matches!(
            status,
            plant_ui::settings::MeshDirStatus::Unreachable(_)
        ));
    }

    #[test]
    fn resolve_tree_source_prefers_environment_then_setting() {
        assert_eq!(
            resolve_tree_source(TreeSourceKind::Direct, Some(" db ".into())),
            ResolvedTreeSource {
                kind: TreeSourceKind::Db,
                overridden: true,
                warning: None,
            }
        );
        assert_eq!(
            resolve_tree_source(TreeSourceKind::Db, Some("E3D".into())),
            ResolvedTreeSource {
                kind: TreeSourceKind::Direct,
                overridden: true,
                warning: None,
            }
        );
        assert_eq!(
            resolve_tree_source(TreeSourceKind::Db, None),
            ResolvedTreeSource {
                kind: TreeSourceKind::Db,
                ..Default::default()
            }
        );
        let invalid = resolve_tree_source(TreeSourceKind::Db, Some("parquet".into()));
        assert_eq!(invalid.kind, TreeSourceKind::Db);
        assert!(!invalid.overridden);
        assert!(invalid.warning.is_some());
    }
}
