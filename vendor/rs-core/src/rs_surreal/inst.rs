use crate::aios_db_mgr::aios_mgr::AiosDBMgr;
use crate::basic::aabb::ParryAabb;
use crate::pdms_types::PdmsGenericType;
use crate::{RefU64, RefnoEnum, SUL_DB, get_inst_relate_keys};
use bevy_transform::components::Transform;
use chrono::{DateTime, Local, NaiveDateTime};
use glam::{DVec3, Vec3};
use parry3d::bounding_volume::Aabb;
use serde_derive::{Deserialize, Serialize};
use serde_with::serde_as;

#[serde_as]
#[derive(Serialize, Deserialize, Debug)]
pub struct TubiInstQuery {
    #[serde(alias = "id")]
    pub refno: RefnoEnum,
    pub old_refno: Option<RefnoEnum>,
    pub generic: Option<String>,
    pub world_aabb: Aabb,
    pub world_trans: Transform,
    pub geo_hash: String,
    /// 该段在 E3D 中不是一根实体管，应按诊断线型显示：生成侧判定为不可成管（方向不共线、
    /// 口径未知），或任一实际端点已经删除。缺字段的历史行按可成管处理。
    #[serde(default)]
    pub invalid: bool,
    pub date: Option<surrealdb::types::Datetime>,
}

pub async fn query_tubi_insts_by_brans(
    bran_refnos: &[RefnoEnum],
) -> anyhow::Result<Vec<TubiInstQuery>> {
    let pes: String = bran_refnos
        .iter()
        .map(|x| x.to_pe_key())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        r#"
             select
                in.id as refno,
                in.old_pe as old_refno,
                in.owner.noun as generic, aabb.d as world_aabb, world_trans.d as world_trans,
                record::id(out) as geo_hash,
                (invalid = true or leave.deleted = true or arrive.deleted = true) as invalid,
                fn::ses_date(in.id) as date
             from  array::flatten([{}]->tubi_relate) where leave.id != none and aabb.d != none
             "#,
        pes
    );
    // println!("Query tubi insts: {}", &sql);
    let mut response = SUL_DB.query(&sql).await?;
    // dbg!(&response);

    let r = response.take::<Vec<TubiInstQuery>>(0)?;
    Ok(r)
}

pub async fn query_tubi_insts_by_flow(refnos: &[RefnoEnum]) -> anyhow::Result<Vec<TubiInstQuery>> {
    let pes: String = refnos
        .iter()
        .map(|x| x.to_pe_key())
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        r#"
        array::group(array::complement(select value
        (select in.id as refno, in.owner.noun as generic, aabb.d as world_aabb, world_trans.d as world_trans, record::id(out) as geo_hash,
            (invalid = true or leave.deleted = true or arrive.deleted = true) as invalid,
            fn::ses_date(in.id) as date
            from tubi_relate where leave=$parent.id or arrive=$parent.id)
                from [{}] where in.id != none and  owner.noun in ['BRAN', 'HANG'], [none]))
             "#,
        pes
    );
    // println!("Sql query_tubi_insts_by_flow: {}", &sql);
    let mut response = SUL_DB.query(sql).await?;

    let r = response.take::<Vec<TubiInstQuery>>(0)?;
    Ok(r)
}

#[serde_as]
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct ModelHashInst {
    pub geo_hash: String,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub is_tubi: bool,
    /// 这一段在 E3D 里画不出实体管（方向拐死、口径未知或端点已删除），三维视口画虚线中心线。
    #[serde(default)]
    pub is_invalid_tubi: bool,
}

#[derive(Debug)]
pub struct ModelInstData {
    pub owner: RefnoEnum,
    pub old_refno: Option<RefnoEnum>,
    pub has_neg: bool,
    pub insts: Vec<ModelHashInst>,
    pub generic: PdmsGenericType,
    pub world_trans: Transform,
    pub world_aabb: ParryAabb,
    pub ptset: Vec<Vec3>,
    pub is_bran_tubi: bool,
    pub date: NaiveDateTime,
}

///
/// 几何实例查询结构体
#[derive(Serialize, Deserialize, Debug)]
pub struct GeomInstQuery {
    /// 构件编号，别名为id
    #[serde(alias = "id")]
    pub refno: RefnoEnum,
    /// 历史构件编号
    pub old_refno: Option<RefnoEnum>,
    /// 所属构件编号
    pub owner: RefnoEnum,
    /// 世界坐标系下的包围盒
    pub world_aabb: Aabb,
    /// 世界坐标系下的变换矩阵
    pub world_trans: Transform,
    /// 几何实例列表
    pub insts: Vec<ModelHashInst>,
    /// 是否包含负实体
    pub has_neg: bool,
    /// 构件类型
    pub generic: String,
    /// 点集数据
    pub pts: Option<Vec<Vec3>>,
    /// 时间戳
    pub date: Option<surrealdb::types::Datetime>,
}

/// 布尔成品网格已经把各正/负原语的局部变换烘进顶点；显示时只能再乘构件的
/// `world_trans`，不能回退到正体列表后把原语缩放重复施加一次。
fn display_insts(
    booled_id: Option<String>,
    positive_insts: Vec<ModelHashInst>,
) -> (Vec<ModelHashInst>, bool) {
    let booled_id = booled_id.filter(|id| {
        let id = id.trim();
        !id.is_empty() && !id.eq_ignore_ascii_case("none")
    });
    match booled_id {
        Some(geo_hash) => (
            vec![ModelHashInst {
                geo_hash,
                ..Default::default()
            }],
            true,
        ),
        None => (positive_insts, false),
    }
}

/// 几何点集查询结构体
#[derive(Serialize, Deserialize, Debug)]
pub struct GeomPtsQuery {
    /// 构件编号，别名为id
    #[serde(alias = "id")]
    pub refno: RefnoEnum,
    /// 世界坐标系下的变换矩阵
    pub world_trans: Transform,
    /// 世界坐标系下的包围盒
    pub world_aabb: Aabb,
    /// 点集组，每组包含一个变换矩阵和可选的点集数据
    pub pts_group: Vec<(Transform, Option<Vec<DVec3>>)>,
}

crate::impl_surreal_value_via_serde!(TubiInstQuery, GeomInstQuery, GeomPtsQuery, GeneratedElement);

/// 根据最新refno查询最新insts
/// 根据构件编号查询几何实例信息
///
/// # 参数
///
/// * `refnos` - 构件编号迭代器
/// * `enable_holes` - 是否启用孔洞查询
///
/// # 返回值
///
/// 返回几何实例查询结果的向量
///
/// # 本地变换有两种写法
///
/// insts 子查询里的 `transform ?? trans.d` 不是冗余：本地变换过去一律是 `geo_relate.trans`
/// 指向的一条 `trans` 行，2026-09-04 起 gen-model 的模型面直接把它写成边上的 `transform`
/// 字段（对象形状逐字相同）——那条 `trans` 行当年只能叫 `direct_local_<id>`，因为世界变换
/// 已经占了同一张表的 `<id>`；挪到边上，id 前缀与后缀一起没了，还少一次解引用。旧行（旧
/// 生成器写的、以及切换前的存量）仍走 `trans.d`，两种一起认。
pub async fn query_insts(
    refnos: impl IntoIterator<Item = &RefnoEnum>,
    enable_holes: bool,
) -> anyhow::Result<Vec<GeomInstQuery>> {
    let refnos = refnos.into_iter().cloned().collect::<Vec<_>>();

    //需要区分历史模型和当前最新模型

    let inst_keys = get_inst_relate_keys(&refnos);

    let sql = if enable_holes {
        format!(
            r#"
            select
                in.id as refno,
                in.old_pe as old_refno,
                in.owner as owner, generic, aabb.d as world_aabb, world_trans.d as world_trans, out.ptset.d.pt as pts,
                if booled_id != none {{ [{{ "geo_hash": booled_id }}] }} else {{ (select (transform ?? trans.d) as transform, record::id(out) as geo_hash from out->geo_relate where visible && out.meshed && (transform ?? trans.d) != none && geo_type='Pos')  }} as insts,
                booled_id != none as has_neg,
                dt as date
            from {inst_keys} where aabb.d != none
        "#
        )
    } else {
        format!(
            r#"
            select
                in.id as refno,
                in.old_pe as old_refno,
                in.owner as owner, generic, aabb.d as world_aabb, world_trans.d as world_trans, out.ptset.d.pt as pts,
                (select (transform ?? trans.d) as transform, record::id(out) as geo_hash from out->geo_relate where visible && out.meshed && (transform ?? trans.d) != none && geo_type='Pos') as insts,
                booled_id != none as has_neg,
                dt as date
            from {inst_keys} where aabb.d != none "#
        )
    };
    // println!("Query insts sql: {}", &sql);
    let mut response = SUL_DB.query(sql).await?;
    let mut geom_insts: Vec<GeomInstQuery> = response.take(0)?;
    // dbg!(&geom_insts);

    Ok(geom_insts)
}

/// [`query_insts`] 的热路径瘦身版（层级查询优化 P2+）：只投影 UI 真正消费的
/// 字段——refno（直接取边上的 `in` 链接，**不解引用 pe 行**）、generic、anc、
/// `aabb.d` / `world_trans.d`、insts 子查询。owner 从写入时物化的 `anc[1]`
/// 还原（省一次 pe 解引用）；old_refno / pts / dt / has_neg 一律缺省——
/// plant-ui 全链路无消费者，要这些字段的调用方仍走 [`query_insts`]。
///
/// AMS 实库整表探针（53,582 行）：旧全投影 ~14.1s，本投影 ~11.1s。省下的是
/// 每行 3 次 pe 解引用（in.id / in.old_pe / in.owner）与 ptset 链走读；剩余
/// 大头是 insts 子查询（~8.7s，图跳 + 每边 trans/meshed 解引用）与 aabb/trans
/// 解引用（~2.0s），那两档只有写时物化能消掉（列为后续项）。
pub async fn query_insts_slim(
    refnos: impl IntoIterator<Item = &RefnoEnum>,
) -> anyhow::Result<Vec<GeomInstQuery>> {
    #[derive(Deserialize)]
    struct SlimInstRow {
        refno: RefnoEnum,
        anc: Option<Vec<u64>>,
        generic: Option<String>,
        world_aabb: Aabb,
        world_trans: Transform,
        booled_id: Option<String>,
        insts: Vec<ModelHashInst>,
    }
    let refnos = refnos.into_iter().cloned().collect::<Vec<_>>();
    let inst_keys = get_inst_relate_keys(&refnos);
    let sql = format!(
        r#"
        select
            in as refno, anc, generic, aabb.d as world_aabb, world_trans.d as world_trans,
            booled_id,
            (select (transform ?? trans.d) as transform, record::id(out) as geo_hash from out->geo_relate where visible && out.meshed && (transform ?? trans.d) != none && geo_type='Pos') as insts
        from {inst_keys} where aabb.d != none "#
    );
    use crate::rs_surreal::IndexedResultsSerdeExt;
    let mut response = SUL_DB.query(sql).await?;
    let rows: Vec<SlimInstRow> = response.take_serde(0)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let (insts, has_neg) = display_insts(row.booled_id, row.insts);
            let owner = row
                .anc
                .as_ref()
                .and_then(|anc| anc.get(1).copied())
                .map(|packed| RefnoEnum::from(RefU64(packed)))
                .unwrap_or(row.refno);
            GeomInstQuery {
                refno: row.refno,
                old_refno: None,
                owner,
                world_aabb: row.world_aabb,
                world_trans: row.world_trans,
                insts,
                has_neg,
                generic: row.generic.unwrap_or_default(),
                pts: None,
                date: None,
            }
        })
        .collect())
}

#[cfg(test)]
mod display_insts_tests {
    use super::{ModelHashInst, Transform, display_insts};

    #[test]
    fn booled_mesh_replaces_positive_instances_with_identity_transform() {
        let positive = ModelHashInst {
            geo_hash: "positive".into(),
            transform: Transform {
                scale: glam::Vec3::new(1.0, 1.0, 234.0),
                ..Default::default()
            },
            ..Default::default()
        };

        let (insts, has_neg) = display_insts(Some("24381_36945_63".into()), vec![positive]);

        assert!(has_neg);
        assert_eq!(insts.len(), 1);
        assert_eq!(insts[0].geo_hash, "24381_36945_63");
        assert_eq!(insts[0].transform.scale, glam::Vec3::ONE);
    }

    #[test]
    fn positive_instances_remain_when_there_is_no_booled_mesh() {
        let positive = ModelHashInst {
            geo_hash: "positive".into(),
            ..Default::default()
        };
        let (insts, has_neg) = display_insts(None, vec![positive]);
        assert!(!has_neg);
        assert_eq!(insts[0].geo_hash, "positive");
    }
}

/// Spec 019 FR-004：平表读的显示集裁决与 slim 同口径——booled 优先、
/// 脏值当缺失、没有成品且平表缺失才交回 slim 兜底。
#[cfg(test)]
mod flat_display_tests {
    use super::{ModelHashInst, Transform, flat_display};

    fn stale_positive() -> ModelHashInst {
        ModelHashInst {
            geo_hash: "positive".into(),
            transform: Transform {
                scale: glam::Vec3::new(1.0, 1.0, 234.0),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn booled_mesh_wins_over_stale_flat_copy() {
        let (insts, has_neg) =
            flat_display(Some("24381_36945_63".into()), Some(vec![stale_positive()]))
                .expect("row is displayable");
        assert!(has_neg);
        assert_eq!(insts.len(), 1);
        assert_eq!(insts[0].geo_hash, "24381_36945_63");
        assert_eq!(insts[0].transform.scale, glam::Vec3::ONE);
    }

    #[test]
    fn booled_mesh_displays_even_when_flat_copy_is_missing() {
        let (insts, has_neg) =
            flat_display(Some("b9".into()), None).expect("booled row needs no flat copy");
        assert!(has_neg);
        assert_eq!(insts[0].geo_hash, "b9");
    }

    #[test]
    fn positive_flat_copy_stays_without_booled_mesh() {
        let (insts, has_neg) =
            flat_display(None, Some(vec![stale_positive()])).expect("row is displayable");
        assert!(!has_neg);
        assert_eq!(insts[0].geo_hash, "positive");
    }

    #[test]
    fn missing_everything_falls_back_to_slim() {
        assert!(flat_display(None, None).is_none());
        assert!(flat_display(Some("".into()), None).is_none());
        assert!(flat_display(Some("NONE".into()), None).is_none());
    }
}

/// P4 平表读连接池：全场景重载的响应载荷在**单条 WS 连接的响应流上串行**——
/// AMS 实测根间 8 路并发下平表阶段的 wall time 几乎等于各批串行之和，管道本身
/// 是瓶颈。4 条只读连接让服务端多核参与序列化，解析与平表投影轮转分摊。
/// 惰性建立；建不出来（配置缺失/服务不可达）回落主连接 `SUL_DB`，只慢不错。
static FLAT_READ_POOL: tokio::sync::OnceCell<Vec<surrealdb::Surreal<surrealdb::engine::any::Any>>> =
    tokio::sync::OnceCell::const_new();
static FLAT_READ_CURSOR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

async fn flat_read_db() -> &'static surrealdb::Surreal<surrealdb::engine::any::Any> {
    async fn build_one() -> anyhow::Result<surrealdb::Surreal<surrealdb::engine::any::Any>> {
        let db_option = crate::try_get_db_option()?;
        let config = surrealdb::opt::Config::default().ast_payload();
        let db =
            surrealdb::engine::any::connect((db_option.get_version_db_conn_str(), config)).await?;
        db.use_ns(&db_option.surreal_ns)
            .use_db(&db_option.project_name)
            .await?;
        db.signin(surrealdb::opt::auth::Root {
            username: db_option.v_user.clone(),
            password: db_option.v_password.clone(),
        })
        .await?;
        Ok(db)
    }
    async fn build() -> anyhow::Result<Vec<surrealdb::Surreal<surrealdb::engine::any::Any>>> {
        // 并行握手：connect+signin 单条约 2s（signin 服务端验密不便宜），串行
        // 建 4 条就是首轮 8s 的延迟尖刺——AMS 实测踩过。
        const POOL: usize = 4;
        futures::future::try_join_all((0..POOL).map(|_| build_one())).await
    }
    let pool = FLAT_READ_POOL
        .get_or_init(|| async {
            match build().await {
                Ok(pool) => pool,
                Err(error) => {
                    eprintln!("平表读连接池建立失败（回落主连接，只慢不错）: {error}");
                    Vec::new()
                }
            }
        })
        .await;
    if pool.is_empty() {
        &SUL_DB
    } else {
        let i = FLAT_READ_CURSOR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        &pool[i % pool.len()]
    }
}

/// 预热平表读连接池（应用启动/连库时后台调一次）：把 4 条连接的握手+签入成本
/// 从首次整场重载挪到启动期。并发调用安全——`OnceCell` 会让后来者等同一次
/// 初始化，不会重复建池。
pub async fn prewarm_flat_read_pool() {
    let _ = flat_read_db().await;
}

/// 平表行的显示集裁决（[`display_insts`] 的平表包装，Spec 019 FR-004）：
/// `booled_id` 有值时成品即完整显示集——平表副本是不是正体残留、甚至在不在，
/// 都不重要；没有成品时平表缺失返回 `None`，交回调用方走 slim 兜底。
///
/// 这层包装的存在理由：存量库里有一批「先回填正体、后写 booled_id」的历史行
/// （RM13 事故形态），gen-model 的修复清扫收敛它们需要一次部署——读侧不等，
/// 拿到行就按 booled 优先裁决，对着旧服务的库也不显示错误正体。
fn flat_display(
    booled_id: Option<String>,
    insts_flat: Option<Vec<ModelHashInst>>,
) -> Option<(Vec<ModelHashInst>, bool)> {
    match insts_flat {
        Some(flat) => Some(display_insts(booled_id, flat)),
        None => {
            let (insts, has_neg) = display_insts(booled_id, Vec::new());
            has_neg.then_some((insts, has_neg))
        }
    }
}

/// [`query_insts_slim`] 的平表版（层级查询优化 P4 写时物化，读侧两段式第一段）：
/// gen-model 写入侧把 `aabb.d` / `world_trans.d` 的行内副本（`aabb_d` /
/// `world_trans_d`）与 insts 子查询的派生缓存（`insts_flat`）物化在
/// `inst_relate` 行上，三件齐活的行**零解引用零子查询**直接成型——服务端只剩
/// 按 id 取行。缺任一副本的行（清扫未及的新行、pre-P4 存量）把 refno 交回
/// 调用方，聚拢后走 [`query_insts_slim`] 现值兜底：**正确性不依赖物化覆盖率，
/// 覆盖率只买速度**。
///
/// 布尔成品行（Spec 019）：`booled_id` 顺行捎带（行内字段，零解引用），显示集
/// 由 [`flat_display`] 按 booled 优先裁决——`insts_flat` 过期或缺失都不影响
/// 正确性，`has_neg` 与 slim / insts 两路同口径。
///
/// AMS 实库成本画像（53,582 行）：slim 投影 ~11.1s 里 insts 子查询占 ~8.7s、
/// aabb/trans 解引用占 ~2.0s——平表版把这两档都归零，只剩 ~0.7s 的平表读。
pub async fn query_insts_flat(
    refnos: impl IntoIterator<Item = &RefnoEnum>,
) -> anyhow::Result<(Vec<GeomInstQuery>, Vec<RefnoEnum>)> {
    #[derive(Deserialize)]
    struct FlatInstRow {
        refno: RefnoEnum,
        owner_packed: Option<u64>,
        generic: Option<String>,
        #[serde(default)]
        has_aabb: bool,
        aabb_d: Option<Aabb>,
        world_trans_d: Option<Transform>,
        insts_flat: Option<Vec<ModelHashInst>>,
        booled_id: Option<String>,
    }
    let refnos = refnos.into_iter().cloned().collect::<Vec<_>>();
    let inst_keys = get_inst_relate_keys(&refnos);
    // 全程零解引用：`aabb != NONE` 只判链接字段在不在，不取 aabb 记录。可见性
    // 判定三分法在客户端完成——副本齐活直接成型；仅链接在而副本缺（清扫未及/
    // pre-P4 存量）走 slim 现值兜底；连链接都没有的行（从未进过读者视野）丢弃。
    // owner 只需要 `anc[1]` 一个值，不搬整条链（载荷 -25%，51k 行省近 1s）。
    let sql = format!(
        "select in as refno, anc[1] as owner_packed, generic, aabb != NONE as has_aabb, \
         aabb_d, world_trans_d, insts_flat, booled_id from {inst_keys}"
    );
    use crate::rs_surreal::IndexedResultsSerdeExt;
    let mut response = flat_read_db().await.query(sql).await?;
    let rows: Vec<FlatInstRow> = response.take_serde(0)?;
    let mut ready = Vec::with_capacity(rows.len());
    let mut missing = Vec::new();
    for row in rows {
        let copies = row.aabb_d.zip(row.world_trans_d);
        let display = flat_display(row.booled_id, row.insts_flat);
        let (Some((world_aabb, world_trans)), Some((insts, has_neg))) = (copies, display) else {
            if row.has_aabb {
                missing.push(row.refno);
            }
            continue;
        };
        let owner = row
            .owner_packed
            .map(|packed| RefnoEnum::from(RefU64(packed)))
            .unwrap_or(row.refno);
        ready.push(GeomInstQuery {
            refno: row.refno,
            old_refno: None,
            owner,
            world_aabb,
            world_trans,
            insts,
            has_neg,
            generic: row.generic.unwrap_or_default(),
            pts: None,
            date: None,
        });
    }
    Ok((ready, missing))
}

/// 任意根子树的全部可见实例 refno：`inst_relate` 上一条 `anc CONTAINS $root`
/// 索引查询（层级查询优化方案 P2，gen-model
/// `docs/plans/2026-08-07-inst-relate-anc-u64-hierarchy-query-plan.md`）。
///
/// 替代「`query_deep_visible_inst_refnos`：两遍 12 层 `<-pe_owner<-` 深遍历 +
/// 巨型 IN 内联」的旧解析形态。`anc` 是 gen-model 写入侧物化的 RefU64 打包
/// 祖先链（含自身，向上到顶），配普通索引 `idx_inst_relate_anc`；根可以是
/// SITE/ZONE/PIPE/BRAN 乃至叶子元素本身，无需先辨类型。
///
/// **刻意只回 id 列表**：投影仍走既有的分批 [`query_insts`]（500/批）。整根
/// 全投影一条响应在大 SITE 上会撑爆单条 WS 消息（AMS 41 根实测直接把连接
/// 打死），id 列表则再大的根也只有百 KB 级。
///
/// 回填完成前的旧行 `anc = NONE`，CONTAINS 天然不命中——调用方先用
/// [`inst_relate_anc_ready`] 探测覆盖；未就绪按响亮失败处理（旧深遍历回退
/// 路径已随 P3 退役，升级 gen-model 并启动一次即自愈回填）。
pub async fn query_inst_refnos_by_root_anc(root: RefnoEnum) -> anyhow::Result<Vec<RefnoEnum>> {
    let root_u64 = root.refno().0;
    // 纯索引扫描，零解引用（P4）：可见性（aabb 在不在）不在这里判——原先的
    // `and aabb.d != none` 是对每条命中行的一次记录点查（整场 ~2s）。判定挪到
    // [`query_insts_flat`] 的三分法（链接判空 + 副本齐活检查 + slim 兜底），
    // 最终集合与旧口径逐行一致。取 `in` 而非 `in.id`——`.id` 会取 pe 行再读
    // 字段（AMS 实测 2k 行差 ~34ms，整场 ~0.9s），`in` 直接回链接本身。
    // 走平表读连接池：id 列表载荷同样受单管道串行之害。
    let mut response = flat_read_db()
        .await
        .query(format!(
            "select value in from inst_relate where anc contains {root_u64}"
        ))
        .await?;
    Ok(response.take(0)?)
}

/// 任意根子树里**已经生成过模型**的元素，连同它们各自的祖先链。
///
/// 与 [`query_inst_refnos_by_root_anc`] 是同一条索引、同一个谓词，只多取 `anc`
/// 那一列。多出来的这一列是「按元素归并生成根」的全部依据：客户端拿到
/// 每个几何元素的整条祖先 refno，再回 `pe` 读一次 noun 就能挑出交付单元，
/// 不必逐个元素爬 owner 链。
///
/// **只找得到已经生成过的**——没有 `inst_relate` 行的元素不在结果里。
/// 「重新生成」正需要这个口径（删的就是已生产的产物），但也因此必须在
/// **任何删除动作之前**查完：删完之后这条查询回的是空集。
///
/// `anc` 的顺序不作承诺，调用方不得依赖它——归根按「链上哪些 noun 是交付单元」
/// 判定，与远近无关（嵌套交付单元由服务端 ensure 的幂等去重收拾）。
/// **根自己那一行单独取。** `anc CONTAINS $root` 找的是后代，根自身的
/// `inst_relate` 行不在其中——右键一个自带几何的叶子（单独一个 ELBO）时，
/// 少了这一条整趟就成了「这里没有已生成的模型」。它是一次 id 直取，不花钱。
pub async fn query_generated_subtree_with_anc(
    root: RefnoEnum,
) -> anyhow::Result<Vec<GeneratedElement>> {
    let root_u64 = root.refno().0;
    let mut response = flat_read_db()
        .await
        .query(format!(
            "select in as refno, anc from inst_relate where anc contains {root_u64};\
             select in as refno, anc from {} limit 1;",
            root.to_inst_relate_key()
        ))
        .await?;
    let mut rows: Vec<GeneratedElement> = response.take(0)?;
    rows.extend(response.take::<Vec<GeneratedElement>>(1)?);
    Ok(rows)
}

/// 一个已生成模型的元素，以及它到库顶那条祖先链上的 refno。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GeneratedElement {
    pub refno: RefnoEnum,
    #[serde(default)]
    pub anc: Vec<u64>,
}

/// 任意根子树里**带直管段**的 BRAN/HANG refno：`tubi_relate` 上同款
/// `anc CONTAINS $root` 索引查询（与 [`query_inst_refnos_by_root_anc`] 配对）。
/// 替代「深遍历过滤子树全部 BRAN/HANG」的旧解析形态；边投影仍走既有的
/// [`query_tubi_insts_by_brans`]（500 支管/批）。`tubi_relate.anc` 由 gen-model
/// 建边时按所属 BRAN 的祖先链写入。
pub async fn query_bran_refnos_by_root_anc(root: RefnoEnum) -> anyhow::Result<Vec<RefnoEnum>> {
    let root_u64 = root.refno().0;
    let mut response = SUL_DB
        .query(format!(
            "return array::distinct((select value in.id from tubi_relate \
             where anc contains {root_u64} and leave.id != none));"
        ))
        .await?;
    Ok(response.take(0)?)
}

/// `anc` 回填覆盖探测：库里是否已有带祖先链的 `inst_relate` 行。
///
/// gen-model 的启动序列会对存量行做幂等回填（`backfill_inst_relate_anc`）；
/// 在那之前 anc 全为 NONE，`anc CONTAINS` 查什么都是空集。读侧在查询前
/// 探一次（`LIMIT 1`，最坏整表扫一遍 id，3.8 万行毫秒级），空库（0 行）视作
/// 就绪；未就绪由调用方响亮失败（旧深遍历回退路径已随 P3 退役）。
pub async fn inst_relate_anc_ready() -> anyhow::Result<bool> {
    let sql = "return array::len((select value id from inst_relate limit 1)) == 0 \
               || array::len((select value id from inst_relate where anc != none limit 1)) > 0;";
    let mut response = SUL_DB.query(sql).await?;
    let ready: Option<bool> = response.take(0)?;
    Ok(ready.unwrap_or(false))
}

// 根据历史refno查询历史insts
// pub async fn query_history_insts(
//     refnos: impl IntoIterator<Item = &RefnoEnum>,
// ) -> anyhow::Result<Vec<GeomInstQuery>> {
//     let refnos = refnos.into_iter().cloned().collect::<Vec<_>>();

//     //需要区分历史模型和当前最新模型

//     let inst_keys = get_inst_relate_keys(&refnos);

//     let sql = format!(
//         r#"
//             select
//                 in.id as refno,
//                 in.old_pe as old_refno,
//                 in.owner as owner, generic, aabb.d as world_aabb, world_trans.d as world_trans, out.ptset.d.pt as pts,
//                 if booled_id != none {{ [{{ "geo_hash": booled_id }}] }} else {{ (select (transform ?? trans.d) as transform, record::id(out) as geo_hash from out->geo_relate where visible && out.meshed && (transform ?? trans.d) != none && geo_type='Pos')  }} as insts,
//                 fn::ses_date(in.id) as date
//             from {inst_keys} where aabb.d != none
//         "#
//     );
//     // println!("Query insts sql: {}", &sql);
//     let mut response = SUL_DB.query(sql).await?;
//     let mut geom_insts: Vec<GeomInstQuery> = response.take(0)?;
//     // dbg!(&geom_insts);

//     Ok(geom_insts)
// }

// todo 生成一个测试案例
// pub async fn query_history_insts(
//     refnos: impl IntoIterator<Item = &(RefnoEnum, u32)>,
// ) -> anyhow::Result<Vec<GeomInstQuery>> {
//     let history_inst_keys = refnos
//         .into_iter()
//         .map(|x| format!("inst_relate:{}_{}", x.0, x.1))
//         .collect::<Vec<_>>()
//         .join(",");

//     //todo 如果是ngmr relate, 也要测试一下有没有问题
//     //ngmr relate 的关系可以直接在inst boolean 做这个处理，不需要单独开方法
//     //ngmr的负实体最后再执行
//     let sql = format!(
//         r#"
//     select in.id as refno, in.owner as owner, generic, aabb.d as world_aabb, world_trans.d as world_trans, out.ptset.d.pt as pts,
//             if (in<-neg_relate)[0] != none && $parent.booled {{ [{{ "geo_hash": record::id(in.id) }}] }} else {{ (select trans.d as transform, record::id(out) as geo_hash from out->geo_relate where visible && trans.d != none && geo_type='Pos')  }} as insts
//             from {history_inst_keys} where aabb.d != none
//             "#
//     );
//     // println!("Query insts: {}", &sql);
//     let mut response = SUL_DB.query(sql).await?;
//     let mut geom_insts: Vec<GeomInstQuery> = response.take(0).unwrap();

//     Ok(geom_insts)
// }

// `query_insts_by_zone` / `query_inst_refnos_by_zone`（按 `inst_relate.zone_refno`
// 过滤的旧读法）已随层级查询优化 P3 退役：gen-model 不再写该列，任意根的子树
// 实例一律走 [`query_inst_refnos_by_root_anc`]。

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RefnoEnum, init_test_surreal};

    #[tokio::test]
    async fn test_query_insts() -> anyhow::Result<()> {
        init_test_surreal().await;
        // Test case 1: Query single refno
        let refnos = vec!["17496/496442".into()];
        let result = query_insts(&refnos, false).await?;
        assert!(!result.is_empty(), "Should return at least one instance");
        dbg!(&result);

        // Verify returned instance has expected fields
        let first_inst = &result[0];
        // assert!(
        //     first_inst.world_aabb.is_some(),
        //     "World AABB should be present"
        // );
        // assert!(
        //     first_inst.world_trans.is_some(),
        //     "World transform should be present"
        // );
        // assert!(
        //     !first_inst.insts.is_empty(),
        //     "Should have geometry instances"
        // );

        assert!(
            first_inst.has_neg == true,
            "Should not have negative geometry"
        );

        // Test case 2: Query multiple refnos
        // let refnos = vec![RefnoEnum::Pe(24383_84088), RefnoEnum::Pe(24383_84089)];
        // let result = query_insts(&refnos).await?;
        // assert!(result.len() >= 2, "Should return multiple instances");

        // // Test case 3: Query non-existent refno
        // let refnos = vec![RefnoEnum::Pe(0)];
        // let result = query_insts(&refnos).await?;
        // assert!(
        //     result.is_empty(),
        //     "Should return empty for non-existent refno"
        // );

        Ok(())
    }
}
