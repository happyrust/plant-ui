use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use url::{Host, Url};

pub const LEGACY_PROJECT_CONFIG: &str = "config/e3d.project.ron";

/// 这次启动的库配置是从哪儿来的，原样说给状态栏的接入点面板听。
///
/// 非记不可：`aios_core::get_db_option()` 在没人注入配置时会**静默回落**去读工作目录的
/// `DbOption.toml`，那次启动与正常启动在界面上一模一样，连到了别处也没人知道。
///
/// 一个进程一份——切项目走的是重启（ADR-0018），不存在中途换配置来源这回事。
static CONFIG_SOURCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn record_config_source(source: impl Into<String>) {
    let _ = CONFIG_SOURCE.set(source.into());
}

pub fn config_source() -> Option<&'static str> {
    CONFIG_SOURCE.get().map(String::as_str)
}

#[derive(Debug, Clone, Deserialize)]
pub struct LegacyProjectConfig {
    pub api_host: String,
    pub db_host: String,
    pub mdb_name: String,
    pub project_name: String,
    pub project_code: String,
    pub module: String,
    pub auto_gen_mesh: bool,
}

#[derive(Debug)]
pub struct RuntimeConfig {
    pub db: aios_core::options::DbOption,
    /// 只有 wasm 的 `start()` 会读它去钉死模型服务地址；原生端不经过这里，
    /// 让 `model_update_api::base_url()` 自己走设置项 / 环境变量的优先级。
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub model_api_url: Option<String>,
    pub data_api_url: String,
    pub auto_gen_mesh: bool,
    /// 站点给的三维外观默认（`config.json` 的 `look` 段，可只给一部分）；只有 wasm 的 `start()` 读，
    /// 原生端的外观走 `settings.ron`。
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub look: plant_ui::ViewportLookOverrides,
    /// Bevy 资产根（`config.json` 的 `assets_url`）。资产与宿主页面不同源时才有，比如 rs-server
    /// 托管页面、网格在模型服务的 `/assets` 下；`None` 时 wasm 的 `start()` 用相对页面的 `assets`。
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub assets_url: Option<String>,
    /// `/forward` 注入的一次性 Bearer 访问令牌（rs-server 入口页经 `/auth/exchange` 换得）。
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub auth_token: Option<String>,
    /// `/forward` 注入的当前登录用户信息（rs-server `/get_user` 响应）。
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub auth_user: Option<AuthUser>,
}

/// rs-server `/get_user` 返回的当前登录用户。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct AuthUser {
    #[serde(default)]
    pub user_name: String,
    #[serde(default)]
    pub chinese_name: String,
    #[serde(default)]
    pub user_major: String,
    #[serde(default)]
    pub b_designer: bool,
}

impl AuthUser {
    /// 界面显示名称：同时有中文名与账号且不同时展示 `中文名 (账号)`，否则取非空项。
    pub fn display_name(&self) -> String {
        let user = self.user_name.trim();
        let chinese = self.chinese_name.trim();
        match (chinese.is_empty(), user.is_empty()) {
            (false, false) if chinese != user => format!("{chinese} ({user})"),
            (false, _) => chinese.to_owned(),
            (true, false) => user.to_owned(),
            (true, true) => String::new(),
        }
    }
}

fn normalize_auth_token(token: Option<String>) -> Option<String> {
    token
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn normalize_auth_user(user: Option<AuthUser>) -> Option<AuthUser> {
    user.filter(|u| !u.user_name.trim().is_empty() || !u.chinese_name.trim().is_empty())
}

/// 这一组连同 [`browser_runtime_config`] 只有 wasm 的 `start()` 入口用得到——配置由
/// 宿主页面以 JSON 注入；原生端从命令行与 `e3d.project.ron` 直接走
/// [`legacy_runtime_config`]，所以在原生目标上它们没有构造点。
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum BrowserStartupConfig {
    Current(BrowserConfig),
    Legacy(LegacyBrowserConfig),
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Debug, Deserialize)]
struct BrowserConfig {
    db: BrowserDb,
    model_api_url: String,
    data_api_url: String,
    #[serde(default)]
    look: plant_ui::ViewportLookOverrides,
    #[serde(default)]
    assets_url: Option<String>,
    #[serde(default)]
    auth_token: Option<String>,
    #[serde(default)]
    auth_user: Option<AuthUser>,
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Debug, Deserialize)]
struct BrowserDb {
    host: String,
    port: u16,
    #[serde(default)]
    secure: bool,
    namespace: String,
    database: String,
    mdb: String,
    username: String,
    password: String,
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
#[derive(Debug, Deserialize)]
struct LegacyBrowserConfig {
    legacy_project_ron: String,
    model_api_url: String,
    #[serde(default)]
    data_api_url: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    look: plant_ui::ViewportLookOverrides,
    #[serde(default)]
    auth_token: Option<String>,
    #[serde(default)]
    auth_user: Option<AuthUser>,
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn browser_runtime_config(json: &str) -> Result<RuntimeConfig> {
    let config: BrowserStartupConfig =
        serde_json::from_str(json).context("解析浏览器启动配置失败")?;
    match config {
        BrowserStartupConfig::Legacy(config) => legacy_runtime_config(
            &config.legacy_project_ron,
            &config.username,
            &config.password,
            Some(config.model_api_url),
            Some(config.data_api_url),
        )
        .map(|mut runtime| {
            runtime.look = config.look;
            runtime.auth_token = normalize_auth_token(config.auth_token);
            runtime.auth_user = normalize_auth_user(config.auth_user);
            runtime
        }),
        BrowserStartupConfig::Current(config) => {
            if config.db.host.trim().is_empty() {
                bail!("db.host 不能为空");
            }
            if config.db.port == 0 {
                bail!("db.port 不能为 0");
            }
            for (label, value) in [
                ("db.namespace", config.db.namespace.as_str()),
                ("db.database", config.db.database.as_str()),
                ("db.mdb", config.db.mdb.as_str()),
            ] {
                if value.trim().is_empty() {
                    bail!("{label} 不能为空");
                }
            }
            let model_api_url = normalize_http_url("model_api_url", &config.model_api_url)?;
            let data_api_url = normalize_http_url("data_api_url", &config.data_api_url)?;
            let assets_url = config
                .assets_url
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| normalize_http_url("assets_url", value))
                .transpose()?;
            let db_host = config.db.host.trim().trim_end_matches('/');
            let mut db = aios_core::options::DbOption::default();
            db.v_ip = if config.db.secure
                && !db_host.starts_with("ws://")
                && !db_host.starts_with("wss://")
            {
                format!("wss://{db_host}")
            } else {
                db_host.to_owned()
            };
            db.v_port = config.db.port;
            db.surreal_ns = config.db.namespace.trim().to_owned();
            db.project_name = config.db.database.trim().to_owned();
            db.mdb_name = config.db.mdb.trim().to_owned();
            db.v_user = defaulted(&config.db.username, "root");
            db.v_password = defaulted(&config.db.password, "root");
            Ok(RuntimeConfig {
                db,
                model_api_url: Some(model_api_url),
                data_api_url,
                auto_gen_mesh: false,
                look: config.look,
                assets_url,
                auth_token: normalize_auth_token(config.auth_token),
                auth_user: normalize_auth_user(config.auth_user),
            })
        }
    }
}

pub fn legacy_runtime_config(
    text: &str,
    username: &str,
    password: &str,
    model_api_url: Option<String>,
    data_api_url: Option<String>,
) -> Result<RuntimeConfig> {
    let legacy: LegacyProjectConfig =
        ron::from_str(text).context("解析旧版 e3d.project.ron 失败")?;
    for (label, value) in [
        ("api_host", legacy.api_host.as_str()),
        ("db_host", legacy.db_host.as_str()),
        ("mdb_name", legacy.mdb_name.as_str()),
        ("project_name", legacy.project_name.as_str()),
        ("project_code", legacy.project_code.as_str()),
        ("module", legacy.module.as_str()),
    ] {
        if value.trim().is_empty() {
            bail!("旧版项目配置的 {label} 不能为空");
        }
    }
    if !legacy.module.trim().eq_ignore_ascii_case("DESI") {
        bail!(
            "当前客户端只支持 DESI，旧版项目配置指定的是 {}",
            legacy.module.trim()
        );
    }

    let (v_ip, v_port) = split_db_host(&legacy.db_host)?;
    let data_api_url = normalize_http_url(
        "data_api_url/api_host",
        data_api_url
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(&legacy.api_host),
    )?;
    // 旧版路径的后端访问地址唯一来源是 ron 的 api_host：调用方显式给了才优先，
    // 否则一律回落到 ron——config.json 的 URL 与页面 origin 都不许兜底。
    let model_api_url = model_api_url
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| legacy.api_host.clone());
    let model_api_url = Some(normalize_http_url("model_api_url", &model_api_url)?);

    let mut db = aios_core::options::DbOption::default();
    db.v_ip = v_ip;
    db.v_port = v_port;
    db.surreal_ns = legacy.project_code.trim().to_owned();
    db.project_name = legacy.project_name.trim().to_owned();
    db.mdb_name = legacy.mdb_name.trim().to_owned();
    db.v_user = defaulted(username, "root");
    db.v_password = defaulted(password, "root");

    Ok(RuntimeConfig {
        db,
        model_api_url,
        data_api_url,
        auto_gen_mesh: legacy.auto_gen_mesh,
        look: plant_ui::ViewportLookOverrides::default(),
        assets_url: None,
        auth_token: None,
        auth_user: None,
    })
}

pub fn resolve_asset_root(
    configured: Option<OsString>,
    executable_dir: Option<&Path>,
    development_root: &Path,
) -> PathBuf {
    if let Some(configured) = configured.filter(|value| !value.to_string_lossy().trim().is_empty())
    {
        return PathBuf::from(configured);
    }
    if let Some(executable_dir) = executable_dir {
        let packaged = executable_dir
            .parent()
            .map(|root| root.join("backend/assets"));
        for candidate in [Some(executable_dir.join("assets")), packaged]
            .into_iter()
            .flatten()
        {
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    development_root.to_owned()
}

fn split_db_host(value: &str) -> Result<(String, u16)> {
    let value = value.trim();
    let (raw_scheme, authority) = value
        .split_once("://")
        .ok_or_else(|| anyhow::anyhow!("旧版 db_host 必须以 ws:// 或 wss:// 开头"))?;
    let scheme = raw_scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "ws" | "wss") {
        bail!("旧版 db_host 必须以 ws:// 或 wss:// 开头");
    }
    let (_, port) = authority
        .trim_end_matches('/')
        .rsplit_once(':')
        .ok_or_else(|| anyhow::anyhow!("旧版 db_host 必须包含显式端口"))?;
    let port = port.parse::<u16>().context("旧版 db_host 的端口无效")?;
    if port == 0 {
        bail!("旧版 db_host 的端口不能为 0");
    }

    let url = Url::parse(value).context("旧版 db_host 不是有效 URL")?;
    if !url.username().is_empty() || url.password().is_some() {
        bail!("旧版 db_host 不能包含用户名或密码");
    }
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        bail!("旧版 db_host 只能包含主机和显式端口");
    }
    let host = match url.host().context("旧版 db_host 的主机不能为空")? {
        Host::Domain(host) => host.to_owned(),
        Host::Ipv4(host) => host.to_string(),
        Host::Ipv6(host) => format!("[{host}]"),
    };
    Ok((format!("{scheme}://{host}"), port))
}

fn normalize_http_url(label: &str, value: &str) -> Result<String> {
    let value = value.trim().trim_end_matches('/');
    let url = Url::parse(value).with_context(|| format!("{label} 不是有效 URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("{label} 必须以 http:// 或 https:// 开头");
    }
    if url.host().is_none() {
        bail!("{label} 缺少主机");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("{label} 不能包含用户名或密码");
    }
    if url.query().is_some() || url.fragment().is_some() {
        bail!("{label} 不能包含查询参数或片段");
    }
    Ok(value.to_owned())
}

fn defaulted(value: &str, fallback: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        fallback.to_owned()
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy_ron(db_host: &str, module: &str) -> String {
        format!(
            r#"(
                api_host: "http://127.0.0.1:9099/",
                db_host: "{db_host}",
                mdb_name: "ALL",
                project_name: "AvevaMarineSample",
                project_code: "1516",
                module: "{module}",
                auto_gen_mesh: true,
            )"#
        )
    }

    #[test]
    fn legacy_project_config_maps_to_the_current_runtime() {
        let config = legacy_runtime_config(
            &legacy_ron("ws://localhost:8009", "DESI"),
            "operator",
            "secret",
            Some("http://127.0.0.1:8021/".into()),
            None,
        )
        .unwrap();

        assert_eq!(config.db.v_ip, "ws://localhost");
        assert_eq!(config.db.v_port, 8009);
        assert_eq!(config.db.surreal_ns, "1516");
        assert_eq!(config.db.project_name, "AvevaMarineSample");
        assert_eq!(config.db.mdb_name, "ALL");
        assert_eq!(config.db.v_user, "operator");
        assert_eq!(config.db.v_password, "secret");
        assert_eq!(
            config.model_api_url.as_deref(),
            Some("http://127.0.0.1:8021")
        );
        assert_eq!(config.data_api_url, "http://127.0.0.1:9099");
        assert!(config.auto_gen_mesh);
    }

    #[test]
    fn legacy_project_config_accepts_wss_and_rejects_invalid_inputs() {
        let secure = legacy_runtime_config(
            &legacy_ron("wss://db.example.test:443", "desi"),
            "root",
            "root",
            None,
            Some("https://data.example.test/".into()),
        )
        .unwrap();
        assert_eq!(secure.db.v_ip, "wss://db.example.test");
        assert_eq!(secure.db.v_port, 443);
        assert_eq!(secure.data_api_url, "https://data.example.test");

        for (host, module, message) in [
            ("localhost:8009", "DESI", "ws://"),
            ("ws://localhost", "DESI", "端口"),
            ("ws://localhost:nope", "DESI", "端口"),
            ("ws://user@localhost:8009", "DESI", "用户名"),
            ("ws://localhost:8009", "CATA", "DESI"),
        ] {
            let error =
                legacy_runtime_config(&legacy_ron(host, module), "root", "root", None, None)
                    .unwrap_err()
                    .to_string();
            assert!(
                error.contains(message),
                "{error:?} should contain {message:?}"
            );
        }

        let empty_project = legacy_ron("ws://localhost:8009", "DESI")
            .replace(r#"project_code: "1516""#, r#"project_code: """#);
        assert!(
            legacy_runtime_config(&empty_project, "root", "root", None, None)
                .unwrap_err()
                .to_string()
                .contains("project_code")
        );

        let ipv6 =
            legacy_runtime_config(&legacy_ron("ws://[::1]:8009/", "DESI"), "", "", None, None)
                .unwrap();
        assert_eq!(ipv6.db.v_ip, "ws://[::1]");
        assert_eq!(ipv6.db.v_user, "root");
        assert_eq!(ipv6.db.v_password, "root");

        let invalid_api = legacy_ron("ws://localhost:8009", "DESI")
            .replace("http://127.0.0.1:9099/", "http://?query");
        assert!(
            legacy_runtime_config(&invalid_api, "root", "root", None, None)
                .unwrap_err()
                .to_string()
                .contains("有效 URL")
        );
    }

    #[test]
    fn asset_root_prefers_configuration_then_executable_layouts() {
        let base = std::env::temp_dir().join(format!(
            "plant-ui-asset-root-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let configured = base.join("old data").join("assets");
        let executable = base.join("release").join("pc");
        let beside_executable = executable.join("assets");
        let packaged = base.join("release").join("backend").join("assets");
        let development = base.join("development-assets");
        for path in [&configured, &executable, &packaged, &development] {
            std::fs::create_dir_all(path).unwrap();
        }

        assert_eq!(
            resolve_asset_root(
                Some(configured.as_os_str().to_owned()),
                Some(&executable),
                &development,
            ),
            configured
        );
        assert_eq!(
            resolve_asset_root(None, Some(&executable), &development),
            packaged
        );
        std::fs::create_dir_all(&beside_executable).unwrap();
        assert_eq!(
            resolve_asset_root(None, Some(&executable), &development),
            beside_executable
        );
        assert_eq!(
            resolve_asset_root(Some("   ".into()), None, &development),
            development
        );
        assert_eq!(resolve_asset_root(None, None, &development), development);

        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn browser_startup_accepts_legacy_and_current_payloads() {
        let legacy = serde_json::json!({
            "legacy_project_ron": legacy_ron("wss://db.example.test:443", "DESI"),
            "model_api_url": "https://plant.example.test/",
            "data_api_url": "https://data.example.test/",
            "username": "web-user",
            "password": "web-secret",
        });
        let legacy = browser_runtime_config(&legacy.to_string()).unwrap();
        assert_eq!(legacy.db.v_ip, "wss://db.example.test");
        assert_eq!(legacy.db.v_user, "web-user");
        assert_eq!(
            legacy.model_api_url.as_deref(),
            Some("https://plant.example.test")
        );
        assert_eq!(legacy.data_api_url, "https://data.example.test");

        let current = serde_json::json!({
            "db": {
                "host": "127.0.0.1",
                "port": 8009,
                "secure": false,
                "namespace": "1516",
                "database": "AvevaMarineSample",
                "mdb": "/ALL",
                "username": "root",
                "password": "root"
            },
            "model_api_url": "http://127.0.0.1:8021",
            "data_api_url": "http://127.0.0.1:9099"
        });
        let current = browser_runtime_config(&current.to_string()).unwrap();
        assert_eq!(current.db.v_ip, "127.0.0.1");
        assert_eq!(current.db.v_port, 8009);
        assert_eq!(current.db.surreal_ns, "1516");
        assert_eq!(current.db.project_name, "AvevaMarineSample");
        assert_eq!(current.db.mdb_name, "/ALL");
        assert!(!current.auto_gen_mesh);
        assert!(current.look.is_empty(), "没给 look 段就是空覆盖");
    }

    /// 站点可在 config.json 里给三维外观默认（`look` 段，可只给一部分）：两种启动形态都带得过来。
    #[test]
    fn browser_startup_carries_the_optional_look_section() {
        let legacy = serde_json::json!({
            "legacy_project_ron": legacy_ron("wss://db.example.test:443", "DESI"),
            "model_api_url": "https://plant.example.test/",
            "look": { "mode": "pbr" },
        });
        let legacy = browser_runtime_config(&legacy.to_string()).unwrap();
        assert_eq!(legacy.look.mode, Some(plant_ui::LookMode::Pbr));
        assert_eq!(legacy.look.aa, None);

        let current = serde_json::json!({
            "db": {
                "host": "127.0.0.1",
                "port": 8009,
                "namespace": "1516",
                "database": "AvevaMarineSample",
                "mdb": "/ALL",
                "username": "root",
                "password": "root"
            },
            "model_api_url": "http://127.0.0.1:8021",
            "data_api_url": "http://127.0.0.1:9099",
            "look": { "aa": "fxaa", "hlr": false }
        });
        let current = browser_runtime_config(&current.to_string()).unwrap();
        assert_eq!(current.look.aa, Some(plant_ui::AntiAlias::Fxaa));
        assert_eq!(current.look.hlr, Some(false));
        assert_eq!(current.look.mode, None);
    }

    /// 资产与宿主页面不同源时（rs-server 托管），config.json 用 `assets_url` 把 Bevy 资产根指过去；
    /// 不给、给 null 或空串都回落到相对的 `assets`，给了就得是 http(s) 绝对地址。
    #[test]
    fn browser_startup_carries_the_optional_assets_url() {
        let current = |assets_url: serde_json::Value| {
            serde_json::json!({
                "db": {
                    "host": "127.0.0.1",
                    "port": 8009,
                    "namespace": "1516",
                    "database": "AvevaMarineSample",
                    "mdb": "/ALL",
                    "username": "",
                    "password": ""
                },
                "model_api_url": "http://127.0.0.1:8022",
                "data_api_url": "http://127.0.0.1:9098",
                "assets_url": assets_url,
            })
        };
        let pointed =
            browser_runtime_config(&current("http://127.0.0.1:8022/assets/".into()).to_string())
                .unwrap();
        assert_eq!(
            pointed.assets_url.as_deref(),
            Some("http://127.0.0.1:8022/assets")
        );

        let mut without = current(serde_json::Value::Null);
        without.as_object_mut().unwrap().remove("assets_url");
        for absent in [
            without,
            current(serde_json::Value::Null),
            current("".into()),
            current("  ".into()),
        ] {
            let config = browser_runtime_config(&absent.to_string()).unwrap();
            assert_eq!(config.assets_url, None, "{absent}");
        }

        let relative = browser_runtime_config(&current("assets".into()).to_string());
        assert!(relative.is_err(), "相对路径应当拒收");

        let legacy = serde_json::json!({
            "legacy_project_ron": legacy_ron("wss://db.example.test:443", "DESI"),
            "model_api_url": "https://plant.example.test/",
        });
        let legacy = browser_runtime_config(&legacy.to_string()).unwrap();
        assert_eq!(legacy.assets_url, None);
    }

    /// 旧 RON 启动形态的后端访问地址唯一来源是 e3d.project.ron 的 api_host：
    /// index.html 不读 config.json 的 model_api_url/data_api_url，也不用页面 origin 兜底，
    /// 否则现场改了 ron 也不会生效（mem 档同理——地址正确性由 ron 文件本身负责）。
    #[test]
    fn browser_legacy_entry_uses_ron_api_host_for_backend_urls() {
        let index = include_str!("../../../web/public/index.html");
        assert!(
            index.contains("model_api_url: apiHost") && index.contains("data_api_url: apiHost"),
            "legacy browser entry must take backend URLs from e3d.project.ron api_host"
        );
    }

    #[test]
    fn browser_startup_carries_optional_forwarded_auth_token_and_user() {
        let with_auth = serde_json::json!({
            "db": {
                "host": "127.0.0.1",
                "port": 8009,
                "namespace": "1516",
                "database": "AvevaMarineSample",
                "mdb": "/ALL",
                "username": "",
                "password": ""
            },
            "model_api_url": "http://127.0.0.1:8022",
            "data_api_url": "http://127.0.0.1:9098",
            "auth_token": "  tok-123  ",
            "auth_user": {
                "user_name": "KANGWP",
                "chinese_name": "",
                "user_major": "test",
                "b_designer": true
            }
        });
        let parsed = browser_runtime_config(&with_auth.to_string()).unwrap();
        assert_eq!(parsed.auth_token.as_deref(), Some("tok-123"));
        let user = parsed.auth_user.expect("auth_user parsed");
        assert_eq!(user.user_name, "KANGWP");
        assert_eq!(user.user_major, "test");
        assert!(user.b_designer);
        assert_eq!(user.display_name(), "KANGWP");

        let without_auth = serde_json::json!({
            "db": {
                "host": "127.0.0.1",
                "port": 8009,
                "namespace": "1516",
                "database": "AvevaMarineSample",
                "mdb": "/ALL",
                "username": "",
                "password": ""
            },
            "model_api_url": "http://127.0.0.1:8022",
            "data_api_url": "http://127.0.0.1:9098",
            "auth_token": "   ",
            "auth_user": null
        });
        let parsed = browser_runtime_config(&without_auth.to_string()).unwrap();
        assert_eq!(parsed.auth_token, None);
        assert_eq!(parsed.auth_user, None);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod config_compatibility {
    use aios_core::options::DbOption;
    #[test]
    #[ignore = "使用本地 AMS 运行配置验证，不将项目配置复制到源码中"]
    fn archived_ams_option() {
        let path = std::env::var_os("PLANT_ROOM_OPTIONS").expect("需要指定工程运行配置");
        let text = std::fs::read_to_string(path).unwrap();
        let config: DbOption = toml::from_str(&text).unwrap_or_else(|_|panic!("本地 AMS 运行配置无法读取"));
        assert_eq!(config.project_name, "AvevaMarineSample");
        assert_eq!(config.mdb_name(), "/ALL");
    }

    #[test]
    fn retired_sync_settings_are_not_required_or_rewritten() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../DbOption.toml");
        let text = std::fs::read_to_string(path).unwrap();
        let mut config: toml::Value = toml::from_str(&text).unwrap();
        let current: DbOption = config.clone().try_into().unwrap_or_else(|_| panic!("当前工程配置必须能独立读取"));
        let obsolete = ["total_sync", "incr_sync", "only_sync_sys", "sync_only_sys", "sync_live",
            "sync_history", "sync_graph_db", "sync_tidb", "sync_versioned", "sync_chunk_size", "need_sync_refno_basic", "only_update_dbinfo", "manual_sync_refnos"];
        for key in obsolete {
            assert!(config.get(key).is_none(),"模板不应再写入 {key}");
            config.as_table_mut().unwrap().insert(key.into(), toml::Value::Boolean(true));
        }
        let legacy: DbOption = config.clone().try_into().unwrap_or_else(|_| panic!("兼容历史同步字段"));
        assert_eq!(legacy.project_name, current.project_name);
        assert_eq!(legacy.surreal_ns, current.surreal_ns);
        let saved = toml::Value::try_from(&legacy).expect("可序列化");
        for key in obsolete {assert!(saved.get(key).is_none(),"{key} 不应被写回");}
        config.as_table_mut().unwrap().remove("project_name");
        let missing:Result<DbOption,_> = config.try_into();
        assert!(missing.is_err(),"不能放松工程身份校验");
    }
}
