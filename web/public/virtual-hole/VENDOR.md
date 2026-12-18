# virtual-hole 第三方资产

## vendor/manifold-3d（官方 manifold WASM 绑定）

- 来源：npm 包 `manifold-3d@3.5.4`（`npm pack manifold-3d@3.5.4`）。
- 文件：`manifold.js`、`manifold.wasm`、`LICENSE`（Apache-2.0）、`package.json`、`README.md`。
- 浏览器端独立使用该版本，回归基准保留在 `crates/plant-csg/tests/fixtures/parity.json`。
- `worker.js` 在浏览器中执行布尔预览，算法位于同目录的 `boolean.js`。
- 更新：换版本时重新 `npm pack`、覆盖 `vendor/` 中的对应文件，并执行 `node scripts/virtual-hole-parity.mjs`。
