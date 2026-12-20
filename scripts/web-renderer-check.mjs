// 用法见 README 的“网页渲染后端”。需要本机 Chrome 和 playwright-core。
// 只启动回环服务器，使用本地模拟数据。要求测试机能够提供 WebGPU 和 WebGL 2.0。
import { strict as assert } from "node:assert";
import { createServer } from "node:http";
import { createReadStream, readFileSync, statSync } from "node:fs";
import { basename, extname, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

const root = fileURLToPath(new URL("../web/public/", import.meta.url));
const pkg = resolve(process.env.PLANT_UI_PKG || root + "pkg");
const server = createServer((request, response) => {
  const path = new URL(request.url, "http://localhost").pathname;
  const origin = "http://127.0.0.1:" + server.address().port;
  const json = value => {
    response.writeHead(200, { "Content-Type": "application/json" });
    response.end(JSON.stringify(value));
  };
  if (path === "/config.json") {
    const config = JSON.parse(readFileSync(root + "config.example.json", "utf8"));
    return json({ ...config, model_api_url: origin, data_api_url: origin });
  }
  if (path === "/api/v1/health") return json({
    version: "test", build_id: "test", project: "DEMO", namespace: "plant",
    mdb: "/ALL", started_at: new Date().toISOString(),
  });
  if (path === "/api/v1/tree/roots") return json({ source: "direct", nodes: [] });
  if (path === "/api/v1/dbnums") return json({ dbnums: [] });
  if (path === "/api/v1/tasks") return json({ tasks: [], has_more: false });
  if (path === "/api/v1/queue") return json({ paused: false, rows: [] });
  const file = path === "/" ? root + "index.html" : resolve(pkg, path.slice(5));
  if (path !== "/" && (!path.startsWith("/pkg/") || !file.startsWith(pkg + sep))
      || !statSync(file, { throwIfNoEntry: false })?.isFile()) {
    response.writeHead(404).end();
    return;
  }
  const mime = { ".wasm": "application/wasm", ".js": "text/javascript", ".html": "text/html; charset=utf-8" };
  response.writeHead(200, { "Content-Type": mime[extname(file)] || "application/octet-stream" });
  createReadStream(file).pipe(response);
});

async function check(browser, scenario, expected, downloads) {
  const page = await browser.newPage({ viewport: { width: 1300, height: 810 } });
  const requests = [];
  const errors = [];
  const backends = [];
  page.on("request", request => {
    const name = basename(new URL(request.url()).pathname);
    if (name.endsWith("_bg.wasm")) requests.push(name);
  });
  page.on("pageerror", error => errors.push(error.message));
  page.on("console", message => {
    const text = message.text();
    if (/panicked at|GL_INVALID|validation error|shader compilation error|wgpu error/i.test(text)) errors.push(text);
    if (text.includes("[渲染] 适配器")) backends.push(text.includes("BrowserWebGpu") ? "webgpu" : "webgl2");
  });
  try {
    await page.addInitScript(mode => {
      window.firstFrames = 0;
      window.probes = 0;
      window.devices = 0;
      const context = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function (type, ...args) {
        if (mode === "neither" && type === "webgl2") return null;
        if (mode === "surface" && type === "webgpu") return null;
        const result = context.call(this, type, ...args);
        if (this.id === "rs-plant" && result) window.actualBackend = type;
        return result;
      };
      window.addEventListener("rs-plant-first-frame", () => window.firstFrames++);
      if (mode === "absent" || mode === "neither") Object.defineProperty(navigator, "gpu", { value: undefined });
      if (navigator.gpu) {
        const original = navigator.gpu.requestAdapter.bind(navigator.gpu);
        navigator.gpu.requestAdapter = options => {
          window.probes++;
          if (mode === "null") return Promise.resolve(null);
          if (mode === "denied") return Promise.reject(Error("adapter denied"));
          if (mode === "timeout") return new Promise(() => {});
          return original(options);
        };
      }
      if (window.GPUAdapter) {
        const original = GPUAdapter.prototype.requestDevice;
        GPUAdapter.prototype.requestDevice = function (...args) {
          window.devices++;
          if (mode === "device") return Promise.reject(Error("device refused"));
          return original.apply(this, args);
        };
      }
    }, scenario);
    if (scenario === "missing") await page.route("**/rs-plant-webgpu_bg.wasm", route => route.fulfill({status: 404}));
    if (scenario === "config") await page.route("**/config.json", route => route.fulfill({status: 500}));
    const query = scenario === "forced" ? "&renderer=webgl2" : "";
    await page.goto("http://127.0.0.1:" + server.address().port + "/?look_demo=1" + query);
    if (!expected) {
      await page.locator(".failed button").waitFor({state: "visible"});
      const label = await page.locator(".failed .label").textContent();
      assert.match(label, scenario === "config" ? /config\.json/ : /WebGL 2\.0/);
      assert.ok(!requests.includes(gl));
      assert.deepEqual(backends, []);
    } else {
      await page.locator("#rs-plant-loading").waitFor({ state: "detached", timeout: 60000 });
      const actual = await page.evaluate(() => ({
        backend: window.actualBackend, frames: window.firstFrames,
        probes: window.probes, devices: window.devices,
      }));
      assert.equal(actual.backend, expected);
      assert.equal(actual.frames, 1);
      assert.deepEqual(backends, [expected]);
      if (scenario === "forced") assert.equal(actual.probes, 0);
      if (expected === "webgpu") assert.equal(actual.devices, 1);
      await page.setViewportSize({ width: 1120, height: 720 });
      await page.screenshot();
    }
    if (downloads) assert.deepEqual(requests, downloads);
    assert.deepEqual(errors, []);
    console.log("通过", scenario, expected || "显示错误提示");
  } finally {
    await page.close();
  }
}

const gpu = "rs-plant-webgpu_bg.wasm";
const gl = "rs-plant_bg.wasm";
const browser = await chromium.launch({ executablePath: process.env.PLANT_UI_CHROME, headless: true });
try {
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  await check(browser, "auto", "webgpu", [gpu]);
  for (const mode of ["forced", "absent", "null", "denied", "timeout"]) await check(browser, mode, "webgl2", [gl]);
  for (const mode of ["device", "surface", "missing"]) await check(browser, mode, "webgl2", [gpu, gl]);
  await check(browser, "neither", null, []);
  await check(browser, "config", null);
} finally {
  await browser.close();
  server.close();
}
