# PBS 树（plant3d-web「PBS」页签移植）· 验证记录（ADR-0037）

计划：`docs/plans/2026-11-26-pbs-tree-port-plannotator.md`。决策：`docs/adr/0037-pbs-tree-is-server-built-lazy-and-service-face-only.md`。
来源：plant3d-web `src/api/genModelV1PbsApi.ts` / `src/composables/usePbsTree.ts` / `src/components/model-tree/PbsTreePanel.vue`（一字不改）。
工作树：`D:/work/plant-code/old/plant-ui-pbs`（分支 `feat/pbs-tree`，从 master `7f0e7d261` 拉），2026-11-26 14:20–15:00（UTC+8）。

## 1. 自动化

- `cargo test -p plant-ui -p rs-plant`：**284 / 295 passed，0 failed**（另有 doctest 与两个集成测试各 1 例通过）。新增：
  - `pbs_tree::tests` 10 例：服务端形状的 JSON 能解（缺 `element_cnt` 的旧服务端、不认得的 `kind`）；行名（「类型 名字」、
    `CAP 1` 不重复、房间行不带 FRMW、没名字退回 refno）；行尾「构件 N」只在能展开的行上、旧服务端退回子节点数；一层只取一次、
    取失败收起再点开重试；`rebuilding` 清树保留过滤词；搜索只看取过的层、命中连祖先、祖先自动展开；眼睛（构件按 refno，
    问过清单的按清单聚合，没问过的按自己与已取到的子行聚合，在途方向）；没有子节点的构件就是自己的清单；单点 / Ctrl / Shift
    选中只写构件行的 refno；外部选中沿路逐层取、过滤词挡住目标就清、路对不上就作废。
  - `workbench::pbs_tree::tests` 2 例（无头真画）：行名、「构件 N」、「房间」标签、状态行与失败条画得出来且不发命令；Idle 拉根、
    重建中 / 不可用是一句注释。
  - `pbs_api::tests` 3 例：节点 id 转义（`pbs%3A…`）与 `a_b` refno；`roots` 404 = 老服务端、其余 404 = 节点不在、超时 = 够不着；
    独立壳剧本自洽（根的构件数 = 清单长度、大节点过 200、祖先链走得通）。
- 先红后绿（变异后跑对应用例、再逐字节还原）：
  - 眼睛不读 refno 清单（只按已取到的子行）→ `eyes_read_refnos_…` 红（根应全显示，得半可见），`mutation-eye-ignores-refnos.log`；
  - 外部选中不清挡住目标的过滤词 → `reveal_fetches_…` 红，`mutation-reveal-keeps-filter.log`。
- `cargo clippy -p plant-ui -p rs-plant --all-targets`：退出 0；四个新文件没有告警，共享文件里的告警都是原有代码（行号被追加推后）。
- `rustfmt --check`：四个新文件干净；共享文件里追加的段落干净（剩下的差异都在原有代码上）。

## 2. 桌面版连新站点后端（服务供数）

debug `rs-plant.exe`（worktree 自己的 `target`）带 `PLANT_MODEL_API_URL=http://192.168.150.15:8422`（新站点
`AvevaMarineSample-PBS-r3`，后端 `0.1.55+g8a69e1a5347e`）、`PLANT_READ_FACE=service`、`PLANT_UI_SETTINGS_FILE` 指到草稿目录（不碰本机存下的设置）、
`EGUI_INSPECTION=127.0.0.1:5731`；网格目录用 worktree 里一个指向 `gen-model/assets/meshes` 的 junction（与主目录同一处，只读）。
用同仓 `inspect` 探针驱动（tree / click / type / key / scroll / shot）。图在 `docs/evidence/2026-11-26-pbs-tree-port/`。

| 画面 | 图 | 看到的 | 判 |
|---|---|---|---|
| 页签与根 | `02-expanded-to-cap1.png` | 左侧「模型树 ｜ 房间树 ｜ PBS 树 ｜ 管段」；状态行「根下构件 18361 · 点开才取一层，搜索只看已展开的层」；根「"华龙一号" 标准SSC结构 构件 18361」 | ✓ |
| 逐层展开到 CAP 1 | `02-expanded-to-cap1.png` | 按箭头点 11 层共 14 秒：安装厂房 → NI → 一号机组 → 1RX → 安装层位 → 5层（4482）→ R512（房间，485）→ 工艺布置专业（485）→ 工艺支架（157）→ BRAN Copy-of-1WCC1135/B1（1）→ CAP 1。楼层 248 / 1459 / 451 / 3924 / 2645 / 4482、房间 R501 821 / R510 68 / R511 34 / R512 485、工艺管道 328、支吊架分组「R512」155、空专业「构件 0」，与 plant3d-web 同一站点逐行一致；没有子节点的行（土建子项、工艺设备、CAP 1）不写数 | ✓ |
| 单击选中 | — | 点 CAP 1 行：属性面板头「CAP 24383_101197」、OWNER 24383/101196、状态栏「=24383/101197」 | ✓ |
| 构件行右键 | `03-cap1-context-menu.png` | 聚焦 · 隔离 · 取消隔离 ｜ 显示 · 隐藏 · 加载模型（1 个构件）｜ 查看关联房间 · 查看属性 · 复制 REFNO | ✓ |
| 加载模型 | `04-cap1-loaded.png` | 日志「PBS 树：加载 CAP 1 下 1 个构件的模型」→「开始查询并显示模型：1 个目标」→「查询到 1 个元素、1 个网格实例」→「模型显示完成」；三维里 CAP 上屏并取景；CAP 1 行眼睛「已显示」，祖先行半可见；属性面板房间芯片 R512 | ✓ |
| 眼睛显示超 200 的房间 | `06-r512-show-confirm-dialog.png` | 点 R512 的眼睛：先问清单，再弹「显示数量较多——「R512」下有 485 个构件（超过 200 个），显示可能要等一会儿。继续吗？」 | ✓ |
| 确认后显示 | `07-r512-shown.png` | 「显示 485 个」后这间房的管道 / 支架上屏，相机不动（眼睛不取景）；R512 行半可见（有的构件「范围内没有已生成的模型」） | ✓ |
| 隔离 | `08-isolate-process-supports.png` | 工艺支架右键「隔离」：管线都藏了，只剩这一枝（BRAN / CAP 与支架） | ✓ |
| 取消隔离 + 聚焦 | `09-r512-focused.png` | R512 右键「取消隔离」再「聚焦」：管线回来，相机拉远取景到这间房已加载的全部构件（一格 2 m） | ✓ |
| 外部选中联动 | `10-external-select-reveal.png` | 标题栏搜索框输入 `24383/75433` 回车（R510 下的阀门，树上 R510 没展开过）：PBS 树问祖先链、逐层取并展开 R510 → 工艺布置专业 → 工艺管道 → BRAN 1RCV0520-21.3-VMC1-R41-R510/B1，选中「VALV 1RCV520VP」并滚到面板中间；属性面板「VALV /1RCV520VP」、房间芯片 R510 | ✓ |
| 搜索 | `11-filter-r51.png` | 输入「R51」：只留 R510 / R511 / R512、名字里带 R510 的两根 BRAN、支吊架分组「R512」及它们的祖先，祖先自动展开；清空后回到 32 行 | ✓ |
| 房间行「在房间树查看」 | `12-reveal-room-in-room-tree.png` | 切到「房间树」面板，定位到「R512 · /1RX-RM05-R512」 | ✓ |

没有在桌面版里验到的：

- **Ctrl / Shift 多选**：探针只把修饰键写在指针事件上，不写 egui 的 `RawInput.modifiers`（房间树证据 §2 同一条）。区间 / 加减的语义由
  `pbs_tree::tests::selection_writes_element_refnos_only_and_follows_the_tree_gestures` 覆盖。
- **重建中**：需要在站点上真触发一次 PBS 重建，没做；`rebuilding` 清树由单测、注释态由无头画图单测覆盖。
- **网格加载失败**：显示 R512 时日志有 20 条「mesh 文件加载失败：N 个」——桌面版从本地网格目录读文件，
  `gen-model/assets/meshes` 里缺这些构件的网格；与 PBS 无关（显示指令与范围查询都正常）。
- 显示链路对「范围里没有已生成模型」的构件走了既有的「默认重新生成」（日志「生成完成，1 个生成根（重算 0、命中 1）」），
  那是 plant-ui 原有的显示行为，PBS 树没有另开路径。

## 3. Web 端（release wasm，ego lite）

做法：与 `scripts/build-wasm.ps1` 同一套工具链，ring 用 `D:/LLVM/bin/clang.exe`（clang 18.1.8，带 wasm32；VS 自带的 clang 没有 wasm32，本机没有 zig），
`cargo build -p rs-plant --target wasm32-unknown-unknown --release`（7 分 49 秒）+ `wasm-bindgen 0.2.126 --target web`，产物放草稿目录
（**没动仓里的 `web/public/pkg`**）。一个临时 node 服务只供 `index.html` / `pkg/*` / 字体贴图，其余请求（`config.json`、`/api/*`、
`/assets/*`）原样转给新站点后端 8422——与站点自己提供 plant-ui 网页版同一份配置（`model_api_url` 空 = 同源）。ego lite 驱动，
视口 2772×1114 CSS 像素，ppp = 1，行与箭头的逻辑坐标与桌面版同一套。

- 点「PBS 树」页签后浏览器发出 `GET /api/v1/pbs/roots -> 200`；按箭头逐层点开 11 层，发出 11 条
  `GET /api/v1/pbs/children?parent=pbs%3A… -> 200`，节点与桌面版同一条路（`web-pbs-requests.log`）。
- `web-01-expanded-to-cap1.png`：根「构件 18361」→ … → 5层 4482 → R512（房间，485）→ 工艺支架 157 → BRAN Copy-of-1WCC1135/B1 → CAP 1，
  与桌面版逐行相同；页面宽，深层行名完整。
- `web-02-cap1-context-menu.png`：单击 CAP 1 选中、右键弹出 聚焦 · 隔离 · 取消隔离 ｜ 显示 · 隐藏 · 加载模型（1 个构件）｜ 查看关联房间 …。
- 没做：网页版里的三维显示与外部选中（与桌面版同一份宿主代码，桌面版 §2 已验）；把新 wasm 发到站点（计划 D9）。

## 3.5 审核修复与 AIOS 部署监控面板 + ego lite 全链路回归（2026-11-26 复验）

经交叉审核 `plant-ui`（`feat/pbs-tree`）与 `gen-model`（`pbs/acceptance-0.1.55`）并在真实 `1524×728`（250% DPI）视口下经 **AIOS 部署监控面板**（`127.0.0.1:8601` → `rs-server` `127.0.0.1:9498` → 后端 `127.0.0.1:8422`）驱动 `ego lite` 走查，补齐并闭环了以下问题：

1. **眼睛半可见死循环与请求风暴收敛**：后端 `/api/v1/pbs/refnos` 增补顶层构件根 `root_refnos`（`R512` 从 485 个全层级节点收敛为 70 个顶层构件根），前端显示链路加 `readonly_targets` 只读门禁（0 次 `/model/generate`）并在聚合时剔除查空无几何节点。实测 `R512` 显示请求从 509 次 `/model/records` + 24 次 `/model/generate` 降至 **70 次 `/model/records` + 0 次生成**；补齐站点静态网格目录 Junction 后 **186 个网格全部 200 上屏渲染、0 个 404**（`web-07-r512-3d-rendered.png`）；第二次点击 `R512` 眼睛 **0 弹窗、0 网络请求瞬时隐藏全部 425 个目标**（`web-08-r512-second-eye-hidden.png`）。
2. **切回页签与首次拉根联动**：补齐 `synced_selection` 帧同步。实测在「模型树」执行 `=24383/75433` 后切到「PBS 树」页签，自动发 `roots` + `ancestors` + 11 层 `children` 展开定位到 `VALV 1RCV520VP`（`web-04-tab-switch-auto-reveal.png`）。
3. **高分屏窄面板横向滚动与 `STRU` 行名去重**：`ScrollArea::both()` + `min_content_width` 保留完整房号与分支名，支吊架 `name == noun` 改写为 `STRU 24383/69063`（消除 `STRU STRU`，`web-05-stru-label-dedup.png`）。
4. **404 精确分型与非 PBS 构件静默**：区分 `ROUTE_MISSING` 与 `not_found`，实测选中土建 `=9304/2` 时 PBS 树 **0 条 `WARN` 日志**（`web-06-non-pbs-silent-404.png`）；后端 `/api/v1/pbs/children` 缺父节点改回 404。
5. **过滤空节点、多选批量右键菜单与整树核对告警**：头部新增「过滤空节点」复选框，勾选后立即隐去 `土建子项`、`1LR` 等 `构件 0` 空分支（`web-09-before-hide-empty.png` → `web-10-after-hide-empty.png`）；在 `ego lite` 中通过 `Shift` 连选 `0层`、`1层`、`2层` 三行后右键，菜单保留 3 行选中并展示 `聚焦 / 隔离 / 显示 / 隐藏 / 加载模型（已选 3 项）`（`web-11-multiselect-batch-menu.png`）；`/api/v1/health.pbs.reinit.integrity` 异常（未挂入构件或悬空边）同步透出到面板头部告警行。
6. **自动化复跑**：`cargo test -p plant-ui -p rs-plant` 全部通过、0 失败；`cargo clippy -p plant-ui -p rs-plant --all-targets` 在 PBS 相关文件 **0 警告**；`gen-model` `web_service::pbs` **11 passed, 0 failed**（`pbs/rules-0.1.55` **19 passed, 0 failed**）。

## 4. 复跑要点

- 本机的 cargo 是定制版：忽略 `CARGO_TARGET_DIR`，最终产物固定在 `./target`，中间产物在 `D:/Rust/.cargo/targets/plant-ui-557ea2cb`
  （与主目录共用，工作区 crate 路径不同不互相覆盖）。只编 `-p plant-ui` 会因 feature 组合不同重编一大批依赖，测试与变异都用
  `-p plant-ui -p rs-plant` 一起编。
- 新 worktree 要补两样东西才编得动：`vendor/registry` 里 39 个被 `.gitignore` 挡住、只在主目录磁盘上的包（tantivy 等），
  以及 2478 个在 git 里是 LF、校验和却按 CRLF 算的文件（从主目录按大小比对只读复制，在 worktree 的索引里标 `--skip-worktree`）。
- 探针坐标是逻辑点，而 `inspect shot` 把窗口缩到 1600 宽；这台机器窗口更宽，按图估坐标要乘约 1.15。行（TreeItem）的标签
  是 `pbs-tree <Kind>; label=…`，`inspect tree pbs-tree` 列得出可见行的包围盒；箭头 x ≈ 20 + 13 × 深度。
- 确认框的两枚按钮不进无障碍树，按窗口几何点（窗口 16,16 440×158，左下角那一枚是「显示 N 个」）。
