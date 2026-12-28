//! 部署向导传入的单次预览。只限制视口中的构件，工作台仍保留完整房间树。
use super::{App, data, model_update_api, spatial_api};
use plant_ui::room_tree::{
    LARGE_LOAD_CONFIRM_THRESHOLD, RoomNodeId, TreeResponse, flatten_room_tree, merge_tree_leaves,
    pending_leaf_nodes_under, refnos_under,
};
use plant_ui::vm::RoomTreeConfirmVm;
use plant_ui_data::RefU64;
use std::collections::HashMap;

// 监控页和 Plant UI 可以在不同端口。随机校验码随本次预览传入，
// 只向一次性 MessagePort 回复加载计数，不访问 opener 或发送工程标识。
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(inline_js = r#"
let plantPreviewStatus;
function replyPlantPreview(event) {
    const data = event.data;
    const port = event.ports?.[0];
    if (!port || data?.type !== 'plant-preview-check' || data.id !== plantPreviewStatus.id) return;
    port.postMessage(plantPreviewStatus);
    port.close();
}
export function publishPlantPreview(id, state, loaded, total) {
    if (!plantPreviewStatus) window.addEventListener('message', replyPlantPreview);
    plantPreviewStatus = {type:'plant-preview-status', id, state, loaded, total};
}
"#)]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = publishPlantPreview)]
    fn publish(id: &str, state: &str, loaded: usize, total: usize);
}

#[cfg(any(test, target_arch = "wasm32"))]
fn guide_id(search: &str) -> Option<String> {
    super::query_value(search, "guide_id").filter(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// 每个关联构件只算一次。回执来自三维视口的实际可见网格，范围查询有结果还不够。
fn visible_members(
    members: &[RefU64],
    scopes: &HashMap<RefU64, Vec<RefU64>>,
    visibility: &HashMap<RefU64, super::ModelVisibility>,
) -> usize {
    members
        .iter()
        .filter(|target| {
            scopes.get(*target).is_some_and(|models| {
                models.iter().any(|model| {
                    visibility
                        .get(model)
                        .is_some_and(|v| v.visible && v.mesh_loaded > 0)
                })
            })
        })
        .count()
}

/// 只有首次连接的房间清单能触发一次，切换项目时与房间树一同清空。
#[derive(Default)]
pub(super) struct Preview {
    requested: Option<(RefU64, String)>,
    waiting: Option<RefU64>,
    pub frame: bool,
    /// URL 自动预览只看已生成的成果，即使用户平时启用了「显示时生成」也不写入。
    pub readonly: std::collections::HashSet<RefU64>,
    pub confirm: Option<(RefU64, Vec<RefU64>)>,
    message: Option<String>,
    receipt_id: Option<String>,
    members: Vec<RefU64>,
    progress: Option<(usize, usize)>,
}

impl Preview {
    pub fn initial(_room: Option<RefU64>) -> Self {
        #[cfg(target_arch = "wasm32")]
        return Self::from_query(&super::location_search(), _room);
        #[cfg(not(target_arch = "wasm32"))]
        Self::default()
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn from_query(search: &str, room: Option<RefU64>) -> Self {
        let mut preview = Self::default();
        if super::query_value(search, "show_room_model").as_deref() != Some("1") {
            return preview;
        }
        preview.receipt_id = guide_id(search);
        let dbnums = super::query_value(search, "dbnums").and_then(|raw| parse_dbnums(&raw));
        preview.requested = room.zip(dbnums);
        if preview.requested.is_none() {
            preview.message = Some("部署预览缺少有效房间或设计库，请从监控部署面板重新打开".into());
        }
        preview
    }

    fn publish(&self, _state: &str, _loaded: usize) {
        #[cfg(target_arch = "wasm32")]
        if let Some(id) = &self.receipt_id {
            publish(id, _state, _loaded, self.members.len());
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.publish("failed", 0);
        self.receipt_id = None;
        self.members.clear();
    }

    pub(super) fn cancel_confirmation(&mut self) {
        if self.confirm.take().is_some() {
            self.message = Some("已取消预览，请从监控部署面板重新打开".into());
            self.invalidate();
        }
    }

    pub fn note(&self, original: Option<String>) -> Option<String> {
        match (&self.message, original) {
            (Some(message), Some(note)) => Some(format!("{note} · {message}")),
            (Some(message), None) => Some(message.clone()),
            (None, note) => note,
        }
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
fn parse_dbnums(raw: &str) -> Option<String> {
    // 浏览器的 URLSearchParams 会对逗号转义。只允许十进制正整数，禁止空筛选回退到所有库。
    let mut seen = std::collections::BTreeSet::new();
    for item in raw.replace("%2C", ",").replace("%2c", ",").split(',') {
        if !item.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let dbnum: u32 = item.parse().ok()?;
        if dbnum == 0 || !seen.insert(dbnum) || seen.len() > 2000 {
            return None;
        }
    }
    Some(
        seen.into_iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(","),
    )
}

#[derive(serde::Deserialize)]
struct Page {
    #[serde(default)]
    leaf_pages: Option<usize>,
    #[serde(flatten)]
    tree: TreeResponse,
}

fn path(identity: &spatial_api::Identity, room: RefU64, dbnums: &str, page: usize) -> String {
    let tree = spatial_api::room_tree_path(identity, room, None);
    format!("{tree}&dbnums={dbnums}&leaf_page={page}")
}

fn targets(room: RefU64, tree: &TreeResponse) -> Result<Vec<RefU64>, String> {
    let root =
        flatten_room_tree(room, tree, None).ok_or("服务端未返回目标房间，请刷新房间清单后重试")?;
    if !pending_leaf_nodes_under(&root).is_empty() {
        return Err("房间构件未取齐，请检查模型服务版本后重试".into());
    }
    let mut refs = refnos_under(&root);
    refs.retain(|r| *r != room);
    if refs.is_empty() {
        return Err("该房间没有所选库的构件，请在监控部署面板换一个房间".into());
    }
    // 房间自己的墙面板与筛选出的构件共用一次显隐、一次取景。
    refs.push(room);
    Ok(refs)
}

pub(super) async fn members(
    base: &str,
    identity: &spatial_api::Identity,
    room: RefU64,
    dbnums: &str,
) -> Result<Vec<RefU64>, String> {
    let fetch = |page| async move {
        model_update_api::get::<Page>(base, &path(identity, room, dbnums, page))
            .await
            .map_err(|e| {
                format!(
                    "获取房间构件失败，请重试（{}）",
                    model_update_api::failure_of(&e).code
                )
            })
    };
    let Page {
        leaf_pages,
        mut tree,
    } = fetch(1).await?;
    for page in 2..=leaf_pages.unwrap_or(1) {
        let next = fetch(page).await?;
        if next.leaf_pages != leaf_pages || next.tree.total_count != tree.total_count {
            return Err("房间构件已变化，请重新打开预览".into());
        }
        tree = merge_tree_leaves(&tree, &next.tree);
    }
    targets(room, &tree)
}

impl App {
    /// 在一帧开头收完视口回执后检查。等范围查询、当帧待装入的模型和网格进度全部落定。
    pub(super) fn sync_deployment_receipt(&mut self) {
        let preview = &mut self.deployment_preview;
        if preview.receipt_id.is_none() {
            return;
        }
        if preview.members.is_empty() {
            if preview.progress.is_some_and(|(_, total)| total > 0) {
                return;
            }
            if preview.requested.is_some()
                && matches!(
                    self.room_tree.status,
                    plant_ui::room_tree::RootsStatus::Unavailable(_)
                        | plant_ui::room_tree::RootsStatus::Failed(_)
                )
                || (preview.requested.is_none()
                    && preview.waiting.is_none()
                    && preview.confirm.is_none())
            {
                preview.invalidate();
            } else if preview.progress.is_none() {
                preview.progress = Some((0, 0));
                preview.publish("loading", 0);
            }
            return;
        }
        let pending = !self.tree.eyes.querying.is_empty()
            || !self.tree.eyes.waiting.is_empty()
            || self.pending_models.is_some()
            || !self.pending_incremental_models.is_empty()
            || !self.pending_refreshes.is_empty()
            || self.latest_mesh_progress.is_some();
        let loaded = visible_members(&preview.members, &self.tree.eyes.scopes, &self.tree.eyes.actual);
        let total = preview.members.len();
        if pending && preview.progress == Some((loaded, total)) {
            return;
        }
        preview.progress = Some((loaded, total));
        if pending {
            preview.publish("loading", loaded);
            preview.message = Some(format!("预览构件已显示 {loaded}/{total}"));
        } else {
            preview.publish(if loaded == 0 { "failed" } else { "ready" }, loaded);
            preview.message = Some(if loaded == 0 {
                "未显示所选库的构件，请检查模型资源或换选房间".into()
            } else {
                format!("预览构件已显示 {loaded}/{total}，可在房间树切换房间")
            });
            // 保留校验码供切换项目时撤销旧回执，停止每帧遍历。
            preview.members.clear();
        }
        self.rebuild_room_tree();
    }

    pub(super) fn begin_deployment_preview(&mut self, room: RefU64) {
        let preview = &mut self.deployment_preview;
        let Some((_, dbnums)) = preview.requested.take_if(|(target, _)| *target == room) else {
            return;
        };
        if !self
            .room_tree
            .root(room)
            .is_some_and(|item| item.panel_count > 0)
        {
            preview.message = Some("目标房间不在册或没有墙面板，请在监控部署面板换一个房间".into());
        } else if self
            .bridge
            .req
            .send(data::Req::DeploymentRoom { room, dbnums })
            .is_err()
        {
            preview.message = Some("数据查询线程已停止，请刷新页面".into());
        } else {
            preview.waiting = Some(room);
            preview.frame = true;
            preview.message = Some("正在读取所选设计库的房间构件…".into());
        }
    }

    pub(super) fn receive_deployment_preview(
        &mut self,
        room: RefU64,
        result: Result<Vec<RefU64>, String>,
    ) {
        let preview = &mut self.deployment_preview;
        if preview.waiting.take_if(|r| *r == room).is_none() {
            return;
        }
        preview.message = None;
        let refs = match result {
            Err(message) => {
                self.logs.warn(&mut self.vm.logs, &message);
                preview.message = Some(message);
                return;
            }
            Ok(refs) => refs,
        };
        if refs.len() > LARGE_LOAD_CONFIRM_THRESHOLD {
            if self.room_tree_confirm.is_some() {
                preview.message = Some("已有加载操作等待确认，请稍后重新打开部署预览".into());
                return;
            }
            self.room_tree_confirm = Some(RoomTreeConfirmVm {
                id: RoomNodeId::Room(room),
                label: "房间墙面板及所选设计库的构件".into(),
                count: refs.len(),
            });
            preview.confirm = Some((room, refs));
            return;
        }
        self.show_deployment_preview(room, refs);
    }

    pub(super) fn confirm_deployment_preview(&mut self, id: &RoomNodeId) -> bool {
        let Some((room, refs)) = self
            .deployment_preview
            .confirm
            .take_if(|(room, _)| *id == RoomNodeId::Room(*room))
        else {
            return false;
        };
        self.supersede_camera_intents();
        self.deployment_preview.frame = true;
        self.show_deployment_preview(room, refs);
        true
    }

    fn show_deployment_preview(&mut self, room: RefU64, refs: Vec<RefU64>) {
        if self.deployment_preview.frame {
            self.space_current = Some(room);
            self.space_frame = Some(room);
        }
        if self.deployment_preview.receipt_id.is_some() {
            self.deployment_preview.members = refs.iter().copied().filter(|r| *r != room).collect();
        }
        if self.deployment_preview.frame {
            self.room_tree_frame = Some(refs.clone());
        }
        self.deployment_preview
            .readonly
            .extend(refs.iter().copied().filter(|target| {
                !self.tree.eyes.scopes.contains_key(target)
                    && !self.tree.eyes.querying.contains(target)
            }));
        self.set_model_visible(refs, true);
        self.settle_room_tree_frame();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn room() -> RefU64 {
        RefU64::from_two_nums(8000, 1)
    }

    #[test]
    fn only_an_explicit_preview_accepts_a_lowercase_nonce() {
        let id = "abcd0123456789efabcd0123456789ef";
        let query = format!("?guide_id={id}&dbnums=11");
        assert!(
            Preview::from_query(&query, Some(room()))
                .receipt_id
                .is_none()
        );
        assert_eq!(
            Preview::from_query(&format!("{query}&show_room_model=1"), Some(room()))
                .receipt_id
                .as_deref(),
            Some(id)
        );
        for invalid in [
            id.to_uppercase(),
            id[1..].into(),
            format!("{id}1"),
            "g".repeat(32),
        ] {
            assert!(guide_id(&format!("?guide_id={invalid}")).is_none());
        }
    }

    #[test]
    fn count_visible_members_only_after_rendering() {
        let member = RefU64::from_two_nums(8000, 2);
        let scopes = HashMap::from([(room(), vec![room()]), (member, vec![member, member])]);
        let mesh = super::super::ModelVisibility {
            visible: true,
            mesh_loaded: 1,
            mesh_failed: 0,
        };
        let mut visibility = HashMap::from([(room(), mesh)]);
        assert_eq!(visible_members(&[member], &scopes, &visibility), 0);
        for bad in [
            super::super::ModelVisibility {
                visible: false,
                ..mesh
            },
            super::super::ModelVisibility {
                mesh_loaded: 0,
                mesh_failed: 1,
                ..mesh
            },
        ] {
            visibility.insert(member, bad);
            assert_eq!(visible_members(&[member], &scopes, &visibility), 0);
        }
        visibility.insert(member, mesh);
        assert_eq!(visible_members(&[member], &scopes, &visibility), 1);
    }

    #[test]
    fn ordinary_room_links_never_load_a_model() {
        let normal = Preview::from_query("?tab=room_tree&room=8000_1&dbnums=11", Some(room()));
        assert!(normal.requested.is_none());
        assert!(normal.message.is_none());
        let valid = Preview::from_query("?show_room_model=1&dbnums=12%2C11", Some(room()));
        assert_eq!(valid.requested, Some((room(), "11,12".to_owned())));
        assert!(
            Preview::from_query("?show_room_model=1&dbnums=11", None)
                .message
                .is_some()
        );
        assert!(
            Preview::from_query("?show_room_model=1", Some(room()))
                .message
                .is_some()
        );
    }

    #[test]
    fn never_drop_the_filter_on_bad_input() {
        for raw in ["", ",", "1,1", "0", "-1", "+1", "4294967296", "1&x", "1,"] {
            assert_eq!(parse_dbnums(raw), None, "{raw}");
        }
        let limit = (1..=2000)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(parse_dbnums(&limit).as_deref(), Some(limit.as_str()));
        assert!(parse_dbnums(&format!("{limit},2001")).is_none());
    }

    #[test]
    fn every_page_keeps_the_database_filter_and_does_not_change_the_normal_path() {
        let id = spatial_api::Identity {
            project: "P".into(),
            ..Default::default()
        };
        let ordinary = spatial_api::room_tree_path(&id, room(), None);
        assert!(!ordinary.contains("dbnums"));
        assert_eq!(
            path(&id, room(), "11,12", 2),
            format!("{ordinary}&dbnums=11,12&leaf_page=2")
        );
    }

    #[test]
    fn only_complete_matching_trees_produce_a_room_with_members() {
        let mut page: Page = serde_json::from_value(json!({
            "leaf_pages":2, "leaves_inline":false, "total_count":2,
            "rooms":[{"refno":"8000_1","room_num":"R1","count":2,"specs":[
              {"spec_value":1,"count":2,"others":{"count":2,"by_noun":[
                {"noun":"PANE","min_distance":1.,"count":1,"elements":[{"noun":"PANE","distance":1.,"refno":"1100_3"}]},
                {"noun":"EQUI","min_distance":1.,"count":1}
              ]}}
            ]}]
        })).unwrap();
        assert_eq!(page.leaf_pages, Some(2));
        assert!(targets(room(), &page.tree).is_err());
        let more: TreeResponse = serde_json::from_value(json!({
            "rooms":[{"refno":"8000_1","room_num":"R1","count":2,"specs":[
              {"spec_value":1,"count":2,"others":{"count":2,"by_noun":[
                {"noun":"EQUI","min_distance":1.,"count":1,"elements":[{"noun":"EQUI","distance":1.,"refno":"1200_4"}]}
              ]}}
            ]}]
        })).unwrap();
        page.tree = merge_tree_leaves(&page.tree, &more);
        let refs = targets(room(), &page.tree).unwrap();
        assert_eq!(refs.len(), 3);
        assert!(refs.contains(&room()));
        assert!(refs.contains(&RefU64::from_two_nums(1100, 3)));
        assert!(refs.contains(&RefU64::from_two_nums(1200, 4)));
        assert!(targets(RefU64::from_two_nums(8000, 2), &page.tree).is_err());
        page.tree.rooms[0].specs.clear();
        assert!(targets(room(), &page.tree).is_err());
    }
}
