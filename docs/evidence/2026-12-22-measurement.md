# 三维测量移植验证

2026-12-22，在 macOS Apple Silicon 上从 plant-ui `f2c13446` 开始开发，参照同级 plant3d-web `cc68add6`。显隐逻辑复用 `383682a8`，已针对现有合批与沿线方案调整。使用独立工作树、nightly-2026-11-13、Forge 和 wasm-bindgen 0.2.130。

## 已验证

- 参考端 92 个相关 Vitest 文件、1,171 个用例通过。Node 25 使用 `NODE_OPTIONS=--no-experimental-webstorage`。
- `forge test --locked --offline --manifest-path plant-ui/Cargo.toml -p plant-ui -p plant-ui-view3d -p rs-plant --no-fail-fast` 从工作树父目录执行。1,447 项通过，9 项按原有外部条件跳过。涵盖坐标与捕捉、网格、记录、显隐、两个主题和不同密度的面板、回环 HTTP 服务契约。G3-02、G3-04 对照样例按 0.01 mm 校验。
- 桌面调试程序以 `PLANT_UI_SIM=1`、独立 `PLANT_UI_SETTINGS_FILE` 和 `--look-demo` 运行，通过本地 egui 探针操作。两点测距 3497.11 mm，终点切换到第二层管道后更新为 3053.95 mm。高差 1798.25 mm。重启后历史记录默认隐藏。
- Chrome 无头模式下分别运行 WebGL2 和 WebGPU 发布包。使用 `scripts/web-measurement-check.mjs` 的回环合成数据，在两个后端点击 13 个入口，检查本机记录、计算依据和刷新。设计点距离、最短距离与中心距 500 mm，采样、管壁名义间隔、构件至墙和外表面精算回放 140 mm。结构净距由候选估算进入精算。
- 两份 WASM 均通过 WebAssembly 校验，Brotli 解压后与原包逐字节一致。渲染器选择、失败回退与错误提示 11 个场景通过。UI 规范、字体检查和 Node 测试通过。

## 复跑网页

安装可供 Node 解析的 `playwright-core`，将 `PLANT_UI_CHROME` 设为 Chrome 可执行文件绝对路径。可设置 `PLANT_MEASURE_SHOTS` 指定截图目录。回放仅使用回环地址和合成模型。

```sh
node scripts/web-measurement-check.mjs webgl2 webgpu
node scripts/web-renderer-check.mjs
node --test scripts/web-renderer.test.mjs scripts/mesh-worker.test.mjs scripts/test-workbench-fixtures.mjs
```

## 验证边界

后续已完成[AMS 样本联调与实测](2026-12-22-measurement-ams.md)，包括点击管身、整支中心距与跨库精算。

首轮验证时本机默认模型服务未连接，未完成真实 AMS 项目联调、生产环境部署或全部几何形态的实机对照。回环响应检验客户端逻辑，无法验证实际项目的空间索引覆盖、设计数据质量与服务器计算精度。两组浏览器用例的输入模型为合成立方体，分支、中心线和墙面回包为受控样例。

[桌面高差](2026-12-22-measurement/delta2.png) · [桌面换层](2026-12-22-measurement/replaced.png) · [记录恢复](2026-12-22-measurement/restored.png) · [WebGL2 距离](2026-12-22-measurement/webgl2-result.png) · [WebGPU 排管](2026-12-22-measurement/webgpu-Rows.png) · [结构复核](2026-12-22-measurement/webgpu-refined.png) · [窄屏](2026-12-22-measurement/webgl2-small.png)
