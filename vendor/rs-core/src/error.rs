use log::error;
use std::collections::HashMap;
use thiserror::Error;

#[derive(Debug, Error, Clone)]
pub enum HandleError {
    #[error("Query Error SQL: {sql} ;\n  Error Message: {msg} ;\n  at {position}")]
    QueryErr {
        sql: String,
        msg: String,
        position: String,
    },
    #[error("Failed to connection {connection_name} ;\n connection_url is {connection_url}")]
    ConnectionErr {
        connection_name: String,
        connection_url: String,
    },
    #[error(
        "Failed to deserialize {struct_name} ;\n Error Message: {msg} ;\n SQL:{sql};  at {position}"
    )]
    DeserializeErr {
        struct_name: String,
        msg: String,
        sql: String,
        position: String,
    },
    // 查询为空异常
    #[error("Query Null: {sql} , at {position}")]
    QueryNullErr { sql: String, position: String },
    #[error("Failed to save: {sql} , at {position}")]
    SaveDatabaseErr { sql: String, position: String },
    #[error("Surreal Database Error: {msg}")]
    SurrealError { msg: String },
    #[error("Invalid Error: {msg} \n , at {position}")]
    InvalidErr { msg: String, position: String },
}

impl HandleError {
    pub fn init_log(self) {
        error!("{}", format!("{:?}", self));
    }
}

/// 将query error注册到日志中
pub fn init_query_error<E: ToString>(sql: &str, error_msg: E, position: &str) {
    HandleError::QueryErr {
        sql: sql.to_string(),
        msg: error_msg.to_string(),
        position: position.to_string(),
    }
    .init_log();
}

/// 将 deserialize error注册到日志中
pub fn init_deserialize_error<E: ToString>(
    struct_name: &str,
    error_msg: E,
    sql: &str,
    position: &str,
) {
    HandleError::DeserializeErr {
        struct_name: struct_name.to_string(),
        msg: error_msg.to_string(),
        sql: sql.to_string(),
        position: position.to_string(),
    }
    .init_log();
}

/// 将查询为空注册到日志中
pub fn init_query_null_error(sql: &str, position: &str) {
    HandleError::QueryNullErr {
        sql: sql.to_string(),
        position: position.to_string(),
    }
    .init_log()
}

/// 将保存到数据库中错误注册到日志中
pub fn init_save_database_error(sql: &str, position: &str) {
    HandleError::SaveDatabaseErr {
        sql: sql.to_string(),
        position: position.to_string(),
    }
    .init_log()
}

fn create_error() -> Result<(), HandleError> {
    let e = HandleError::QueryErr {
        sql: "hello".to_string(),
        msg: "test".to_string(),
        position: std::panic::Location::caller().to_string(),
    };
    e.clone().init_log();
    Err(e)
}

#[test]
fn test_err() -> anyhow::Result<()> {
    let json = "[]";
    let r = serde_json::from_str::<Vec<HashMap<String, String>>>(json)?;
    assert!(r.is_empty());
    Ok(())
}
