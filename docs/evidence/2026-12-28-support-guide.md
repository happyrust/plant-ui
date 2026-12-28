# Plant UI v2.0 · 支吊架计算交互验收

2026-12-28，基于 v2.0 的 efebe838c，独立工作树。此记录用于复核本地实现，不代表已部署、发布或已接入元数据提资。 [图解教程](../features/support-guide.md)

## 界面与操作

在「测量 → 支吊架计算」打开，五个项目切换六种示意图。首次进入或变更条件后只展示原理。计算返回后按当前对象、分组、分轴和左右邻架显示读数。已确认、待复核、未命中是不同状态，partial 另表明覆盖不完整。图解与三维视口的注释为临时预览，保留记录仍走原本机存储。

组件参考 Plant-UI-组件库.pen 的 R45 亮暗色角色、C01 操作、C02 输入、C03 选中行、C04 属性行、C06 页签、C07 状态及 C10 测量读数。面板用原有 Tokens、Density、Font 和共享控件。以下为 Windows 原生端录得的同一跨度选中状态。

| 亮色 | 暗色 |
|---|---|
| ![Windows 亮色](2026-12-28-support-guide/span-light.png) | ![Windows 暗色](2026-12-28-support-guide/span-dark.png) |

## 工程值与回放值不能混用

Windows 原生客户端通过专用检查端口逐项操作，隔离配置、按编号添加、计算、放大、Esc 返回并点选右侧跨度。当前只读 AvevaMarineSample 服务使用 7999@242 与 1112@749。历史数据来自 [固定练习包的接口记录](https://github.com/happyrust/gen-model/tree/2ad4ec30094a6858caf77207acd2740c61d99577)，仅解析其中的 JSON，经本机回环送到客户端解码；没有执行包内脚本，也没有重跑历史设计库几何。

| 功能 / 输入 | 当前 AMS 服务 | 7999@88 + 1112@721 回放 |
|---|---|---|
| S1 · 24383/90540 | 横臂替代标高 −2992，待复核 | 同左 |
| S2 · 24383/86739 | 5000 mm 内 −Z 738 待核，X/Y 未命中 | +Y 512.756 已确认，−Z 858 待核，X 未命中 |
| 对应埋板 · 24383/89904 | 覆盖不全，无匹配 | 17496/120666，间隙 0 mm |
| 埋板偏移 · 24383/88342 | 覆盖不全，无匹配 | XYZ 约 [+501.061, −174.729, +122] mm |
| 管夹 · 24383/69029 | 轴线偏差约 0.00519 mm，外径 89、估计开口 93.57，待核 | 同为工艺隐式段，待核 |
| 跨度 · 24383/86525 | 1100.001 / 1599.998 mm，可能遗漏更近邻架，待核 | 双库固定样本两侧已确认 |

将固定回放切换为 1112@722 后，**仅复测两项埋板查询**：两者均无结果，覆盖完整，没有复用 721 的板或偏移。完整工程服务的空结果有覆盖警告，不能由此推断板件删除。标准 S1 圆板、真实电气显式 FTUB、工程级元数据输出与发布不在本次通过结论内。

## 自动回归与复现

- Rust：在工作树外用本机离线缓存，cargo test --offline --locked --manifest-path <工作树>/Cargo.toml -p plant-ui -p plant-ui-view3d -p rs-plant --no-fail-fast，1655 通过、0 失败、21 默认跳过。图解点击在 100%、125%、150% 的 egui 上下文中覆盖普通和放大尺寸；六套原理图覆盖三种密度与两种主题。
- 专项：设置 PLANT_SPATIAL_TEST_BASE 后，以 --ignored 单独执行 measurement_support_live_ams（当前服务、固定 721）及 measurement_support_deleted_panels_ams（仅 722），三次通过。其他默认跳过项未算入已验。
- Node：node --test scripts/web-renderer.test.mjs scripts/mesh-worker.test.mjs scripts/test-workbench-fixtures.mjs scripts/test-support-fixture.mjs，52 通过。
- 网页：用 PLANT_UI_PKG 指向同一工作树构建的双后端包，PLANT_UI_CHROME 指向独立 Chromium。node scripts/web-measurement-check.mjs webgl2 webgpu 回归原 13 项；另设置 PLANT_SUPPORT_CHECK=1 重跑测量脚本验证六种图解。网页使用合成几何及回包，检查主画布实际渲染后端、请求、图解高亮和放大，不将 WebGL2 回退当作 WebGPU 通过。
- 以下为合成场景的分量选择示例，立方体只用来检验测点投影与点击，不是工程支架。

![WebGL2 测量与图解联动](2026-12-28-support-guide/webgl2-offset.png)

![WebGPU 测量与图解联动](2026-12-28-support-guide/webgpu-offset.png)

## 交互链路复查

在两种网页后端分别用相同的三构件示例运行。先在图中点击 ΔX，再点视口的 ΔY，最后点列表 ΔZ。三次分别核对所选图解的背景区域；结果行的对应变化可在截图中对照。检查弹窗确实展开，再按 Esc 返回。三项分量共享一条原始位移记录，不累计为三次测量。

![Windows 原生端：右跨与邻架、未确认原因](2026-12-28-support-guide/span-detail.png)

功能分支网页包校验（合并前，两份 Brotli 解压后分别与原始 WASM 逐字节一致）：

| 文件 | SHA-256 |
|---|---|
| rs-plant_bg.wasm | 4fcaf35e10abf5d0740b77775a06be843dae7814dc9382f2d35c3fd7814f88dd |
| rs-plant-webgpu_bg.wasm | fbc78c051cbd8c5dd7c5488816db83979119b9f1b0dd8f1a94163c35d2488de0 |

复核限制：真实服务、历史记录回放、网页合成测试分别报告。这里没有证明全部工厂库覆盖、生产版已发布、完整历史场景三维几何或所有侧栏宽度均无裁切。程序分支为 v2.0，本轮没有修改应用原有标题版本号。

## 合并后验证 · v2.0

将支吊架功能 ca317199c 与上游 1fe75005f 合并后重新构建双端网页包。Rust 三包默认回归 1663 通过、0 失败、21 默认跳过，Node 52 通过，字体检查与 UI 规范检查通过。单独复跑 AMS 只读服务和 721 / 722 录制结果回放。WebGL2 和 WebGPU 均完成原 13 项测量及 6 项图解的回归，首次专项等待模型树超时，重新执行完整专项通过。以此处 SHA-256 对照仓库中的网页包，Brotli 解压后与对应 WASM 逐字节一致。

| 文件 | SHA-256 |
|---|---|
| rs-plant_bg.wasm | 9f9dcafb11f79dcfa6bd51adc54be2584946ffdbefc5a3779fe98d090b02bff2 |
| rs-plant-webgpu_bg.wasm | 6149d71915cfc410f8006a8d401248460b6417ed496bb588f8089284028bd7f4 |

首次推送的增量规范检查发现图解有三处直接创建字体（F02）。改为复用组件库字体后，按上游基线和修正前版本分别执行带 --base 的 UI 规范检查，重新构建并验证上述两份网页包。
