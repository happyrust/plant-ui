# plant-ui 与 gen-model 的 Bevy / egui 升级到最新版 · 开发计划

日期：2026-11-27；状态：**已定案，施工中**（用户 2026-11-27 13:10「使用plannatator 制定计划 ，我想将plant-ui 和当前的gen-model依赖的bevy 和egui 都升级到最新版」；计划在 plannotator 评审页打开后，用户 13:47 在聊天里回「[无人值守] 按推荐方案继续下一步。如果没有任务就去issue里面去领取。」，D1–D14 按推荐项实施；评审页未操作）。施工在成套 worktree `D:/work/plant-code/old/wt-bevy20/` 里，本地提交、不推送；进度见文末「进度」。

以下「计划」部分是定案时的原文。调研全程只读（两个仓、依赖仓、cargo 的 git 缓存、crates.io、上游迁移指南与变更记录），除了新增本文件没有改任何文件，也**没有试编过任何升级后的组合**。没实测的结论在文中标「待验」，集中列在 §九。

读法：§四的决策表是要你拍板的地方，每条的推荐项排在 (a)；不同意就在那一行批注。其余各节是这些推荐的依据与落地步骤。

## 一、结论先说

- 目标组合：**Bevy 0.20.1 + egui 0.37.0**（都是 2026-11-27 的 crates.io 最新正式版）。glam 被 Bevy 钉在 0.33.x，到不了它自己的最新版 0.34。
- egui 这一半改动面小（0.35 → 0.37，隔两个小版本），可以先在现有 Bevy 上单独做完、单独验收。
- Bevy 这一半不是「0.16 → 0.20」，而是「2025-06-11 的 main 快照 → 0.20.1」，中间隔着四份迁移指南。其中两条直接落在三维的自定义渲染上：0.19 删掉了渲染图 API（渲染通道改成系统），0.20 把着色器预处理从 naga_oil 换成了 WESL。这两条是主要工作量，也是主要风险。
- gen-model 自己几乎不用 Bevy（只用 `Transform`），但它经 aios_core 与 glam 0.29、rkyv 0.7 捆在一起；升 Bevy 等于把服务端这条线的 glam 一起抬到 0.33，牵动 old-aios-core、e3d-model、plant-mbd。
- gen-model **没有 egui 依赖**（全部 Cargo.toml 与 Cargo.lock 零命中）。它与 egui 的关系只有一条：`web_service/handlers.rs` 用 `include_bytes!` 把 plant-ui 的网页版产物（`web/public/pkg`）编进后端。
- 上游的 bevy_egui、egui-phosphor 今天都还停在 egui 0.36；要上 0.37 得各带一处小补丁（6 行 / 1 行依赖声明）。

```mermaid
flowchart LR
  P0[阶段零 基线与预检] --> P1[阶段一 服务端线 glam 0.33 与 Bevy 0.20.1]
  P0 --> P2[阶段二 plant-ui 的 egui 0.37]
  P1 --> P3[阶段三 plant-ui 的 Bevy 0.20.1]
  P2 --> P3
  P3 --> P4[阶段四 两仓合龙与证据]
```

## 二、当前基线（实查）

### 2.1 仓库

| 仓库 | 路径 | 分支 / 提交 | 工作区现状 |
|---|---|---|---|
| plant-ui | `D:/work/plant-code/old/plant-ui` | master `565147eb4` | 1 个已改文件（`crates/plant-ui/src/task_queue.rs`）+ 几个未跟踪目录；另有 9 个 worktree 分支在途 |
| gen-model | `D:/work/plant-code/old/gen-model` | refactor `b38334d05` | 至少 30 个文件有未提交改动；另有 41 个 worktree |
| old-aios-core | `old/vendor/old-aios-core` | `codex/libgm-snout-caliber` `1d17e36` | 干净。gen-model 的 Cargo.toml 钉的是 `3a3df62`，但 LOCAL-DEPS 补丁开着，实际编的是这份本地副本 |
| e3d-model | `old/vendor/e3d-model` | main `aa7fc2b` | 干净；没有远端，纯本地仓 |
| plant-mbd | `old/vendor/plant-mbd` | main `3dbf13a` | 1 个未提交改动；**plant-ui 与 gen-model 共用这一棵**（两边都是 `../vendor/plant-mbd` 路径依赖） |
| e3d-io / e3d-attlib | `old/vendor/…` | main | e3d-io 有 103 个未提交改动。两者不含 glam / bevy，这次不用改 |

### 2.2 版本

| 项 | plant-ui | gen-model |
|---|---|---|
| Bevy | `gitee.com/happydpc/bevy` @ `9d8f7921`，版本串 0.16.0-dev。实际是上游 main 在 2025-06-11 的快照（`8ab71a699`，最后合入 #19592）+ fork 自己的改动；`vendor/registry` 里 bevy 开头的 crate 目录有 45 个 | 同一个 fork、同一个提交，只进了 14 个 crate（bevy_transform / bevy_reflect / bevy_ecs / bevy_math / bevy_app …），没有渲染 |
| egui 一族 | egui / eframe / egui_extras / egui_inspection 0.35.0，egui_dock 0.20.1，egui-phosphor 0.13.0 | 无 |
| egui 与 Bevy 的桥 | `vendor/bevy_egui35`：上游 bevy_egui 0.35.1 手工移植到 egui 0.35，另有 4 个本地提交（网页端剪贴板、中文输入法切换、粘贴两次、复制） | — |
| 图形栈 | wgpu 24（gitee fork `d7dfe449`）、naga_oil 0.17（gitee fork）、winit 0.30.9（gitee fork `63a3129a`）外加 eframe 带进来的第二份 winit 0.30.13、accesskit 0.18（gitee fork）与 0.24.1 并存 | — |
| 数学 | glam 0.29.3；nalgebra 0.33.0（gitee fork，带 `glam029`）；parry 0.17（`vendor/forks/parry`）；hexasphere 15 | glam 0.29.3（开着 `rkyv`）；nalgebra / parry 同一批 fork（git 依赖）；hexasphere 15.1 |
| aios_core | `vendor/rs-core`（rs-core-pin `5667b70` + 一处修正，可编辑源码树） | old-aios-core（见上表） |
| rkyv | 0.7；rs-core 里 87 处 `rkyv::Archive` 派生 | 0.7；old-aios-core 里 92 处派生。`.mesh` 文件是 rkyv 归档的 `PlantMesh`，布局是对 plant-ui 的冻结契约 |
| 工具链 | `rust-toolchain.toml` 钉 nightly-2026-07-21（rustc 1.99.0-nightly），带 wasm32 | 不钉，跟本机默认 nightly（1.102.0-nightly，2026-11-18），用了 `-Z threads=8` |
| 依赖分发 | `.cargo/config.toml` 把 crates.io 与 12 个 gitee git 源全部替换到 `vendor/registry`：1053 个 crate、5.2 万个文件、1.1 GB，全部入库 | 直接联网取 |

### 2.3 fork 与本地补丁相对上游到底改了什么

在 cargo 的 git 缓存里对着上游合并点做的 diff，不是凭印象。

| fork / 补丁 | 实质改动 |
|---|---|
| bevy | 源码约 40 行：依赖改指 gitee（accesskit / wgpu / winit / naga-oil）；`Transform` 加了 rkyv 0.7 派生、`is_nan()`、`transform_vec3()`；`NextState::is_pending` / `clone_pending`；WebGL2 下 `MAX_DIRECTIONAL_LIGHTS` 与 `MAX_CASCADES_PER_LIGHT` 从 1 改到 10；sprite 拾取去掉视口偏移。其余是注释、示例与资源文件 |
| wgpu | 一处：`set_viewport` / `set_scissor` 的越界校验整段注释掉 |
| winit | 网页端加了一个隐藏的 `<input id="winit_input_agent">`，把 composition 事件转成 `WindowEvent::Ime`（中文输入法靠它）；另有 Windows 编译修正与一处依赖版本 |
| accesskit | 改指 gitee、macOS 一处 14 行、两个 Cargo.toml |
| naga-oil | 只是把 wgpu 改指 gitee |
| nalgebra | 加 glam 0.29 互转（`glam029` / `convert-glam029`，约 20 行），外加 2024 年的几处旧改动 |
| parry | nalgebra 改指 gitee，`src/lib.rs` 少一行 |
| bevy-wasm-tasks | 基于上游 2024-05，自己的 3 个提交（适配 bevy_ecs、`sleep_updates` 在宿主退出后永久挂起） |
| gpu-allocator（`[patch.crates-io]`） | 把 `windows` 钉到 0.58，对齐 wgpu-hal 24 |
| `vendor/patches/0001` | bevy_core_pipeline：非 HDR 视图不排色调映射管线（缺 `EXT_color_buffer_float` 的 WebGL2 设备启动即 panic，ADR-0032 D7） |

### 2.4 代码规模与触面

| 位置 | .rs 文件 / 行 | 用到 bevy 的文件 | 用到 egui 的文件 |
|---|---|---|---|
| `crates/plant-ui`（绘制层） | 40 / 48,426 | 0 | 34 |
| `crates/plant-ui-app`（`rs-plant`） | 34 / 39,265 | 3（`main.rs` 13,640 行、`data.rs`、`dimension_layer.rs`） | 14 |
| `crates/plant-ui-view3d` | 15 / 16,101，另有 4 个 WGSL 共 727 行 | 12 | 2 |
| plant-ui-data / plant-room / plant-csg | 29 / 7,584 | 0 | 0 |
| `vendor/bevy_egui35` | 10 / 5,374 | — | — |
| `vendor/rs-core` | 225 / 43,777 | 67 | 0 |
| gen-model `src` | 480 个文件 | 28 个文件 37 行，几乎全是 `Transform` | 0 |
| old-aios-core `src` | 230 个文件 | 67 个文件 111 行 | 0 |
| e3d-model / plant-mbd | 167 / 108 个文件 | 0（glam 分别 69 / 68 个文件） | 0 |

三维这一半用到的 Bevy 能力：PBR 网格与一盏平行光（车头灯）、一个自定义 `Material`（`sgl_look.wgsl`）、两组自定义全屏后处理（E3D 外观 6 个通道；选中描边的遮罩相机 + 两个通道）、渲染到离屏图再贴进 egui、自定义 `AssetReader` / `AssetSource` / `AssetLoader`、网格拾取、截图、空闲停画闸门（`render_gate.rs`）。eframe 只剩组件画廊（`gallery.rs` + `run_gallery`）一条路在用。

## 三、上游现状与这一跳要跨过什么

### 3.1 目标版本（crates.io，2026-11-27 实查）

| crate | 现用 | 最新 | 约束 |
|---|---|---|---|
| bevy | 0.16.0-dev 快照 | **0.20.1**（2026-10-28），MSRV 1.97.1 | glam ^0.33.2、wgpu ^30、winit ^0.30、accesskit ^0.24、hexasphere ^19、encase ^0.12 |
| egui / eframe / egui_extras / egui_inspection | 0.35.0 | **0.37.0**（2026-10-15），MSRV 1.95 | accesskit ^0.25、winit ^0.30.13、glow ^0.17 |
| egui_dock | 0.20.1 | **0.22.0**（2026-11-20） | 依赖 egui ^0.37 |
| egui-phosphor | 0.13.0 | 0.14.0（2026-09-10） | 依赖声明仍是 egui ^0.36，main 分支也是 |
| bevy_egui | 0.35.1 的本地移植 | 0.43.1（2026-10-10）= Bevy 0.20 + egui **0.36** | egui 0.37 的支持在未合的 PR 里：#510 共 3 个文件 6 行；#512 另带网页端输入法改进 |
| bevy-wasm-tasks | fork | 0.18.0（对应 Bevy 0.18） | 没有 0.19 / 0.20 版 |
| glam | 0.29.3 | 0.34.3 | Bevy 0.20.1 钉 ^0.33.2；要与 `Transform` 共用类型只能到 **0.33.x**。0.30 起它的 `rkyv` feature 对应 rkyv 0.8 |
| nalgebra | 0.33.0 fork | 0.35.0（支持 glam 0.30–0.33） | parry 0.17 钉 nalgebra ^0.33，所以在 fork 上补 `glam033` |
| wgpu / winit | 24 fork / 0.30.9 fork | 30.0.2 / 0.30.13（0.31 还是 beta） | 随 Bevy |

本机工具链够用：plant-ui 钉的 1.99.0-nightly 与 gen-model 用的 1.102.0-nightly 都高于 Bevy 0.20.1 的 MSRV 1.97.1，不需要为这次升级动工具链。

### 3.2 Bevy：四份迁移指南里命中我们代码的条目

命中处是在 `crates/` 里按名字数出来的，是改动面的量级，不是工时。

| 版本 | 变更 | 命中 |
|---|---|---|
| 0.17 | `bevy_render` 拆分：相机与可见性 → `bevy::camera`，网格 → `bevy::mesh`，灯光 → `bevy::light`，着色器类型 → `bevy::shader`，`RenderAssetUsages` → `bevy::asset`，FXAA → `bevy::anti_alias` | view3d 12 个文件的 import |
| 0.17 | `weak_handle!` → `uuid_handle!` | 4 处 |
| 0.17 | 事件拆成 Event（观察者）与 Message（缓冲）：`EventWriter` / `EventReader` → `MessageWriter` / `MessageReader`；`Trigger` → `On` | 6 处 + 1 处（截图回执） |
| 0.17 | `fullscreen_shader_vertex_state()` → `FullscreenShader` 资源；许多渲染资源改在 `RenderStartup` 里初始化 | 4 处；`FromWorld` 2 处、`Plugin::finish` 3 处 |
| 0.17 | wgpu 25：材质绑定组不再是 `@group(2)` | `sgl_look.wgsl` |
| 0.17 | `Transform::compute_matrix` → `to_matrix` | 10 处 |
| 0.18 | `RenderTarget` 从 `Camera` 的字段变成独立组件 | `RenderTarget::` 9 处、`Camera { … }` 8 处 |
| 0.18 | 管线描述符改持 `BindGroupLayoutDescriptor`，布局由管线缓存按需创建 | `create_bind_group_layout` 8 处 |
| 0.18 | 自定义资产源必须带 reader（`AssetSourceBuilder::new`）；`Reader::seekable`；`AssetLoader` 要求 `TypePath` | `mesh_source.rs`、`lib.rs` 里的装载器 |
| 0.18 | `AmbientLight` 资源改名 `GlobalAmbientLight`；`Assets<Mesh>` 会留着只在渲染世界的网格，访问改用 `Mesh::try_*` | 1 处；访问网格资产 22 处 |
| 0.18 | feature 改名（`bevy_mesh_picking_backend` → `mesh_picking`），输入源各自成 feature，出现 feature 集合（`3d`、`default_app` …） | 根 `Cargo.toml` 的特性清单要重列 |
| 0.19 | **渲染图 API 删除**：渲染通道是 `Core3d` 调度里的系统（`ViewQuery`、`RenderContext` 作参数，按 `Core3dSystems` 的 Prepass / MainPass / EarlyPostProcess / PostProcess 排） | `e3d_look/post/mod.rs`（1,028 行，6 个通道）与 `selection_outline.rs`（854 行）：`ViewNode` 7 处、`add_render_graph_*` 4 处 |
| 0.19 | `render_system` 这个排序锚点随渲染图一起变了 | 空闲停画闸门与离屏尺寸回执 4 处 |
| 0.19 | `ExtractComponent` 改造（`SyncComponent`）；`ViewTarget` 的输出访问器返回 `Option`；`ViewTarget::is_hdr` 移除 | 提取 11 处、`post_process_write` 3 处 |
| 0.19 | 资源即组件：不能同时派生 `Resource` 与 `Component` | plant-ui 自己 0 处；rs-core 与 old-aios-core 各 1 处（`data_center.rs:491`） |
| 0.19 | `SpecializedMeshPipelineError` 等搬到 `bevy_material`；网页端丢弃 `Task` 即取消 | 自定义材质；网页端取网格 |
| 0.20 | **着色器改 WESL**，naga_oil 预处理器移除：`#import` / `#ifdef` 方言要翻译，Bevy 自己的模块路径也变了 | 4 个 WGSL 全部命中：`#import` 7 处、`#ifdef` 分支 12 处 |
| 0.20 | 指针事件拍平（`Pointer<Press>` → `PointerPress`）；观察者 `On<E, B>` 的 B 并进事件类型 | 拾取 8 处 |
| 0.20 | 提取对任意世界泛化：`#[extract_app(RenderApp)]`，新 crate `bevy_extract` | 提取 11 处 |
| 0.20 | `ViewPrepassTextures::depth` 类型变了（为模板缓冲让路） | 后处理 3 处 |
| 0.20 | `Tonemapping::None` 变成完全直通：不再抖动，不再把负值夹到零 | 主相机与遮罩相机都用 `Tonemapping::None`，像素可能变 |
| 0.20 | 内置调度的集合改成弱排序：靠原子量、通道跨系统传话的先后不再保证 | 闸门与尺寸回执正是用 `Arc<AtomicU64>` 在两个世界之间传话 |

### 3.3 egui：0.35 → 0.37 命中我们代码的条目

| 版本 | 变更 | 命中 |
|---|---|---|
| 0.36 | `RawInput` 的 `modifiers` 字段移除，改成事件（#8336） | `RawInput` 构造 9 处（测试、模拟注入）+ bevy_egui 的输入层 |
| 0.36 | 「按下后移出控件」算拖动（#8365）；MSRV 1.95 | 行为变化，树行点选 / 拖动要过一遍 |
| 0.37 | `default_fonts` 不再是缺省 feature（#8583） | 根 `Cargo.toml`。不显式开的话，`cargo test -p plant-ui` 单独编时没有字体 |
| 0.37 | `ViewportCommand::Screenshot` 改成带回调（#8489） | 截图链路 14 处（`main.rs` 13、`inspect.rs` 1） |
| 0.37 | `Id::new`、`AsId` 弃用，改用 `Id::unique` / `IdSalt`（#8534、#8586）；`Panel` 的构造参数改成 `impl AsIdSalt`（#8592） | 至少 45 处；5 处 |
| 0.37 | `WidgetType` 换成 `accesskit::Role`（#8555）；`Ui::id` 改名 `scope_id`（#8542） | 无障碍相关的自绘控件 |
| 0.37 | 缺省样式变了（按钮更宽松、圆角更大，#8617、#8445）；字形栅格化与字体加载重做（彩色 emoji、`FontProvider`）；动量滚动手感变了 | 像素采样验收 |
| 0.37 | 无障碍树变了：弹出层 / 菜单 / 面板的层级（#8581），不可见控件不再进树（#8621） | `inspect tree` 以及靠控件树的验收脚本 |
| egui_dock 0.21 / 0.22 | `TabViewer::id()` 必须实现；0.22 给页签、分隔条、页签栏加了 AccessKit 节点；窗口高度计入边距 | 停靠面板；控件树 |
| eframe 0.37 | 新增缺省 feature `system_fonts`；剪贴板成了可选 feature | 只影响画廊那条路；我们是 `default-features = false` |
| bevy_egui 0.36 → 0.43 | 0.39.1 起不再对用户纹理重复预乘 alpha（会改变用户纹理的呈现）；0.40 起用 `native_pixels_per_point` 而不是 `set_pixels_per_point`；0.41.1 把 3D 上的 egui 通道排到 PostProcess 之后；0.42 删掉单遍模式 | 三维视口就是一张用户纹理；选中描边按 `pixels_per_point` 定宽 |

### 3.4 服务端这条线的连锁

1. Bevy 0.20.1 的 `Transform` 字段是 glam 0.33 的类型，所以 old-aios-core、gen-model、pipe-model、e3d-model、plant-mbd、rust-ploop-processor 的 glam 都得到 0.33，否则图里是两套 `Vec3`。
2. glam 0.30 起 `rkyv` feature 对应 rkyv 0.8。现在靠 glam 的 `rkyv` feature 才编得过的 rkyv 0.7 派生都得处理；fork 给 `Transform` 加的 rkyv 派生上游也没有。`PlantMesh` 已经不靠它了——顶点用自己的 `MeshVec3Archive` 包装成 `[f32; 3]`，并带一条旧文件兼容测试。
3. hexasphere 15 → 19（与 bevy_mesh 0.20.1 一致）；nalgebra fork 要补 `glam033` 互转。
4. fork 私有 API：`transform_vec3` 在 gen-model 有 9 处、old-aios-core 有 2 处。上游 0.20.1 的 `transform_vector` 语义不同（它会乘缩放），不能直接换，要用等价的 `rotation * v`。
5. 一处 `Resource` + `Component` 双派生；8 处 `#[derive(Event)]` 要按 0.17 的 Event / Message 拆分核对用途。
6. `render` feature 里的网格转换：`Mesh` 现在在 bevy_mesh，`RenderAssetUsages` 在 bevy_asset，不必再拖整个 bevy_render。

## 四、决策摘要（推荐项在前）

| 编号 | 决策 | 选项 | 推荐与理由 |
|---|---|---|---|
| D1 目标版本 | 升到哪 | (a) 今天的最新正式版：Bevy 0.20.1；egui / eframe / egui_extras / egui_inspection 0.37.0；egui_dock 0.22.0；egui-phosphor 0.14.0 加一处依赖补丁；bevy_egui 0.43.x 加 6 行升到 egui 0.37；glam 0.33.x。(b) egui 先停在 0.36.2（bevy_egui、phosphor 都不用补丁），等上游发了 0.37 支持再跟 | **(a)**：你要的是最新版；差的只是 6 行和 1 行，而且 bevy_egui 因为带着本地的网页端补丁，无论哪个选项都得以可编辑源码树进 vendor |
| D2 Bevy 来源 | 还用不用 gitee fork | (a) 直接用 crates.io 的 0.20.1，gitee 的 bevy fork 退役。(b) 把 fork 变基到 v0.20.1，继续 git 依赖 | **(a)**：fork 的实质改动只有约 40 行，渲染这边一条都不再需要（场景里只有一盏平行光，用不到 WebGL2 灯数上限那处改动），`Transform` 的 rkyv 派生与两个私有方法挪回 aios_core 自己解决。留着 fork 就得连带养 wgpu / winit / accesskit 三个 fork |
| D3 其余 fork 与补丁 | 逐个去留 | wgpu：退役。winit：以网页端中文输入法与复制粘贴的验收为准，上游 bevy_egui 的 text agent 顶得住就退役，顶不住就把那处补丁变基到 0.30.13 用 `[patch.crates-io]` 挂回来。accesskit、naga-oil：退役。nalgebra：留 fork，补 `glam033` / `convert-glam033`。parry：不动。bevy-wasm-tasks：fork 移植到 Bevy 0.20。gpu-allocator 补丁、色调映射补丁：阶段零预检后定，预期前者可删、后者待验 | 能退的都退，少养 fork。wgpu 那处是把越界校验关掉的权宜做法，回到上游后如果真撞上，在我们自己的代码里把矩形夹住，不再改 wgpu |
| D4 plant-ui 分几段 | 两个升级合不合并 | (a) 两段：先 egui 0.37（Bevy 不动，可单独合入），再 Bevy。(b) 一段做完 | **(a)**：界面回归与三维回归分开找。第一段对现有 `vendor/bevy_egui35` 的适配量小（上游对应的两次改动是 4 个文件 78 增 60 删，加 3 个文件 6 行），做完即弃也不可惜；vendor 只动 egui 一族 |
| D5 Bevy 这一跳怎么走 | 中间停不停站 | (a) 直接落到 0.20.1，代码按四份指南逐份改，**按功能切片点亮**：先关掉自定义材质与两组后处理，让 PBR 外观跑通（装载、相机、拾取、闸门），再依次开材质、E3D 后处理的 6 个通道、选中描边，每片对着基线出证据。(b) 在 0.19.1 停一站再到 0.20.1。(c) 每个版本都停 | **(a)**：0.19.1 钉的是 glam 0.32、wgpu 29、hexasphere 18，bevy_egui 得换 0.42 作底——rs-core、plant-mbd、nalgebra fork、bevy_egui 的本地补丁都要多做一遍中间版本，换来的只是把「渲染图」与「WESL」分开验。按功能切片能得到同样的隔离，依赖只解析一次、vendor 只重跑一次 |
| D6 gen-model 这条线 | 跟不跟 | (a) 同步升：old-aios-core、e3d-model、plant-mbd、pipe-model、gen-model 一起到 Bevy 0.20.1 的那几个 crate 与 glam 0.33。(b) gen-model 不动，只升 plant-ui，plant-mbd 的 glam 在 plant-ui 边界上转换 | **(a)**：这是你点名要的；而且 plant-mbd 是两边共用的一棵树，只升一边就得长期维持两套 glam 的转换层 |
| D7 rkyv | 留 0.7 还是上 0.8 | (a) 留在 0.7，`.mesh` 字节不变。把依赖 glam `rkyv` feature 的派生清点一遍：运行期真在归档的类型用 `ArchiveWith` 包装（`PlantMesh` 现成的做法），没人用的派生删掉。(b) 升 rkyv 0.8（glam 0.33 自带的就是 0.8） | **(a)**：`.mesh` 的布局是冻结契约，语料按内容寻址落盘，换 0.8 等于旧文件全部读不了 |
| D8 着色器 | 怎么过 WESL | (a) 四个着色器译成 WESL。(b) 改成不带预处理指令的纯 WGSL：把用到的 Bevy 结构体抄进来，`#ifdef` 变体拆成多个文件 | **(a)**：0.20 起 Bevy 自己的着色器模块只能用 WESL 的 import 引；抄结构体会在下次升级时悄悄对不上 |
| D9 bevy_egui | 以什么为底 | (a) 第二段以上游 0.43.x 为底重新进 vendor（目录改名 `vendor/bevy_egui`），升 egui 0.37 的 6 行照上游 #510，4 个本地补丁逐条重放，上游已经解决的就不带；上游发了带 0.37 的版本后再评估回到 crates.io。(b) 在现有 0.35.1 的底子上继续手工移植到 Bevy 0.20 | **(a)**：现在的底子落后 8 个版本，重放 4 个本地提交远比把它一路移植过 Bevy 0.17–0.20 便宜 |
| D10 外观口径 | egui 0.37 改了缺省样式怎么办 | (a) 外观不因升级而变：被 0.37 改掉的缺省间距、圆角在主题里钉回现值，像素采样仍对着现有设计令牌过。(b) 接受上游的新缺省外观 | **(a)**：这次是依赖升级，不是改版；要跟新样式可以另开一件事 |
| D11 数值口径 | glam 换版本后几何结果末位可能有浮点差 | (a) 以现有容差口径的对拍为准；另加一项：同一批输入升级前后各生成一遍，逐文件比 `.mesh` 字节，不一致的逐类解释并留档。(b) 要求逐字节一致，不一致就不合 | **(a)**：glam 0.29 → 0.33 跨四个版本，不能预先保证每个运算逐位相同；(b) 可能把升级卡在与正确性无关的末位差上。字节变了的构件会在内容寻址的缓存里多出新文件，旧的不删 |
| D12 施工方式 | 在哪做 | (a) 成套 worktree：新建 `old/wt-bevy20/`，里面放 plant-ui、gen-model 以及要改的依赖仓（old-aios-core、e3d-model、plant-mbd）的 worktree，不改的（e3d-io、e3d-attlib、manifold-csg）用目录联接指回主目录；单独的编译输出目录；本地提交，不推送。(b) 直接在主目录开分支 | **(a)**：主目录都有未提交的改动在动；路径依赖是相对的（`../vendor/…`），成套放在同一个父目录下才能让升级中的依赖仓只被升级中的两个仓看到。`old/` 下已有同样摆法的先例（`wt-gate`、`wt92-dash-vue` 等） |
| D13 vendor | plant-ui 的 `vendor/registry` 怎么处理 | (a) 沿用现状继续入库：每段收尾时重跑一次 `cargo vendor`，单独一个提交。(b) 借这次把它移出 git | **(a)**：分发方式不是这次要动的东西 |
| D14 收口范围 | 做到哪算完 | 做到「两仓在升级分支上全绿、证据齐」为止。推 gitee / GitHub、把 old-aios-core 的 rev 改到新提交、合入 master 与 refactor、发版、把新 wasm 换进 `web/public/pkg`、换站点上的网页版，都由你另定 | 与以往计划一致；推送权限也在你手里 |

节奏：每个阶段的出口判据过了就停下来报一次，由你决定是否进下一阶段。

## 五、实施阶段

### 阶段零：基线与预检（不改依赖）

1. 按 D12 建成套 worktree 与独立编译目录；plant-ui 从 master `565147eb4` 拉，gen-model 从 refactor `b38334d05` 拉（主目录里未提交的改动不带）。gen-model 内嵌前端要的 `web/public/pkg` 先从主目录拷一份。
2. 录升级前的基线，之后每一段都对着它比：
   - plant-ui：`cargo check` / `cargo test -p plant-ui -p rs-plant` / `cargo clippy` 的结果；画廊各场景与独立壳（`PLANT_UI_SIM=1`）的截图；`inspect tree` 的控件树导出；固定相机、固定 refno 清单下 PBR 外观、E3D 外观、选中描边、房间截断、虚拟孔洞的三维截图；帧时间与装载耗时；release wasm 的体积。
   - 几何数值基准（refno → 实体数 / AABB / 世界变换）：`view3d-migration.md` 工作项 1 里「plant-ui 侧按同样格式写一份导出器」那一条仓库里还没有，这里补一个最小的，只为这次比对用。
   - gen-model：`.github/workflows/windows-tests.yml` 各层的跑法（`cargo check --locked`、`cargo test --locked --lib`、各集成层、`--doc`）；一批固定输入生成的 `.mesh` 哈希清单；你点名的对拍套件（见 §九 第 13 条）。
3. 预检几条会改变方案的事实，都只在草稿提交里做：
   - 把目标版本写进清单、移开 `.cargo/config.toml` 做一次只解析不构建的 `cargo metadata`：确认 winit 收敛成一份、gpu-allocator 补丁还要不要、lock 的增减（做法同 `view3d-migration.md` §六）。
   - 上游 bevy_egui 0.43 的示例在浏览器里的中文输入法与复制粘贴（定 winit fork 的去留）。
   - 0.20.1 在缺 `EXT_color_buffer_float` 的 WebGL2 上是否仍然启动即 panic（定色调映射补丁的去留；复现办法照 `docs/evidence/2026-10-22-e3d-look.md` §5）。
   - nalgebra fork 补上 `glam033` 之后能否通过 `cargo check`。

出口：基线证据齐；预检结论写回本文 D3 与 §九。

### 阶段一：服务端这条线（glam 0.33 + Bevy 0.20.1 的四个 crate）

1. gitee 的 nalgebra fork：照着已有的 v029 那次提交补 `glam033` / `convert-glam033`。parry fork 不用改，只是锁文件跟着动。rust-ploop-processor 的 glam 同步。
2. old-aios-core（新分支）：
   - `bevy_transform` / `bevy_math` / `bevy_ecs` / `bevy_reflect` 换成 crates.io 的 0.20.1；`render` feature 改依赖 bevy_mesh 与 bevy_asset；glam 0.33；hexasphere 19。
   - rkyv（D7）：清点 92 处派生。运行期在归档的（已知 `PlantMesh`、attmap，其余逐个追）给 glam 字段与 `Transform` 字段加 `ArchiveWith` 包装，布局保持与现在逐字节一致；没人归档的派生删掉。
   - `transform_vec3`、`is_nan` 收进 aios_core 的一个扩展 trait，语义与 fork 里的实现一致。
   - `data_center.rs:491` 的双派生拆开；8 处 `Event` 派生按用途改成 `Message` 或保留；`bevy_reflect` 的 import 路径按 0.19 的重组调整。
3. e3d-model、plant-mbd、pipe-model：glam 0.29 → 0.33，按编译错误收。
4. gen-model：直接依赖的 `bevy_transform` / `bevy_reflect` 换 0.20.1；glam 0.33 并去掉 `rkyv` feature（`e3d_mesh_store.rs` 里那个旧格式的测试结构跟着改）；9 处 `transform_vec3` 换成扩展 trait；`python/`、`tools/aios-patch` 跟随；更新 `Cargo.lock`。在 worktree 里用 LOCAL-DEPS 补丁走路径依赖来编，rev 留到收口再改（D14）。

出口判据：
- CI 里那几层在本机全绿；`scripts/Check-LegacyPdmsIo.ps1`、`Check-LegacyParsePdmsDb.ps1` 两道护栏照过。
- 旧 `.mesh` 文件全部读得回来（现有兼容测试 + 拿语料目录里的真实文件批量过一遍）。
- 升级前后各生成一遍的 `.mesh` 逐文件对比清单，差异逐类有解释（D11）。
- 你点名的对拍套件结论与基线一致。

### 阶段二：plant-ui 第一段——egui 0.35 → 0.37（Bevy 不动）

1. 根 `Cargo.toml`：egui 一族到 0.37.0（egui 显式开 `default_fonts`），egui_dock 0.22.0，egui-phosphor 0.14.0 并用 `[patch.crates-io]` 指到 `vendor/forks/egui-phosphor`（只改它的 egui 依赖声明）。eframe 的 feature 清单复核：`system_fonts` 不开（字体仍只用我们自己装的那几款，行为不变），剪贴板按需显式开。
2. `vendor/bevy_egui35` 适配 egui 0.36 / 0.37，照上游 #493 与 #510：修饰键改成事件、`MouseWheelSource`、`TextSelectionSettled`、截图回调。
3. plant-ui 与 rs-plant：`Id::new` → `Id::unique` / `IdSalt`（机械替换单独一个提交，方便在途分支解冲突）；`Panel` 构造参数；`WidgetType` → `Role`；`Ui::id` → `scope_id`；`TabViewer::id()`；`RawInput` 构造 9 处；截图链路 14 处连同 `inspect` 那一半。
4. 外观（D10）：对着基线截图与设计令牌逐项核，把 0.37 改掉的缺省值在主题里钉回去；字体栅格化的差异单独记一节。
5. 探针：`inspect` 与主程序用同一版 egui_inspection 重编；控件树的层级与角色变了的地方，更新依赖它的验收脚本并在证据里列出前后对照。
6. 重跑 `cargo vendor`（预期只动 egui 一族及其新增依赖），按 `.cargo/config.toml` 头上的说明先移开再放回，复验离线构建。

出口判据：
- `cargo check -p plant-ui -p rs-plant --all-targets`、`cargo test -p plant-ui -p rs-plant`、`cargo clippy -p plant-ui -p rs-plant --all-targets` 全绿、无告警（含弃用告警）。
- 画廊与独立壳截图对基线：差异只剩字形栅格化这一类，并有说明。
- 桌面版连后端走一遍主要流程；`inspect` 的 `tree` / `click` / `shot` 可用。
- release wasm 在浏览器里：中文输入、复制粘贴、截图探针可用（产物出到草稿目录，不覆盖入库的 `web/public/pkg`）。

### 阶段三：plant-ui 第二段——Bevy 快照 → 0.20.1

1. 依赖切换：
   - `bevy = "0.20.1"`（crates.io），特性清单按 0.20.1 重列并用 `cargo tree -e features` 核对后定稿。
   - `vendor/rs-core`：把阶段一对 old-aios-core 做的同一组改动重放一遍（两条线不同源，能直接套补丁的套补丁，套不上的手改，最后对两边的 diff）；plant-ui-data、plant-csg 的 glam 到 0.33；plant-mbd 用阶段一的分支。
   - bevy_egui 按 D9 换底；bevy-wasm-tasks 的 fork 移植到 Bevy 0.20；按 D3 的预检结论处理 winit、gpu-allocator、色调映射补丁。
   - wasm 相关的钉版一起复核：`wasm-bindgen = "=0.2.126"` 与 `scripts/build-wasm.ps1` 里的 CLI 版本、getrandom 的后端配置。
2. 代码迁移：按 §3.2 的表逐条过，四份指南各一个或几个提交，提交说明里写明对应的是指南的哪一条。
3. 按功能切片点亮（D5），每片过了再开下一片：
   - 片一：应用起得来，egui 界面正常，视口贴图显示占位。
   - 片二：PBR 外观——装载、相机手势、网格拾取、显隐与隔离、截图。对数值基准与截图。
   - 片三：空闲停画闸门与离屏尺寸回执。这两处靠原子量跨世界传话，0.19 换了锚点、0.20 又改成弱排序，要显式排序并做压测：连续拖动分隔条、最小化再恢复、反复改窗口大小，不 panic、不出现停在旧尺寸或黑帧。
   - 片四：自定义材质 `sgl_look`（译成 WESL，绑定组按新约定）。
   - 片五：E3D 外观后处理，6 个通道按法线深度 → AO → 模糊 → 隐藏线 → 去杂 → 合成的顺序逐个开，每个通道对基线。
   - 片六：选中描边（遮罩相机、遮罩解析、描边）。
   - 片七：房间截断、虚拟孔洞（含 `scripts/virtual-hole-parity.mjs`）、尺寸标注层。
4. 两处会悄悄改像素的地方单独核：`Tonemapping::None` 的新语义（核对后在 `None` 与 `Linear` 之间选一个与基线一致的）；bevy_egui 对用户纹理的 alpha 处理（视口贴图的颜色与透明边缘）。
5. 网页端：release wasm 在 WebGL2 上把片二到片七走一遍，包括缺 `EXT_color_buffer_float` 的那类设备。
6. 收尾：重跑 `cargo vendor`，`.cargo/config.toml` 里删掉不再用的 gitee 源；`vendor/patches` 与其 README 更新；README、`CONTEXT.md`、`CHANGELOG.md` 更新；补一篇 ADR 记下「Bevy 改用 crates.io 正式版、哪些 fork 退役、为什么」；用 stable 工具链、移开 vendor 配置的方式把 `.github/workflows/release.yml` 那条构建在本机复跑一次。

出口判据：
- 同阶段二的三条命令全绿、无告警。
- 几何数值基准与升级前逐行一致（浮点按导出器既定的位数）。
- 各切片的截图对基线：有差异的逐项说明，属于升级引入且不可接受的要修到一致。
- 帧时间、装载耗时、wasm 体积相对基线的变化有数字；明显变差的要有解释或修正。
- vendor 之后离线构建通过（原生与 wasm）。

### 阶段四：两仓合龙

1. 用升级后的 plant-ui 出 release wasm，放进升级用 worktree 的 `web/public/pkg`（单独一个提交，方便你决定带不带），让升级后的 gen-model 把它编进后端，起本地栈把网页版走一遍。
2. 桌面版连升级后的 gen-model：装载、增量刷新、`.mesh` 原生读取各走一遍。
3. 证据：plant-ui 一篇 `docs/evidence/2026-11-27-bevy-egui-upgrade.md`，gen-model 侧一篇，写清跑了什么、结果、与基线的差异、没验到的。
4. 把 D14 列的收口动作整理成清单交给你。

## 六、风险

- **三维画面回归难定位**：四个版本的变更叠在一起。对策是 D5 的切片与阶段零的基线；没有基线的地方（材质、法线朝向不在数值基准里）只能靠截图与人眼。
- **闸门与尺寸回执**：依赖的调度语义连变两次。这是最可能出「偶发、难复现」问题的地方，所以单独成片并做压测。
- **WebGL2**：缺浮点颜色缓冲的设备、prepass 配 `Msaa::Off` 的前提、WESL 着色器在 WebGL2 上的表现，都要在真浏览器里验；网页端输入法与剪贴板取决于 winit fork 的去留。
- **wgpu 校验补丁退役**：可能冒出视口或裁剪矩形越界的 panic，原生与网页端都可能。
- **像素会变的三个来源**：egui 0.37 的缺省样式与字体栅格化、`Tonemapping::None` 的新语义、bevy_egui 对用户纹理 alpha 的处理。像素采样验收可能先大面积变红，再逐项收。
- **探针**：无障碍树的层级与角色变了，`inspect tree` 的输出以及靠它的脚本要跟着改，改之前这套验收手段本身是瘸的。
- **gen-model 的数值漂移**：见 D11。影响内容寻址缓存与对拍基线。
- **rkyv 清点量大**：两条 aios_core 线各约 90 处派生。漏项会在编译期暴露，但「布局保持逐字节一致」要靠测试守。
- **两条 aios_core 线改两遍**：容易改出分歧，靠补丁重放与对 diff 控制。
- **在途分支冲突**：plant-ui 有 9 个、gen-model 有 41 个 worktree 在途。egui 那段有大面积机械替换，`main.rs` 一万三千多行是冲突重灾区。机械替换单独成提交；什么时候合由你定。
- **vendor 重跑**：5 万文件量级的提交，仓库体积会明显增长（增量没量，见 §九）。
- **磁盘与编译**：一整套新的编译目录（原生与 wasm、debug 与 release）。D 盘剩 114 GB，并发仍按 `jobs = 8`。
- **上游还在动**：版本在阶段零冻结，中途不追新的补丁版；bevy_egui 发了带 0.37 的版本后按 D9 评估。
- **依赖仓的主目录在动**：e3d-io 有 103 个未提交改动，联接过去等于跟着它走，那边一改，这边的编译结果也会变。

## 七、非目标

- 不换渲染后端（WebGL2 不换 WebGPU），不引入 Bevy 的新能力（bevy_ui、Feathers、BSN 等），不借机重构 view3d。
- 不合并两条 aios_core 线。
- 不升 rkyv 0.8，不升 parry、surrealdb、nalgebra 的大版本，不动 e3d-io 与 e3d-attlib。
- 不改任何功能，不改界面外观（D10）。
- 不推送、不合入主线、不发版、不换站点上的网页版（D14）。

## 八、每段的改动落点

| 阶段 | 仓 / 目录 | 分支（名字可改） |
|---|---|---|
| 一 | gitee：nalgebra、rust-ploop-processor | `glam-0.33` |
| 一 | old-aios-core | `upgrade/bevy-0.20` |
| 一 | e3d-model、plant-mbd | `upgrade/glam-0.33` |
| 一 | gen-model（含 pipe-model、python、tools/aios-patch） | `upgrade/bevy-0.20` |
| 二 | plant-ui | `upgrade/egui-0.37` |
| 三 | plant-ui（含 `vendor/rs-core`、`vendor/bevy_egui`）；gitee：bevy-wasm-tasks | `upgrade/bevy-0.20`，从阶段二的分支上拉 |

## 九、没核实的与要你补的

1. 2025-06-11 的快照里，0.17 指南的哪些条目已经生效：只按 PR 号（大于 #19592 的一定没进）和代码里的名字判断（`RenderSystems`、`TransformSystems` 已是新名；`fullscreen_shader_vertex_state`、`weak_handle!`、`Trigger`、`EventWriter` 还是旧名），没有逐条核。
2. winit fork 的网页输入法补丁现在是否还在起作用（`vendor/bevy_egui35` 自己也有 text agent 与 `web_clipboard.rs`）：只读了 diff，没在浏览器里验。
3. wgpu 那处校验补丁现在还有没有触发场景。
4. 色调映射补丁在 0.20.1 下是否仍需要：0.20.1 的 `prepare_view_tonemapping_pipelines` 仍对所有带 `ViewTarget` 的视图建管线，但 `Tonemapping::None` 的实现变了。
5. gpu-allocator 补丁在 wgpu-hal 30 下是否还需要。
6. `Transform::is_nan` 的调用点数量（与 f32 的同名方法混在一起，没分开数）；gen-model 里 `bevy_reflect::List` 那一处的用途。
7. rkyv 派生里哪些类型运行期真的被归档：已知 `PlantMesh` 与 attmap，其余没追。
8. e3d-model、plant-mbd、rs-core 在 glam 0.33 下有没有 API 级的编译差异。
9. eframe 0.37 在 `default-features = false` 下剪贴板 feature 要不要显式开；`wasm-bindgen = "=0.2.126"` 在新依赖图里是否还成立；getrandom 0.3 与 0.4 并存时 wasm 的后端配置。
10. 0.20.1 下 `load_internal_asset!` 是否还在（`weak_handle!` 还在，但已标弃用）；`render_system` 的替代锚点是哪个。
11. egui_dock 的 CHANGELOG 最新一节标题写的是「0.20.0 … egui 0.27」，看着是笔误；本文以 crates.io 上 0.22.0 的依赖声明（egui ^0.37）为准。
12. vendor 重跑后的仓库体积增量、全量构建耗时、wasm 体积变化，都没量。
13. **要你补的**：gen-model 这边哪几套对拍算这次的验收门槛（`scripts/` 下有 `mission-gate.ps1`、`Run-L3Suite.ps1`、`Run-E3DFixtureSuite.ps1`、`Compare-SlykRvm*.ps1` 等，我没法替你选）；三维截图用哪批固定 refno；网页端验收用哪台缺浮点颜色缓冲的设备。

## 十、调研依据

- 两仓的 `Cargo.toml`、`Cargo.lock`、`.cargo/config.toml`、`rust-toolchain.toml`；`cargo tree --locked --offline -i`（gen-model）。
- cargo git 缓存（`D:/Rust/.cargo/git/db`）里各 fork 对上游合并点的 `git log` 与 `git diff`。
- 在 `crates/`、`vendor/rs-core`、`old/vendor/*`、gen-model `src` 里按名字做的统计（§2.4、§3.2、§3.3 的命中数）。
- crates.io API：各 crate 的版本列表与依赖声明（2026-11-27）。
- Bevy 迁移指南 0.16→0.17、0.17→0.18、0.18→0.19、0.19→0.20（bevy.org）；Bevy `v0.20.1` 标签下的 `bevy_transform`、`bevy_pbr/src/render/light.rs`、`bevy_core_pipeline/src/tonemapping/mod.rs`、`examples/shader_advanced/custom_post_processing.rs`。
- egui、eframe、egui_extras、egui_dock、bevy_egui 的 CHANGELOG；bevy_egui 的 PR #493、#500、#510、#512；egui-phosphor 与 bevy-wasm-tasks 主分支的 `Cargo.toml`。
- 本仓文档：`docs/plans/view3d-migration.md`、`vendor/patches/README.md`、`README.md`、`docs/plans/2026-11-26-pbs-tree-port-plannotator.md`（格式参照）。

## 进度

每阶段追加一节：跑了什么、结果、与计划不符之处。日志在 `wt-bevy20/_logs/`，证据在 `wt-bevy20/_evidence/`，脚本在 `wt-bevy20/_scripts/`。

### 阶段零：基线与预检（2026-11-27 15:30 完成）

**工作区**（`D:/work/plant-code/old/wt-bevy20/`，只在本地提交，不推送）

| 目录 | 分支 @ 基点 | 用途 |
|---|---|---|
| `plant-ui` | `upgrade/egui-0.37` @ `565147eb4` | 升级 |
| `gen-model` | `upgrade/bevy-0.20` @ `b38334d05` | 升级 |
| `gen-model-wip` | `upgrade/wip-snapshot` @ `bef8dc867` | 主目录当时未提交状态的快照（84 改 4 删，另有未跟踪源文件），只用来验证，不合并 |
| `vendor/old-aios-core` | `upgrade/bevy-0.20` @ `1d17e36` | 升级 |
| `vendor/e3d-model`、`vendor/plant-mbd` | `upgrade/glam-0.33` @ `aa7fc2b` / `3dbf13a` | 升级 |
| `forks/nalgebra` | `glam-0.33`（`b1ac7e0f`） | 从 cargo 的 git 缓存克隆，补了 `glam033` |
| `base/` | 游离在各自基点 | 一整套不动的基线副本（gen-model 快照、old-aios-core、e3d-model、plant-mbd），录金标准与做对照用 |
| `vendor/e3d-io`、`vendor/e3d-attlib`、`manifold-csg` | 目录联接 | 指回主目录 |

主目录这段时间在继续前进（e3d-model main 到了 `a700ac0`，plant-ui master 到了 `65c4e6467`）。升级分支停在录基线时的基点上不追，否则前后对比不成立；并到最新主线放在收口时做。

**与计划写的不一样的四件事**

1. plant-ui 的 `vendor/registry` 没有「全部入库」。`.gitignore` 忽略了它，git 里留着的是一份旧残本：比盘上少 37 个 crate 目录，另有 2478 个文件内容不同；离线构建靠的是主目录盘上那份。§2.2 那一格与 D13 的「继续入库」都不成立。改为：`vendor/registry` 不提交，升级 worktree 里重跑 `cargo vendor` 得到的目录在收口时整目录交接。
2. gen-model `refactor` 的 HEAD 自己编不全：带 `http_api` 的 `aios-database`（缺 `data_interface::db_tree`、`handlers::rooms_rule_*`，它们只在主目录未提交的改动里，自 `5d950b0d4` 起）与 lib 测试（对不上 e3d-model 的 `CompareReport.root_name_mismatch`）都编不过。所以基线录了两份：干净 HEAD 一份、未提交状态快照一份。升级分支留在干净 HEAD 上，这两层在快照上验。
3. rkyv 的归档字节不只是 `.mesh` 的契约。`trans:⟨…⟩`、`aabb:⟨…⟩`、`geo_relate` 的记录 id 是 `gen_bytes_hash` 对归档字节算的，字节一变，库里既有的行就对不上新算的 id。D7 的「逐字节一致」因此是硬要求。
4. plant-ui 的基线本来就有告警（`cargo check`：rs-plant 2、view3d 15、bevy_egui35 2；clippy：plant-ui 27、rs-plant 19、view3d 26、plant-csg 8、plant-room 4、plant-ui-data 4）。阶段二、三出口判据里的「无告警」按「不比基线多」执行。

**基线**

| 对象 | 跑法 | 结果 |
|---|---|---|
| plant-ui `565147eb4` | `cargo check -p plant-ui -p rs-plant --all-targets` | 通过 |
| | `cargo test -p plant-ui -p rs-plant` | 699 过 / 0 败 / 1 忽略 |
| | `cargo clippy -p plant-ui -p rs-plant --all-targets` | 通过（告警数见上） |
| | `cargo test -p plant-ui-view3d -p plant-room -p plant-csg` | 193 过 / 0 败 |
| | 画廊 9 个场景、独立壳 3 个场景（含 `--look-demo` 两档）的截图与控件树 | 12 组齐；look-demo 稳态帧时间 16.7 ms，离屏图 3936×2370 |
| | 入库的 `web/public/pkg/rs-plant_bg.wasm` | 97,269,645 字节 |
| gen-model 干净 HEAD | CI `offline-increment-regression` 的各层 | 三道护栏、增量契约 35、两删 6、会话自检 16、会话对 20、基线流 10、登记表 5 全过；`http_api` 的 check 与两份 lib 测试编不过（上面第 2 条） |
| gen-model 未提交快照 | 同上 | 全部编得过。lib（`project_hd`）3329 过 / 2 败 / 169 忽略；lib（`project_hh`）3325 过 / 2 败 / 169 忽略。两个失败是 `cata_dependency::…::all_three_write_points_persist_catalogue_dependencies` 与 `model_impact::…::the_generation_read_set_mirrors_e3d_model_and_the_model_side_modules`，升级前就红 |

三维截图只有内置的 `--look-demo` 场景；固定 refno 的 PBR、选中描边、房间截断、虚拟孔洞要连后端，没录。基线的可执行文件留了一份（`_evidence/plant-ui-baseline-bin/`），阶段三要补对照时用它。

**预检结论（对应 D3 与 §九）**

- 只解析不构建：egui 一族单升到 0.37，lock 1019 → 1017；整套目标版本 1019 → 1098，winit 收敛成一份 0.30.13。
- gpu-allocator 补丁可以删：wgpu-hal 30 自己用的就是 gpu-allocator 0.28 + windows 0.62（§九 第 5 条）。
- `wasm-bindgen = "=0.2.126"` 不成立了：wgpu-types 30 要 js-sys ≥ 0.3.104，得改钉 0.2.130，`scripts/build-wasm.ps1` 里的 CLI 版本同步；getrandom 0.2 / 0.3 / 0.4 三份并存（§九 第 9 条）。
- nalgebra fork 补 `glam033` / `convert-glam033` 后 `cargo check` 通过。
- 要进浏览器验的两条还没验（上游 bevy_egui 的中文输入法与复制粘贴；缺 `EXT_color_buffer_float` 的 WebGL2 是否仍然启动即 panic），要等阶段三出了 wasm。在那之前 winit fork 与色调映射补丁的去留不定。
- §九 第 13 条没等到回复，按可自动跑的替代执行：gen-model 用 CI 的离线各层加两份金标准测试；e3d-model 用它 README 列的门（`cargo test --lib`、四道静态守卫、55 个集成与真库门）再加六个样例库全量生成、升级前后逐文件比字节；三维截图用 `--look-demo`；缺浮点颜色缓冲的设备记为未验。

### 阶段一：服务端这条线（2026-11-27 19:20 完成；收口动作等你定）

**结果**

old-aios-core、e3d-model、plant-mbd、pipe-model、gen-model 已在 Bevy 0.20.1（crates.io）+ glam 0.33.12 上。gitee 的 bevy fork 与 wgpu fork 从这条线的依赖图里退出。各层测试与升级前逐项相同，落库字节与数值结果逐位不变。细目、证据与复跑办法在 gen-model 的 `docs/verification/2026-11-27-bevy-glam-upgrade.md`（分支 `upgrade/bevy-0.20`）。

| 仓 | 分支（都只在本地） | 提交 |
|---|---|---|
| old-aios-core | `upgrade/bevy-0.20` | `714f560`、`e3e0766`、`39d45a3`、`f949901` |
| e3d-model | `upgrade/glam-0.33` | `629fb5d`、`711f60b` |
| plant-mbd | `upgrade/glam-0.33` | `cdf5de8` |
| gen-model | `upgrade/bevy-0.20` | `f4a9a4e7b`、`09840b5b7`、`6625d3dee`、`06126bd70`、`30ec36390` |
| nalgebra（本地克隆 `forks/nalgebra`） | `glam-0.33` | `b1ac7e0f` |
| rust-ploop-processor（本地克隆 `forks/rust-ploop-processor`） | `glam-0.33` | `8c54e6e` |

**出口判据逐条**

| 判据 | 结果 |
|---|---|
| CI 那几层在本机全绿，两道护栏照过 | 与升级前逐项相同。升级前就不成立的照旧：干净 HEAD 编不全（在未提交状态的快照上验）、两个 lib 测试 |
| 旧 `.mesh` 文件全部读得回来 | 兼容测试过；语料目录 118,452 个文件，新旧两版读出的内容相同，重新序列化仍是原字节 |
| 升级前后各生成一遍、逐文件对比（D11） | e3d-model 六个样例库全量生成（70,587 件）的 36 个产物文件逐字节相同。gen-model 连数据库的整库生成没跑，要现场的数据库栈 |
| 你点名的对拍套件 | 没等到点名，用的是能自动跑的：CI 离线各层、CI 之外的 15 个集成测试、e3d-model README 列的全部门、两份金标准 |

**与计划不同的地方**

1. D11 原本接受「末位有浮点差，逐类解释」。实际做到了没有差。办法是把 glam 0.29.3 与 0.33.12 逐函数对拍（1,037 个用例，每例两万组输入），再让编译器列出服务端对 glam 的全部调用点（170 个函数、4,699 处），两边一对：会变的只有 5 个函数、15 处调用，都按旧算式留在了本仓（aios_core 的 `transform_from_mat4` 与 `mat3_inverse`，e3d-model 的 `glam_pin`）。不这么做的话：世界变换约八分之一的末位会变，`trans:` 记录 id 跟着变；e3d-model 六个样例库里有两个库的产物会变（试过）。
2. §六 说 rkyv 的漏项「会在编译期暴露」，不成立。rkyv 的派生把字段约束放在 `where` 子句里，字段漏挂包装要到有人归档那个类型才报错。第一遍清点就漏了两个字段，是金标准测试编不过才发现的。现在 aios_core 里有一张编译期清单（74 个 rkyv 类型逐个要求仍能归档），§九 第 7 条不再需要逐个追。
3. e3d-model、plant-mbd 在 glam 0.33 下没有 API 级的编译差异（§九 第 8 条）。
4. plant-mbd 的 glam 版本要求在过渡期写成范围（`>=0.29, <0.34`）：它被两条线共用，gen-model 已到 0.33，plant-ui 要到阶段三才到。阶段三做完收紧。
5. §九 第 6 条：`Transform::is_nan` 在 old-aios-core 只有 1 处调用；gen-model `main.rs` 里的 `bevy_reflect::List` 是一处没被用到的 import，按新路径改了，没删。
6. plant-ui 那条线的 `vendor/rs-core` 重放这组改动时，直接用 `wt-bevy20/_scripts/patches/aios_core_*.py` 与 `rkyv_glam_with.py`。

**没验的**

- 连数据库的整库生成与增量、`aios-database rvm-check` 全库对拍。
- Linux 出包。`min` / `max` 一族对正负零的取法跟工具链有关（本机这套上两版相同，旧 rustc 上不同），换工具链出包前要在那套工具链上把对拍程序跑一遍。
- `python/`（aios-py）升级前后都编不过，同样的两处错，与升级无关。

**收口时要做的（D14，等你定）**

1. 推 gitee：nalgebra 与 rust-ploop-processor 的 `glam-0.33` 分支；推完删掉 gen-model `Cargo.toml` 里两段临时 `[patch]`，重新解析 `Cargo.lock`。
2. 推 old-aios-core 的 `upgrade/bevy-0.20`，把 gen-model `Cargo.toml` 与 `python/Cargo.toml` 里 aios_core 的 rev 改到新提交。
3. e3d-model、plant-mbd 的分支并进各自主线（e3d-model 主线已前进，`changelog.md` 顶部两边各加了一节，都留）。
4. gen-model 的 `upgrade/bevy-0.20` 并进 refactor（升级改动在主目录未提交状态的快照上能干净套上）。

### 阶段二：plant-ui 第一段——egui 0.35 → 0.37（2026-11-27 22:00 完成；收口动作等你定）

**结果**

plant-ui 在 `upgrade/egui-0.37` 上到了 egui / eframe / egui_extras / egui_inspection 0.37.0、egui_dock 0.22.0、egui-phosphor 0.14.0，Bevy 没动。测试与告警数同升级前。界面拿升级前后两份可执行文件逐像素对过：除了两处一两个点的差别，相同。细目、图与复跑办法在 plant-ui 的 `docs/evidence/2026-11-27-egui-0.37-upgrade.md`（该分支上）。

| 提交（都只在本地） | 内容 |
|---|---|
| `6ec2da487` | 换依赖，连同编得过、测得过所需的全部改动（`vendor/bevy_egui35` 适配、截图回调、`TabViewer::id`、测试帧清纹理增量等） |
| `44e7681a6` | 0.37 的三个改名（`Id::new` → `Id::unique`，`UiBuilder::id` / `Ui::id` → `scope_id`），81 处，机械替换，单独一个提交 |
| `5e300572b` | 主题里钉回文本框与「闲时不画框的按钮」的尺寸（D10） |
| `0e6e9f15f` | calamine 两处声明对齐到同一个 rev——不改这个，`cargo vendor` 跑不起来 |
| `2566278bc` | 证据文档、图、CHANGELOG 一条 |

**出口判据逐条**

| 判据 | 结果 |
|---|---|
| `cargo check` / `cargo test` / `cargo clippy` 全绿、无告警（含弃用告警） | 入库的离线配置下与升级前逐项相同：699 过 / 0 败 / 1 忽略，另三个 crate 193 过；告警行数不比升级前多；0.37 的弃用告警为 0 |
| 画廊与独立壳截图对基线：差异只剩字形栅格化这一类 | 画廊 9 个、独立壳 3 个场景，加独立壳里 20 条操作路径 42 处停靠。字形栅格化没有差别。要靠主题钉回去才不变的两类已钉；留下两处没钉：下拉框在行里上移 1.1 个点（原先偏下，现在居中）、带子菜单的右键菜单宽 2.3 个点 |
| 桌面版连后端走一遍主要流程；`inspect` 的 `tree` / `click` / `shot` 可用 | 探针的读树、点击、右键、拖动、滚轮、敲字、敲键、截图在两份可执行文件上跑同一套路径，结果一致。连真后端没做 |
| release wasm 在浏览器里：中文输入、复制粘贴、截图探针可用 | 包出得来（97.6 MB，比入库的大 0.36%），没有覆盖 `web/public/pkg`。Chrome 里界面起得来；仓库里请求层验证脚本的 `look` / `post` / `baseline` 三个计划通过；脚本驱动的输入法组字、键入、复制、粘贴四步都对，入库的旧包上同样。「截图探针」是判据写错了，网页版没有探针 |

**与计划不同的地方**

1. D10 说「在主题里钉回现值」。0.37 改的不是 `Style` 里的缺省值，而是把文本框的内边距与最小高度挪进了新的主题机制，`Style` 够不着；钉它要实现 `StyleProvider`，这个 trait 只在 egui 的 `experimental` 特性下公开，所以根 `Cargo.toml` 给 egui 开了这个特性（只放开可见性）。下次升级这一处可能要跟着改。
2. 钉了但连旧毛病一起留着的一处：「闲时不画框的按钮」（下拉列表里没选中的行、`selectable_label` 一类）在 0.35 里悬停或选中时会长大 2 个点，0.37 修掉了。按 D10 钉回了 0.35 的尺寸，那 2 个点的跳动也就还在。想跟上游，删掉 `ButtonMetrics` 与注册它的一行即可——**这一处由你定**。
3. 没钉的两处（下拉框、右键菜单）主题够不着：前者要在每个调用点上故意挪 1.1 个点，后者是控件自己的画法。**要不要另想办法钉，由你定**；我的建议是不钉。
4. §3.3 没列到的一条：egui 0.36 起 `TexturesDelta` 在 debug 构建里断言「丢弃时必须为空」。不处理的话 debug 版第二帧就 panic，`cargo test -p plant-ui` 有 34 个失败。
5. §3.3 列了而实际没命中的：`Panel` 的构造参数、`WidgetType` → `Role`、`RawInput` 构造 9 处，都不用改。
6. 修饰键改成事件之后只在变化时发（照上游 bevy_egui #505）；每帧都发会让界面永远不停地重绘。
7. 重跑 `cargo vendor` 被一个 10 月 25 日起就在的问题挡住（calamine 一个带 rev、一个不带，算两个 git 源），顺手修了。重跑还会冲掉 `vendor/registry/bevy_core_pipeline` 里那处本地补丁，已从重跑前的副本放回。
8. 当天这台机器的显示设置变过（每点像素 2 → 2.25），阶段零录的界面基线对不上了。之后的对照改成每次把升级前那一对可执行文件重跑一遍，两边背靠背。
9. 探针读到的控件树变了形状（面板、页签、分隔条、弹出层的角色；图标按钮有了名字；一部分自动 id 重排）。仓库里没有按角色名或 id 找控件的脚本，不用改。

**没验的**

- 连 gen-model / rs-server 的流程（装载、提资、模型更新）。
- 真人在浏览器里用系统输入法敲字、按 Ctrl+C / Ctrl+V。
- Linux / macOS。

**收口时要做的（D14，等你定）**

1. `upgrade/egui-0.37` 并进 master。master 这段时间在继续前进（阶段零时看是 `65c4e6467`），在途改动里新写的 `Id::new` / `.id(…)` 合过来会有弃用告警，照 `44e7681a6` 的三条改名重做；CHANGELOG「未发布」一节两边都加了内容，都留。
2. `vendor/registry` 不入库：升级工作区里重跑出来的那份（1000 个目录）要整目录交接到主目录，否则主目录离线编不过。重跑前的副本在 `wt-bevy20/_backup/vendor-registry-before-stage2`。
3. 网页发行包（`web/public/pkg`）没有动，要不要用新代码重出由你定。
