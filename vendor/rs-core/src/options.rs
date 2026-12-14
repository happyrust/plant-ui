use std::path::{Path, PathBuf};

use crate::{RefU64, RefnoEnum};
use serde::{Deserialize, Serialize};

fn de_string_or_scalar<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct ScalarOrStringVisitor;

    impl<'de> serde::de::Visitor<'de> for ScalarOrStringVisitor {
        type Value = String;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a string or scalar value")
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok(v.to_string())
        }

        fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
            Ok(v)
        }

        fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
            Ok(v.to_string())
        }

        fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
            Ok(v.to_string())
        }

        fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Self::Value, E> {
            Ok(v.to_string())
        }

        fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
            Ok(v.to_string())
        }
    }

    deserializer.deserialize_any(ScalarOrStringVisitor)
}

fn de_u16_or_string<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct U16OrStringVisitor;

    impl<'de> serde::de::Visitor<'de> for U16OrStringVisitor {
        type Value = u16;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a u16 integer or numeric string")
        }

        fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
            u16::try_from(v).map_err(|_| E::custom(format!("u16 数值越界: {v}")))
        }

        fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
            u16::try_from(v).map_err(|_| E::custom(format!("u16 数值越界: {v}")))
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            v.trim()
                .parse::<u16>()
                .map_err(|e| E::custom(format!("无法将 '{v}' 解析为 u16: {e}")))
        }
    }

    deserializer.deserialize_any(U16OrStringVisitor)
}

fn de_opt_string_or_vec<'de, D>(deserializer: D) -> Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct OptStringOrVecVisitor;

    impl<'de> serde::de::Visitor<'de> for OptStringOrVecVisitor {
        type Value = Option<Vec<String>>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an optional string or sequence of strings")
        }

        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok(Some(vec![v.to_string()]))
        }

        fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
            Ok(Some(vec![v]))
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
            while let Some(item) = seq.next_element::<String>()? {
                items.push(item);
            }
            Ok(Some(items))
        }
    }

    deserializer.deserialize_any(OptStringOrVecVisitor)
}

fn version_db_conn_str(host: &str, port: u16) -> String {
    let host = host.trim_end_matches('/');
    if host.starts_with("ws://") || host.starts_with("wss://") {
        format!("{host}:{port}")
    } else {
        format!("ws://{host}:{port}")
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct DbOption {
    /// 是否启用日志
    pub enable_log: bool,
    /// 是否全量同步
    pub total_sync: bool,
    /// 是否启用索引
    pub enable_index: Option<bool>,
    /// 是否同步图数据库
    pub sync_graph_db: Option<bool>,
    /// 是否同步TiDB
    pub sync_tidb: Option<bool>,
    /// 是否同步版本化数据,默认为true
    pub sync_versioned: Option<bool>,
    /// 是否同步实时数据
    pub sync_live: Option<bool>,
    /// 是否同步历史数据
    pub sync_history: Option<bool>,
    /// 是否增量同步
    pub incr_sync: bool,
    /// 是否只同步系统数据
    pub sync_only_sys: Option<bool>,
    // #[clap(long)]
    // pub replace_insert: Option<bool>,
    /// 同步的chunk size
    pub sync_chunk_size: Option<u32>,

    /// 是否使用tidb
    pub use_tidb: Option<bool>,

    /// 版本库的ip
    pub v_ip: String,
    /// 版本库的用户
    pub v_user: String,
    /// 版本库的密码
    pub v_password: String,
    /// 版本库的端口
    #[serde(deserialize_with = "de_u16_or_string")]
    pub v_port: u16,
    // #[clap(long)]
    // pub kv_ip: String,
    // #[clap(long)]
    // pub kv_port: String,
    /// mqtt的host
    pub mqtt_host: String,
    /// mqtt的端口
    #[serde(deserialize_with = "de_u16_or_string")]
    pub mqtt_port: u16,
    /// 需要同步的location
    pub location: String,
    /// 需要同步的location的db
    pub location_dbs: Option<Vec<u32>>,

    pub remote_file_server_hosts: Vec<String>,

    pub file_server_host: String,

    pub replace_dbs: bool,
    pub replace_types: Option<Vec<String>>,
    pub gen_model: bool,
    pub build_cate_relate: Option<bool>,
    pub mesh_tol_ratio: Option<f32>,
    pub apply_boolean_operation: bool,
    pub save_model_mesh_to_graph_db: bool,
    pub gen_spatial_tree: bool,
    pub load_spatial_tree: bool,
    pub project_path: String,
    pub included_projects: Vec<String>,
    //覆盖project的目录名
    pub project_dirs: Option<Vec<String>>,
    /// 包含的数据库文件列表
    pub included_db_files: Option<Vec<String>>,
    /// MDB数据库名称
    pub mdb_name: String,
    /// 模块名称
    pub module: String,
    /// 项目名称
    pub project_name: String,
    /// 项目代码
    #[serde(deserialize_with = "de_string_or_scalar")]
    pub project_code: String,
    /// SurrealDB命名空间
    #[serde(deserialize_with = "de_string_or_scalar")]
    pub surreal_ns: String,
    /// 手动指定的数据库编号列表
    pub manual_db_nums: Option<Vec<u32>>,
    /// 需要排除的数据库编号列表
    pub exclude_db_nums: Option<Vec<u32>>,
    /// 是否重置MDB项目
    pub reset_mdb_project: Option<bool>,

    /// 是否打印世界坐标系变换矩阵
    pub debug_print_world_transform: bool,
    /// 调试用的根节点引用号列表
    pub debug_root_refnos: Option<Vec<String>>,
    /// 是否生成历史模型
    pub gen_history_model: Option<bool>,
    /// 测试用的引用号
    pub test_refno: Option<String>,
    /// 使用特定引用号生成模型
    pub gen_using_spref_refnos: Option<Vec<String>>,
    /// 手动同步的引用号列表
    pub manual_sync_refnos: Option<Vec<String>>,
    /// 房间根节点引用号列表
    pub room_root_refnos: Option<Vec<String>>,
    /// 调试用的引用号类型列表
    pub debug_refno_types: Vec<String>,
    /// 是否替换网格
    pub replace_mesh: Option<bool>,
    /// 是否生成网格
    pub gen_mesh: bool,
    /// 是否生成材质
    pub gen_material: Option<bool>,
    /// 是否保存到数据库
    pub save_db: Option<bool>,
    /// 是否需要同步基础引用号
    pub need_sync_refno_basic: bool,
    /// 是否仅更新数据库信息
    pub only_update_dbinfo: bool,
    /// 数据库IP地址
    pub ip: String,
    /// 数据库用户名
    pub user: String,
    /// 数据库密码
    pub password: String,
    /// 数据库端口号
    #[serde(deserialize_with = "de_string_or_scalar")]
    pub port: String,
    /// SQL线程数量
    pub sql_threads_number: u32,
    /// 是否重建SSC树
    pub rebuild_ssc_tree: bool,
    /// 批量插入SQL语句的数量
    pub batch_insert_sql_cnt: u32,
    /// PE块大小
    pub pe_chunk: u32,
    /// 属性块大小
    pub att_chunk: u32,
    /// 生成模型的批处理大小
    pub gen_model_batch_size: usize,
    /// ArangoDB数据库URL地址
    pub arangodb_url: String,
    /// 服务器发布IP地址
    pub server_release_ip: String,
    /// ArangoDB数据库用户名
    pub arangodb_user: String,
    /// ArangoDB数据库密码
    pub arangodb_password: String,
    /// ArangoDB数据库名称
    pub arangodb_database: String,
    /// 房间内的引用号列表
    pub withing_room_refnos: Option<String>,
    /// 建筑数据库编号列表
    pub arch_db_nums: Option<Vec<i32>>,
    /// 是否将空间树保存到数据库
    pub save_spatial_tree_to_db: bool,
    /// 是否启用多线程
    pub multi_threads: bool,
    /// 是否仅同步系统
    pub only_sync_sys: bool,
    /// 平台URL地址
    pub plat_url: String,
    /// 普华数据库IP地址
    pub puhua_database_ip: String,
    /// 普华数据库用户名
    pub puhua_database_user: String,
    /// 普华数据库密码
    pub puhua_database_password: String,

    #[serde(default, alias = "room_keyword", deserialize_with = "de_opt_string_or_vec")]
    pub room_key_word: Option<Vec<String>>,

    pub meshes_path: Option<String>,
    // pub geom_live: Option<bool>,
}

impl DbOption {
    // #[inline]
    // pub fn is_geom_live(&self) -> bool {
    //     self.geom_live.unwrap_or(false)
    // }

    pub fn get_test_refno(&self) -> Option<RefnoEnum> {
        self.test_refno.as_ref().map(|x| x.as_str().into())
    }

    pub fn build_cate_relate(&self) -> bool {
        self.build_cate_relate.unwrap_or(false)
    }

    #[inline]
    pub fn is_replace_mesh(&self) -> bool {
        self.replace_mesh.unwrap_or(false)
    }

    #[inline]
    pub fn is_gen_mesh_or_model(&self) -> bool {
        self.gen_mesh || self.gen_model
    }

    #[inline]
    pub fn is_sync_history(&self) -> bool {
        self.sync_history.unwrap_or(false)
    }

    #[inline]
    pub fn mdb_name(&self) -> String {
        if self.mdb_name.starts_with("/") {
            self.mdb_name.clone()
        } else {
            format!("/{}", self.mdb_name)
        }
    }

    #[inline]
    pub fn get_room_key_word(&self) -> Vec<String> {
        self.room_key_word
            .clone()
            .unwrap_or(vec!["-RM".to_string()])
    }

    #[inline]
    pub fn get_project_path(&self, project: &str) -> Option<PathBuf> {
        let mut data_dir = Path::new(&self.project_path);
        if self.project_dirs.is_none() {
            Some(data_dir.join(project))
        } else {
            let index = self.included_projects.iter().position(|x| x == project)?;
            Some(data_dir.join(&self.project_dirs.as_ref().unwrap()[index]))
        }
    }

    pub fn get_meshes_path(&self) -> PathBuf {
        let pathbuf = self
            .meshes_path
            .as_ref()
            .map(|x| Path::new(x).to_path_buf())
            .unwrap_or("assets/meshes".into());
        if !pathbuf.exists() {
            std::fs::create_dir_all(&pathbuf).unwrap();
        }
        pathbuf
    }

    #[inline]
    pub fn get_project_dir_names(&self) -> &Vec<String> {
        self.project_dirs
            .as_ref()
            .unwrap_or(&self.included_projects)
    }

    #[inline]
    pub fn is_save_db(&self) -> bool {
        self.save_db.unwrap_or(true)
    }

    #[inline]
    pub fn is_gen_history_model(&self) -> bool {
        self.gen_history_model.unwrap_or(false)
    }

    #[inline]
    pub async fn get_all_debug_refnos(&self) -> Vec<RefnoEnum> {
        let mut refnos = self
            .debug_root_refnos
            .as_ref()
            .map(|x| x.iter().map(|x| x.as_str().into()).collect::<Vec<_>>())
            .unwrap_or_default();
        if self.is_gen_history_model() {
            let mut h_refnos = vec![];
            for r in refnos.clone() {
                h_refnos.extend(crate::query_history_pes(r).await.unwrap_or_default());
            }
            refnos.extend(h_refnos);
        }
        //还要补充使用了gen_using_spref_refnos的模型
        let mut debug_spref_refnos = self
            .gen_using_spref_refnos
            .as_ref()
            .map(|x| x.iter().map(|x| x.as_str().into()).collect::<Vec<_>>())
            .unwrap_or_default();
        let using_debug_spref_ele_refnos = if !debug_spref_refnos.is_empty() {
            let refnos = crate::query_ele_refnos_by_spres(&debug_spref_refnos)
                .await
                .unwrap();
            refnos
        } else {
            vec![]
        };
        refnos.extend(
            using_debug_spref_ele_refnos
                .into_iter()
                .map(|x| RefnoEnum::Refno(x)),
        );

        refnos
    }

    #[inline]
    pub fn get_manual_sync_refnos(&self) -> Vec<RefU64> {
        self.manual_sync_refnos
            .as_ref()
            .map(|x| x.iter().map(|x| x.as_str().into()).collect::<Vec<_>>())
            .unwrap_or_default()
    }

    #[inline]
    pub fn get_version_db_conn_str(&self) -> String {
        version_db_conn_str(&self.v_ip, self.v_port)
    }

    // #[inline]
    // pub fn get_kv_db_conn_str(&self) -> String {
    //     let ip = self.kv_ip.as_str();
    //     let port = self.kv_port.as_str();
    //     format!("ws://{ip}:{port}")
    // }

    #[inline]
    pub fn get_mysql_conn_str(&self) -> String {
        let user = self.user.as_str();
        let pwd = urlencoding::encode(self.password.as_str());
        let ip = self.ip.as_str();
        let port = self.port.as_str();
        format!("mysql://{user}:{pwd}@{ip}:{port}")
    }

    #[inline]
    pub fn get_mysql_project_db_conn_str(&self) -> String {
        let user = self.user.as_str();
        let pwd = urlencoding::encode(self.password.as_str());
        let ip = self.ip.as_str();
        let port = self.port.as_str();
        format!("mysql://{user}:{pwd}@{ip}:{port}/{}", &self.project_name)
    }

    // #[inline]
    // pub fn get_mysql_db_conn_str(&self, db: &str) -> String {
    //     let user = self.user.as_str();
    //     let pwd = urlencoding::encode(self.password.as_str());
    //     let ip = self.ip.as_str();
    //     let port = self.port.as_str();
    //     format!("mysql://{user}:{pwd}@{ip}:{port}/{}", db)
    // }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SecondUnitDbOption {
    // 项目名称
    pub project_name: String,
    /// 项目代码
    #[serde(deserialize_with = "de_string_or_scalar")]
    pub project_code: String,
    /// SurrealDB命名空间
    #[serde(deserialize_with = "de_string_or_scalar")]
    pub surreal_ns: String,
    /// 二号机组的ip
    pub v_ip: String,
    /// 二号机组的用户
    pub v_user: String,
    /// 二号机组的密码
    pub v_password: String,
    /// 二号机组的端口
    #[serde(deserialize_with = "de_u16_or_string")]
    pub v_port: u16,
}

impl SecondUnitDbOption {
    #[inline]
    pub fn get_version_db_conn_str(&self) -> String {
        version_db_conn_str(&self.v_ip, self.v_port)
    }
}

#[cfg(test)]
mod tests {
    use super::version_db_conn_str;

    #[test]
    fn version_db_connection_keeps_secure_websocket_scheme() {
        assert_eq!(
            version_db_conn_str("wss://db.example.test/", 443),
            "wss://db.example.test:443"
        );
        assert_eq!(
            version_db_conn_str("127.0.0.1", 8000),
            "ws://127.0.0.1:8000"
        );
    }
}
