// node --test scripts/web-renderer.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const source = file => readFile(new URL("../web/" + file, import.meta.url), "utf8");
const stub = (name) => [
  'const name = "' + name + '";',
  'export default async function init(input) { calls.push([name, "init", input]); return name; }',
  'export function initSync(input) { calls.push([name, "sync", input]); return name; }',
  'export function prepare_webgpu() { calls.push([name, "prepare"]); return prepare(); }',
  'export function release_webgpu() { calls.push([name, "release"]); }',
  'export function start(...args) { calls.push([name, "start", ...args]); }',
  'export function preload_font(bytes) { calls.push([name, "font", bytes]); }',
].join("\n");

async function setup(t, { noPackage = false } = {}) {
  const dir = await mkdtemp(join(tmpdir(), "plant-renderer-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeFile(join(dir, "package.json"), '{"type":"module"}');
  for (const file of ["rs-plant.js", "first-frame.js"]) await writeFile(join(dir, file), await source(file));
  await writeFile(join(dir, "rs-plant-webgl2.js"), stub("gl"));
  if (!noPackage) await writeFile(join(dir, "rs-plant-webgpu.js"), stub("gpu"));
  const calls = [];
  const files = [];
  const globals = {
    calls, prepare: async () => {}, isSecureContext: true,
    navigator: { gpu: { requestAdapter: async () => ({}) } },
    location: { search: "", pathname: "/", reload: () => calls.push(["reload"]) },
    history: { state: { other: 1 }, replaceState(state) { this.state = state; } },
    document: Object.assign(new EventTarget(), {
      hidden: false, createElement: () => ({ getContext: () => ({ getExtension: () => null }) }),
    }),
    window: new EventTarget(),
  };
  for (const [key, value] of Object.entries(globals)) {
    const old = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
    t.after(() => old ? Object.defineProperty(globalThis, key, old) : delete globalThis[key]);
  }
  const loadWasm = async url => { files.push(url.pathname.split("/").pop()); return url; };
  return {
    renderer: await import(pathToFileURL(join(dir, "rs-plant.js"))),
    frame: await import(pathToFileURL(join(dir, "first-frame.js"))),
    calls, files, loadWasm,
  };
}

test("WebGPU 成功时只下载一份 WASM，所有调用都交给同一个模块", async t => {
  const { renderer, files, calls, loadWasm } = await setup(t);
  const [backend, output] = await Promise.all([renderer.initRenderer({loadWasm}), renderer.default()]);
  assert.equal(backend, "webgpu");
  assert.equal(output, "gpu");
  renderer.preload_font([8]);
  renderer.start("#rs-plant", "{}");
  assert.deepEqual(files, ["rs-plant-webgpu_bg.wasm"]);
  assert.deepEqual(calls.map(call => call.slice(0, 2)), [
    ["gpu", "init"], ["gpu", "prepare"], ["gpu", "font"], ["gpu", "start"],
  ]);
});

for (const [scenario, change] of [
  ["普通 HTTP", () => { globalThis.isSecureContext = false; }],
  ["缺少 API", () => { delete navigator.gpu; }],
  ["适配器为空", () => { navigator.gpu.requestAdapter = async () => null; }],
  ["拒绝访问", () => { navigator.gpu.requestAdapter = async () => { throw Error("denied"); }; }],
  ["缺少 WebGPU 脚本", () => {}],
  ["一次性回退标志", () => {}],
  ["网址强制 WebGL2", () => {
    location.search = "?look=pbr&renderer=webgl2";
    navigator.gpu.requestAdapter = () => { globalThis.calls.push(["probe"]); };
  }],
]) {
  test(scenario + "时只下载 WebGL2", async t => {
    const { renderer, files, calls, loadWasm } = await setup(t, {noPackage: scenario === "缺少 WebGPU 脚本"});
    change();
    assert.equal(await renderer.initRenderer({loadWasm, forceWebGl2: scenario === "一次性回退标志"}), "webgl2");
    assert.deepEqual(files, ["rs-plant_bg.wasm"]);
    assert.equal(calls.length, 1);
  });
}

test("WebGPU 资源加载或设备申请失败时只启动一次 WebGL2", async t => {
  for (const step of ["fetch", "device"]) await t.test(step, async t => {
    const { renderer, files, calls, loadWasm } = await setup(t);
    if (step === "device") globalThis.prepare = async () => { throw Error("requestDevice"); };
    const backend = await renderer.initRenderer({loadWasm: async url => {
      const result = await loadWasm(url);
      if (step === "fetch" && files.length === 1) throw Error("404");
      return result;
    }});
    renderer.start("#rs-plant", "{}");
    assert.equal(backend, "webgl2");
    assert.deepEqual(files, ["rs-plant-webgpu_bg.wasm", "rs-plant_bg.wasm"]);
    assert.deepEqual(calls.filter(c => c[1] === "start"), [["gl", "start", "#rs-plant", "{}"]]);
  });
});

test("适配器超时后不会再下载 WebGPU", async t => {
  const { renderer, files, loadWasm } = await setup(t);
  t.mock.timers.enable({apis:["setTimeout"]});
  navigator.gpu.requestAdapter = () => new Promise(() => {});
  const pending = renderer.initRenderer({loadWasm});
  t.mock.timers.tick(3000);
  assert.equal(await pending, "webgl2");
  assert.deepEqual(files, ["rs-plant_bg.wasm"]);
});

test("设备超时后释放迟到的 WebGPU 设备", async t => {
  const { renderer, calls } = await setup(t);
  t.mock.timers.enable({apis:["setTimeout"]});
  const ready = Promise.withResolvers();
  const device = Promise.withResolvers();
  globalThis.prepare = () => { ready.resolve(); return device.promise; };
  const pending = renderer.default();
  await ready.promise;
  t.mock.timers.tick(10000);
  assert.equal(await pending, "gl");
  device.resolve();
  await Promise.resolve();
  assert.deepEqual(calls.at(-1), ["gpu", "release"]);
  assert.equal(await renderer.default(), "gl");
});

test("两种后端均不可用时显示明确错误，不启动应用", async t => {
  const { renderer, files, calls, loadWasm } = await setup(t);
  navigator.gpu = undefined;
  document.createElement = () => ({getContext: () => null});
  await assert.rejects(renderer.initRenderer({loadWasm}), /WebGL 2\.0/);
  assert.deepEqual(files, []);
  assert.deepEqual(calls, []);
});

test("配置中止不会触发 WebGL2 重试", async t => {
  const { renderer, files, calls } = await setup(t);
  const controller = new AbortController();
  navigator.gpu.requestAdapter = async () => { calls.push(["probe"]); return null; };
  controller.abort(Error("配置失败"));
  await assert.rejects(renderer.initRenderer({signal:controller.signal}), /配置失败/);
  assert.deepEqual(files, []);
  assert.deepEqual(calls, [], "配置已中止时不再申请适配器");
});

for (const mode of ["initSync", "default"]) {
  test(mode + " 显式传入模块时保留兼容调用", async t => {
    const {renderer, calls} = await setup(t);
    const input = new Uint8Array([3]);
    assert.equal(await renderer[mode](input), "gl");
    assert.equal(await renderer.default(), "gl");
    assert.equal(calls.length, 1);
    assert.equal(calls[0][2], input);
  });
}

test("主画布首帧通知移除超时任务，配置错误不触发重载", async t => {
  const { frame, calls } = await setup(t);
  t.mock.timers.enable({apis:["setTimeout"]});
  await frame.startAndWaitForFrame(() => window.dispatchEvent(new Event("rs-plant-first-frame")), {}, "webgpu");
  await assert.rejects(frame.startAndWaitForFrame(() => {throw Error("配置错误");}, {}, "webgpu"), /配置错误/);
  t.mock.timers.tick(60000);
  assert.deepEqual(calls, []);
});

test("只累计前台时间，重载标志只生效一次且保留已有历史状态", async t => {
  const { frame, calls } = await setup(t);
  t.mock.timers.enable({apis:["setTimeout"]});
  let now = 0;
  t.mock.method(performance, "now", () => now);
  const advance = ms => { now += ms; t.mock.timers.tick(ms); };
  frame.startAndWaitForFrame(() => {}, {}, "webgpu");
  advance(10000);
  document.hidden = true;
  document.dispatchEvent(new Event("visibilitychange"));
  advance(80000);
  assert.deepEqual(calls, []);
  document.hidden = false;
  document.dispatchEvent(new Event("visibilitychange"));
  advance(19999);
  assert.deepEqual(calls, []);
  advance(1);
  assert.deepEqual(calls, [["reload"]]);
  assert.equal(frame.consumeRetry(), true);
  assert.equal(frame.consumeRetry(), false);
  assert.deepEqual(history.state, {other:1});
  const gl = frame.startAndWaitForFrame(() => {}, {}, "webgl2");
  advance(30000);
  await assert.rejects(gl, /首帧/);
  assert.equal(calls.length, 1);
});

test("一次性授权不自动重载", async t => {
  const { frame, calls } = await setup(t);
  t.mock.timers.enable({apis:["setTimeout"]});
  const gpu = frame.startAndWaitForFrame(() => {}, {auth_token:"test"}, "webgpu");
  t.mock.timers.tick(30000);
  await assert.rejects(gpu, /首帧/);
  assert.deepEqual(calls, []);
});

test("中止正在加载的 WebGL2 包后可以重新初始化", async t => {
  const { renderer, loadWasm } = await setup(t);
  const controller = new AbortController();
  const abortOnLoad = url => {
    controller.abort(Error("加载中止"));
    return loadWasm(url);
  };
  await assert.rejects(renderer.initRenderer({
    forceWebGl2: true, signal: controller.signal, loadWasm: abortOnLoad,
  }), /加载中止/);
  assert.equal(await renderer.initRenderer({ loadWasm }), "webgpu");
});

test("独立宿主默认 init 走自动选择，强制参数跳过 WebGPU", async t => {
  for (const [query, expected] of [["?renderer=webgl2", "gl"], ["?renderer=auto", "gpu"], ["", "gpu"]]) {
    await t.test(query || "默认", async t => {
      const { renderer, calls } = await setup(t);
      location.search = query;
      assert.equal(await renderer.default(), expected);
      renderer.start("#rs-plant", "{}");
      assert.deepEqual(calls.at(-1), [expected, "start", "#rs-plant", "{}"]);
    });
  }
});

test("配置取消时不允许迟到的适配器覆盖错误或触发下载", async t => {
  const { renderer, files, loadWasm } = await setup(t);
  const controller = new AbortController();
  const probe = Promise.withResolvers();
  navigator.gpu.requestAdapter = () => probe.promise;
  const pending = renderer.initRenderer({ signal: controller.signal, loadWasm });
  controller.abort(Error("配置不可用"));
  probe.resolve({});
  await assert.rejects(pending, /配置不可用/);
  assert.deepEqual(files, []);
});

test("不启用计时就不安装绘制探针", async t => {
  const { renderer } = await setup(t);
  assert.equal(await renderer.default(), "gpu");
  assert.equal(globalThis.__plantFrameStats, undefined);
});

test("打开帧探针时只统计应用画布，关闭后归还方法并停止采样", async t => {
  const { renderer, loadWasm } = await setup(t);
  const previous = new Map();
  let now = 1, tick;
  class GL {
    constructor(id) { this.canvas = { id }; }
    drawElementsInstanced() { return "drawn"; }
  }
  const original = GL.prototype.drawElementsInstanced;
  for (const [name, value] of Object.entries({
    WebGL2RenderingContext: GL,
    requestAnimationFrame: callback => { tick = callback; return 2; },
    cancelAnimationFrame: () => { tick = undefined; },
    performance: { now: () => now },
  })) {
    previous.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { configurable: true, value });
  }
  t.after(() => {
    globalThis.__plantFrameStats?.dispose();
    for (const [name, old] of previous) {
      if (old) Object.defineProperty(globalThis, name, old);
      else delete globalThis[name];
    }
  });
  location.search = "?load_timing=1&renderer=webgl2";
  await renderer.initRenderer({loadWasm});
  renderer.start("#rs-plant", "{}");
  assert.equal(tick, undefined);
  window.dispatchEvent(new Event("rs-plant-first-frame"));
  const app = new GL("rs-plant"), other = new GL("foreign");
  for (const time of [5, 25, 1025]) {
    now = time;
    other.drawElementsInstanced(99);
    assert.equal(app.drawElementsInstanced(3), "drawn");
    tick();
  }
  const report = globalThis.__plantFrameStats.latest;
  assert.equal(report.meanInstancesDirect, 3);
  assert.equal(report.meanDraws, 1);
  assert.equal(report.gpuTimeMs, null);
  window.dispatchEvent(new Event("pagehide"));
  assert.equal(globalThis.__plantFrameStats, undefined);
  assert.equal(tick, undefined);
  assert.equal(GL.prototype.drawElementsInstanced, original);
});

test("长任务诊断只结算当前窗口并在页面退出时释放观察器", async t => {
  const {renderer,loadWasm}=await setup(t);
  const saved=new Map();
  let now=1, callback, tick, detached=false;
  class Observer {
    static supportedEntryTypes=["longtask"];
    constructor(cb){callback=cb;}
    observe(opts){assert.equal(opts.type,"longtask");}
    takeRecords(){return [];}
    disconnect(){detached=true;}
  }
  class GL {
    constructor(){this.canvas={id:"rs-plant"};}
    drawElements(){}
  }
  for (const [name,value] of Object.entries({WebGL2RenderingContext:GL,PerformanceObserver:Observer,
      requestAnimationFrame:cb=>{tick=cb;return 8;},cancelAnimationFrame:()=>{tick=undefined;},performance:{now:()=>now}})){
    saved.set(name,Object.getOwnPropertyDescriptor(globalThis,name));
    Object.defineProperty(globalThis,name,{configurable:true,value});
  }
  t.after(()=>{
    globalThis.__plantFrameStats?.dispose();
    for (const [name,old] of saved) {
      if(old)Object.defineProperty(globalThis,name,old);else delete globalThis[name];
    }
  });
  location.search="?load_timing=1&renderer=webgl2";
  await renderer.initRenderer({loadWasm});
  renderer.start("#rs-plant","{}");
  callback({getEntries:()=>[{duration:200}]});
  window.dispatchEvent(new Event("rs-plant-first-frame"));
  const gl=new GL();
  now=10;gl.drawElements();tick();
  callback({getEntries:()=>[{duration:70},{duration:120}]});
  now=1020;gl.drawElements();tick();
  const first=globalThis.__plantFrameStats.latest;
  assert.equal(first.longTaskCount,2);
  assert.equal(first.longTaskMaxMs,120);
  assert.equal(first.blockingMs,90);
  now=2050;gl.drawElements();tick();
  assert.equal(globalThis.__plantFrameStats.latest.longTaskCount,0);
  window.dispatchEvent(new Event("pagehide"));
  assert.equal(detached,true);
});
