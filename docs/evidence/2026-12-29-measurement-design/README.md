# 测量工作台 · 界面更新与验收

**已完成测量界面重设计、实现与受控验收。** 基线为独立工作树中的测量 F 版。未部署、未推送、未修改模型数据，未在正式校审任务上写入。客户端回放结果不代表真实项目全量签收。

![同场景的旧版、浅色新版和深色新版](comparison.png)

## 设计取舍

- 参考用户提供的 Plant-UI-组件库.pen 中 R45–R48 页与 C10 三维测量分类。源文件保持不变。Pencil 的画板检查受额度限制，颜色、字号和交互按仓库的[界面开发指南](../../ui/index.md)、[C01 至 C10](../../ui/components.md)和现有工作台主题实现。没有宣称与 .pen 逐像素相同。
- 标准密度下，面板正文宽 356 逻辑点，标题高 36，页签高 32。优先避开方向立方体和视口导航；紧凑时让正文滚动。测点 A/B/C 和主读数分开；主值、方法、坐标系、分量不再混在按钮中。估算与历史值同时保留文字和色彩区别。
- 测量、捕捉、辅助和记录按当前操作出现。将高频的定位、复制、转尺寸和显隐放在读数附近，重测与删除归入「更多」。清空测量和清空净距仍需分别确认，取消不丢失记录。记录无匹配和首次使用是不同的提示。
- 工程净空保留顶部八个入口，面板内改用任务选择器，标明当前是试算、规则还是历史批次。主操作、结果与依据分组。动态移位手柄沿用视图立方体的轴色并按密度缩放。尺寸拾取只提示一次，导入状态放在操作之后。
- 复用已有 Session、Panel、Record、Spec 和 Cmd；没有重写几何计算、权限、文件版本、远端协议或多用户控制。

## 复验摘要

|项目|验证范围|结果|
|---|---|---|
|命令|Plant 3D Web 22ce93b5 测量页 23 个 commandId 按顺序比对|一致，见[入口清单](inventory.txt)|
|Rust|默认特性，plant-ui、plant-ui-view3d、rs-plant|1,736 通过，0 失败，26 跳过。[日志摘要](host-checks.txt)|
|窗口|两套主题、三档密度、连续帧尺寸与遮挡断言；1366×768、536×328 等|通过|
|浏览器|WebGL2、WebGPU 实际 Canvas，每个后端 12 组，退出码、脚本和结果摘要一并核对|24/24 通过。[逐项记录](browser-checks.txt)|
|界面|亮暗主题、收起再展开、筛选、窄窗和小窗滚动|重开后仍可选 B 点。最小窗滚动前后标题区像素一致，内容变化。两后端九种状态指定采样区域无差异。[对照指标](display-checks.json)|
|互操作|五类尺寸、手动转换、撤销重做、链式总长、SVG、V7 导入和再导出|原版 Web 尺寸适配器和测量校验器通过。[校验](web-compatibility.txt)|
|Windows|DX12 开发版、隔离演示模型和本进程 egui 探针|两点测距 1833.22 mm；收起恢复、删除取消与确认、未登录禁用、八个净空入口均通过。穿越长度 100 mm，名义孔壁余量 −190 mm。[记录](native-checks.txt)|
|界面规则|项目 UI 规范检查、规范自测、嵌入字体、受改模块 rustfmt、git diff --check|通过。全库既有匹配仅统计，增量无违规。|
|成品|同源码 Windows 开发程序与两套 WASM；逐个验证 WASM 和 Brotli 解压字节|通过。[校验清单](artifacts.txt)|

## 实际界面

![Windows 演示场景测量](windows.png)

![工程净空工作台](workbench.png)

![用户尺寸](dimensions.png)

## 复跑

Windows 全程在非系统盘准备独立测试目录、临时目录、浏览器配置、缓存与构建输出。确认路径、空间、重解析点及 [IO.Path]::GetTempPath()，不要把测试配置写入用户目录。固定依赖，保持默认主机特性。用 cargo test --locked --offline -p plant-ui -p plant-ui-view3d -p rs-plant --no-fail-fast -- --test-threads=3。分别使用 Forge、wasm32-unknown-unknown、wasm-release、--no-default-features 和 webgl2、webgpu，随后 wasm-bindgen 和 scripts/package-wasm.mjs。浏览器脚本用已安装的 playwright-core，指定 PLANT_UI_PKG、PLANT_UI_CHROME 和空的 PLANT_MEASURE_SHOTS。

使用 node scripts/web-measurement-check.mjs webgl2 或 webgpu。先不设置分项开关跑主流程，再每次只将下列一个开关设为 1。PLANT_REDESIGN_CHECK、PLANT_OPERAND_CHECK、PLANT_SUPPORT_CHECK、PLANT_DRAWING_CHECK、PLANT_ALL_DIMS、PLANT_CLEAR_CHECK、PLANT_OPENING_CHECK、PLANT_ENGINEERING_CHECK、PLANT_SCAN_CHECK、PLANT_SLEEVE_CHECK、PLANT_V7_CHECK。使用全新隔离浏览器上下文，不复用旧截图。Windows 原生在独立演示目录设置独立 PLANT_UI_SETTINGS_FILE 和回环 EGUI_INSPECTION，用 --look-demo 和同版 inspect 探针读树并驱动操作。

## 不能替代的验证

- 浏览器测试使用可控模型及只读夹具；Windows 为本地演示场景，未在登录后真实校审任务执行写操作。本轮 AMS 服务健康检查为 degraded，库目录返回 HTTP 503，未通过模型会话预检。历史网格、套管附件、三端同一真实工程的数值与性能、正式批次及工单仍需独立验收。
- [旧版记录](../2026-12-29-measurement-continued/README.md)中的历史样本、旧程序和旧 SHA-256 只能用于追溯，不是新版证据。升级或回退前备份用户文档，按版本成套替换 Web 资源和 Windows 程序，不要单独替换 wasm。
