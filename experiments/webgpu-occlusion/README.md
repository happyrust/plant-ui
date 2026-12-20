# Plant UI 的 WebGPU 遮挡剔除实验

本实验固定 [Bevy PR #27052](https://github.com/bevyengine/bevy/pull/27052) 的 [9b45d1c1](https://github.com/motif-io/bevy/commit/9b45d1c19ecebe01ffb7442ab8102948e5c22b89)。该提交包含 [#26372](https://github.com/bevyengine/bevy/pull/26372) 的 Hi-Z 回退和 #27052 的 uniform 回退。上游源码的版本字段为 `0.20.0-dev`。Plant UI 主工程仍使用 Bevy 0.20.1。

## 运行

在新工作树的根目录执行命令。Windows 需要 Python 3.12+、Pillow、Chrome、Forge、nightly-2026-11-13 的 wasm32-unknown-unknown 目标和 wasm-bindgen-cli 0.2.130。脚本会生成独立的工作目录，编译时不会继承主工程的 vendor 源替换。仓库里的 Cargo.toml 用于暂存，直接在该目录执行 cargo 会缺少相邻的 Bevy 源码。

```powershell
$script = '.\experiments\webgpu-occlusion\run.ps1'
pwsh -NoProfile -File $script -Action Check
pwsh -NoProfile -File $script -Action Build
```

把构建输出的 Root 目录填入下方变量。此前构建已存在时可直接使用。使用 `pwsh -File` 将环境变量限制在子进程内。只监听本机回环地址。

```powershell
$root = 'D:\CodexTests\plant-ui\webgpu-occlusion-替换为实际目录'
pwsh -NoProfile -File $script -Action Serve -Root $root
```

用支持硬件 WebGPU 的浏览器访问 [本机实验页](http://127.0.0.1:8765/?scene=wall&profile=normal&mode=on)。每次运行加载同一画布和相机轨迹。选择渲染配置、模型和组数后切换模式。关闭页面并按 Ctrl+C 停止本机服务。自动化计时请先关闭其他 GPU 密集程序并保持供电模式一致。

```powershell
pwsh -NoProfile -File $script -Action Test -Root $root -Profile normal -Scenes wall -Rounds 6
pwsh -NoProfile -File $script -Action Test -Root $root -Profile plain -Side 12 -Layers 16 -Rounds 3 -Count 180 -Warm 75
pwsh -NoProfile -File $script -Action Test -Root $root -Profile normal -Rounds 3 -NoTimestamps -NoAudit
```

在 `pwsh -File` 传递多场景时，建议每次使用一个场景，或在子进程中用 PowerShell 数组传参。每次测试生成独立结果目录。`-Action All` 在新目录构建并测试，默认运行四个场景。指定 `-Browser` 可更换兼容 Chromium 的浏览器，指定 `-Archive` 可使用已下载的固定源码压缩包。脚本校验归档 SHA-256，遇到 GitHub 重新打包会停止，需复核源码。Rust 工具链目录、Cargo 缓存、工作区和测试数据应位于非 C 盘的本地物理路径。脚本不会永久修改系统配置。

## 模型

- `single` 读取仓库内的 `crates/plant-ui-app/src/fixtures/pipe26229-member-records.json`，通过 geo_hash 取得相邻 gen-model/assets/meshes 中的 10 个不同网格。11 个构件共 4,492 个三角形，包括焊缝、阀门、弯头、附件及弯管。只绘制记录里提供的实体，不补齐缺失的直管段。可用 `-Meshes` 指定网格目录。
- `open` 将管件组单层平铺。默认 8 × 8 组。
- `dense` 默认叠放 12 层，8,448 个实体，共 3,449,856 个三角形。各层轻微错开。
- `wall` 在密集组前增加两块不透明挡墙，中间留一道观察缝。这个场景用于测量大面积遮挡时的收益上限。
- `panel` 在密集组前摆放相邻 gen-model/tests/fixtures 下的 room_panel_24381_34950_R320.mesh。采用现成弧形墙板网格，按场景宽度等比缩放并转向相机。没有此可选文件时可运行其他场景。

网格解析检查数组边界、索引、法线与坐标。每个构件先应用实例变换，再应用世界变换。超出记录包围盒超过 0.1 mm 时停止。转到 Y 向上的米制坐标后，各模式共用同一份二进制输入。生成的 pipe.json 包含各源网格哈希、包围盒偏差和打包结果哈希。重复阵列、挡墙尺寸和房间墙板位置都是实验布置，无法代表整厂原始分布。

## 如何读结果

| 配置 | off 基线 | depth | on |
|---|---|---|---|
| plain | 单采样 | 增加 DepthPrepass | 增加 DepthPrepass 和 OcclusionCulling |
| normal | 单采样和 NormalPrepass | 再增加 DepthPrepass | 再增加 DepthPrepass 和 OcclusionCulling |
| msaa | 4× MSAA | 增加 DepthPrepass | 增加 DepthPrepass 和 OcclusionCulling |

同一行内，on 对 off 是用户切换功能的整体影响。on 对 depth 衡量已支付深度预通道成本后的额外影响。三组保留 GPU 视锥剔除。normal 近似 Plant UI E3D 使用法线预通道的情况，msaa 近似普通 PBR 的 4× 多重采样。本程序使用 Bevy StandardMaterial、正交相机和固定 960 × 540 画布。未包含 Plant UI 的自定义材质、超采样、边线、选中遮罩、伪阴影、界面合成、网络加载和静止时的停绘逻辑。

默认每组先预热 90 帧，按帧号沿同一路线采样 240 帧。每轮轮换三种模式的顺序，六轮覆盖所有顺序。每次用独立 Chromium 配置目录串行运行。每轮 FPS 取总帧数除以总耗时，帧间隔 P95 取最近秩。GPU 查询在每次非空队列提交前后插入时间戳，按帧累加提交区间，不含提交间的空闲时间。查询、提交及读回有开销，短时间戳有量化误差。使用 `-NoTimestamps` 交叉检查帧率。每个模式取多轮中位数，然后单独报告同轮配对变化的中位数和范围。显示刷新上限附近应结合 GPU 时间解读。

独立诊断运行在 0、1/4、1/2、3/4 周期读取画面和主不透明阶段间接绘制参数。记录实际提交的早、晚两次遮挡剔除计算管线及 Hi-Z 回退。主绘制实例数取间接参数中的 instanceCount 总和，三角形数取 indexCount × instanceCount / 3 的总和。实例和三角形节省比例仅统计四个固定视角。逐像素比较 RGB，并另外记录任一通道差值大于 8 的像素数。颜色差异需查看差异图和模型，避免把漏画当成性能改善。四个视角无法排除整段轨迹的所有瞬时差异。

- `result.json` 保存每帧间隔、GPU 时间、后端、设备能力、模式和错误。
- `*-audit/view-*.png` 是独立诊断帧。运行计时时不复制画面或间接绘制缓冲区。
- `*-comparison.json` 记录各视角像素差异和三角形变化。
- `summary.json` 含每轮数据及配对变化，`site-hashes.json` 用于确认同一批次的构建产物。
- 具体测试结果见 [RESULTS.md](RESULTS.md)。
