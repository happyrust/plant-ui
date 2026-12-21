# 完整工作台 CPU 分段与 WebGPU 配对测试

使用同目录 build.ps1 的默认回放构建。只有同时启用 viewport-bench 和 WASM 目标时才编入 CPU 标记。回放数据目录需包含冻结的场景 JSON、对应的 .manifest.json 和经 SHA-256 核对的网格。请使用独立快照副本，运行时会在其下暂存页面和 WASM 资源。只在本机回环地址提供数据，不连接模型服务。

在独立 PowerShell 进程里将工作目录、TEMP、TMP、TMPDIR、用户配置和缓存指向已核实的非 C 盘目录。用 [IO.Path]::GetTempPath() 核对路径和可写性，检查联接及映射。下列变量分别指向已有快照站点、构建根目录和互不重复的新结果目录。

```powershell
python.exe -B run.py $site $build $singleRun --scene dense --cpu_profile 1 --mesh_opt dedup
python.exe -B profile_matrix.py $site $build $cpuRuns --scene dense --look e3d --kind cpu --rounds 6
python.exe -B profile_matrix.py $site $build $cleanRuns --scene dense --look e3d --kind clean --rounds 6 --control
python.exe -B profile_matrix.py $site $build $gpuRuns --scene dense --look e3d --kind gpu --rounds 3
python.exe -B test_cpu_report.py
```

CPU 分段、GPU 时间戳、截图和无额外计时器的对照分别运行。A 关闭两项复用，B 只去重顶点，C 再增加材质复用。repeat 重复 A 配置。按轮次轮换顺序。批量统计要求设备、二进制、画布尺寸、样本和帧数一致，拒绝缺失、重复或错位轮次。测量时避免其他 GPU 密集任务。

CPU 分段将帧分为主世界 First 到 Last、Last 到末次队列提交调用返回、末次提交到下一帧 First。它们是墙钟间隔，包含所在区间内其他系统和浏览器调度，最后一段还可能包含呈现和 GPU 背压。单独记录的队列提交调用时间与上述区间重叠，不重复相加。资产计时区分 L0 解码、校验与去重、转换成 Bevy Mesh，不统计 LOD1。诊断汇总见 cpu-summary.json，批量结果见 runs.csv 和 summary.json。

进行截图验收前先核对画布尺寸，尺寸不一致时在相同环境下重新采集两份构建。禁止对图片缩放后声称逐像素相等。对比同配置波动、帧间隔 P95 和 GPU 时间后再判断是否采用优化。
