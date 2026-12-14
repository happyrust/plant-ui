use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct DataCenterOptions {
    // 电气支吊架型钢类型
    pub dq_support_sctn_types: Vec<String>,
}
