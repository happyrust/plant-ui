# PBS 树（plant3d-web「PBS」页签）移植 plant-ui 开发计划

日期：2026-11-26；状态：**已定案，施工中**（用户 2026-11-26 13:36「将PBS树的显示和操作功能，都移植到 ../plant-ui 这个里，和plant3d-web 一样实现PBS的查看功能等。」，
14:11「使用plannatator制定开发计划。」；计划在 plannotator 评审页打开后，用户 14:20 在聊天里回「按照推荐继续制定解决方案。」，
D1–D10 按推荐项实施；评审页未操作）。施工分支 `feat/pbs-tree`（worktree `D:/work/plant-code/old/plant-ui-pbs`，从 master `7f0e7d261` 拉），
本地提交、不推送。

## 当前基线

仓库：`D:/work/plant-code/old/plant3d-web`（来源，一字不改；PBS 页签在 `pbs/acceptance-0.2.12` 与 `main` 上）+ `D:/work/plant-code/old/plant-ui`（落点）。
服务端是 gen-model 的 PBS 路由（`pbs/acceptance-0.1.55`，新站点 `192.168.150.15:8422` 跑的就是它），不动。

### 来源侧：plant3d-web 已经做成、这次照搬口径的东西

「PBS」是模型树面板里与「PDMS」「房间」并列的第三个页签（gen-model 计划 `.planning/2026-11-25-pbs-tree`、
`.planning/2026-11-26-pbs-acceptance` 的 CT-11 / CT-13）：一棵服务端建好的 PBS 树（项目 → 厂房 → 机组 → 厂房号 → 层位 → 层 →
房间 → 专业 → … → 构件），**逐层懒加载**。样例工程根节点「构件 18361」，最深 12 层。

| 文件 | 内容 | 要搬的核心 |
|---|---|---|
| `src/api/genModelV1PbsApi.ts` | 四条只读路由：`GET /api/v1/pbs/roots`、`/children?parent=pbs:<n>`、`/ancestors?refno=a_b`（`{path, complete}`）、`/refnos?node=pbs:<n>`（`{node, count, refnos[]}`）；节点 `{id, name, noun, refno (a_b 或 null), children_cnt, element_cnt, kind (fixed / room / element)}`；任一响应带 `rebuilding: true` = 重建中 | 契约照搬 |
| `src/composables/usePbsTree.ts` | 点开才取一层、同一节点只取一次，取失败记在节点上、收起再点开重试；搜索只按名字过滤已经取过的层（命中节点连同祖先留下、祖先自动展开，不跨层深搜）；`rebuilding` 时整棵清掉、显「重建中」、页签在前台时 5 秒再问一次根；眼睛 / 选中 / 隔离 / 聚焦与房间树同手势，节点下的构件 refno 问 `refnos`（每代树每节点只问一次）；外部选中 → `ancestors` → 沿路展开、选中、滚到 | 状态语义照搬（眼睛除外，见 D4） |
| `src/components/model-tree/PbsTreePanel.vue` | 行沿用 `ModelTreeRow`：构件行「类型 名字」、房间行带「房间」标签、行尾「构件 N」（只在能展开的行上）；右键：聚焦飞行 · 隔离 · 取消隔离 · 显示 · 隐藏 · 加载模型（N 个构件）；构件行多「查看关联房间」「查看属性」，房间行多「查看所属房间」；显示 / 加载超过 200 个先确认；取失败的节点原因列在树上方 | 菜单项与门槛照搬 |

### 落点侧：plant-ui 现状

- 已有一棵同类的树可以照抄骨架：房间树（ADR-0033，2026-10-25 从 plant3d-web 移植）。状态机 `crates/plant-ui/src/room_tree.rs`
  （`RoomTreeModel`，不做 IO）、绘制层 `workbench/room_tree.rs`（虚拟滚动的 `tree_row_ui`、搜索框、失败条、右键、> 200 确认框）、
  取数 `plant-ui-app/src/spatial_api.rs`（`model_update_api::get` + 错误分型）、宿主接线在 `plant-ui-app/src/main.rs` 的 `room_tree_*` 一组方法
  （取数、挂起动作、`set_model_visible`、`FocusGroup`、`Isolate`、外部选中联动）。
- 眼睛的房规（ADR-0016、`CONTEXT.md`「实际可见性」）：只读 View3d 的实际可见性回执；没装进场景是「未加载」，不是隐藏。
- 「显示」只读已生成的产物（ADR-0030）：眼睛、加载模型都是显示，不触发生成。
- plant-ui 目前**没有**任何 `/api/v1/pbs/*` 调用。
- master 主目录（`D:/work/plant-code/old/plant-ui`）此刻有别人没提交的改动压在 `main.rs`、`vm.rs`、`room_tree.rs`、`lib.rs` 等文件上
  （19 个已改文件，13:30 还在动），所以本计划在单独的 worktree 施工。

## 决策摘要（推荐项在前）

| 编号 | 决策 | 推荐与理由 |
|---|---|---|
| D1 落点 | (a) **新增 dock 面板「PBS 树」**（`Pane::PbsTree`），缺省与「模型树」「房间树」同一侧同一组页签；(b) 在模型树面板里自画子页签；(c) 并进房间树 | **(a)**：理由同 ADR-0033 D1——plant-ui 的面板本身就是 dock 页签，再套一层是两套页签样式；PBS 树与房间树是两棵不同的树 |
| D2 供数 | (a) **只走服务供数**（gen-model 四条 PBS 路由），库供数下面板一句注释；老服务端（`/pbs/roots` 404）也是注释态；(b) 库供数直读 SurrealDB 的 `pbs` 表 | **(a)**：PBS 树是 gen-model 建的（`pbs` / `pbs_owner` 两张表 + 构件数缓存），前端再拼一遍就是第二套口径；ADR-0026 要求缺的格标出来，所以是一句明白的注释，带「重试」 |
| D3 树形与文案 | 层次、行文案（构件行「类型 名字」、房间行「房间」标签、行尾「构件 N」只在能展开的行上）、顺序（服务端给的顺序）、搜索（只过滤已取过的层）**全部照搬**；行沿用 `tree_row_ui`（「构件 N」走 `meta`，「房间」走 `tags`） | 这是「显示功能」本身，不重新设计；两端看到的是同一棵树 |
| D4 眼睛 | (a) **读 View3d 的实际可见性**：构件行按 refno；非构件行问过 `refnos` 清单的按清单聚合成 全 / 半 / 无，没问过的按已取到的子行聚合，都没有就是「未加载」；点眼睛 = 问 `refnos` → `set_model_visible`，显示超过 200 个先确认，隐藏不问；(b) 照 plant3d-web 自维一份勾选表、缺省全亮 | **(a)**：plant-ui 的房规（ADR-0016、ADR-0033 D4），另记勾选表会和模型树、房间树说两套话。代价是新开的树整棵显「未加载」，和 plant3d-web 的缺省全亮不一样——有意为之 |
| D5 右键菜单 | 照搬并落到既有动作：聚焦（已加载几何的并集盒 `FocusGroup`，一个都没加载就提示先加载）· 隔离（`Isolate{RefnoOrOwner}`）· 取消隔离（`ExitIsolate`）· 显示 / 隐藏（同眼睛）· 加载模型（N 个构件；= 显示 + 落地后取景，> 200 先确认）；构件行：查看关联房间（`ShowRooms`）· 查看属性（`SelectElement` + 聚焦属性面板）· 复制 REFNO；房间行：在房间树查看（`RevealRoomInTree`，即 plant3d-web 的「查看所属房间」）· 聚焦房间（房间视图，`FocusRoom`） | 不另造动作；模型类动作吃 `live` 门禁（没有渲染器不摆），同房间树 |
| D6 选中联动 | 树内点选（单点 / Ctrl / Shift，与模型树同手势）把构件行的 refno 写全局 `Selection`，只选了非构件行时全局选中不动；外部选中变了、面板在前台时问 `ancestors?refno=`，沿路逐层取、展开、选中、滚到可见；`complete=false`（回不到根）只在日志里说一句 | 同 plant3d-web。与房间树 D6 不同的是 PBS 有 `ancestors` 路由，所以会为它去取没展开的层 |
| D7 取数与缓存 | 面板第一次成为活动页签才拉根；点开才取一层，同一节点只取一次，缓存到「刷新」或换接入点；节点下 refno 清单按节点缓存；取失败的节点原因列在树上方，收起再点开重试；任一响应 `rebuilding: true` → 整棵清掉、显「重建中」，面板在前台时每 5 秒再问一次根 | 照搬；IO 全在宿主数据线程，状态机不做 IO，绘制层只拿展平好的行 |
| D8 两端 | PC 先跑通并验收（连新站点 8422）；HTTP 走 `ehttp`（与房间树同一套），两端共用；Web 端（wasm）做浏览器验收 | 同 ADR-0033 D8 |
| D9 非目标 | 部署面板 / 任务队列里的「PBS 树」重建卡片（触发重建、回执、阶段条）；模型树本身的改动；gen-model / plant3d-web 一字不改；把新 wasm 发到站点（换 gen-model 编进后端的 plant-ui 文件、出 r5 包、升级站点）——看过效果再单独定 | 用户要的是「查看功能等」；重建入口 plant3d-web 的部署面板已有 |
| D10 施工方式 | 单独 worktree `plant-ui-pbs`（分支 `feat/pbs-tree`）；PBS 代码放新文件（`plant-ui/src/pbs_tree.rs`、`workbench/pbs_tree.rs`、`plant-ui-app/src/pbs_api.rs`），共享文件（`lib.rs`、`vm.rs`、`workbench/mod.rs`、`panes.rs`、`main.rs`、`data.rs`、`sim.rs`）只做追加；本地提交、不推送；单独的编译输出目录，不覆盖 `D:/Rust/target/debug/rs-plant.exe` | 主目录有人在改同一批文件；合并时冲突面只剩几处追加的段落 |

## 实施阶段

### 阶段一：契约与数据（不动 UI）

1. `plant-ui/src/pbs_tree.rs`（新，纯逻辑）：四条路由的 serde 结构（照 `genModelV1PbsApi.ts`，一字不增减）；节点身份 `PbsNodeId`；
   状态机 `PbsTreeModel`：根 / 各层子节点缓存、展开 / 在途 / 失败、过滤（只过滤已取过的层，命中连祖先、祖先自动展开）、选中（单 / Ctrl / Shift）、
   refno 清单缓存、`rows(eyes)` 展平（含眼睛聚合）、`reveal_path(path)`、`rebuilding` 清树。单测照 plant3d-web `usePbsTree.test.ts` 的用例改写。
2. `plant-ui-app/src/pbs_api.rs`（新）：四条路由的取数与错误分型（够不着 / 老服务端没有路由（roots 404）/ 节点不在树里（children、refnos 404）/ 其余服务端错误），
   复用 `model_update_api` 的 `get` / `urlencode` / `failure_of` / `endpoint_missing`；单测钉路径与分型。
3. `data.rs`：`Req` / `Evt` 各加四条 PBS 取数（带 epoch，刷新 / 换接入点后迟到的回包丢掉）；`sim.rs` 加一份小剧本（几层骨架 + 一间房 +
   构件，含一个超过 200 个构件的节点、一个取失败的节点），供独立壳截图。

### 阶段二：面板与宿主

4. 契约：`vm::PbsTreeVm`（Idle / Loading / Rebuilding / Unavailable(原因) / Failed(原因) / Ready{rows, filter, errors, reveal, confirm}）与 `PbsTreeRowVm`；
   `Cmd::PbsTree(PbsTreeAction::{Load, Refresh, SetFilter, ToggleExpand, Select, SetVisible, Focus, Isolate, LoadModels, CancelConfirm})`。
5. `Pane::PbsTree`（标题「PBS 树」），缺省布局在左侧「模型树」「房间树」之后；`workbench/pbs_tree.rs`：搜索框 + 刷新 + 状态行、失败条、
   虚拟滚动行（行 id 按节点身份定死）、手势同房间树、> 200 确认框、注释态（库供数 / 老服务端 / 重建中）。
6. 宿主（`main.rs` 追加一组 `pbs_tree_*`）：取数与缓存；挂起动作（refno 清单没到先挂着，到了再做）；眼睛读 `TreeModel::visibility_for`；
   显隐 / 隔离 / 聚焦 / 加载转成既有 `ModelAction`；选中写 `Selection`；外部选中 → `ancestors` → 逐层展开；房间行「在房间树查看」接
   `reveal_room_in_tree`；重建中 5 秒轮询（面板在前台才问）。

### 阶段三：验收

7. `cargo test -p plant-ui -p rs-plant` 全绿、`cargo clippy -p plant-ui -p rs-plant --all-targets` 无告警；关键用例先红后绿（逐层取数只取一次、
   眼睛聚合、过滤保祖先、`rebuilding` 清树、外部选中沿路展开、> 200 确认）。
8. 独立壳（`PLANT_UI_SIM=1`）截图：根、逐层展开、搜索、右键菜单、确认框、注释态。
9. 桌面版连新站点后端（`PLANT_MODEL_API_URL=http://192.168.150.15:8422`），`inspect` 探针走一遍：根「构件 18361」，展开到
   1RX / 5层 / R512 / 工艺支架 / CAP 1 与 plant3d-web 逐行一致；眼睛显示 / 隐藏、隔离、聚焦、加载模型在三维里的结果截图；三维点选一个构件，PBS 树沿路展开到它。
   探针注不进修饰键（房间树同样），Ctrl / Shift 多选只有单测证据。
10. Web 端：release wasm 本地起页面，在 ego lite 里同一条路走一遍（只留证据，不发到站点）。
11. 证据 `docs/evidence/2026-11-26-pbs-tree-port.md`；ADR-0037（「PBS 树是服务端建的、逐层懒加载、只在服务供数下有」）；`CONTEXT.md` 补词条「PBS 树」；
    `CHANGELOG.md` 一条。

## 风险

- **主目录在改同一批文件**：合回 master 时 `main.rs` / `vm.rs` / `lib.rs` / `workbench/mod.rs` 可能冲突。PBS 代码放新文件、共享文件只追加，
  冲突面就是这几处追加的段落；什么时候合、怎么合由用户定。
- **磁盘与编译**：单独的编译目录要从头编 Bevy（D 盘剩 31 GB）。空间不够就改 E 盘；编译并发照 `.cargo/config.toml` 的 `jobs = 8`。
- **大节点**：根下 18361 个构件，眼睛 / 隔离 / 加载在大节点上要问一次 `refnos`（约 1.8 万条、几百 KB），宿主按 refno 查表聚合眼睛；
  显示 / 加载超过 200 个先确认。
- **眼睛与 plant3d-web 不一致**：新开的树显「未加载」（D4 有意为之）。
- **站点上暂时看不到**：站点的 plant-ui 网页版是 gen-model 编进后端的那一份，这次不换（D9）。
- **服务端口径照搬**：PBS 树的已知限制（空房间、按房号建的支吊架分组、构件数缓存）一并带过来，见 gen-model
  `.planning/2026-11-26-pbs-acceptance/验收说明.md` §6。

## 进度（2026-11-26）

阶段一二按计划落地（`74060a320`），阶段三的 7–9 与 11 已做，证据 `docs/evidence/2026-11-26-pbs-tree-port.md`。与计划的出入：

- **显示 / 加载超 200 的确认在清单到了之后弹**：按节点下真正问到的 refno 个数判（不靠 `element_cnt`，旧服务端没有那一格也一样准），
  代价是点下去到弹框之间多一次很快的取数。
- **独立壳截图（阶段三第 8 条）没单做**：桌面版直接连新站点，根 / 展开 / 搜索 / 右键 / 确认框都在真数据上截了图；独立壳剧本（`pbs_api::sim`）
  由单测钉住自洽，仍可用 `PLANT_UI_SIM=1` 看失败条与大节点。
- **网格目录**：worktree 里没有 `web/public/assets/meshes`，实机验收时加了一个指向 `gen-model/assets/meshes` 的 junction（与主目录同一处，
  只读、不入库）；少数构件的网格不在里面，日志报「mesh 文件加载失败」，与 PBS 无关。
- **没验到的**：Ctrl / Shift 多选（探针注不进修饰键，单测覆盖）；「重建中」在站点上的实机画面（没去动站点触发重建，单测覆盖）。
- **第 10 条 Web 端**：已做（证据 §3）。本机没有 zig、VS 自带 clang 不带 wasm32，ring 改用 `D:/LLVM` 的 clang 18；产物放草稿目录，
  没动 `web/public/pkg`。临时服务只供页面与 wasm，其余请求转给新站点后端，与站点自己提供网页版同一份配置。
