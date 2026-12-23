# AMS 大场景导航

目标是在加载完成后流畅旋转、平移和缩放，停手后恢复原来可见的全部细节。网页的 E3D 外观默认开启。自动模式把 60 FPS 当作调节目标。实际帧率取决于设备、浏览器、窗口大小和场景。

## 画面什么时候改变

1. 模型、网格和 DTX 分页就绪，渲染管线稳定，三维相机连续两个空闲帧后才建立缓存。处理至少 32,768 件的大场景，或至少 8,192 件且达到 75 万三角形的密集场景。未就绪、可简化对象不足或需要精确操作时保留常规路径。
2. 静止时沿用已画好的全精度离屏图，工作台继续响应。帧率面板中的界面刷新和三维提交应分开看。
3. 旋转、平移和缩放时，按世界包围球在屏幕上的直径筛选。设备、墙体、楼板、结构和管线主件以 4 个逻辑像素为起点，管段、型钢和面板为 8，普通小件为 14。密集近景按相对大小分档，优先保留最大的整档。一般场景从大到小累加，已有 1,300 件且下一整档会使数量超过 2,300 时停止。CPU 构建实例的兼容后端在可见件数达到十万时使用 350 和 600 这两个阈值。同档不拆分，因此数量会超过阈值。选中件、悬停件、透明件、线段和无法可靠估算的网格走原件路径。
4. 移动几何按材质合批，额外几何预算 64 MiB。上传完成前继续绘制来源，完成后每个来源只绘制一次。鼠标转心和悬停用空间索引查找候选，再与可见原件的三角面求交。
5. 最后一次相机动作后约 200 毫秒开始恢复。只有 GPU 实例可复用、源件覆盖完整且缩放变化较小时，才复用精绘名单。部分覆盖、CPU 构建实例和大幅缩放会重新启用原件。恢复时会等到全分辨率图发布和渲染回执。恢复耗时应单列，不能用稳定帧率推算。
6. 装卸、显隐、选择、拾取、测量、房间裁剪、虚拟孔洞、视口尺寸或外观变化会退出缓存。普通鼠标掠过会合并悬停请求，停留 280 毫秒再检查目标。精确点击无需等待。

## 配置

[按视角启用 WebGPU 遮挡剔除](./webgpu-occlusion.md) 介绍了可选的 GPU 收益检测、能力回退和计时验证。

默认入口为 `?look=e3d`。启用 `load_timing=1` 可在控制台查看 `plant-navigation`、`plant-quality`、`plant-batch` 和 `plant-load`。显式 `lod`、旧合批、关闭 DTX 和 PBR 外观保留各自的显示策略。`scene_navigation=0` 关闭导航缓存及隐式自动质量。手动指定 `scene_cull=auto` 仍可单独使用自动质量控制器。`scene_cull=0` 关闭交互筛选。详见[场景加载和分页](./scene-stream.md)。

## 用真实快照复测

脚本依赖 Node.js、支持硬件加速的 Chrome、Python 和 Pillow。原始工程数据和凭据均不入库。快照目录需要同名的 `ams-all.json`、`ams-all.manifest.json` 和 `assets/meshes/*.mesh`。清单包含项目身份、模型记录 SHA-256、每份网格的 SHA-256、字节数及实例数。使用现成的真实导出清单。脚本拒绝合成数据、摘要不一致和重复使用的输出目录。

在 Windows 上按仓库测试规则预建独立非 C 盘临时目录，把 TEMP、TMP、TMPDIR 和各工具缓存指向经检查的目录。设置 `PLANT_UI_CHROME` 为 Chrome 可执行文件的绝对路径。用 `PLANT_UI_PKG` 分别指定原包和新版包，其他设置保持相同。脚本在装载工程前检查画布，并在每次恢复时复查。默认浏览器外窗为 1462 × 998。本次 Windows 环境也出现过需要 1466 × 1000 才能得到目标画布的情况。若标题栏或边框尺寸不同，按实际画布与目标的差值调整 AMS_WINDOW_WIDTH 和 AMS_WINDOW_HEIGHT。有效画布固定为 1440 × 900，24 个预热输入帧后采集 166 个输入帧，舍弃第一个交界样本。每个结果目录保存 JSON 和 PNG。

```powershell
$env:AMS_REPEATS = "5"
$env:AMS_PROFILE = "1"
$env:AMS_DIAG = "1"
$env:PLANT_UI_PKG = $originalPackage
node.exe scripts/ams-fps.mjs $snapshot ams-all $before webgpu
$env:PLANT_UI_PKG = $newPackage
node.exe scripts/ams-fps.mjs $snapshot ams-all $after webgpu
python.exe -B scripts/compare-ams-fps.py $before $after --strict
```

连续滚轮由 egui 按帧平滑，相同的输入序列在不同帧率下可能产生不同机位。用 `AMS_HIDE=1` 在最后一轮恢复后隐藏再显示，记录同一机位下完全重绘与恢复图的差异。redraw.changed 为差异像素数，redraw.above8 为任一通道差值大于 8 的像素数，redraw.mae 为 8 位 RGB 通道平均绝对差。该检查拒绝平均差大于等于 1 的画面，精确一致仍需 changed 等于 0。

在同一快照和同一轨迹上分别设置 `AMS_NEAR=1`、`AMS_PAN=1`、`AMS_ZOOM=1`、`AMS_HOVER=1`、`AMS_HIDE=1` 验证近景、平移、边旋转边缩放、悬停后拖动、隐藏再显示。每次复测前重置其余选项。`AMS_MULTI=1` 依次循环旋转、平移和旋转加缩放。切换 WebGL2 时将最后一个参数换成 `webgl2`。无诊断对照用 `AMS_DIAG=0` 并显式指定 `AMS_WAIT_MS`，这时缺少分页就绪回执，不能用于严格对比。

脚本使用本机回环服务回放快照，树上用一个测试根承载原始记录。加载耗时包含本机回放和浏览器处理，不代表线上服务延迟。WebGPU 按真实主三维不透明通道和队列提交计数。WebGL2 只能估算超过空闲基线的离屏三角绘制。每轮单列按下至首个采样三维帧、CPU 恢复、松手至 GPU 队列完成的时间上界。这些指标不能代替显示器实际呈现时刻。

比较脚本以画布中央的 790 × 520 像素为准，避开工具栏、侧栏和动态状态文字。严格检查要求初始和恢复图精确一致，每个有效动态采样帧都有绘制，每轮静止界面与运动均至少 50 FPS，运动帧间隔 P95 不超过 20 毫秒。首次画面与恢复画面分别报告。比较失败时应检查原图和事件记录。

## 大项目运动帧率验收

以 60 FPS 为调节目标。每轮稳定运动和静止界面均要求至少 50 FPS，稳定运动帧间隔的 P95 不超过 20 ms。更快的设备不锁帧。首次响应和停手到全精度恢复的时间单独计量。

WebGL2 的 CPU 实例路径在渲染实例数降至 8,192 以下、原实例缓冲至少 16 MiB 时切换到小缓冲。再次绘制大场景时复用原缓冲。两套缓冲的切换发生在分配绘制偏移之前。此改动不缩减几何，不改变模型排序或材质。

缓存缺少完整精绘名单时，实际拖动事件延长 500 ms 保持期，避免暂停片刻就展开所有原件。松开鼠标时等待时间收回到最多 200 ms。失焦或长时间停止操作仍会退出。只有滚轮输入时沿用原保持期。

### 重跑检查

先按本文的快照说明设置独立的非 C 盘临时目录和浏览器。每个结果目录必须是新目录。两个后端分别跑五轮旋转、五轮暂停恢复、六轮混合操作。将下列示例中的后端变量分别设为 webgpu 和 webgl2。$run 是本轮输出目录，$snapshot 是已核对的真实快照目录。

~~~powershell
$env:AMS_PROFILE = "1"
$env:AMS_DIAG = "1"
$env:AMS_HIDE = "1"
$env:AMS_FRAMES = "166"
$env:AMS_WARM = "24"
$env:AMS_REPEATS = "5"
$env:AMS_PAUSE_MS = "0"
$env:AMS_MULTI = "0"
$env:AMS_NEAR = $env:AMS_PAN = $env:AMS_ZOOM = $env:AMS_HOVER = "0"
$backend = "webgpu"
$orbit = Join-Path $run "$backend-orbit"
$pause = Join-Path $run "$backend-pause"
$mixed = Join-Path $run "$backend-mixed"
node.exe scripts/ams-fps.mjs $snapshot ams-all $orbit $backend
if ($LASTEXITCODE) { throw "Orbit failed" }
$env:AMS_PAUSE_MS = "380"
node.exe scripts/ams-fps.mjs $snapshot ams-all $pause $backend
if ($LASTEXITCODE) { throw "Pause failed" }
$env:AMS_PAUSE_MS = "0"
$env:AMS_MULTI = "1"
$env:AMS_REPEATS = "6"
node.exe scripts/ams-fps.mjs $snapshot ams-all $mixed $backend
if ($LASTEXITCODE) { throw "Mixed motions failed" }
python.exe -B scripts/check-ams-frame-budget.py "$snapshot\ams-all.manifest.json" $orbit $pause $mixed
if ($LASTEXITCODE) { throw "Frame budget failed" }
~~~

检查脚本比对快照、实际 WASM、模型记录、网格上传和 1440 × 900 画布。传入 --pkg 可检查其他构建。它要求每轮至少 165 个连续运动样本并核对实际绘制。暂停复测还检查拖动中是否意外退出缓存。每次运行最后核对同机位隐藏重显前后的中央 790 × 520 区域。跨版本首次画面和逐轮恢复图仍用 compare-ams-fps.py 检查。

### RX590 GME 验证范围

本次可读取的 AMS 快照覆盖 20 个已初始化的 DESI 库，包含 316,993 个实例、24,538 份网格和 48,016,594 个三角形。另有 9 个声明库未完成初始化。使用相同输入和正式网页包，每个后端 16 轮。下表列出每组逐轮平均 FPS 的中位数、最低值及最差一轮 P95。

| 后端 | 操作 | 轮数 | 中位 FPS | 最低 FPS | 最差 P95 |
|---|---|---:|---:|---:|---:|
| WebGL2 | 旋转 | 5 | 106.50 | 99.21 | 10.9 ms |
| WebGL2 | 暂停再拖动 | 5 | 105.45 | 104.25 | 11.1 ms |
| WebGL2 | 旋转、平移、滚轮 | 6 | 100.73 | 96.94 | 11.7 ms |
| WebGPU | 旋转 | 5 | 82.46 | 81.66 | 13.3 ms |
| WebGPU | 暂停再拖动 | 5 | 81.35 | 79.03 | 13.6 ms |
| WebGPU | 旋转、平移、滚轮 | 6 | 81.98 | 75.07 | 15.1 ms |

此结果只描述本机稳定运动段。静止时 WebGPU 没有重复提交三维主通道。WebGL2 通过高于静止基线的离屏绘制判断运动帧。停手到报告全精度恢复的中位时间为 WebGPU 1.27 秒、WebGL2 3.15 秒。首次输入至首个运动帧最长 189.9 毫秒，WebGL2 运动段个别间隔达到 46.5 毫秒。首次画面跨运行存在少量差异，同机位旋转恢复图和最终隐藏重显图通过像素比较。未据此承诺所有设备、所有视角或完整 29 库都达标。

### 近景与无诊断对照

附加设置 AMS_NEAR=1 可复测滚轮放大后的旋转。近景 WebGL2 在开始静止计时前，等本次缩放提交完整画面，并在原件重新展开时等运动合批重新就绪。缩放后仍在绘制的全精度帧会抬高静止基线，让接下来的轻量运动帧全部被误判为没有绘制。等待发生在采样窗口外，运动段仍要求连续 165 帧都有绘制。

本机两种后端各测五轮，WebGL2 最低轮均 144.21 FPS，最差 P95 为 7.2 ms。WebGPU 最低轮均 100.39 FPS，最差 P95 为 10.6 ms。近景可见几何随相机变化，按各自的同机位恢复图与隐藏重显图检查。

设置 AMS_DIAG=0 并配置 AMS_WAIT_MS 可去掉诊断输出。无诊断对照缺少分页和全质量恢复回执，单独列示，不计入正式验收。
