//! Client for the read-only PSC1 tile stream. Discard the entire candidate if
//! any leaf is stale or malformed. Never combine a partial tree with legacy rows.
use super::{
    ModelRecords, ModelRecordsPage, ModelRecordsRequest, model_capabilities, post_bytes, post_text,
};
use anyhow::{Result, anyhow, ensure};
use futures::{StreamExt, stream::FuturesOrdered};
use plant_ui_view3d::scene_decode::DecodeBudget;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

#[derive(Deserialize)]
struct Manifest {
    version: u8,
    snapshot: String,
    generation_root: String,
    nodes: Vec<Node>,
    origin: ModelRecordsPage,
    #[serde(default)]
    assets: HashMap<String, (u64, bool)>,
    lod_version: u32,
}

#[derive(Deserialize)]
struct Node {
    bounds: [f64; 6],
    records: usize,
    instances: usize,
    estimated_bytes: u64,
    tile: Option<usize>,
    children: Option<[usize; 2]>,
}

struct Reader<'a> {
    bytes: &'a [u8],
    symbols: Vec<&'a str>,
    remaining: usize,
    string_budget: usize,
}
impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            symbols: Vec::new(),
            remaining: bytes.len().min(2_000_000),
            string_budget: bytes.len().saturating_mul(16).min(32 * 1024 * 1024),
        }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (v, b) = self
            .bytes
            .split_at_checked(n)
            .ok_or_else(|| anyhow!("场景数据已截断"))?;
        self.bytes = b;
        Ok(v)
    }
    fn word(&mut self) -> Result<usize> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?) as usize)
    }
    fn symbol(&mut self) -> Result<&'a str> {
        let id = self.word()?;
        if id == self.symbols.len() {
            let n = self.word()?;
            let s = std::str::from_utf8(self.take(n)?)?;
            self.symbols.push(s);
        }
        let s = *self
            .symbols
            .get(id)
            .ok_or_else(|| anyhow!("无效场景字典索引"))?;
        self.string_budget = self
            .string_budget
            .checked_sub(s.len())
            .ok_or_else(|| anyhow!("场景字典展开超限"))?;
        Ok(s)
    }
    fn read(&mut self, depth: usize) -> Result<Value> {
        ensure!(depth < 32 && self.remaining > 0, "场景数据嵌套或数量超限");
        self.remaining -= 1;
        Ok(match self.take(1)?[0] {
            0 => Value::Null,
            1 => Value::Bool(false),
            2 => Value::Bool(true),
            3 => Value::from(u64::from_le_bytes(self.take(8)?.try_into()?)),
            4 => Value::from(i64::from_le_bytes(self.take(8)?.try_into()?)),
            5 => {
                let n = f64::from_le_bytes(self.take(8)?.try_into()?);
                ensure!(n.is_finite(), "非法坐标");
                Value::from(n)
            }
            6 => Value::String(self.symbol()?.to_owned()),
            7 => {
                let n = self.word()?;
                ensure!(n <= self.remaining, "数组过长");
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(self.read(depth + 1)?)
                }
                Value::Array(v)
            }
            8 => {
                let n = self.word()?;
                ensure!(n <= self.remaining / 5, "对象过大");
                let mut v = serde_json::Map::new();
                for _ in 0..n {
                    let k = self.symbol()?;
                    ensure!(
                        v.insert(k.to_owned(), self.read(depth + 1)?).is_none(),
                        "重复的属性"
                    );
                }
                Value::Object(v)
            }
            _ => anyhow::bail!("不支持的场景字段"),
        })
    }
}

async fn decode_packet(
    bytes: &[u8],
    expected: &[(usize, usize)],
    seen: &mut HashSet<u32>,
    records: &mut Vec<(u32, plant_ui::ModelRecord)>,
    budget: &mut DecodeBudget,
) -> Result<()> {
    ensure!(
        bytes.len() <= 32 * 1024 * 1024 && expected.len() <= 32,
        "实例包超限"
    );
    let mut r = Reader::new(bytes);
    ensure!(
        r.take(4)? == b"PSC1" && r.word()? == expected.len(),
        "实例包头不匹配"
    );
    for &(id, n) in expected {
        ensure!(r.word()? == id, "实例分块顺序错误");
        let len = r.word()?;
        let mut tile = Reader::new(r.take(len)?);
        ensure!(tile.word()? == n, "分块记录数不匹配");
        for _ in 0..n {
            let (ordinal, model): (u32, plant_ui::ModelRecord) =
                serde_json::from_value(tile.read(0)?)?;
            ensure!(seen.insert(ordinal), "重复的场景记录");
            records.push((ordinal, model));
            budget.record().await;
        }
        ensure!(tile.bytes.is_empty(), "分块包含多余数据");
    }
    ensure!(
        r.take(4)? == b"PSCE" && r.bytes.is_empty(),
        "实例包尾不匹配"
    );
    Ok(())
}

#[cfg(test)]
fn decode(
    bytes: &[u8],
    expected: &[(usize, usize)],
    seen: &mut HashSet<u32>,
    records: &mut Vec<(u32, plant_ui::ModelRecord)>,
) -> Result<()> {
    use futures::FutureExt;
    decode_packet(
        bytes,
        expected,
        seen,
        records,
        &mut DecodeBudget::new(false),
    )
    .now_or_never()
    .expect("同步解码测试")
}

/// 在候选快照内就地复原原查询顺序。每次交换至少归位一条记录。
async fn restore_order<T>(rows: &mut [(u32, T)], budget: &mut DecodeBudget) -> Result<()> {
    for i in 0..rows.len() {
        while rows[i].0 as usize != i {
            let next = rows[i].0 as usize;
            ensure!(
                next < rows.len() && rows[next].0 as usize != next,
                "场景序号缺失或重复"
            );
            rows.swap(i, next);
            budget.reorder().await;
        }
        budget.reorder().await;
    }
    Ok(())
}

fn leaves(nodes: &[Node]) -> Result<Vec<(usize, usize)>> {
    if nodes.is_empty() {
        return Ok(Vec::new());
    }
    ensure!(
        nodes[0].records <= 250_000 && nodes.len() <= 500_000,
        "清单过大"
    );
    let mut stack = vec![0usize];
    let mut visited = HashSet::new();
    let mut ids = HashSet::new();
    let mut leaves = vec![];
    while let Some(i) = stack.pop() {
        let n = nodes.get(i).ok_or_else(|| anyhow!("空间树越界"))?;
        ensure!(
            visited.insert(i)
                && n.bounds.iter().all(|x| x.is_finite())
                && (0..3).all(|a| n.bounds[a] <= n.bounds[a + 3]),
            "无效或重复的空间节点"
        );
        match (n.tile, n.children) {
            (Some(id), None) => {
                ensure!(ids.insert(id) && n.records > 0, "分块重复或为空");
                let diameter = (0..3)
                    .map(|k| (n.bounds[k + 3] - n.bounds[k]).powi(2))
                    .sum::<f64>();
                leaves.push((
                    id,
                    n.records,
                    n.instances,
                    diameter / (n.estimated_bytes.max(1) as f64).sqrt(),
                ));
            }
            (None, Some([l, r])) => {
                let left = nodes.get(l).ok_or_else(|| anyhow!("左子节点越界"))?;
                let right = nodes.get(r).ok_or_else(|| anyhow!("右子节点越界"))?;
                ensure!(
                    left.records.checked_add(right.records) == Some(n.records)
                        && left.instances.checked_add(right.instances) == Some(n.instances)
                        && [left, right]
                            .iter()
                            .all(|child| (0..3).all(|a| n.bounds[a] <= child.bounds[a]
                                && child.bounds[a + 3] <= n.bounds[a + 3])),
                    "子节点覆盖或数量不完整"
                );
                stack.push(r);
                stack.push(l)
            }
            _ => anyhow::bail!("非法分块节点"),
        }
    }
    ensure!(
        visited.len() == nodes.len()
            && leaves.iter().try_fold(0usize, |s, v| s.checked_add(v.1)) == Some(nodes[0].records)
            && leaves.iter().try_fold(0usize, |s, v| s.checked_add(v.2))
                == Some(nodes[0].instances),
        "场景清单数量不一致"
    );
    leaves.sort_by(|a, b| b.3.total_cmp(&a.3).then(a.0.cmp(&b.0)));
    Ok(leaves
        .into_iter()
        .map(|(id, count, _, _)| (id, count))
        .collect())
}

/// 只调整还没发出的后缀。已提交包的期望 ID 顺序保持不变，乱序回包仍按原规则校验。
struct PendingTiles {
    sent: usize,
    last: Option<plant_ui_view3d::scene_priority::Lens>,
    bounds: HashMap<usize, (Option<plant_ui_view3d::scene_priority::Bounds>, usize)>,
    passes: usize,
}
impl PendingTiles {
    fn new(nodes: &[Node], schedule: &[(usize, usize)], enabled: bool) -> Self {
        use plant_ui_view3d::scene_priority::Bounds;
        let bounds = if enabled {
            let mut index: HashMap<_, _> = nodes
                .iter()
                .filter_map(|n| n.tile.map(|id| (id, (Bounds::from_mm(n.bounds), 0))))
                .collect();
            for (order, (id, _)) in schedule.iter().enumerate() {
                if let Some(entry) = index.get_mut(id) {
                    entry.1 = order;
                }
            }
            index
        } else {
            HashMap::new()
        };
        Self {
            sent: 0,
            last: None,
            bounds,
            passes: 0,
        }
    }
    fn next<'a>(
        &mut self,
        schedule: &'a mut [(usize, usize)],
        lens: Option<plant_ui_view3d::scene_priority::Lens>,
    ) -> Option<&'a [(usize, usize)]> {
        if self.sent >= schedule.len() {
            return None;
        }
        let count = if self.sent == 0 { 1 } else { 8 };
        let tail = &mut schedule[self.sent..];
        if !self.bounds.is_empty() && lens != self.last {
            self.last = lens;
            self.passes += 1;
            // 同级回到清单的原始面积/成本顺序，不能让旧镜头的排序影响下一次平局。
            tail.sort_by_cached_key(|(id, _)| {
                let (bounds, order) = self.bounds[id];
                (lens.map_or(0, |camera| camera.tile_rank(bounds)), order)
            });
        }
        let n = count.min(tail.len());
        self.sent += n;
        Some(&tail[..n])
    }
}

async fn fetch_window(
    base: String,
    body: String,
    length: usize,
    timeout: Duration,
) -> Result<(usize, Vec<u8>)> {
    let payload = post_bytes(&base, "/api/v1/scene/instances/batch", body, timeout).await?;
    Ok((length, payload))
}

pub(super) async fn collect(
    base: &str,
    req: &ModelRecordsRequest<'_>,
    progress: &mut (dyn FnMut(usize, usize) + Send),
    preview: Option<&crate::read_face::PreviewSink>,
) -> Result<ModelRecords> {
    let root = req.scope_roots[0].to_slash_string();
    let mut body = json!({"project":req.project,"mdb":req.mdb,"namespace":req.namespace,"generation_root":root});
    let timeout = Duration::from_secs(30);
    let text = post_text(base, "/api/v1/scene/manifest", body.to_string(), timeout).await?;
    let manifest: Manifest = serde_json::from_str(&text)?;
    ensure!(
        manifest.version == 1 && manifest.generation_root == root && !manifest.snapshot.is_empty(),
        "清单版本或目标不匹配"
    );
    let mut schedule = leaves(&manifest.nodes)?;
    let priority = plant_ui_view3d::scene_hints::enabled("scene_priority", false);
    let mut chunks = PendingTiles::new(&manifest.nodes, &schedule, priority);
    let mut bytes = text.len();
    drop(text);
    let mut assets = manifest.assets;
    if manifest.lod_version != 1 || model_capabilities(base).mesh_batch_lod_version != Some(1) {
        for (_, coarse) in assets.values_mut() {
            *coarse = false;
        }
    }
    plant_ui_view3d::scene_hints::remember(&assets);
    drop(assets);
    let mut requests = 1;
    let mut records = vec![];
    let mut seen = HashSet::new();
    body.as_object_mut().unwrap().remove("generation_root");
    body["snapshot"] = json!(manifest.snapshot);
    let mut finished = 0;
    let mut preview_budget = plant_ui_view3d::PreviewBudget::default();
    let lanes = if plant_ui_view3d::scene_hints::enabled("scene_parallel", true) {
        3
    } else {
        1
    };
    let yielding =
        cfg!(target_arch = "wasm32") && plant_ui_view3d::scene_hints::enabled("scene_yield", true);
    let timing = plant_ui_view3d::scene_hints::enabled("load_timing", false);
    let mut budget = DecodeBudget::new(yielding);
    let total = manifest.nodes.first().map_or(0, |node| node.records);
    records.reserve(total);
    seen.reserve(total);
    let started = web_time::Instant::now();
    let mut first: Option<Duration> = None;
    let mut max_packet = 0;
    let mut instance_count = 0usize;
    // 只有空出窗口才组装下一包。请求独立持有小型参数，丢弃队列即停止后续调度。
    let mut pending = FuturesOrdered::new();

    loop {
        while pending.len() < lanes {
            let lens = if priority {
                plant_ui_view3d::scene_priority::current()
            } else {
                None
            };
            let Some(chunk) = chunks.next(&mut schedule, lens) else {
                break;
            };
            let mut query = body.clone();
            query["tiles"] = json!(chunk.iter().map(|v| v.0).collect::<Vec<_>>());
            pending.push_back(fetch_window(
                base.to_owned(),
                query.to_string(),
                chunk.len(),
                timeout,
            ));
        }
        let Some(reply) = pending.next().await else {
            break;
        };
        let (length, payload) = reply?;
        let chunk = &schedule[finished..finished + length];
        let start = records.len();
        max_packet = max_packet.max(payload.len());
        bytes += payload.len();
        requests += 1;
        budget.begin();
        decode_packet(&payload, chunk, &mut seen, &mut records, &mut budget).await?;
        drop(payload);
        for (ordinal, row) in &records[start..] {
            ensure!((*ordinal as usize) < total, "记录序号越界");
            instance_count = instance_count
                .checked_add(row.insts.len())
                .ok_or_else(|| anyhow!("实例数量溢出"))?;
        }
        if let Some(send) = preview
            && let Some(tile) = preview_budget.stage(
                manifest.nodes[0].bounds,
                records[start..].iter().map(|(_, row)| row),
            )
        {
            send(Some(tile));
        }
        budget.end();
        first.get_or_insert_with(|| started.elapsed());
        finished += chunk.len();
        progress(finished, schedule.len());
    }
    ensure!(
        records.len() == total && finished == schedule.len(),
        "场景覆盖不完整"
    );
    ensure!(
        instance_count == manifest.nodes.first().map_or(0, |node| node.instances),
        "实例数量不一致"
    );
    drop(seen);
    budget.begin();
    restore_order(&mut records, &mut budget).await?;
    budget.end();
    if timing {
        let report = json!({
           "lanes":lanes,"tiles":finished,"packets":requests-1,"records":total,
           "tile_priority_passes":chunks.passes,
           "max_packet_bytes":max_packet,"yielding":yielding,"yields":budget.yields,
           "first_packet_ms":first.map(|d|d.as_secs_f64()*1000.),
           "stream_ms":started.elapsed().as_secs_f64()*1000.,
           "decode_active_ms":budget.active.as_secs_f64()*1000.,
           "max_slice_ms":budget.maximum.as_secs_f64()*1000.
        });
        #[cfg(target_arch = "wasm32")]
        web_sys::console::info_1(&format!("[plant-stream] {report}").into());
        #[cfg(not(target_arch = "wasm32"))]
        eprintln!("[plant-stream] {report}");
    }
    let origin = manifest.origin.scope();
    let mut records:Vec<_>=records.into_iter().map(|x|x.1).collect();
    origin.bind_sessions(&manifest.origin.model_sessions,&mut records);
    Ok(ModelRecords {
        records,
        sources: origin
            .source
            .map(|s| (origin.dbnum, s))
            .into_iter()
            .collect(),
        requests,
        bytes,
        lines: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decoder_rejects_bad_envelopes_and_dictionary() {
        let mut rows = vec![];
        let mut ids = HashSet::new();
        assert!(decode(b"PSC1\0\0\0\0PSCE", &[], &mut ids, &mut rows).is_ok());
        for b in [
            b"PSC1\0\0\0\0PSCX".as_slice(),
            b"PSC1\0\0\0\0PSCE!",
            b"PSC1\x01\0\0\0",
        ] {
            assert!(decode(b, &[], &mut ids, &mut rows).is_err())
        }
        assert!(Reader::new(&[6, 5, 0, 0, 0]).read(0).is_err());
        assert!(Reader::new(&[7, 255, 255, 255, 255]).read(0).is_err());
    }
    #[test]
    fn forest_refuses_cycles_and_incomplete_roots() {
        let node = |tile, children| Node {
            bounds: [0.; 6],
            tile,
            children,
            records: 1,
            instances: 1,
            estimated_bytes: 64,
        };
        assert!(leaves(&[node(None, Some([0, 0]))]).is_err());
        assert!(leaves(&[node(Some(0), None), node(Some(1), None)]).is_err());
        assert_eq!(leaves(&[node(Some(3), None)]).unwrap(), vec![(3, 1)]);
    }

    #[test]
    fn dictionary_references_cannot_expand_without_bound() {
        let mut bytes = vec![0, 0, 0, 0, 128, 0, 0, 0];
        bytes.extend([b'x'; 128]);
        bytes.extend([0; 400]);
        let mut r = Reader::new(&bytes);
        assert_eq!(r.symbol().unwrap().len(), 128);
        assert!((0..100).any(|_| r.symbol().is_err()));
    }

    #[test]
    fn server_fixture_retains_geometry_and_coincident_tubes() {
        let bytes = include_bytes!("fixtures/scene-tubes.psc1");
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        decode(bytes, &[(0, 2)], &mut seen, &mut rows).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].0, rows[1].0), (0, 1));
        for (_, row) in &rows {
            assert_eq!(row.refno.refno().to_slash_string(), "7/4");
            assert_eq!(row.owner.refno().to_slash_string(), "7/3");
            assert_eq!(row.world_aabb.mins.x, -1.25);
            assert_eq!(row.world_trans.translation.x, -1.25);
            assert_eq!(row.insts[0].geo_hash, "tube01");
            let tube = row.tube.as_ref().unwrap();
            assert_eq!((&*tube.from, &*tube.to, tube.ordinal), ("7_1", "7_2", 7));
        }
        assert!(decode(bytes, &[(0, 2)], &mut seen, &mut rows).is_err());
        for len in [0, 8, 14, bytes.len() - 1] {
            assert!(decode(&bytes[..len], &[(0, 2)], &mut HashSet::new(), &mut vec![]).is_err());
        }
    }

    #[test]
    fn preview_is_bounded_and_ignores_invalid_tubes() {
        let mut rows = vec![];
        decode(
            include_bytes!("fixtures/scene-tubes.psc1"),
            &[(0, 2)],
            &mut HashSet::new(),
            &mut rows,
        )
        .unwrap();
        let (_, mut row) = rows.pop().unwrap();
        let mut budget = plant_ui_view3d::PreviewBudget::default();
        row.model.insts[0].is_invalid_tubi = true;
        assert!(budget.stage([0.; 6], std::iter::once(&row)).is_none());
        row.model.insts[0].is_invalid_tubi = false;
        assert!(
            budget
                .stage([0.; 6], std::iter::repeat_n(&row, 1023))
                .is_some()
        );
        assert!(budget.stage([0.; 6], std::iter::once(&row)).is_some());
        assert!(budget.stage([0.; 6], std::iter::once(&row)).is_none());
    }

    #[test]
    fn windows_cover_every_tile_once_without_truncating_large_sites() {
        for n in [0, 1, 2, 3, 7, 8, 19, 512, 50001] {
            let tiles: Vec<_> = (0..n).map(|i| (i, 1)).collect();
            let mut unsent = tiles.clone();
            let mut picker = PendingTiles::new(&[], &unsent, false);
            let mut schedule = Vec::new();
            while let Some(chunk) = picker.next(&mut unsent, None) {
                schedule.push(chunk.to_vec());
            }
            if n > 0 {
                assert_eq!(schedule[0].len(), 1);
            }
            assert!(
                schedule
                    .iter()
                    .all(|packet| !packet.is_empty() && packet.len() <= 8)
            );
            assert_eq!(schedule.concat(), tiles);
        }
    }
    #[test]
    fn reordering_keeps_coincident_instances_and_rejects_bad_permutations() {
        use futures::FutureExt;
        let mut budget = DecodeBudget::new(false);
        let mut rows = [(4, "same"), (2, "b"), (1, "a"), (0, "same"), (3, "c")];
        restore_order(&mut rows, &mut budget)
            .now_or_never()
            .unwrap()
            .unwrap();
        assert_eq!(
            rows,
            [(0, "same"), (1, "a"), (2, "b"), (3, "c"), (4, "same")]
        );
        for mut bad in [[(1, ()), (1, ())], [(0, ()), (3, ())], [(0, ()), (0, ())]] {
            assert!(
                restore_order(&mut bad, &mut budget)
                    .now_or_never()
                    .unwrap()
                    .is_err()
            );
        }
    }

    #[test]
    fn submitted_windows_are_immutable_and_unsent_windows_cover_all_leaves() {
        let mut schedule: Vec<_> = (0..26).map(|id| (id, 1)).collect();
        let original = schedule.clone();
        let mut picker = PendingTiles::new(&[], &schedule, true);
        let mut lengths = vec![];
        while let Some(slice) = picker.next(&mut schedule, None) {
            lengths.push(slice.len());
        }
        assert_eq!(lengths, [1, 8, 8, 8, 1]);
        assert_eq!(schedule, original);
    }

    #[test]
    fn turning_the_camera_only_reorders_unsent_leaves() {
        use plant_ui_view3d::scene_priority::Lens;
        let camera = |x| {
            Lens::from_clip([
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., x, 0., 0.5, 1.,
            ])
        };
        let nodes: Vec<_> = (0..21)
            .map(|i| {
                let x = if i % 2 == 0 { 400. } else { 0. };
                Node {
                    bounds: [x, 0., 0., x + 1., 1., 1.],
                    records: 1,
                    instances: 1,
                    estimated_bytes: 80,
                    tile: Some(i),
                    children: None,
                }
            })
            .collect();
        let mut plan: Vec<_> = (0..21).map(|id| (id, 1)).collect();
        let mut picker = PendingTiles::new(&nodes, &plan, true);
        let first = picker.next(&mut plan, Some(camera(0.))).unwrap().to_vec();
        assert_eq!(first, [(1, 1)]);
        let mut fallback = plan.clone();
        let mut reset =
            PendingTiles::new(&nodes, &(0..21).map(|id| (id, 1)).collect::<Vec<_>>(), true);
        reset.next(&mut fallback, Some(camera(0.)));
        let restored = reset.next(&mut fallback, None).unwrap();
        assert_eq!(
            restored.iter().map(|x| x.0).collect::<Vec<_>>(),
            [0, 2, 3, 4, 5, 6, 7, 8]
        );
        let second = picker.next(&mut plan, Some(camera(-4.))).unwrap().to_vec();
        assert!(second.iter().all(|(id, _)| id % 2 == 0));
        assert_eq!(plan[0], (1, 1));
        while picker.next(&mut plan, Some(camera(-4.))).is_some() {}
        assert_eq!(picker.passes, 2);
        plan.sort_unstable();
        assert_eq!(plan, (0..21).map(|i| (i, 1)).collect::<Vec<_>>());
    }
}
