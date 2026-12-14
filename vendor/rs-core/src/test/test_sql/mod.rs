use sea_orm::DatabaseConnection;
use crate::options::DbOption;

pub mod test_table;
pub mod test_query_log;
pub mod test_insert;


pub async fn get_version_conn() -> DatabaseConnection{
    let db_option: DbOption = crate::load_toml_option(&crate::get_config_file_name()).unwrap();
    let conn_str = db_option.get_mysql_project_db_conn_str();
    let db = sea_orm::Database::connect(&conn_str).await.unwrap();
    db
}