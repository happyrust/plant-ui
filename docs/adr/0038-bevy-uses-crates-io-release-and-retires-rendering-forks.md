# Bevy 改用 crates.io 正式版，退役渲染侧 gitee fork 与本地补丁

状态：**已接受**（2026-11-27 随计划定案：用户 13:10「使用plannatator 制定计划 ，我想将plant-ui 和当前的gen-model依赖的bevy 和egui 都升级到最新版」，
13:47「[无人值守] 按推荐方案继续下一步。如果没有任务就去issue里面去领取。」，计划 D1–D14 按推荐项实施，评审页没有操作。
2026-11-28 在 plant-ui 上实施完，本地提交，还没推送）。
本文记计划 D1–D3、D5、D7–D9、D14 落到 plant-ui 上的部分；决定按本文自己的 D1–D3 编号，提到计划里的条目写「计划 Dn」。
本文 D3 第 4 条是施工中才冒出来的取舍，同样是在无人值守的答复下照推荐项做的，不是用户亲口定的；改动单独一个提交（`3c3729173`），可以单独撤回。
计划：`docs/plans/2026-11-27-bevy-egui-upgrade-plannotator.md`（眼下还没入库）。
验证：`docs/evidence/2026-11-28-bevy-0.20-upgrade.md`。
相关：ADR-0032（E3D 外观；它的 D7 带的色调映射补丁在这里退役）。

## 背景

升级前，plant-ui 的三维栈绑在一套 gitee 分叉组合上：

- `bevy`：`gitee.com/happydpc/bevy @ 9d8f7921`（版本串 `0.16.0-dev`，实为上游 main 在 2025-06-11 的快照 `8ab71a699` / `#19592` 加上约 40 行本地改动）。
- 连带捆绑的四个图形与窗口 fork：`wgpu`（24，`d7dfe449`）、`winit`（0.30.9，`63a3129a`，与 eframe 带进来的 `0.30.13` 并存）、`accesskit`（0.18）、`naga-oil`（0.17）。
- 两处额外本地补丁：`vendor/gpu-allocator`（把 `windows` 钉到 0.58 对齐 `wgpu-hal 24`）与 `vendor/patches/0001-bevy_core_pipeline-only-queue-the-tonemapping-pipeline-for-HDR-views.patch`（ADR-0032 D7）。
- `vendor/bevy_egui35`：落后上游 8 个版本的 `0.35.1` 手工移植版，另带 4 个网页端剪贴板 / 中文输入法补丁。

留着这套 fork 组合，每次升 Bevy 或 egui 都要连带维护五个图形仓分叉和旧版 `bevy_egui35`。对照 cargo 的 git 缓存核过实质 diff：渲染侧的本地改动大多数已经不再需要，剩下的可以挪回本仓自己的代码，或者收到更小的范围里。

## 决定

### D1　Bevy 改用 crates.io 正式版 `0.20.1`，退役五家图形侧 gitee fork 与两处本地补丁

根 `Cargo.toml` 改为 `bevy = { version = "0.20.1", default-features = false, features = [...] }`（25 个特性，按 0.20.1 拆分后的清单重列：相机 / 灯光 / 网格 / 着色器 / 材质及鼠标 / 键盘 / 触摸各自成特性，显式开 `async_executor` 与 `multi_threaded`，`bevy_anti_aliasing` → `bevy_anti_alias`，`bevy_mesh_picking_backend` → `mesh_picking`，见提交 `156cb81a2`），`glam` 同步升到 `0.33.12`。中间不停站，一次跨到 0.20.1（计划 D5）。

下表记退役的每一项当初为什么在、现在为什么不需要、验到了哪一步：

| 退役项 | 原先为何存在 | 现在为何不需要 | 验到哪一步 |
|---|---|---|---|
| `gitee.com/happydpc/bevy`（`9d8f7921`） | 源码约 40 行：依赖改指 gitee；给 `Transform` 加 rkyv 0.7 派生与 `is_nan()` / `transform_vec3()`；`NextState::is_pending` / `clone_pending`；WebGL2 下平行光数与级联数的上限从 1 改到 10；sprite 拾取去掉视口偏移 | 场景里只有一盏不投影的平行光（车头灯），`NextState` 那两个方法与 sprite 拾取本仓不用；`Transform` 的 rkyv 0.7 归档包装（21 个文件 93 个字段、72 个类型的编译期清单）与原来靠 fork 私有方法的几处入口都收进了 `vendor/rs-core`（`b0be3f678`–`34869208a`），归档字节不变（计划 D7：rkyv 留在 0.7） | 原生五层全过；`rkyv_glam` 的布局单测通过 |
| `gitee.com/happydpc/wgpu`（`d7dfe449`，v24） | 把 `set_viewport` / `set_scissor` 的越界校验整段注释掉 | 关掉上游校验是权宜做法；回到上游 `wgpu 30.0.2`，真撞上越界就在宿主 / view3d 这边把矩形夹住，不再改 wgpu（计划 D3） | 原生压测 13 轮（拖分隔条、最小化再恢复、连发改尺寸）没撞上越界校验；网页端在 Chrome（WebGL2）里带演示厂画过 E3D 外观、web PBR 外观与点选描边，控制台没有 wgpu 的报错。带真模型的网页端**没验** |
| `gitee.com/happydpc/winit`（`63a3129a`，0.30.9） | 网页端加一个隐藏的 `<input id="winit_input_agent">`，把组字事件转成 `WindowEvent::Ime`；另有一处 Windows 编译修正。结果是与 eframe 的 `0.30.13` 并存两份 | Bevy 0.20.1 与 eframe 0.37 收敛到 crates.io 的同一份 `winit 0.30.13`；网页端桌面浏览器的中文输入法改由 `vendor/bevy_egui` 的文本代理补丁（`4eca94e77`）承担 | 原生端走窗口消息的真实输入 14 步新旧一致；Chrome 里脚本驱动的文本输入 4 条期望全过（输入法组字、键入、组字接在已有文字后面、粘贴，每条都经页面的复制路径读回），0 panic。真人用系统输入法敲字**没验**（顶不住的话，按计划 D3 把那处补丁变基到 `0.30.13`，经 `[patch.crates-io]` 挂回来） |
| `gitee.com/happydpc/accesskit`（0.18） | 依赖改指 gitee，加 macOS 一处 14 行改动 | Bevy 0.20.1 直接用 crates.io 的 `accesskit 0.24`（与 egui 0.37 的 `0.25` 并存） | 原生端控件树新旧对照全部按 id 配上 |
| `gitee.com/happydpc/naga-oil`（0.17） | 只是把 `wgpu` 改指 gitee | Bevy 0.20 去掉了 `naga_oil`，改用 WESL；`plant-ui-view3d` 的 4 个着色器都译成了 `.wesl`（计划 D8；`2b7fd9e5b`、`703a88c29`、`f195527b7`、`78fd44d59`） | 原生端与 WebGL2 上，运行时四个着色器都编译通过；原生端新旧抓图对过 |
| `vendor/gpu-allocator`（`[patch.crates-io]`） | 把 `windows` 钉到 `0.58`，对齐 `wgpu-hal 24` | `wgpu-hal 30` 自己依赖 `gpu-allocator 0.28` + `windows 0.62`，补丁目录在 `156cb81a2` 删了 | 编译、运行都过 |
| `vendor/patches/0001-bevy_core_pipeline-…patch`（ADR-0032 D7） | 旧快照的 `prepare_view_tonemapping_pipelines` 对所有视图写死按 `ViewTarget::TEXTURE_FORMAT_HDR`（`Rgba16Float`）特化，缺 `EXT_color_buffer_float` 的 WebGL2 设备一启动就 panic | 上游 0.20.1 的 `bevy_core_pipeline` `tonemapping/mod.rs`（265、345–351 行）按 `key.target_format = view.target_format` 特化，非 HDR 视图不再要 `Rgba16Float` | 源码核过；照当初发现问题的办法（在 Chrome 里把这两个扩展藏起来，`docs/evidence/2026-10-22-e3d-look.md` §5）复验过：不带补丁也起得来，带着演示厂的模型点选也不崩，降级那句照出。真缺扩展的物理设备手头没有。`.patch` 文件留作记录（`vendor/patches/README.md`） |

### D2　留下来的本地源码树与 fork，以及各自回到上游的条件

眼下回不到 crates.io 的改动集中在下面几处，各自写明什么时候可以退：

| 保留项 | 当前来源与改动 | 回到上游的条件 |
|---|---|---|
| `vendor/bevy_egui`（替下已删除的 `vendor/bevy_egui35`） | 以上游 `bevy_egui 0.43.1` 原样为底（`7946746b0`，计划 D9），叠加：1）照上游 PR `#510` 升 egui 0.37（`aaccdff8d`，3 个文件 6 行）；2）重放原 `bevy_egui35` 的 4 个网页端补丁——`Ctrl/Cmd+C/X/V` 在捕获阶段放行（`7b1009c5e`）、粘贴只进一次（`e63f74718`）、内网 HTTP 下退回 `execCommand('copy')`（`1decd42fc`）、桌面浏览器里的中文输入法（`4eca94e77`） | 上游发出支持 egui 0.37 的正式版，并且这 4 个网页端剪贴板 / 输入法问题在上游解决（`#512` 覆盖其中一部分输入法）之后，再评估换回 crates.io |
| `vendor/forks/egui-phosphor` | 上游 `0.14.0` 只改 `Cargo.toml` 里 1 行依赖（`egui ^0.36` → `^0.37`），经 `[patch.crates-io]` 挂入 | 上游发出声明 `egui ^0.37` 的版本后，删掉该目录与 `[patch.crates-io]` 条目 |
| `bevy-wasm-tasks`（`github.com/happyrust/bevy-wasm-tasks`，原先在 `gitee.com/happydpc`） | 上游停在 Bevy 0.18；本仓还依赖 fork 里「宿主退出后 `sleep_updates` 永久挂起」的修正（`28b30f8ee`）。`bevy-0.20` 分支（`46a41e65a`）把它换到了 Bevy 0.20.1：升级期间经临时 `[patch]` 指到本地克隆，收口时（2026-11-29，计划 D14）推到 GitHub，`Cargo.toml` 的 `rev` 钉在这个提交上，临时 `[patch]` 删掉 | 上游出了 Bevy 0.20+ 的版本并合入宿主退出的修法后退役 fork |
| `nalgebra`（`github.com/happyrust/nalgebra`，原先在 `gitee.com/happydpc`） | `parry 0.17` 钉 `nalgebra ^0.33`（上游到 `0.35` 才支持 glam 0.30–0.33），所以在 `0.33` 的 fork 上补了 `glam033` / `convert-glam033`（`glam-0.33` 分支，`b1ac7e0f4`）：升级期间经临时 `[patch]` 指到本地克隆，收口时（2026-11-29，计划 D14）推到 GitHub，`vendor/rs-core` 与 `vendor/forks/parry` 里的声明都钉在这个提交上，临时 `[patch]` 删掉 | `parry` 升级到不再钉 `nalgebra 0.33` 之后退役 fork |
| `rust-ploop-processor`（`github.com/happyrust/rust-ploop-processor`，原先在 `gitee.com/happydpc`） | 内部的仓，跟着 `glam 0.29 → 0.33`（`glam-0.33` 分支，`8c54e6e27`）：升级期间经临时 `[patch]` 指到本地克隆，收口时（2026-11-29，计划 D14）推到 GitHub，`vendor/rs-core/Cargo.toml` 里的声明钉在这个提交上，临时 `[patch]` 删掉 | 内部的仓，没有上游可回 |
| `vendor/forks/parry`（以及 `vendor/forks/rstar`、`vendor/rs-core`） | `parry 0.17` 是本地 path fork（`vendor/rs-core/Cargo.toml` 60、65 行），里面的 `nalgebra` 指到上面那个 fork；`vendor/rs-core` 是可编辑的 `aios_core` 源码树 | 这次不动（计划 D3）；等几何内核升级到不再用 `parry 0.17` 时再看 |

### D3　跑起来之后遇到的四处语义变化与处理

这次一步跨过 Bevy 四个版本、`bevy_egui` 八个版本。编译期的 API 迁移之外，背靠背抓图与压测查出四处会动到像素或稳定性的变化，逐条处理如下。

1. **`Tonemapping::None` → `Tonemapping::Linear`（提交 `9d8bb697f`）**
   - **变化**：两台相机都不是 HDR，色调映射在 PBR 片元着色器里做（`TONEMAP_IN_SHADER`），不走 tonemapping 那一遍。升级前的快照里 `None` 只是曲线恒等，负值照夹、曝光照乘、去色带抖动照加；0.20.1（`bevy_pbr` `render/mesh.rs` 485–494 行）这一整段要求 `tonemapping.is_enabled()`，`None` 下连夹负值与抖动也没了，还会因为 `Camera3d` 缺省带着 `DebandDither::Enabled`（`bevy_core_pipeline` `core_3d/mod.rs` 104 行）在启动时打一条告警。
   - **处理**：主相机（`crates/plant-ui-view3d/src/lib.rs` 1473 行）与选中描边的遮罩相机（`selection_outline.rs` 245 行）改成 `Tonemapping::Linear`——0.20.1 的 `TONEMAP_METHOD_LINEAR` 就是原来 `TONEMAP_METHOD_NONE` 那一支，函数其余部分逐行相同。E3D 外观下走 `StandardMaterial` 的演示蓝球，新旧在阈值 0 下 0 个像素不同。

2. **`PbrPlugin::prepass_enabled` 成了没人读的字段（提交 `d80f230ad`）**
   - **变化**：升级前的快照里 `PbrPlugin` 把这个字段交给 `MaterialPlugin::<StandardMaterial>`；0.20.1 里字段还在（`bevy_pbr` `lib.rs` 129 行），但 217 行建 `MaterialPlugin::<StandardMaterial>` 时不带它，没有代码再读——材质进不进 prepass 只看 `Material::enable_prepass()`（`material.rs` 1688 行，缺省 `true`）。`crates/plant-ui-app/src/main.rs` 450–453 行的 `PbrPlugin { prepass_enabled: false }` 于是静悄悄失效：E3D 外观下 `StandardMaterial` 画的辅助几何（三轴、断口、标注线、无效 TUBI 的兜底虚线、演示蓝球）全进了 prepass，被后处理描上边线，还挡掉身后的边线。
   - **处理**：`SglLookPostPlugin` 在渲染世界里加一个系统 `keep_standard_materials_out_of_prepass`（`e3d_look/post/mod.rs`），排在 `StandardMaterial` 的材质准备之后、prepass 特化之前，把每份已准备好的 `StandardMaterial` 的 `prepass_enabled` 关掉；没有要关的就只读不写。单测钉住。`main.rs` 那句设置留着并写了说明，上游把字段接回去之后这个系统可以直接删。它依赖的是 Bevy 渲染内部的公开字段，上游改了会编译不过，不会悄悄失效。

3. **离屏图的格式改成 `Rgba8UnormSrgb`（提交 `bcbb88740`）**
   - **变化**：0.20.1 里渲染到图像的相机用这张图的格式建主纹理，格式是提取相机时在渲染世界里查的（`bevy_render` `camera.rs` 606–618 行）；升级前主纹理一律是 `bevy_default()`，与目标图无关。改窗口大小时 `apply_resize` 新建一张离屏图并把相机指过去，那一帧新图在渲染世界里还没准备好，查不到格式，退回 `Rgba8UnormSrgb`。合成与选中描边两条管线的目标格式原来写死 `Bgra8UnormSrgb`，对不上，触发 wgpu 校验错误；Bevy 0.20 遇到校验错误直接退出程序（退出码 0，没有 panic）。
   - **处理**：`VIEWPORT_TEXTURE_FORMAT` 改成 `Rgba8UnormSrgb`，也就是 Bevy 退回的那个格式，每一帧都对得上；遮罩图本来就是它，没有别的地方依赖字节序。离屏图的单测加一条断言钉住。压测 13 轮（拖分隔条、最小化再恢复、连发改尺寸）新旧都过，逐轮对拍视口没有超过 8 / 255 的像素。

4. **`bevy_egui` 不再给纹理多乘一次 alpha（提交 `3c3729173`；无人值守的答复下照推荐项做的，可以单独撤回）**
   - **变化**：旧的 `vendor/bevy_egui35` 在 CPU 上把 egui 纹理除回直通色，再在 `egui.wgsl` 里线性空间乘一次 `rgb * a`，等于把所有纹理当直通 alpha 读。上游 0.39.1（`#465`，`vendor/bevy_egui/CHANGELOG.md` 78 行）删掉了这一次乘法，CPU 上保留预乘色（`vendor/bevy_egui/src/render/mod.rs` 401 行），与 egui 自己的 `egui_glow` 一致。
   - **影响**：
     - 界面：深色底上的白字抗锯齿边缘略暗（「模型更新」按钮、左上角图标、设置窗里蓝底白字），与画廊（`egui_glow`）同一个口径。
     - E3D 外观：离屏图合成之后 alpha 恒为 1，三维画面逐像素一致（桌面端与 WebGL2 上都拿新旧两版对过）。
     - web PBR 外观：主相机清成透明（`Color::NONE`），Bevy 在透明黑底上混出来的本来就是预乘色。旧版再乘一次 alpha，半透明面落在空背景上的地方偏暗（ADR-0032 76–77 行、`e3d_look/post/mod.rs` 131 行早就把它记成旧 bevy_egui 的毛病）；新版不乘，这些像素比升级前亮：演示厂近景三个通道平均 +8.6 / +6.7 / +5.3，最多 13 / 255，选中之后最多 18 / 255。按「旧 = P·a + B·(1−a)、新 = P + B·(1−a)」逐像素解出的 a 是 0.441，拿它预测另两个通道，误差平均 0.48 / 255。不透明的件平均只差 +0.16 ~ +0.50，没有超过 8 的。
     - 降级的 E3D 外观（缺半浮点颜色附件的 WebGL2 设备，ADR-0032 D7）：降级之后不跑合成那一遍，离屏图底同样是透明的，半透明的件落在空背景上的地方也比升级前亮，而且更明显——网页端藏扩展的新旧对照里，演示厂的半透明房间那一片平均亮约 20、最多 33 / 255。原因与处理口径同 web PBR 外观。
     - 连带一处：`selection_outline.wesl` 原先照旧 bevy_egui 按直通 alpha 输出，换底之后描边落在透明底上的抗锯齿像素偏亮（R 高 5 ~ 10 / 255）。
   - **处理**：保留新画法；`selection_outline.wesl` 改成进出都是预乘色（叠之前把 src 除回直通色，叠完乘上 alpha 交出去；alpha 满的时候不乘，E3D 外观与压在不透明件上的描边逐位不变），单测加三处文本钉子，`e3d_look/post/mod.rs` 与 `sgl_look_post.wesl` 两处注释改成说明那是升级前 bevy_egui 的做法。
   - **复验**（证据文档第 3.8 节）：离线配置下五层全过，数字与改动前相同；改动前后的新版在阈值 0 下对拍，E3D 外观、PBR 未选中、E3D 下点选的视口都是 0 个像素不同，PBR 点选之后只差描边一圈（远景 1948 个、近景 5850 个像素，最大 10 / 255）；对升级前的程序，PBR 下选中半透明壳时描边靠背景一侧的 2866 个像素平均差 0.06 ~ 0.08、最大 5，这一圈回到了升级前的像素。wasm release 包里嵌的四个着色器与入库的逐字节相同。
   - **要撤回**：撤掉 `3c3729173`，再在 `vendor/bevy_egui` 里给用户纹理乘回那一次 alpha。代价是多背一处偏离上游的本地补丁，并且把旧版多乘一次的偏差留下来。

## 为什么不是别的做法

- **把 `happydpc/bevy` fork 变基到 0.20.1（计划 D2 的另一项）**：fork 的实质改动只有约 40 行，渲染这边一条都不再需要；留着 fork 就得连带养 `wgpu` / `winit` / `accesskit` 几个 fork，每次升级再付一遍。
- **在 `vendor/bevy_egui35` 上一路移植到 Bevy 0.20（计划 D9 的另一项）**：这份底子落后上游 8 个版本，中间隔着渲染图拆除与 WESL 迁移；以 `0.43.1` 为底重放 4 个互不相干的网页端补丁便宜得多。
- **在 0.19 停一站（计划 D5 的另一项）**：0.19.1 钉的是 glam 0.32、wgpu 29，`bevy_egui` 得换 0.42 作底，rs-core、nalgebra fork、bevy_egui 的本地补丁都要多做一遍中间版本；按功能切片验收能得到同样的隔离。
- **给 `bevy_pbr` 打本地补丁把 `prepass_enabled` 接回去**：与「fork 与补丁能退就退」（计划 D3）相反；渲染世界里的那个系统受编译期类型检查保护，上游修了可以直接删。把 view3d 的 `StandardMaterial` 全换成 `ExtendedMaterial` 包一层则要动 7 个文件约 93 处，还得手写绑定代码才不丢 bindless。
- **在 `vendor/bevy_egui` 里把多乘的那一次 alpha 加回去（D3 第 4 条的另一项）**：能保住 web PBR 外观升级前的观感，但那是仓库里早就记为毛病的画法，还要多背一处偏离上游的补丁。眼下做的是保留新画法；这一条等用户确认。

## 后果

- 渲染侧 5 个 gitee fork 与 2 处本地补丁退役，主依赖图收敛到 crates.io 正式版 `bevy 0.20.1`、`wgpu 30.0.2`、`winit 0.30.13`（只剩一份）、`glam 0.33.12`。
- `plant-ui-view3d` 的自定义后处理从渲染图节点改成 `Core3d` 调度里的系统，4 个着色器全部是 WESL，不再依赖 `naga_oil`。
- 工具链：`bevy 0.20.1` 要求 Rust `1.97.1`、`bevy_egui 0.43.1` 要求 `1.95.0`，`rust-toolchain.toml`（`nightly-2026-07-21`，rustc `1.99.0-nightly`）不用动。`wasm-bindgen` 钉到 `=0.2.130`，`wasm-bindgen-cli` 要用同一个版本：`scripts/build-wasm.ps1` 只在找不到 `wasm-bindgen` 时才装，不核版本，本机装着旧版的要自己换。
- 网页发行包变大：`rs-plant_bg.wasm` 97,623,611 → 122,258,407 字节（+25.2%），gzip 后 21,810,956 → 25,541,416（+17.1%）。来自 Bevy 0.20.1 本身（ECS 与泛型实例、运行时的 WESL 编译前端、新拆出的 crate）和随之变长的函数名段，不是我们的代码。入库的 `web/public/pkg` 在阶段四换成了这次的包（单独的提交 `87bcee9f3`，随后是带着树滚动修正重出的 `b8bc00672`，122,258,495 字节），带不带由用户定。
- 对过的场景里，看得出来的画面变化只有 D3 第 4 条那几处：web PBR 外观下（以及缺半浮点颜色附件、E3D 外观降级显示的设备上）半透明面落在空背景上的部分亮一点，界面上深色底的白字边缘暗一点。正常的 E3D 外观三维画面逐像素一致。
- 与画面无关的一处行为差别：两个件的面完全重合的地方，点选选中哪一件由射线求交的浮点末位定，新旧可能不同（Bevy 的网格射线求交把变换从 `Mat4` 换成了 `Affine3A`；演示厂里设备盒底面与半透明房间底面重合处，升级前选中哪一件随点的位置变，试的三个点里两个是设备盒、一个是房间，升级后三个点都是房间）。拾取代码没有动，没有为此加规矩，细节在证据文档第 3.7 节。
- 并进 master 之前的收口（2026-11-29）：三个 fork 改用 GitHub（上面保留项表里那三行）；升级分支出发之后 master 上的 6 个提交（任务队列贴底两格让地方 `#30`、E3D 线框图层）并了进来，连同它们在 egui 0.37 / Bevy 0.20.1 上要改的地方。改了什么、怎么验的、没验的，在 `docs/evidence/2026-11-29-bevy-0.20-merge-master.md`。
- 还没做完的：
  1. D3 第 4 条等用户确认留不留。
  2. 没验的（证据文档第 7 节）：真人用系统输入法敲字、真缺 `EXT_color_buffer_float` 的物理设备（在 Chrome 里藏扩展模拟过，不带色调映射补丁也起得来）。winit fork 的网页输入法补丁最终删不删，等真人用系统输入法敲过再定。带真模型与真后端的网页端和桌面端流程在阶段四走过（`docs/evidence/2026-11-28-bevy-0.20-with-backend.md`：装载、点选、重新生成后取回工作，新旧一致；期间查出并修掉 egui 0.37 带来的一处回归，定位之后模型树不滚到目标行）；读面对拍、真模型上的房间截断与虚拟孔洞、由文件保存推进的增量更新仍没走。
  3. 计划 D14 的收口做了（2026-11-29），与计划不同的一处：三个 fork 的分支没有推 gitee，按用户 01:38 的话（「这些依赖如果是在 gitee的，可以帮我上传到github ，改用 github」）推到了 GitHub（`happyrust/nalgebra`、`happyrust/rust-ploop-processor`、`happyrust/bevy-wasm-tasks`）。声明改指 GitHub 并钉到提交，临时 `[patch]` 删掉，`.cargo/config.toml` 的源替换清单多三段，`cargo vendor` 重跑过（`vendor/registry` 只多出这 4 个包，原有的 1074 个逐字节没变）。还在 gitee 上的依赖（`calamine`、`id_tree`、`cavalier_contours`、`surrealdb`，以及没启用的 `manifold-sys`、`occt-rs`）这次没有动，搬不搬等用户定。
