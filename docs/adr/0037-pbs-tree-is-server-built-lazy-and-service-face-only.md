# PBS 树是服务端建的，逐层懒加载，只在服务供数下有

状态：**已接受**（2026-11-26；用户 13:36「将PBS树的显示和操作功能，都移植到 ../plant-ui 这个里，和plant3d-web 一样实现PBS的查看功能等。」，
14:11「使用plannatator制定开发计划。」，14:20「按照推荐继续制定解决方案。」；计划 D1–D10 按推荐项实施）。
计划：`docs/plans/2026-11-26-pbs-tree-port-plannotator.md`。来源：plant3d-web 模型树「PBS」页签（`src/api/genModelV1PbsApi.ts` /
`src/composables/usePbsTree.ts` / `src/components/model-tree/PbsTreePanel.vue`），一字不改；服务端口径见 gen-model
`.planning/2026-11-25-pbs-tree` 与 `.planning/2026-11-26-pbs-acceptance`（CT-11 构件数、CT-13 交互）。
验证：`docs/evidence/2026-11-26-pbs-tree-port.md`。

## 背景

gen-model 建了一棵 PBS 树（`pbs` / `pbs_owner` 两张表：项目 → 厂房 → 机组 → 厂房号 → 层位 → 层 → 房间 → 专业 → … → 构件），
给了四条只读路由：`GET /api/v1/pbs/roots`、`/children?parent=pbs:<n>`、`/ancestors?refno=a_b`、`/refnos?node=pbs:<n>`。每个节点带
`element_cnt`（这一层下面一共多少构件），重建期间任一响应带 `rebuilding: true`。样例工程根下 18361 个构件，最深 12 层。

plant3d-web 把它做成模型树里的「PBS」页签：逐层懒加载、行尾「构件 N」、眼睛 / 选中 / 右键与房间树同手势、外部选中沿祖先链
展开。plant-ui 没有这棵树，也没有任何 `/api/v1/pbs/*` 调用。要定的和 ADR-0033 一样：不是树长什么样（照搬），而是
它在 plant-ui 里**落在哪、数据从哪来、显隐怎么说话**。

## 决定

### D1　单立一个 dock 面板「PBS 树」，跟在模型树、房间树后面同一组

`Pane::PbsTree`，缺省在左侧「模型树」「房间树」之后。理由同 ADR-0033 D1：plant-ui 的面板本身就是 dock 页签，再套一层
子页签是两套页签样式；PBS 树与房间树是两棵不同的树，不并。

### D2　只走服务供数；库供数 / 老服务端是一句明白的注释

树只从 gen-model 的四条路由来（`plant-ui-app/src/pbs_api.rs`，走与 `spatial_api` 同一套 `model_update_api` 包封），
不进读面。前端用 SurrealDB 再拼一遍是第二套口径。库供数下宿主不发请求，面板显「PBS 树只在服务供数下有…」；
老服务端（`/pbs/roots` 404）是「当前服务端没有 PBS 接口」；两者都带一枚「重试」（ADR-0026：缺的格要标出来）。

### D3　层次、文案、顺序、搜索照搬；窄面板横向滚动不截断

节点身份就是服务端的 `pbs:<n>`（`PbsNodeId`）。构件行写「类型 名字」（去掉开头的 `/`；名字已是「类型 …」如
`CAP 1` 就不重复；支吊架下 `name` 等于 `noun` 如 `STRU` 时写 `STRU <refno>` 避免 `STRU STRU` 重复并保持可区分），
房间行只写房号、带「房间」标签，骨架行只写名字；行尾「构件 N」只在能展开的行上（旧版服务端退回子节点数）；
顺序是服务端给的顺序；搜索只过滤已经取过的层（匹配原始名、展示名与 `refno`），命中节点连同祖先留下、祖先自动展开，
不跨层深搜。列表使用 `ScrollArea::both()` 并按可见行深度与字长给足最小内容宽，在 1080p / 4K 缩放的窄面板下横向滚动，
不把房号或深层分支名挤丢。

### D4　眼睛读三维的实际可见性，按顶层构件根只读查询，空几何不锁死半可见

与 ADR-0016、ADR-0033 D4 同一条房规：行上画的是 View3d 的实际可见性回执，没加载的是「未加载」。问过 `refnos`
清单的节点优先按服务端给的顶层构件根 `root_refnos`（老服务端由本地父子边收敛）查 `ModelScopes` 并聚合，避免对父容器与
子构件重复发几百次请求；已查证无独立几何的空构件（如 `ATTA`）不计入分母，不把整间房永久拖成 `Partial`；当范围内无未加载
亦无已隐藏几何时，再点眼睛直接切换为隐藏（0 网络请求只隐藏已装模型），杜绝重复弹出 > 200 确认框的死循环。显示链路遵守
ADR-0030 只读已生成产物，不触发默认重新生成。

### D5　右键落到既有动作上，聚焦与隔离经 `model_scopes` 展开深层几何

聚焦（节点目标连同 `model_scopes` 已解析几何叶子的并集盒 `FocusGroup`，一个都没加载就提示先加载）· 隔离（同并集配
`Isolate{RefnoOrOwner}`）· 取消隔离（`ExitIsolate`）· 显示 / 隐藏（同眼睛）· 加载模型（N 个构件；= 显示 + 范围回包落地后
取景，> 200 先确认）；构件行多「查看关联房间」（`ShowRooms`）「查看属性」（`SelectElement` + 属性面板）「复制 REFNO」；
房间行多「在房间树查看」（`RevealRoomInTree`）与「聚焦房间（房间视图）」（`FocusRoom`）。

### D6　选中双向联动；切回页签与首次就绪补做定位，非 PBS 构件 404 静默

树内点选（单点 / Ctrl / Shift）把构件行的 refno 写全局 `Selection`（Ctrl 取消最后一项构件选中时同步清空全局选中）；
只选了骨架 / 房间行时全局选中不动。面板在前台且树就绪时（含先在模型树 / 三维选中再切到 PBS 树页签、以及首次拉根刚就绪时），
只要全局主选中未对齐就问 `ancestors` 沿路逐层展开、单选并滚到可见；不在 PBS 树覆盖范围内的构件（如土建 SITE、未配专业码的 ZONE，
服务端回 404 `not_found`）静默收口，不刷告警日志。

### D7　取数按需、缓存跟 `/health.pbs` 版本失效；服务地址热更新生效

面板第一次画出来才拉根；点开才取一层，同一节点只取一次；错误分型区分裸 404 `route_missing`（缺接口提示升级服务端）与带包封
404 `not_found`（节点不在树里）。复用常驻 `QueuePoll` 的 `/api/v1/health.pbs`：跨端触发重建时立即进 `Rebuilding`，
回执 `(started_at, finished_at)` 换代时自动清缓存重取，上次重建失败导致空树时透出失败阶段与原因。运行时修改设置里的
模型服务地址同步刷新全局 `base_url` 并重置 PBS 树。

### D8　宿主代码单放 `pbs_host.rs`

宿主一侧的方法（取数、挂起动作、执行、联动、轮询、展平）写在 `plant-ui-app/src/pbs_host.rs` 的 `impl App` 里，
状态收在一个 `PbsHost` 字段；`main.rs` 只留挂钩（回包分派、命令分派、选中联动、重置、可见性回执后重展平、帧末结算、
取景意图收口）。这是施工时的一条纪律：同一时间别的改动也压在 `main.rs` 上，合并时冲突面只剩这几处挂钩。

## 后果

- gen-model / plant3d-web 一字不改；两端看到的是同一棵树。
- 新开的树整棵显「未加载」，与 plant3d-web 的缺省全亮不同（D4 有意为之）。
- PBS 树的已知限制照样带过来：空房间（专业分类口径）、按房号建的支吊架分组、构件数按后端进程缓存（gen-model
  `.planning/2026-11-26-pbs-acceptance/验收说明.md` §6）。
- 部署面板的「PBS 树」重建卡片（触发重建、回执、阶段条）不在这一次（计划 D9）。
