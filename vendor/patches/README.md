# vendor/patches

`vendor/registry` 里**直接改过源码**的第三方 crate，每一处改动在这里留一份按**上游仓路径**写的 `git am` 补丁。
日常构建不读这里：`vendor/registry` 那份已经改好、`.cargo-checksum.json` 已同步。这里的文件是给「重新 vendor / 升级」用的：
先把补丁 `git am` 到对应的 fork 并推上去，把 `Cargo.toml` 里的 rev 指到新提交，再按 `.cargo/config.toml` 头上的说明重跑 `cargo vendor`，改动就不会丢。

cargo 不跟踪 vendor 源码的改动：改了 `vendor/registry/<crate>` 之后要 `cargo clean -p <crate>`（每个 target / profile 各一次）才会重编。

## 眼下生效的补丁

没有。Bevy 换成 crates.io 的 `0.20.1` 之后，`vendor/registry` 里没有改过源码的 crate 了（ADR-0038）。

## 已退役的补丁

| 补丁 | 原上游与基线 | 原说明 | 为什么退役、还差什么 |
|---|---|---|---|
| `0001-bevy_core_pipeline-only-queue-the-tonemapping-pipeline-for-HDR-views.patch` | https://gitee.com/happydpc/bevy @ `9d8f7921` | 非 HDR 视图不排色调映射管线；否则缺 `EXT_color_buffer_float` 的 WebGL2 设备上一启动就 panic（ADR-0032 D7，`docs/evidence/2026-10-22-e3d-look.md` §5）。 | Bevy 0.20.1 的 `bevy_core_pipeline` `tonemapping/mod.rs`（265、345–351 行）按视图的目标格式特化管线，非 HDR 视图不再要 `Rgba16Float`，补丁没有带过来（ADR-0038 D1）。源码核过；照当初发现问题的办法（在 Chrome 里把这两个扩展藏起来）复验过，不带补丁也起得来，带着演示厂的模型也一样（`docs/evidence/2026-11-28-bevy-0.20-upgrade.md` 第 5 节）。真缺扩展的物理设备没有试过。这个 `.patch` 文件留作记录，确认不再需要后可以删。 |
