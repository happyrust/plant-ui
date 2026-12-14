#![feature(let_chains)]
#![feature(trivial_bounds)]
#![feature(result_flattening)]
#![allow(warnings)]

use crate::error::HandleError;
use dashmap::DashMap;
#[allow(unused_mut)]
use std::collections::BTreeMap;
use std::io::Read;

pub use types::db_info::PdmsDatabaseInfo;

extern crate bitflags;
extern crate core;
extern crate futures;
extern crate phf;
extern crate serde_json;

pub mod accel_tree;
pub mod aios_db_mgr;
pub mod aql_types;
pub mod attr_types;
pub mod axis_param;

pub mod basic;

pub mod bevy_types;
pub mod cache;
pub mod consts;
pub mod csg;
pub mod error;
pub mod geom_types;
pub mod table_const;

pub mod geometry;

pub mod helper;
pub mod parsed_data;
pub mod pdms_data;
pub mod pdms_types;
pub mod plot_struct;
pub mod prim_geo;
pub mod shape;
pub mod tiny_expr;
pub mod tool;
// 全自动出图所需的结构体
pub mod create_attas_structs;
pub mod data_center;
pub mod datacenter_options;
pub mod metadata;
pub mod metadata_manager;
pub mod negative_mesh_type;
pub mod options;
pub mod pdms_pluggin;
pub mod pdms_user;
pub mod penetration;
pub mod plat_user;
pub mod rvm_types;
pub mod ssc_setting;
pub mod three_dimensional_review;
pub mod vague_search;
pub mod version_control;
pub mod virtual_hole;

pub mod achiver;
pub mod enso_types;
pub mod plugging_material;
pub mod room_setting;
pub mod water_calculation;

pub mod noun_graph;

/// E3D 未命名元素的默认全名（伪属性 `FLNM`）：`SITE 10 of WORLD /*XXX`。
pub mod e3d_full_name;

pub mod data_state;
pub mod threed_review;

pub mod transform;

#[cfg(not(feature = "web"))]
pub mod test;

#[cfg(feature = "sea-orm")]
pub mod orm;
pub mod rs_surreal;
pub mod schema;
pub mod types;

pub mod material;
pub mod math;
pub mod rkyv_glam;
pub mod room;

pub mod file_helper;

pub mod petgraph;

pub mod db;

#[cfg(not(target_arch = "wasm32"))]
pub mod spatial;

pub mod dblist;

pub mod expression;

pub mod export_data;

pub use crate::types::*;
pub use rs_surreal::*;

pub type BHashMap<K, V> = BTreeMap<K, V>;

use crate::function::define_common_functions;
use crate::options::{DbOption, SecondUnitDbOption};
use once_cell::sync::OnceCell;
use surrealdb::opt::auth::Root;

static DB_OPTION: OnceCell<DbOption> = OnceCell::new();

pub(crate) fn get_config_file_name() -> String {
    std::env::var("DB_OPTION_FILE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "DbOption".to_string())
}

pub(crate) fn resolve_toml_path(stem: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(stem);
    if path.is_file() {
        return path.to_path_buf();
    }
    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
    {
        return path.to_path_buf();
    }
    std::path::PathBuf::from(format!("{stem}.toml"))
}

struct LenientTomlValue(toml::Value);

struct LenientTomlSeq(std::vec::IntoIter<toml::Value>);

impl<'de> serde::de::SeqAccess<'de> for LenientTomlSeq {
    type Error = toml::de::Error;

    fn next_element_seed<T>(&mut self, seed: T) -> Result<Option<T::Value>, Self::Error>
    where
        T: serde::de::DeserializeSeed<'de>,
    {
        match self.0.next() {
            Some(v) => seed.deserialize(LenientTomlValue(v)).map(Some),
            None => Ok(None),
        }
    }
}

struct LenientTomlMap {
    iter: toml::map::IntoIter<String, toml::Value>,
    next_value: Option<toml::Value>,
}

impl<'de> serde::de::MapAccess<'de> for LenientTomlMap {
    type Error = toml::de::Error;

    fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error>
    where
        K: serde::de::DeserializeSeed<'de>,
    {
        use serde::de::IntoDeserializer;

        match self.iter.next() {
            Some((k, v)) => {
                self.next_value = Some(v);
                seed.deserialize(k.into_deserializer()).map(Some)
            }
            None => Ok(None),
        }
    }

    fn next_value_seed<V>(&mut self, seed: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::DeserializeSeed<'de>,
    {
        use serde::de::Error;

        let v = self
            .next_value
            .take()
            .ok_or_else(|| Error::custom("missing map value"))?;
        seed.deserialize(LenientTomlValue(v))
    }
}

macro_rules! impl_lenient_int {
    ($method:ident, $visit:ident, $ty:ty) => {
        fn $method<V>(self, visitor: V) -> Result<V::Value, Self::Error>
        where
            V: serde::de::Visitor<'de>,
        {
            use serde::de::Error;

            match self.0 {
                toml::Value::String(s) => {
                    let parsed = s
                        .trim()
                        .parse::<$ty>()
                        .map_err(|e| Error::custom(format!("无法将 '{s}' 解析为整数: {e}")))?;
                    visitor.$visit(parsed)
                }
                other => other.$method(visitor),
            }
        }
    };
}

impl<'de> serde::Deserializer<'de> for LenientTomlValue {
    type Error = toml::de::Error;

    fn deserialize_any<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        match self.0 {
            toml::Value::Array(_) => self.deserialize_seq(visitor),
            toml::Value::Table(_) => self.deserialize_map(visitor),
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_bool<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        match self.0 {
            toml::Value::Boolean(b) => visitor.visit_bool(b),
            toml::Value::Integer(n) => visitor.visit_bool(n != 0),
            toml::Value::String(ref s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => visitor.visit_bool(true),
                "false" | "0" | "no" | "off" => visitor.visit_bool(false),
                _ => self.0.deserialize_bool(visitor),
            },
            other => other.deserialize_bool(visitor),
        }
    }

    impl_lenient_int!(deserialize_i8, visit_i8, i8);
    impl_lenient_int!(deserialize_i16, visit_i16, i16);
    impl_lenient_int!(deserialize_i32, visit_i32, i32);
    impl_lenient_int!(deserialize_i64, visit_i64, i64);
    impl_lenient_int!(deserialize_u8, visit_u8, u8);
    impl_lenient_int!(deserialize_u16, visit_u16, u16);
    impl_lenient_int!(deserialize_u32, visit_u32, u32);
    impl_lenient_int!(deserialize_u64, visit_u64, u64);

    fn deserialize_f32<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        use serde::de::Error;

        match self.0 {
            toml::Value::Integer(n) => visitor.visit_f32(n as f32),
            toml::Value::String(s) => {
                let parsed = s
                    .trim()
                    .parse::<f32>()
                    .map_err(|e| Error::custom(format!("无法将 '{s}' 解析为 f32: {e}")))?;
                visitor.visit_f32(parsed)
            }
            other => other.deserialize_f32(visitor),
        }
    }

    fn deserialize_f64<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        use serde::de::Error;

        match self.0 {
            toml::Value::Integer(n) => visitor.visit_f64(n as f64),
            toml::Value::String(s) => {
                let parsed = s
                    .trim()
                    .parse::<f64>()
                    .map_err(|e| Error::custom(format!("无法将 '{s}' 解析为 f64: {e}")))?;
                visitor.visit_f64(parsed)
            }
            other => other.deserialize_f64(visitor),
        }
    }

    fn deserialize_str<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.deserialize_string(visitor)
    }

    fn deserialize_string<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        match self.0 {
            toml::Value::String(s) => visitor.visit_string(s),
            toml::Value::Integer(n) => visitor.visit_string(n.to_string()),
            toml::Value::Float(f) => visitor.visit_string(f.to_string()),
            toml::Value::Boolean(b) => visitor.visit_string(b.to_string()),
            toml::Value::Datetime(dt) => visitor.visit_string(dt.to_string()),
            other => other.deserialize_string(visitor),
        }
    }

    fn deserialize_option<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        match self.0 {
            toml::Value::Array(arr) => visitor.visit_seq(LenientTomlSeq(arr.into_iter())),
            other @ (toml::Value::String(_)
            | toml::Value::Integer(_)
            | toml::Value::Float(_)
            | toml::Value::Boolean(_)
            | toml::Value::Datetime(_)) => {
                visitor.visit_seq(LenientTomlSeq(vec![other].into_iter()))
            }
            other => other.deserialize_seq(visitor),
        }
    }

    fn deserialize_tuple<V>(self, _len: usize, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        match self.0 {
            toml::Value::Table(table) => visitor.visit_map(LenientTomlMap {
                iter: table.into_iter(),
                next_value: None,
            }),
            other => other.deserialize_map(visitor),
        }
    }

    fn deserialize_struct<V>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.deserialize_map(visitor)
    }

    fn deserialize_char<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.0.deserialize_char(visitor)
    }

    fn deserialize_bytes<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.0.deserialize_bytes(visitor)
    }

    fn deserialize_byte_buf<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.0.deserialize_byte_buf(visitor)
    }

    fn deserialize_unit<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.0.deserialize_unit(visitor)
    }

    fn deserialize_unit_struct<V>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.0.deserialize_unit_struct(name, visitor)
    }

    fn deserialize_enum<V>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.0.deserialize_enum(name, variants, visitor)
    }

    fn deserialize_identifier<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.0.deserialize_identifier(visitor)
    }

    fn deserialize_ignored_any<V>(self, visitor: V) -> Result<V::Value, Self::Error>
    where
        V: serde::de::Visitor<'de>,
    {
        self.0.deserialize_ignored_any(visitor)
    }
}

pub(crate) fn load_toml_option<T: serde::de::DeserializeOwned>(stem: &str) -> anyhow::Result<T> {
    use anyhow::Context;

    let resolved = resolve_toml_path(stem);
    let text = std::fs::read_to_string(&resolved)
        .with_context(|| format!("读取配置文件失败: {}", resolved.display()))?;
    let value: toml::Value = toml::from_str(&text)
        .with_context(|| format!("解析 TOML 配置失败: {}", resolved.display()))?;
    T::deserialize(LenientTomlValue(value))
        .with_context(|| format!("反序列化配置失败: {}", resolved.display()))
}

/// 注入数据库配置。浏览器没有工作目录，wasm 启动入口必须先调用它。
pub fn set_db_option(option: DbOption) -> anyhow::Result<()> {
    DB_OPTION
        .set(option)
        .map_err(|_| anyhow::anyhow!("DbOption 已初始化，不能重复覆盖"))
}

///获得db option
#[inline]
pub fn get_db_option() -> &'static DbOption {
    DB_OPTION.get_or_init(|| load_toml_option(&get_config_file_name()).unwrap())
}

/// 读取数据库配置，并把读取失败返回给调用方。
pub fn try_get_db_option() -> anyhow::Result<&'static DbOption> {
    DB_OPTION.get_or_try_init(|| load_toml_option(&get_config_file_name()))
}

pub fn get_uda_info() -> &'static (DashMap<u32, String>, DashMap<String, u32>) {
    static INSTANCE: OnceCell<(DashMap<u32, String>, DashMap<String, u32>)> = OnceCell::new();
    INSTANCE.get_or_init(|| {
        let mut ukey_udna_map = DashMap::new();
        let mut udna_ukey_map = DashMap::new();
        let db_option = match load_toml_option::<DbOption>(&get_config_file_name()) {
            Ok(opt) => opt,
            Err(err) => {
                let is_not_found = err.chain().any(|cause| {
                    cause
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|io_err| io_err.kind() == std::io::ErrorKind::NotFound)
                });
                if !is_not_found {
                    log::warn!("get_uda_info 加载配置失败: {err:#}");
                }
                return (DashMap::new(), DashMap::new());
            }
        };
        for project in db_option.included_projects {
            let path = format!("{}_uda.bin", project);
            if let Ok(mut file) = std::fs::File::open(path) {
                let mut data = Vec::new();
                let _ = file.read_to_end(&mut data);
                let map = bincode::deserialize::<DashMap<u32, String>>(&data).unwrap_or_default();
                for (k, v) in map {
                    ukey_udna_map.entry(k).or_insert(v.to_string());
                    udna_ukey_map.entry(v).or_insert(k);
                }
            }
        }
        (ukey_udna_map, udna_ukey_map)
    })
}

pub async fn init_test_surreal() -> Result<DbOption, HandleError> {
    let db_option: DbOption =
        load_toml_option(&get_config_file_name()).map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to load DbOption config: {e:#}"),
        })?;

    // 创建配置
    let config = surrealdb::opt::Config::default().ast_payload(); // 启用AST格式

    // Connect to database
    SUL_DB
        .connect((db_option.get_version_db_conn_str(), config))
        .with_capacity(1000)
        .await
        .map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to connect to database: {}", e),
        })?;

    // Set namespace and database
    SUL_DB
        .use_ns(&db_option.surreal_ns)
        .use_db(&db_option.project_name)
        .await
        .map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to set namespace and database: {}", e),
        })?;

    // Sign in
    SUL_DB
        .signin(Root {
            username: &db_option.v_user,
            password: &db_option.v_password,
        })
        .await
        .map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to sign in: {}", e),
        })?;

    // Define common functions
    define_common_functions()
        .await
        .map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to define common functions: {}", e),
        })?;

    Ok(db_option)
}

pub async fn init_surreal() -> anyhow::Result<()> {
    init_surreal_with(try_get_db_option()?).await
}

pub async fn init_surreal_with(db_option: &DbOption) -> anyhow::Result<()> {
    // 创建配置
    let config = surrealdb::opt::Config::default().ast_payload(); // 启用AST格式
    SUL_DB
        .connect((db_option.get_version_db_conn_str(), config))
        .with_capacity(1000)
        .await?;
    SUL_DB
        .use_ns(&db_option.surreal_ns)
        .use_db(&db_option.project_name)
        .await?;
    SUL_DB
        .signin(Root {
            username: &db_option.v_user,
            password: &db_option.v_password,
        })
        .await?;
    // Define common functions
    define_common_functions()
        .await
        .map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to define common functions: {}", e),
        })?;
    define_owner_index().await?;
    define_pe_index().await?;
    Ok(())
}

/// 连接二号机组
pub async fn init_second_unit_surreal() -> anyhow::Result<()> {
    let db_option: SecondUnitDbOption = load_toml_option("SecondUnitDbOption")?;
    let config = surrealdb::opt::Config::default().ast_payload(); // 启用AST格式
    SECOND_SUL_DB
        .connect((db_option.get_version_db_conn_str(), config))
        .with_capacity(1000)
        .await?;
    SECOND_SUL_DB
        .use_ns(&db_option.surreal_ns)
        .use_db(&db_option.project_name)
        .await?;
    SECOND_SUL_DB
        .signin(Root {
            username: &db_option.v_user,
            password: &db_option.v_password,
        })
        .await?;
    Ok(())
}

/// 判断是否连接到二号机组
pub async fn b_connected_second_unit() -> anyhow::Result<()> {
    let db_option: SecondUnitDbOption = load_toml_option("SecondUnitDbOption")?;
    SECOND_SUL_DB
        .signin(Root {
            username: &db_option.v_user,
            password: &db_option.v_password,
        })
        .await?;
    Ok(())
}

/// 初始化测试数据库
pub async fn init_demo_test_surreal() -> Result<DbOption, HandleError> {
    let db_option: DbOption =
        load_toml_option(&get_config_file_name()).map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to load DbOption config: {e:#}"),
        })?;

    // 创建配置
    let config = surrealdb::opt::Config::default().ast_payload(); // 启用AST格式

    // Connect to database
    SUL_DB
        .connect((db_option.get_version_db_conn_str(), config))
        .with_capacity(1000)
        .await
        .map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to connect to database: {}", e),
        })?;

    // Set namespace and database
    SUL_DB
        .use_ns(&db_option.surreal_ns)
        .use_db(&db_option.project_name)
        .await
        .map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to set namespace and database: {}", e),
        })?;

    // Sign in
    SUL_DB
        .signin(Root {
            username: &db_option.v_user,
            password: &db_option.v_password,
        })
        .await
        .map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to sign in: {}", e),
        })?;

    // Define common functions
    define_common_functions()
        .await
        .map_err(|e| HandleError::SurrealError {
            msg: format!("Failed to define common functions: {}", e),
        })?;

    Ok(db_option)
}

#[cfg(test)]
mod toml_option_tests {
    use super::*;
    use crate::options::SecondUnitDbOption;
    use serde::Deserialize;

    #[test]
    fn test_load_plant_ui_db_option() {
        let env_file = std::env::var("DB_OPTION_FILE").ok();
        let stem = env_file.as_deref().unwrap_or("DbOption");
        let opt = load_toml_option::<DbOption>(stem)
            .unwrap_or_else(|e| panic!("加载配置 {stem} 失败: {e:#}"));
        if env_file.is_none() {
            assert_eq!(opt.project_code, "1516");
            assert_eq!(opt.surreal_ns, "1516");
            assert_eq!(opt.v_port, 8009);
            assert_eq!(opt.room_key_word.as_deref(), Some(&["-RM".to_string()][..]));

            let ui_opt = load_toml_option::<DbOption>("../../DbOption")
                .expect("加载 plant-ui/DbOption.toml 失败");
            assert_eq!(ui_opt.project_code, "1516");
            assert_eq!(ui_opt.surreal_ns, "1516");
            assert_eq!(ui_opt.v_port, 8009);
            assert_eq!(ui_opt.room_key_word.as_deref(), Some(&["-R-".to_string()][..]));
        }
    }

    #[test]
    fn test_direct_toml_from_str_second_unit_and_room_keyword() {
        let second_unit_toml = r#"
            project_name = "AvevaMarineSample"
            project_code = 1517
            v_ip = "127.0.0.1"
            v_user = "root"
            v_password = "root"
            v_port = "1517"
            surreal_ns = 1517
        "#;
        let su_direct: SecondUnitDbOption = toml::from_str(second_unit_toml).unwrap();
        assert_eq!(su_direct.project_code, "1517");
        assert_eq!(su_direct.surreal_ns, "1517");
        assert_eq!(su_direct.v_port, 1517);

        let val: toml::Value = toml::from_str(second_unit_toml).unwrap();
        let su_lenient = SecondUnitDbOption::deserialize(LenientTomlValue(val)).unwrap();
        assert_eq!(su_lenient.project_code, "1517");
        assert_eq!(su_lenient.surreal_ns, "1517");
        assert_eq!(su_lenient.v_port, 1517);
    }

    #[test]
    fn test_resolve_toml_path_and_error_context() {
        let missing = resolve_toml_path("db_options/missing.toml");
        assert_eq!(missing, std::path::PathBuf::from("db_options/missing.toml"));

        let err = load_toml_option::<DbOption>("db_options/missing.toml").unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("db_options/missing.toml"), "unexpected err: {msg}");
        assert!(!msg.contains(".toml.toml"), "duplicate suffix in err: {msg}");
    }
}
