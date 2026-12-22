// 发布时复制到 pkg/rs-plant.js。显式传入旧模块和 initSync 都沿用 WebGL2 的绑定。
import * as webgl2 from "./rs-plant-webgl2.js";

let selected;
let initializing;

function timeout(promise, ms, message) {
  let timer;
  return Promise.race([
    promise,
    new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(message)), ms);
    }),
  ]).finally(() => clearTimeout(timer));
}

async function probeWebGpu() {
  if (!globalThis.isSecureContext || !globalThis.navigator?.gpu?.requestAdapter) return false;
  const adapter = await timeout(
    navigator.gpu.requestAdapter({ powerPreference: "high-performance" }),
    3000, "WebGPU 适配器探测超时",
  );
  return Boolean(adapter);
}

function checkWebGl2() {
  // 主画布的上下文只能选择一次。用独立画布探测，避免改变 wgpu 的上下文参数。
  let gl;
  try {
    gl = document.createElement("canvas").getContext("webgl2", { antialias: false });
  } catch (error) {
    console.warn("[渲染] WebGL 2.0 探测失败", error);
  }
  if (!gl) throw new Error("无法启用 WebGL 2.0，请开启浏览器硬件加速或更换支持的浏览器。");
  gl.getExtension("WEBGL_lose_context")?.loseContext();
}

async function loadCandidate(bindings, file, loadWasm) {
  if (!loadWasm) return bindings.default();
  const response = await loadWasm(new URL(file, import.meta.url));
  return bindings.default({ module_or_path: response });
}

async function chooseRenderer(loadWasm, forceWebGl2, signal) {
  signal?.throwIfAborted();
  const query = new URLSearchParams(globalThis.location?.search);
  if (!forceWebGl2 && query.get("renderer") !== "webgl2") {
    try {
      if (await probeWebGpu()) {
        signal?.throwIfAborted();
        const gpu = await import("./rs-plant-webgpu.js");
        signal?.throwIfAborted();
        const output = await loadCandidate(gpu, "rs-plant-webgpu_bg.wasm", loadWasm);
        signal?.throwIfAborted();
        const preparation = gpu.prepare_webgpu();
        try {
          await timeout(preparation, 10000, "WebGPU 设备初始化超时");
          signal?.throwIfAborted();
        } catch (error) {
          // requestDevice 不能取消。即使它在超时后才成功，也要释放这份设备。
          preparation.then(() => gpu.release_webgpu(), () => {});
          throw error;
        }
        selected = gpu;
        console.info("[渲染] WebGPU 设备已就绪");
        return output;
      }
      console.info("[渲染] 当前页面没有可用的 WebGPU 适配器，使用 WebGL 2.0");
    } catch (error) {
      signal?.throwIfAborted();
      console.warn("[渲染] WebGPU 初始化失败，回退到 WebGL 2.0", error);
    }
  }
  signal?.throwIfAborted();
  checkWebGl2();
  const output = await loadCandidate(webgl2, "rs-plant_bg.wasm", loadWasm);
  signal?.throwIfAborted();
  selected = webgl2;
  console.info("[渲染] 使用 WebGL 2.0");
  return output;
}

function initialize(create) {
  if (!initializing) {
    monitorFrames();
    initializing = create().then(output => {
      globalThis.__plantFrameStats?.setMemory?.(output?.memory);
      return output;
    });
    initializing.catch(() => { globalThis.__plantFrameStats?.dispose?.(); initializing = undefined; });
  }
  return initializing;
}

// 带进度的网页入口。由页面决定是否需要对首次绘制超时进行一次重载。
export async function initRenderer({ loadWasm, forceWebGl2 = false, signal } = {}) {
  await initialize(() => chooseRenderer(loadWasm, forceWebGl2, signal));
  return selected === webgl2 ? "webgl2" : "webgpu";
}

export default function init(input) {
  return initialize(async () => {
    if (input === undefined) return chooseRenderer();
    const output = await webgl2.default(input);
    selected = webgl2;
    return output;
  });
}

export function initSync(input) {
  if (initializing && selected !== webgl2) throw new Error("渲染器初始化中或已选择 WebGPU");
  const output = webgl2.initSync(input);
  selected = webgl2;
  initializing = Promise.resolve(output);
  return output;
}

export function start(canvas, configJson) {
  globalThis.__plantFrameStats?.setCanvas?.(canvas);
  selected.start(canvas, configJson);
}

export function preload_font(bytes) {
  selected.preload_font(bytes);
}

// 仅在显式启用计时时追踪本应用的画布及其设备。所有结果只写入当前页面。
function monitorFrames() {
  if (typeof window === "undefined" || globalThis.__plantFrameStats ||
      new URLSearchParams(location.search).get("load_timing") !== "1" ||
      typeof requestAnimationFrame !== "function") return;
  const counters = () => ({ draws: 0, instances: 0, indirect: 0, renderPasses: 0, submitted: 0, bytesWritten: 0 });
  const undo = [], encoders = new WeakSet(), passes = new WeakMap();
  let device, queue, canvas, memory, timer, frame = counters(), frames = [], byPass = new Map();
  let on = false, stopped = false, last = 0, next = 0, lastInput = null;
  // 仅在诊断开启时观察主线程长任务。浏览器不支持此 API 时保留 null。
  let taskObserver = null;
  let longTaskCount = 0, longTaskMaxMs = 0, blockingMs = 0;
  function collectTasks(entries) {
    if (!on || stopped || document.hidden) return;
    for (const entry of entries) {
      longTaskCount++;
      longTaskMaxMs = Math.max(longTaskMaxMs, entry.duration);
      blockingMs += Math.max(0, entry.duration - 50);
    }
  }
  if (globalThis.PerformanceObserver?.supportedEntryTypes?.includes("longtask")) {
    try {
      taskObserver = new PerformanceObserver(list => collectTasks(list.getEntries()));
      taskObserver.observe({ type: "longtask" });
    } catch {
      taskObserver?.disconnect();
      taskObserver = null;
    }
  }
  const stats = { latest: null, dispose, setMemory: value => { memory = value; }, setCanvas: value => { canvas = value; } };
  const ours = value => value && (value === canvas || value.id === (typeof canvas === "string" ? canvas.replace(/^#/, "") : "rs-plant"));
  function wrap(proto, name, handler) {
    const raw = proto?.[name];
    if (typeof raw !== "function") return;
    function instrumented(...args) {
      const result = raw.apply(this, args);
      if (!stopped) handler(this, args, result);
      return result;
    }
    try {
      proto[name] = instrumented;
      undo.push(() => { if (proto[name] === instrumented) proto[name] = raw; });
    } catch { /* 部分平台禁止改写原型方法。 */ }
  }
  function draw(count, indirect, kind) {
    if (!on) return;
    frame.draws++;
    if (indirect) frame.indirect++;
    else frame.instances += count;
    byPass.set(kind, (byPass.get(kind) ?? 0) + 1);
  }
  wrap(globalThis.GPUCanvasContext?.prototype, "configure", (context, [config]) => {
    if (ours(context.canvas)) {
      device = config.device;
      queue = device.queue;
    }
  });
  wrap(globalThis.GPUDevice?.prototype, "createCommandEncoder", (owner, args, encoder) => {
    if (device && owner === device) encoders.add(encoder);
  });
  wrap(globalThis.GPUCommandEncoder?.prototype, "beginRenderPass", (encoder, [descriptor], pass) => {
    if (!encoders.has(encoder)) return;
    if (on) frame.renderPasses++;
    const label = descriptor?.label || "";
    const kind = /prepass/i.test(label) ? "prepass" : /opaque/i.test(label) ? "opaque"
      : /transparent/i.test(label) ? "transparent" : /egui/i.test(label) ? "egui" : "unclassified";
    passes.set(pass, kind);
  });
  const pass = globalThis.GPURenderPassEncoder?.prototype;
  for (const name of ["draw", "drawIndexed", "drawIndirect", "drawIndexedIndirect"]) {
    wrap(pass, name, (p, args) => {
      if (passes.has(p)) draw(args[1] ?? 1, name.endsWith("Indirect"), passes.get(p));
    });
  }
  wrap(globalThis.GPUQueue?.prototype, "submit", q => { if (on && q === queue) frame.submitted++; });
  wrap(globalThis.GPUQueue?.prototype, "writeBuffer", (q, args) => {
    if (!on || q !== queue) return;
    const source = args[2];
    const unit = source?.BYTES_PER_ELEMENT ?? 1;
    frame.bytesWritten += args[4] === undefined ? Math.max(0, (source?.byteLength ?? 0) - (args[3] ?? 0) * unit) : args[4] * unit;
  });
  for (const name of ["drawArrays", "drawElements", "drawArraysInstanced", "drawElementsInstanced"]) {
    wrap(globalThis.WebGL2RenderingContext?.prototype, name, (gl, args) => {
      if (ours(gl.canvas)) draw(name.endsWith("Instanced") ? args.at(-1) : 1, false, "webgl2");
    });
  }
  function input(e) {
    if (on && lastInput == null && ours(e.target)) lastInput = performance.now();
  }
  function reset() {
    taskObserver?.takeRecords();
    longTaskCount = longTaskMaxMs = blockingMs = 0;
    last = 0;
    lastInput = null;
    frames = [];
    frame = counters();
    byPass.clear();
  }
  function measure() {
    if (stopped) return;
    const now = performance.now();
    if (document.hidden) reset();
    else if (frame.draws > 0) {
      if (last) frames.push({ ...frame, intervalMs: now - last, inputMs: lastInput == null ? null : now - lastInput });
      lastInput = null;
      last = now;
    }
    frame = counters();
    if (now >= next) {
      if (frames.length) {
        const p95 = values => values.length ? values.sort((a, b) => a - b)[Math.ceil(values.length * .95) - 1] : null;
        const average = name => frames.reduce((sum, v) => sum + v[name], 0) / frames.length;
        if (taskObserver) collectTasks(taskObserver.takeRecords());
        const report = {
          longTaskCount: taskObserver ? longTaskCount : null,
          longTaskMaxMs: taskObserver ? longTaskMaxMs : null,
          blockingMs: taskObserver ? blockingMs : null,
          meshWorker: globalThis.__plantMeshStats ? { ...globalThis.__plantMeshStats } : null,
          frames: frames.length, intervalP95Ms: p95(frames.map(v => v.intervalMs)),
          inputToDrawCallbackP95Ms: p95(frames.map(v => v.inputMs).filter(v => v != null)),
          meanDraws: average("draws"), meanInstancesDirect: average("instances"),
          meanIndirect: average("indirect"), meanPasses: average("renderPasses"),
          meanSubmits: average("submitted"), meanWebGpuWriteBufferBytes: average("bytesWritten"),
          drawsByPass: Object.fromEntries(byPass), gpuTimeMs: null,
          jsHeapBytes: performance.memory?.usedJSHeapSize ?? null,
          wasmBytes: memory?.buffer?.byteLength ?? null,
        };
        stats.latest = report;
        console.info("[plant-frame]", JSON.stringify(report));
      }
      longTaskCount = longTaskMaxMs = blockingMs = 0;
      next = now + 1000;
      frames = [];
      byPass = new Map();
    }
    timer = requestAnimationFrame(measure);
  }
  function start() {
    on = true;
    next = performance.now() + 1000;
    timer = requestAnimationFrame(measure);
  }
  function dispose() {
    stopped = true;
    taskObserver?.disconnect();
    taskObserver = null;
    if (timer != null) cancelAnimationFrame(timer);
    for (const restore of undo) restore();
    window.removeEventListener("rs-plant-first-frame", start);
    window.removeEventListener("pagehide", dispose);
    for (const type of ["pointermove", "wheel", "pointerdown"]) window.removeEventListener(type, input, true);
    document.removeEventListener("visibilitychange", reset);
    device = queue = memory = canvas = null;
    if (globalThis.__plantFrameStats === stats) delete globalThis.__plantFrameStats;
  }
  globalThis.__plantFrameStats = stats;
  window.addEventListener("rs-plant-first-frame", start, { once: true });
  window.addEventListener("pagehide", dispose, { once: true });
  for (const type of ["pointermove", "wheel", "pointerdown"]) window.addEventListener(type, input, { capture: true, passive: true });
  document.addEventListener("visibilitychange", reset);
}
