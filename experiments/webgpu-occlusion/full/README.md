# 完整工作台的 WebGPU 遮挡剔除验证

[自动 LOD 的画质、帧率和加载复测](LOD-QUALITY.md)

要判断是否值得打开遮挡剔除，先比较同一份 WASM 在相同 LOD 下的关闭与强制开启，再单独测试自动策略。这里运行完整 Plant UI 的离线回放。上一级目录里的独立 Bevy 原型使用另一套场景和相机，结果不可混用。

## 运行环境

使用 Windows、PowerShell 7、Python 3.12 与 Pillow、Node、Chrome、Forge、nightly-2026-11-13 和 wasm-bindgen 0.2.130。提前准备 Cargo.lock 所需的离线源及仓库旁边的 vendor/plant-mbd。检查 Forge 的实际编译后端，所有比较使用同一工具链和 release 参数。

为每次运行选一个新的 D 盘或 E 盘目录。检查物理盘、可用空间、映射和祖先目录的重解析点。每个 PowerShell 进程把 TEMP、TMP、TMPDIR、HOME、USERPROFILE、APPDATA、LOCALAPPDATA 和缓存指到已核实的非系统盘。核对 [IO.Path]::GetTempPath()，确认目录可写。Cargo 和 rustup 的源与工具链也要位于已核实的非系统盘。编译脚本在子进程中使用独立目录。不要在正在提供模型服务的站点目录里运行回放。

以下命令在本目录执行。$run 是已准备好的独立运行目录。$site 是该目录下一个可写的快照副本。每次回放会把脚本与绑定文件复制到 $site，不要让两个任务共享站点或同时占用 GPU。浏览器仅访问本机回环地址，使用独立配置目录。

~~~powershell
pwsh -NoProfile -File ./build.ps1 -Root $run -Label gpu -Backend webgpu -Backport
pwsh -NoProfile -File ./build.ps1 -Root $run -Label stock -Backend webgpu
pwsh -NoProfile -File ./build.ps1 -Root $run -Label gl -Backend webgl2
~~~

-Backport 在临时目录中按 Cargo.lock 的校验值展开三个 Bevy 0.20.1 crate，并应用 [实验补丁](../../../vendor/patches/webgpu-occlusion-0.20.1.patch)。仓库的依赖锁和 Cargo 缓存源码保持原样。-NoBench 可编译不带回放入口的包。

## 准备输入

每个场景需要同名的 JSON 记录、.manifest.json 清单及 assets/meshes 下的原网格。清单记录模型与每个网格的 SHA-256。可基于按顺序保存的 model/records 响应创建快照，也可传入一份已冻结的完整记录数组。示例中的 $meshes 是精模目录，$pages 是同一来源按顺序保存的响应路径数组。

~~~powershell
python.exe -B snapshot.py $site dense $meshes @pages
~~~

快照服务不生成服务端 LOD1。对原网格的缺失、摘要不符、未知网格或异常响应都会使验证失败。只有清单中网格的可选 lod=1 请求可以返回 404。显式自动 LOD 可用本地简化副本，几何条件不满足时继续显示精模。记录页需要保持来源、版本和根一致。源数据是否覆盖目标工程须另外对照项目清单。

## 配对与复查

| 变体 | 顶点去重 | 材质复用 | 显示 LOD | 遮挡剔除 |
|---|---|---|---|---|
| A | 关 | 关 | 沿用场景设置 | 关 |
| B | 开 | 关 | 沿用场景设置 | 关 |
| C | 开 | 开 | 沿用场景设置 | 关 |
| D | 开 | 开 | 自动 | 关 |
| E | 开 | 开 | 自动 | 强制请求 |
| F | 开 | 开 | 自动 | 自动 |
| H | 开 | 开 | 沿用场景设置 | 强制请求 |

固定画布为 1258 × 702。回放在 Update 更新相机，在 PostUpdate 中按三维相机逐帧记录 Mesh3d 可见名单长度。该名单含辅助几何，反映 CPU 视锥筛选后的数量，GPU 间接参数另看 draws。未开启交互裁剪和静态合批时，整圈可见数峰值至少要覆盖快照实例数。矩阵还逐帧比较同场景、同外观、同 LOD 的可见数量。仅计时的运行只能检查该次矩阵内的轨迹一致性。预热两整圈再测下一圈，防止首次进入近景时仍在申请或上传显示网格。回放在采样区间发现等待中的代理会报错。默认采样 240 帧、预热 480 帧。改变采样帧数时按相同比例设置 --warm。以下示例要求 $site 中已有 dense 和 wall 两个场景。

~~~powershell
python.exe -B matrix.py $site "$run/gpu" "$run/check" --scenes dense wall --variants CDEHF --repeat-baseline --rounds 0
python.exe -B matrix.py $site "$run/gpu" "$run/gpu-time" --scenes dense wall --variants CDEH --no-audit --rounds 6
python.exe -B matrix.py $site "$run/gpu" "$run/frame-time" --scenes dense wall --variants CDEH --no-clock --no-audit --rounds 6
python.exe -B matrix.py $site "$run/gpu" "$run/auto" --scenes wall --variants DF --rounds 6
python.exe -B matrix.py $site "$run/stock" "$run/stock-check" --scenes dense wall --variants DEF --stock --rounds 0
python.exe -B matrix.py $site "$run/gl" "$run/gl-check" --scenes dense wall --variants DEF --backend webgl2 --no-clock --rounds 0
python.exe -B run.py $site "$run/gpu" "$run/direct" --scene wall --lod auto --gpu_occlusion on --force_direct 1
python.exe -B run.py $site "$run/gpu" "$run/cpu" --scene wall --lod auto --cpu_profile 1 --queue_probe 1
~~~

诊断、时间戳、无时间戳和 CPU 分段应分开。先在相同构建与输入上完成诊断再解释时间。D 对 E 隔离自动 LOD 下的遮挡收益，C 对 H 检查精模路径，C 对 D 衡量近似几何的收益与损失。比较 A/B/C/H 时要确认场景 LOD 设置相同。需要显式强制精模时用 run.py 的 --lod off。

- 核对四个相机相位的画布、显示档位、主绘制、正实例零索引、早晚两阶段派发与深度降采样。GPU 存储纹理上限低于 12 时检查 depth_2mips_fallback。WebGL2 要有硬件渲染器信息和离屏三角形绘制，其离屏计数还包含界面，不能用于判定三维停画。
- 每个无损对照以 RGB 完全相同为通过条件。任一像素变化均保留差图和差异数，矩阵返回非零状态。检查重复基线和最大通道差。LOD 本身会改变几何，单独评估。四帧抽检无法覆盖整条轨迹。
- 自动模式仅在具备时间戳且存在可见大遮挡物候选时试探。取两个 16 样本窗口中较快的基线。连续两个试探窗口中位 GPU 耗时都至少降低 10% 才持续启用。超过基线 5% 后退回冷却。观察 trial_frames、sustained_frames、cooling_frames 和 enabled_frames，末态可能发生在计时结束后。--no-clock 同时禁止自动试探。
- GPU 时间取每个测量帧各次队列提交前后时间戳之和，再取中位数。帧率用实际总时长计算，P95 使用最近秩。加载计时从调用应用 start 开始，到首次满足回放稳定条件，不含 WASM 下载编译、输入拉取或实库服务延时。wasm_peak 是线性内存增长的观察峰值。CPU 与队列回调的解释见 [CPU 分段说明](CPU-PROFILE.md)。
- 保留 request.json、原始 result.json、HTTP 日志、PNG 和 evidence.json。矩阵从原始材料重建 summary.json 和 runs.csv。续跑需匹配构建、绑定、页面、快照及每例摘要。中断留下的未确认结果应独立留档，再换新目录复跑。

## 本地回归

~~~powershell
python.exe -B -m unittest -v test_matrix test_snapshot test_cpu_report
node.exe --test probe.test.mjs
~~~
