pub mod datacenter_query;
pub mod geom;
pub mod graph;
pub mod index;
pub mod mdb;
pub mod query;

// 新的重构模块
// pub mod query_builder;
// pub mod error_handler;
// pub mod cache_manager;
// pub mod queries;

pub mod cate;
pub mod resolve;
pub mod spatial;
mod table_const;
pub mod uda;

pub mod pbs;

pub mod inst;

pub mod point;

pub mod function;

pub mod version;

pub mod e3d_db;
pub mod topology;

pub mod operation;

pub use cate::*;
pub use e3d_db::*;
pub use geom::*;
pub use graph::*;
pub use index::*;
pub use inst::*;
pub use mdb::*;
pub use pbs::*;
pub use point::*;
pub use query::*;
pub use resolve::*;
pub use spatial::*;
pub use topology::*;
pub use uda::*;

use once_cell::sync::Lazy;
use surrealdb::Surreal;
use surrealdb::engine::any::Any;
use surrealdb::opt::auth::Root;
use surrealdb::types::ToSql;

pub type SurlValue = surrealdb::types::Value;
pub type SurlStrand = String;

/// Extract raw string key from a `RecordIdKey` without outer escaping where possible.
#[inline]
pub fn record_id_key_to_raw(key: &surrealdb::types::RecordIdKey) -> String {
    match key {
        surrealdb::types::RecordIdKey::String(s) => s.clone(),
        surrealdb::types::RecordIdKey::Number(n) => n.to_string(),
        other => other.to_sql(),
    }
}

/// Format a `RecordId` as valid SurrealQL literal.
#[inline]
pub fn record_id_to_sql(id: &surrealdb::types::RecordId) -> String {
    id.to_sql()
}

/// Detect error returned when querying a table that has not been defined/created yet.
#[inline]
pub fn is_missing_table_error(err: &(impl std::fmt::Display + ?Sized)) -> bool {
    let msg = err.to_string();
    msg.contains("The table '") && msg.contains("does not exist")
}

/// Implement `SurrealValue` for types whose `serde` representation already matches DB values.
#[macro_export]
macro_rules! impl_surreal_value_via_serde {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl surrealdb::types::SurrealValue for $ty {
                fn kind_of() -> surrealdb::types::Kind {
                    surrealdb::types::Kind::Any
                }

                fn into_value(self) -> surrealdb::types::Value {
                    surrealdb::types::SerdeWrapper(self).into_value()
                }

                fn from_value(value: surrealdb::types::Value) -> surrealdb::Result<Self> {
                    surrealdb::types::SerdeWrapper::<Self>::from_value(value).map(|w| w.0)
                }
            }
        )+
    };
}

/// Extension trait for extracting serde-compatible values from `IndexedResults`.
pub trait IndexedResultsSerdeExt {
    fn take_serde<T: serde::de::DeserializeOwned>(
        &mut self,
        index: impl surrealdb::opt::QueryResult<surrealdb::types::Value>,
    ) -> surrealdb::Result<T>;
}

impl IndexedResultsSerdeExt for surrealdb::IndexedResults {
    #[inline]
    fn take_serde<T: serde::de::DeserializeOwned>(
        &mut self,
        index: impl surrealdb::opt::QueryResult<surrealdb::types::Value>,
    ) -> surrealdb::Result<T> {
        let value = self.take::<surrealdb::types::Value>(index)?;
        T::deserialize(value)
    }
}
pub static SUL_DB: Lazy<Surreal<Any>> = Lazy::new(Surreal::init);
pub static SECOND_SUL_DB: Lazy<Surreal<Any>> = Lazy::new(Surreal::init);
pub static KV_DB: Lazy<Surreal<Any>> = Lazy::new(Surreal::init);

///连接surreal
pub async fn connect_surdb(
    conn_str: &str,
    ns: &str,
    db: &str,
    username: &str,
    password: &str,
) -> Result<(), surrealdb::Error> {
    // 创建配置
    let config = surrealdb::opt::Config::default()
        .ast_payload()  // 启用AST格式
        ; // 设置容量
    SUL_DB
        .connect((conn_str, config))
        .with_capacity(1000)
        .await?;
    SUL_DB.use_ns(ns).use_db(db).await?;
    SUL_DB.signin(Root {
        username: username.to_string(),
        password: password.to_string(),
    }).await?;
    Ok(())
}

pub async fn connect_kvdb(
    conn_str: &str,
    ns: &str,
    db: &str,
    username: &str,
    password: &str,
) -> Result<(), surrealdb::Error> {
    SUL_DB.connect(conn_str).with_capacity(1000).await?;
    SUL_DB.use_ns(ns).use_db(db).await?;
    SUL_DB.signin(Root {
        username: username.to_string(),
        password: password.to_string(),
    }).await?;
    Ok(())
}

pub fn convert_to_sql_str_array(nouns: &[&str]) -> String {
    let nouns_str = nouns
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(",");
    nouns_str
}
