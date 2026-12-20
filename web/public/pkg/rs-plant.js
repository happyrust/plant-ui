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
    initializing = create();
    initializing.catch(() => { initializing = undefined; });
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
  selected.start(canvas, configJson);
}

export function preload_font(bytes) {
  selected.preload_font(bytes);
}
