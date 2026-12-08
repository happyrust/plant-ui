//元件库相关的查询方法
use crate::consts::MAX_INSERT_LENGTH;
use crate::parsed_data::CateAxisParam;
use crate::pdms_types::{CataHashRefnoKV, EleTreeNode, PdmsElement};
use crate::pe::SPdmsElement;
use crate::ssc_setting::PbsElement;
use crate::table::ToTable;
use crate::tool::db_tool::{db1_dehash, db1_hash};
use crate::tool::math_tool::*;
use crate::{NamedAttrMap, RefU64};
use crate::{SUL_DB, SurlValue};
use crate::{graph::QUERY_DEEP_CHILDREN_REFNOS, types::*};
use cached::Cached;
use cached::proc_macro::cached;
use dashmap::DashMap;
use indexmap::IndexMap;
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use serde_with::DisplayFromStr;
use serde_with::serde_as;
use std::collections::{BTreeMap, HashMap};
use surrealdb::Surreal;
use surrealdb::engine::any::Any;

fn is_noun_table_name(name: &str) -> bool {
    !matches!(name, "ATT_UDA" | "UDA")
        && !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

async fn noun_tables_from_db_on(db: &Surreal<Any>) -> anyhow::Result<Vec<String>> {
    let mut response = db.query("INFO FOR DB;").await?.check()?;
    let info: Option<serde_json::Value> = response.take(0)?;
    let mut tables: Vec<String> = info
        .as_ref()
        .and_then(|value| value.get("tables"))
        .and_then(|value| value.as_object())
        .map(|map| {
            map.keys()
                .filter(|name| is_noun_table_name(name))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    tables.sort_unstable();
    tables.dedup();
    Ok(tables)
}

/// 创建所有的元件库的 relate 关系
pub async fn build_cate_relate(replace_exist: bool) -> anyhow::Result<()> {
    build_cate_relate_on(&SUL_DB, replace_exist).await
}

pub async fn build_cate_relate_on(
    db: &Surreal<Any>,
    replace_exist: bool,
) -> anyhow::Result<()> {
    let all_cate_types = noun_tables_from_db_on(db)
        .await?
        .into_iter()
        .map(|table| format!("'{table}'"))
        .join(",");
    let mut sql = if replace_exist {
        "delete cate_relate;".to_string()
    } else {
        "".to_string()
    };
    sql.push_str(&format!(
        r#"
        let $a = select id from only cate_relate limit 1;
        if $a == none {{
            for $table in [{}] {{
                for $e in (select REFNO, SPRE from type::table($table) where SPRE != NONE and REFNO != NONE) {{
                    let $id = type::thing("cate_relate", record::id($e.REFNO));
                    relate ($e.REFNO)->$id->($e.SPRE);
                }}
            }};

            for $e in (select REFNO, CATR from type::table("SPCO") where CATR != NONE and REFNO != NONE) {{
                let $id = type::thing("cate_relate", record::id($e.REFNO));
                relate ($e.REFNO)->$id->($e.CATR);
            }}
        }}
    "#,
        all_cate_types
    ));
    db.query(sql).await?.check()?;
    Ok(())
}

pub async fn query_ele_refnos_by_spres(spres: &[RefU64]) -> anyhow::Result<Vec<RefU64>> {
    if spres.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        r#"
        array::flatten(select value <-cate_relate.in from  [{}])
        "#,
        spres.into_iter().map(|x| x.to_pe_key()).join(",")
    );
    let mut response = SUL_DB.query(sql).await?;
    let refnos: Vec<RefU64> = response.take(0).unwrap();
    Ok(refnos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use surrealdb::engine::any::connect;

    #[tokio::test]
    async fn build_cate_relate_skips_uda_and_links_spre_and_catr() {
        let db = connect("mem://").await.unwrap();
        db.use_ns("test").use_db("cate").await.unwrap();
        db.query(
            "CREATE UDA:1 CONTENT { UKEY: 1, UDNA: 'U1' }; \
             CREATE ATT_UDA:1 CONTENT { UKEY: 2, UDNA: 'U2' }; \
             CREATE BOX:⟨100_0⟩ CONTENT { REFNO: pe:⟨100_0⟩, XLEN: 10 }; \
             CREATE VALV:⟨100_1⟩ CONTENT { REFNO: pe:⟨100_1⟩, SPRE: pe:⟨200_1⟩ }; \
             CREATE SPCO:⟨200_1⟩ CONTENT { REFNO: pe:⟨200_1⟩, CATR: pe:⟨300_1⟩ };",
        )
        .await
        .unwrap()
        .check()
        .unwrap();

        build_cate_relate_on(&db, true).await.unwrap();

        let mut resp = db
            .query("SELECT <string> in AS in_id, <string> out AS out_id FROM cate_relate ORDER BY in_id ASC;")
            .await
            .unwrap()
            .check()
            .unwrap();
        let rows: Vec<serde_json::Value> = resp.take(0).unwrap();
        assert_eq!(rows.len(), 2, "expected 2 cate_relate edges, got {rows:?}");
        assert_eq!(rows[0]["in_id"], serde_json::json!("pe:100_1"));
        assert_eq!(rows[0]["out_id"], serde_json::json!("pe:200_1"));
        assert_eq!(rows[1]["in_id"], serde_json::json!("pe:200_1"));
        assert_eq!(rows[1]["out_id"], serde_json::json!("pe:300_1"));
    }
}
