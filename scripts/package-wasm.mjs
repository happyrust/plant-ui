// 将两次 wasm-bindgen 的输出组装成同一版网页包。两个包都验证完毕后才写入发布目录。
import { readFileSync, mkdirSync, writeFileSync, existsSync } from "node:fs";
import { join, resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const [input, destination = join(root, "web/public/pkg")] = process.argv.slice(2);
if (!input) throw new Error("需要提供包含 webgl2 和 webgpu 的构建目录");
const files = new Map();

for (const backend of ["webgl2", "webgpu"]) {
  const dir = join(input, backend);
  const name = backend === "webgpu" ? "rs-plant-webgpu" : "rs-plant";
  const binding = backend === "webgpu" ? name : "rs-plant-webgl2";
  const read = (suffix) => readFileSync(join(dir, name + suffix));
  const js = read(".js").toString("utf8")
    .replace(/@ts-self-types="\.\/rs-plant\.d\.ts"/, '@ts-self-types="./' + binding + '.d.ts"')
    .replace(/^import \{ [^}]+ \} from ['"](\.\/snippets\/[^'"]+)['"];\r?$/gm, (_, path) =>
      readFileSync(join(dir, path), "utf8").replace(/^export\s+/gm, ""));
  if (js.includes("./snippets/") || !js.includes("export function start(")
      || !js.includes("export function preload_font(")
      || js.includes("function prepare_webgpu(") !== (backend === "webgpu")
      || !js.includes(name + "_bg.wasm")) {
    throw new Error("请检查 " + backend + " 的 wasm-bindgen 输出与构建特性");
  }
  files.set(binding + ".js", js);
  files.set(binding + ".d.ts", read(".d.ts"));
  files.set(name + "_bg.wasm.d.ts", read("_bg.wasm.d.ts"));
  const wasm = read("_bg.wasm");
  if (!WebAssembly.validate(wasm)) throw new Error("无效的 WASM 文件：" + name);
  files.set(name + "_bg.wasm", wasm);
  const compressed = join(dir, name + "_bg.wasm.br");
  const result = spawnSync("brotli", ["-q", "11", "-w", "24", "-f", "-o", compressed,
    join(dir, name + "_bg.wasm")], { stdio: "inherit" });
  if (result.error || result.status !== 0 || !existsSync(compressed)) {
    throw result.error ?? new Error("压缩失败：" + name);
  }
  files.set(name + "_bg.wasm.br", readFileSync(compressed));
}
for (const file of ["rs-plant.js", "rs-plant.d.ts", "first-frame.js"]) {
  files.set(file, readFileSync(join(root, "web", file)));
}
mkdirSync(destination, { recursive: true });
for (const [name, bytes] of files) {
  writeFileSync(join(destination, name), bytes);
  console.log(name, Buffer.byteLength(bytes));
}
