# 支吊架测量的保存与复核

2026-12-28。基线 f3f69691e。验收范围限于 Plant UI 桌面与两个网页渲染后端。没有改动 gen-model 的查询协议，也没有把本机测量接入提资。

## 同一输入的前后对照

旧版使用基线跟踪的 WebGL2 包。新版使用本次构建的 WebGL2、WebGPU 包。网页在隔离合成视口中重放 [既有 AMS 回包](https://github.com/happyrust/gen-model/tree/2ad4ec30094a6858caf77207acd2740c61d99577)，检查初始空记录，计算、保留后读取网页存储，再重载并对照。未修改项目数据。

| 场景 | 修复前 | 修复后 |
|---|---|---|
| 721 记录，24383/89904 对应埋板 1RS02TT0265P | 表面间隙为零却输出方向，历史端点相距 237.576 mm | 间隙仍为零，只标真实板面测点。无测点时仅供定位 |
| 同支架两条 BRAN，筛选 99870 | 列表已筛选，图解仍指向 99847，保留 4 条 | 图解切到 99870，保留 2 条 |
| 检索 999999，无匹配 | 仍写入 4 条 | 按钮禁用，写入 0 条 |
| 构造 24383/86525 左待核、右确认 | 两条均待核 | 左待核，右确认 |
| 构造同点异配对，型钢 89908 与 89907 | 提示 2 条，实际 1 条 | 2 条记录号不同，重新加载仍是 2 条 |

![间隙记录修复前后](2026-12-28-support-retention/panel-history.png)

![筛选、独立判定和多配对](2026-12-28-support-retention/review-groups.png)

## 原生端

Windows 连接 AMS 7999@242、1112@749。S1、S2、对应埋板、偏移、管夹、跨度的面板均已实际操作。对 24383/86525 连续保留两次，首次新增 2 条，再次跳过 2 条。重启后两条均为隐藏历史值，展开右侧可见邻架 24383/86540 和覆盖不完整提示。当前服务的两项埋板均没有匹配，不能以此判断删除。另在历史回放中验证 721 命中、722 不复用已删除板。

![Windows 重启后展开历史值](2026-12-28-support-retention/native-history.png)

## 复验

- Rust 三包默认回归 1687 通过，0 失败，21 默认跳过。另运行 measurement_support_live_ams 的只读服务及 721 回放，以及 measurement_support_deleted_panels_ams 的 722 回放。
- Node 52 通过。UI 增量规范、字形检查通过。
- 配置 PLANT_UI_CHROME 和 PLANT_UI_PKG，运行 node scripts/web-measurement-check.mjs webgl2 webgpu。先不设置 PLANT_SUPPORT_CHECK 检查原 13 个测量入口，再设为 1 检查六套图解，最后设为 retain 检查保存、重复保留、混合判定、筛选与重载。复验使用真实浏览器和合成场景。retain 在基线包的板面测点断言处失败，在修复包两端通过。

网页逐例记录，依次为历史端点距离、单分支保存条数、零匹配保存条数、两侧判定和同点异配对条数。首个数值不是板件间隙。

~~~text
before webgl2 [237.576, 4, 4, ['Review', 'Review'], 1]
after webgl2 [0.0, 2, 0, ['Review', 'Support'], 2]
after webgpu [0.0, 2, 0, ['Review', 'Support'], 2]
~~~

## 构建校验

两份 Brotli 文件解压后与 WASM 字节一致。

| 文件 | SHA-256 |
|---|---|
| rs-plant_bg.wasm | 40c4ab831fd6275e888058ffffd7244a82e622c6c22eb61b5cac9aa9166cde1b |
| rs-plant-webgpu_bg.wasm | 5ff1f094266e02665012bb7d782a1cb05bdb07ec3ec044db036e757d62660f07 |

旧记录不自动回填未知测点。历史上已经被覆盖的配对没有可用的原始数据，无法凭当前存储恢复。未新增真实标准圆板、显式电气 FTUB 或提资报文的工程验收结论。
