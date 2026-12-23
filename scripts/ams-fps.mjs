// node scripts/ams-fps.mjs <snapshot-directory> <scene> <new-results-directory> [webgpu|webgl2] [query]
// PLANT_UI_CHROME points to Chrome. PLANT_UI_PKG overrides web/public/pkg.
// AMS_FRAMES=166 AMS_WARM=24 AMS_REPEATS=1. AMS_PAN, AMS_NEAR, AMS_ZOOM and AMS_HIDE enable extra cases.
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { once } from "node:events";
import {
  existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync,
  realpathSync, rmSync, statSync, writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, extname, isAbsolute, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const env = process.env;
const [site, scene, output, backend = "webgpu", query = ""] = process.argv.slice(2);
assert.ok(site && output && /^[\w-]+$/.test(scene), "Expected snapshot directory, scene and new results directory");
assert.ok(["webgpu", "webgl2"].includes(backend));
assert.ok(env.PLANT_UI_CHROME && isAbsolute(env.PLANT_UI_CHROME) && statSync(env.PLANT_UI_CHROME).isFile(),
  "Set PLANT_UI_CHROME to the absolute path of the Chrome executable");
const web = resolve(env.AMS_REPO || fileURLToPath(new URL("../", import.meta.url)), "web/public");
const pkg = resolve(env.PLANT_UI_PKG || join(web, "pkg"));
const dest = resolve(output);
const temp = resolve(tmpdir());

function checkedDirectory(path) {
  assert.ok(statSync(path).isDirectory(), path);
  for (let parent = path; ; parent = dirname(parent)) {
    assert.ok(!lstatSync(parent).isSymbolicLink(), "No links in output or scratch paths: " + parent);
    if (dirname(parent) === parent) break;
  }
  if (process.platform !== "win32") return;
  assert.match(path, /^[A-BD-Z]:\\/i, "Use a local drive other than C for results and scratch space");
  assert.equal(realpathSync.native(path).toLowerCase(), path.toLowerCase());
  const drives = execFileSync("subst.exe", { encoding: "utf8", windowsHide: true });
  assert.ok(!drives.toUpperCase().split(/\r?\n/).some(s => s.startsWith(path.slice(0, 2).toUpperCase())));
}

checkedDirectory(dirname(dest));
checkedDirectory(temp);
if (process.platform === "win32") {
  for (const key of ["TEMP", "TMP", "TMPDIR"]) {
    assert.ok(env[key] && resolve(env[key]).toLowerCase() === temp.toLowerCase(), "Set TEMP, TMP and TMPDIR to the same non-C directory");
  }
}

function integer(name, fallback, minimum) {
  const n = Number(env[name] ?? fallback);
  assert.ok(Number.isSafeInteger(n) && n >= minimum, name);
  return n;
}

const token = randomUUID();
const options = {
  backend, query, diag: env.AMS_DIAG !== "0",
  count: integer("AMS_FRAMES", 166, 12),
  warm: integer("AMS_WARM", 24, 4),
  repeats: integer("AMS_REPEATS", 1, 1),
  timeout: integer("AMS_TIMEOUT", 1_500_000, 1000),
  steps: env.AMS_ZOOM === "1",
  pan: env.AMS_PAN === "1",
  near: env.AMS_NEAR === "1",
  hover: env.AMS_HOVER === "1",
  multi: env.AMS_MULTI === "1",
  orbitRadius: integer("AMS_ORBIT_RADIUS", 102, 1),
  wheelAmount: integer("AMS_WHEEL_AMOUNT", 455, 1),
  waitMs: integer("AMS_WAIT_MS", 0, 0),
  hide: env.AMS_HIDE === "1",
  pauseMs: integer("AMS_PAUSE_MS", 0, 0),
  profile: env.AMS_PROFILE === "1",
  cpuProbe: env.AMS_CPU === "1",
};
const hash = bytes => createHash("sha256").update(bytes).digest("hex");
const read = file => JSON.parse(readFileSync(file, "utf8"));
const manifest = read(join(site, scene + ".manifest.json"));
const { summary, meshHash, project, recordHash } = manifest;
assert.equal(manifest.synthetic, false, "Real AMS records required");
assert.equal(project.project, "AvevaMarineSample");
assert.equal(project.namespace, "1516");
assert.equal(project.mdb, "/ALL");
assert.equal(summary.invalid, 0);
const rows = readFileSync(join(site, scene + ".json"));
assert.equal(hash(rows), recordHash);
const records = JSON.parse(rows);
assert.equal(records.length, summary.rows);
assert.equal(records.reduce((n, row) => n + row.insts.length, 0), summary.instances);
assert.ok(summary.instances > 0 && summary.unique > 0);
assert.equal(Object.keys(meshHash).length, summary.unique);
const meshes = new Map();
const loaded = new Set();
let bytes = 0;
for (const [file, digest] of Object.entries(meshHash)) {
  assert.match(file, /^[\w-]+\.mesh$/);
  const data = readFileSync(join(site, "assets/meshes", file));
  assert.equal(hash(data), digest, file);
  bytes += data.length;
  meshes.set(file.slice(0, -5), data);
}
assert.equal(bytes, summary.bytes);
const wasm = backend === "webgpu" ? "rs-plant-webgpu_bg.wasm" : "rs-plant_bg.wasm";
const status = {
  scene, ...options, size: { width: 1440, height: 900 }, summary, recordHash,
  wasm: hash(readFileSync(join(pkg, wasm))),
  errors: [], warnings: [], batches: 0, pages: 0, individual: 0, rows: 0,
  loads: [], quality: [], dt: [], frame: [], samples: [],
};
mkdirSync(dest);
const save = (name, data) => writeFileSync(join(dest, name), data, { flag: "wx" });

const root = {
  refno: "77_101", owner: "77_100", name: "/AMS-REPLAY", noun: "SITE", children_count: 1,
  dbnum: 7, order: 1, op: 1, mod_cnt: null, children_updated: null, status_code: null,
};
const health = {
  ...project, version: "test", build_id: "replay", started_at: new Date().toISOString(),
  status: "ok", data_face: "read-through",
  capabilities: {
    mesh_batch_max_keys: 128, mesh_batch_max_bytes: 33554432, mesh_batch_lod_version: 1, model_lines: false,
  },
};

function getMesh(key) {
  const data = meshes.get(key);
  assert.ok(data, "Unknown mesh " + key);
  loaded.add(key);
  return data;
}

function meshPacket(keys) {
  const header = Buffer.alloc(8);
  header.write("PMB1");
  header.writeUInt32LE(keys.length, 4);
  const parts = [header];
  for (const key of keys) {
    const data = getMesh(key);
    const meta = Buffer.alloc(8);
    meta[1] = key.length;
    meta.writeUInt32LE(data.length, 4);
    const name = Buffer.alloc(Math.ceil(key.length / 8) * 8);
    name.write(key);
    parts.push(meta, name, data, Buffer.alloc((-data.length) & 7));
  }
  const end = Buffer.from(header);
  end.write("PMBE");
  return Buffer.concat([...parts, end]);
}

let accept, reject;
const received = new Promise((resolve, fail) => { accept = resolve; reject = fail; });
const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, origin);
    const path = url.pathname;
    const json = obj => res.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(obj));
    const bin = data => res.writeHead(200, { "content-type": "application/octet-stream" }).end(data);
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const body = () => JSON.parse(Buffer.concat(chunks));

    if (path === "/" + token && req.method === "POST") {
      const result = body();
      if (result.image) {
        assert.match(result.image, /^(loaded|moving|end|restored|failed|near|return|zoomed|hidden|reshown|hover)[0-9-]*$/);
        save(result.image + ".png", Buffer.from(result.png, "base64"));
      } else if (result.progress) {
        console.log("Progress", result.progress, status.rows, loaded.size, result.info);
      } else accept(result);
      return json({ ok: true });
    }
    if (path === "/") {
      const html = readFileSync(join(web, "index.html"), "utf8");
      const config = JSON.stringify({ ...options, token }).replaceAll("<", "\\u003c");
      const script = "<script>(" + observe + ")();(" + run + ")(" + config + ")</script>";
      return res.writeHead(200, { "content-type": "text/html; charset=utf-8" })
        .end(html.replace("<head>", () => "<head>" + script));
    }
    if (path === "/config.json") {
      const config = read(join(web, "config.example.json"));
      return json({
        ...config, db: { ...config.db, username: "", password: "", database: project.project,
          mdb: project.mdb, namespace: project.namespace },
        model_api_url: origin, data_api_url: origin, asset_root: "assets", read_face: "service",
      });
    }
    if (path === "/api/v1/health") return json(health);
    if (path === "/api/v1/tree/roots") {
      const filter = url.searchParams.get("nouns");
      return json({ source: "direct", nodes: filter && !filter.includes("SITE") ? [] : [root] });
    }
    if (path === "/api/v1/dbnums") {
      return json({ dbnums: [{ dbnum: 7, db_type: "DESI", file_name: "replay",
        initialized: true, ref0s: [7], not_in_project: false }] });
    }
    if (path === "/api/v1/queue") return json({ paused: false, rows: [] });
    if (path === "/api/v1/tasks") return json({ tasks: [], has_more: false });
    if (path === "/api/v1/tree/children" || path.endsWith("/model/roots")) {
      return json({ source: "direct", nodes: [], roots: [] });
    }
    if (path === "/api/v1/model/records") {
      const { cursor, limit, generation_root } = body();
      const start = cursor || 0;
      const end = Math.min(records.length, start + (limit || 5000));
      if (options.hide && start === 0 && status.rows === records.length) status.rows = 0;
      assert.equal(start, status.rows);
      status.rows = end;
      status.pages++;
      return json({ source: "model-database", dbnum: 7, items: records.slice(start, end),
        generation_root, total: records.length, next_cursor: end < records.length ? end : null,
        truncated: end < records.length, complete: true });
    }
    if (path === "/api/v1/meshes/batch") {
      status.batches++;
      return bin(meshPacket(body().keys));
    }
    if (path.endsWith(".mesh")) {
      status.individual++;
      return bin(getMesh(path.split("/").at(-1).slice(0, -5)));
    }
    if (path === "/assets/config/e3d.project.ron") return res.writeHead(404).end();
    if (path === "/favicon.ico") return res.writeHead(204).end();
    const isPackage = path.startsWith("/pkg/");
    if (!isPackage && !path.startsWith("/assets/")) return res.writeHead(404).end();
    const upper = isPackage ? pkg : web;
    const file = resolve(upper, isPackage ? path.slice(5) : "." + path);
    if (!file.startsWith(upper + sep) || !existsSync(file) || !statSync(file).isFile()) {
      status.warnings.push("HTTP 404 " + path);
      return res.writeHead(404).end();
    }
    const type = { ".js": "text/javascript", ".wasm": "application/wasm" }[extname(file)];
    res.writeHead(200, { "content-type": type || "application/octet-stream" });
    res.end(readFileSync(file));
  } catch (error) {
    status.errors.push(String(error));
    res.writeHead(500).end();
    reject(error);
  }
});

function observe() {
  const a = window.ams = {
    frames: [], n: 0, main: 0, pre: 0, submits: 0, errors: [], types: {},
    quiet: 0, draws: 0, record: false,
  };
  const tick = () => {
    if (a.record) a.frames.push([performance.now(), a.n, a.main, a.pre, a.submits,
      window.__plantGpuProbe?.sequence ?? 0, window.__plantGpuMs ?? null, window.__plantAuto ?? null]);
    if (a.main) a.draws++;
    a.quiet = a.main ? 0 : a.quiet + 1;
    a.n = a.main = a.pre = a.submits = 0;
    requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
  document.addEventListener("workbench-update", event => {
    const { data, version } = JSON.parse(event.detail);
    window.snap = { ...data, version };
  }, true);

  function wrap(obj, name, callback) {
    if (!obj?.[name]) return;
    const original = obj[name];
    obj[name] = function (...args) {
      const result = original.apply(this, args);
      callback(this, args, result);
      return result;
    };
  }
  wrap(HTMLCanvasElement.prototype, "getContext", (canvas, [type], ctx) => {
    if (!ctx || canvas.id !== "rs-plant") return;
    a.backend = type;
    if (type === "webgl2") {
      const debug = ctx.getExtension("WEBGL_debug_renderer_info");
      if (debug) a.renderer = ctx.getParameter(debug.UNMASKED_RENDERER_WEBGL);
      canvas.addEventListener("webglcontextlost", () => a.errors.push("WebGL context lost"));
    }
  });
  const watch = new WeakSet();
  wrap(globalThis.GPUCanvasContext?.prototype, "configure", (ctx, [{ device }]) => {
    if (watch.has(device)) return;
    watch.add(device);
    window.amsQueue = device.queue;
    a.gpuFeatures = Array.from(device.features);
    a.storageSlots = device.limits.maxStorageBuffersPerShaderStage;
    const info = device.adapterInfo;
    a.adapter = info && { vendor: info.vendor, architecture: info.architecture,
      device: info.device, fallback: info.isFallbackAdapter };
    device.lost.then(v => a.errors.push("Device lost " + v.message));
    device.addEventListener("uncapturederror", e => a.errors.push(e.error.message));
  });
  wrap(globalThis.GPUQueue?.prototype, "submit", () => a.submits++);
  wrap(globalThis.GPUCommandEncoder?.prototype, "beginRenderPass", (_, [descriptor]) => {
    const label = descriptor.label || "unknown";
    a.types[label] = (a.types[label] || 0) + 1;
    if (label === "main_opaque_pass_3d") a.main++;
    if (/prepass/i.test(label)) a.pre++;
    a.n++;
  });

  const fb = new WeakMap();
  const glProto = globalThis.WebGL2RenderingContext?.prototype;
  wrap(glProto, "bindFramebuffer", (gl, [target, buffer]) => {
    if (target !== gl.READ_FRAMEBUFFER) fb.set(gl, buffer);
  });
  for (const name of ["drawElements", "drawArrays", "drawArraysInstanced", "drawElementsInstanced"]) {
    wrap(glProto, name, (gl, args) => {
      if (gl.canvas.id !== "rs-plant") return;
      a.n++;
      if (fb.get(gl) && args[0] === gl.TRIANGLES && (name.startsWith("drawElements") ? args[1] : args[2]) > 6) a.main++;
    });
  }
}

function run(config) {
  const a = window.ams;
  const data = {
    navigation: [], occlusion: [], loads: [], quality: [], dt: [], frame: [], samples: [],
    errors: a.errors, warnings: [], browser: navigator.userAgent, images: {}, cpu: [],
  };
  const send = value => fetch("/" + config.token, { method: "POST", body: JSON.stringify(value) });
  if (config.cpuProbe) {
    window.__plantCpuMark = name => {
      if (a.record) data.cpu.push([name, performance.now()]);
    };
  }
  let stage = "boot";
  const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
  const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
  const canvas = () => document.getElementById("rs-plant");
  async function until(test, ms = 90000) {
    const end = performance.now() + ms;
    while (!test()) {
      if (a.errors.length || performance.now() >= end) throw Error("Failed " + stage + " " + (a.errors[0] || "timeout"));
      await delay(50);
    }
  }

  let prior, savedFull;
  async function capture(name) {
    const source = canvas();
    const dest = document.createElement("canvas");
    dest.width = source.width;
    dest.height = source.height;
    const ctx = dest.getContext("2d");
    await frame();
    ctx.drawImage(source, 0, 0);
    const pixels = ctx.getImageData(310, 210, 790, 520).data;
    let dark = 0, changed = 0;
    for (let i = 0; i < pixels.length; i += 4) {
      if (pixels[i + 3] && Math.max(pixels[i], pixels[i + 1], pixels[i + 2]) < 180) dark++;
      if (prior && Math.abs(pixels[i] - prior[i]) + Math.abs(pixels[i + 1] - prior[i + 1])
          + Math.abs(pixels[i + 2] - prior[i + 2]) > 24) changed++;
    }
    data.images[name] = { dark, changed };
    if (name === "reshown" && savedFull) {
      let count = 0, above8 = 0, absolute = 0;
      for (let i = 0; i < pixels.length; i += 4) {
        const red = Math.abs(pixels[i] - savedFull[i]);
        const green = Math.abs(pixels[i + 1] - savedFull[i + 1]);
        const blue = Math.abs(pixels[i + 2] - savedFull[i + 2]);
        if (red + green + blue) count++;
        if (Math.max(red, green, blue) > 8) above8++;
        absolute += red + green + blue;
      }
      data.redraw = { changed: count, above8, mae: absolute / (790 * 520 * 3) };
    }
    if (config.hide && name === "restored-" + (config.repeats - 1)) savedFull = pixels;
    prior = pixels;
    await send({ image: name, png: dest.toDataURL("image/png").split(",")[1] });
  }
  const series = { occlusion: "occlusion", navigation: "navigation", load: "loads", batch: "dt", quality: "quality", frame: "frame" };
  function monitor(text) {
    const match = text.match(/\[plant-(load|batch|frame|quality|navigation|occlusion)\]\s*(\{.*\})/);
    if (match) {
      try {
        data[series[match[1]]].push({ ...JSON.parse(match[2]), t: performance.now() });
      } catch (error) {
        a.errors.push(String(error));
      }
    } else if (/panic|GL_INVALID|validation error|shader compilation error|wgpu error|out of memory|device lost/i.test(text)) {
      if (a.errors.length < 20) a.errors.push(text.slice(0, 540));
    } else if (data.warnings.length < 20 && /error|\[scene\]/i.test(text)) data.warnings.push(text.slice(0, 200));
  }
  for (const key of ["log", "info", "debug", "warn", "error"]) {
    const original = console[key];
    console[key] = function (...args) {
      monitor(args.join(" "));
      return original.apply(this, args);
    };
  }
  addEventListener("error", e => a.errors.push(String(e.message).slice(0, 400)));
  addEventListener("unhandledrejection", e => a.errors.push(String(e.reason).slice(0, 400)));
  const ping = setInterval(() => send({
    progress: stage, info: [data.loads.length, data.dt.at(-1)?.ready, data.frame.at(-1)?.wasmBytes,
      data.quality.at(-1)?.event, a.errors[0]],
  }), 15000);
  const state = () => window.snap?.rows?.find(row => row.name.includes("AMS-REPLAY"));
  async function act(op) {
    const host = document.getElementById("wb-access");
    await until(() => window.snap?.connected && !window.snap.blocked && state()
      && (op === "toggle" || window.snap.canAct) && host && !host.dataset.intent);
    host.dataset.intent = window.snap.version + "|" + op + (op === "toggle" ? ":" + state().id : "");
  }

  let px = 720, py = 495;
  function input(name, x, y, buttons, button = 0) {
    const values = { pointerId: 1, pointerType: "mouse", isPrimary: true, buttons, button,
      bubbles: true, cancelable: true, clientX: x, clientY: y, view: window, screenX: x, screenY: y,
      composed: true, movementX: x - px, movementY: y - py };
    const evt = new PointerEvent("pointer" + name, values);
    if (evt.getCoalescedEvents?.().length === 0) Object.defineProperty(evt, "getCoalescedEvents", { value: () => [evt] });
    canvas().dispatchEvent(evt);
    canvas().dispatchEvent(new MouseEvent("mouse" + name, values));
    px = x;
    py = y;
  }

  function wheel(deltaY) {
    canvas().dispatchEvent(new WheelEvent("wheel", {
      view: window, clientX: 720, clientY: 495, deltaMode: 0, bubbles: true, cancelable: true, deltaY,
    }));
  }

  let button = config.pan ? 1 : 2;
  let buttons = config.pan ? 4 : 2;
  async function sample(n, offset) {
    a.frames = [];
    a.record = true;
    for (let j = 1; j <= n; j++) {
      if (offset !== undefined) {
        const i = offset + j;
        const x = 720 + Math.round(config.orbitRadius * Math.sin(i * Math.PI / 48));
        const y = 495 + Math.round(Math.min(30, config.orbitRadius) * Math.sin(i * Math.PI / 24));
        input("move", x, y, buttons, -1);
        if (config.steps) wheel(Math.floor((i - 1) / 12) % 2 ? 22 : -22);
      }
      await frame();
    }
    a.record = false;
    return a.frames.slice(1);
  }

  async function settle(delayMs) {
    await delay(delayMs);
    if (config.backend === "webgpu") await until(() => a.quiet >= 5, config.timeout);
  }

  async function measure(round) {
    if (config.multi) {
      config.pan = round % 3 === 1;
      config.steps = round % 3 === 2;
      button = config.pan ? 1 : 2;
      buttons = config.pan ? 4 : 2;
    }
    const seg = { round, qualityStart: data.quality.length,
      gesture: config.pan ? "pan" : config.steps ? "orbit-wheel" : "orbit" };
    data.samples.push(seg);
    stage = "idle";
    if (config.backend === "webgpu") {
      await delay(700);
      await until(() => a.quiet >= 24, config.timeout);
    }
    seg.idle = await sample(52);
    stage = "begin";
    seg.start = performance.now();
    input("move", 720, 495, 0, -1);
    await frame();
    await frame();
    if (config.hover) {
      await settle(3000);
      await capture("hover-" + round);
    }
    seg.pressed = performance.now();
    input("down", 720, 495, buttons, button);
    await frame();
    await frame();
    stage = "warm";
    seg.warm = await sample(config.warm, 0);
    if (config.profile) await capture("near-" + round);
    stage = config.pan ? "pan" : "rotate";
    if (config.pauseMs) {
      seg.pauseStart = performance.now();
      await delay(config.pauseMs);
      seg.pauseEnd = performance.now();
      // Resume with the next points on the same path before recording the full window.
      await sample(config.warm, 0);
    }
    seg.active = performance.now();
    seg.motion = await sample(config.count, config.warm);
    stage = "end";
    seg.release = performance.now();
    input("up", px, py, 0, button);
    await capture("moving-" + round);
    input("move", 500, 112, 0, -1);
    const quality = () => data.quality.slice(seg.qualityStart);
    const restored = () => quality().findLast(q => q.event === "restored" && q.t >= seg.release);
    if (quality().some(event => event.event === "window" || event.event === "restore")) {
      await until(restored, Math.min(config.timeout, 60_000));
    }
    if (restored()) seg.cpuRestoredMs = restored().t - seg.release;
    if (window.amsQueue) {
      if (!restored()) await until(() => a.quiet >= 5, config.timeout);
      await frame();
      const before = performance.now();
      await window.amsQueue.onSubmittedWorkDone();
      const end = performance.now();
      seg.queueWaitMs = end - before;
      seg.queueDrainedMs = end - seg.release;
    }
    await settle(Math.max(0, 1750 - (performance.now() - seg.release)));
    seg.after = await sample(24);
    seg.elapsed = performance.now() - seg.release;
    await capture("restored-" + round);
    seg.viewport = [canvas().width, canvas().height];
    seg.lastQuality = restored() ?? quality().at(-1);
    seg.qualityTail = quality().at(-1);
    seg.lastDraw = data.dt.findLast(d => d.event === "draw");
    await send({ progress: "sample", info: [seg.idle.length, seg.motion.length,
      seg.motion.filter(v => v[2]).length, seg.lastQuality] });
  }

  addEventListener("load", async () => {
    try {
      canvas().focus();
      window.focus();
      data.focus = document.hasFocus();
      stage = "tree";
      await until(() => state() && window.snap.connected && !window.snap.blocked);
      await frame();
      await frame();
      data.initialViewport = [canvas().width, canvas().height];
      data.windowSize = [innerWidth, innerHeight, outerWidth, outerHeight];
      if (data.initialViewport[0] && data.initialViewport[1]
          && (data.initialViewport[0] !== 1440 || data.initialViewport[1] !== 900)) {
        await settle(600);
        data.initialViewport = [canvas().width, canvas().height];
        if (data.initialViewport[0] !== 1440 || data.initialViewport[1] !== 900)
          throw Error("Wrong viewport " + data.initialViewport.join("x") + " before loading");
      }
      stage = "toggle";
      await act("toggle");
      await until(() => state()?.selected && window.snap.canAct);
      stage = "show";
      const click = performance.now();
      await act("show");
      await until(() => state()?.state === "已显示", config.timeout);
      data.shownMs = performance.now() - click;
      stage = "pages";
      if (config.diag) {
        const dtx = new URLSearchParams(config.query).get("scene_dtx") !== "0";
        await until(() => data.loads.length && (!dtx || data.dt.some(d => d.pages > 0 && d.ready === d.pages)), config.timeout);
      } else {
        if (!config.waitMs) throw Error("Set AMS_WAIT_MS for an untimed readiness interval");
        await delay(config.waitMs);
      }
      data.readyMs = performance.now() - click;
      await settle(1800);
      data.adapter = a.adapter && { ...a.adapter, arch: a.adapter.architecture };
      await send({ progress: "ready", info: [data.shownMs, data.readyMs, a.backend, data.adapter,
        data.loads[0]?.instances_created, data.dt.at(-1)?.ready] });
      stage = "idle";
      await capture("loaded");
      data.viewport = [canvas().width, canvas().height];
      if (config.near) {
        stage = "zoom";
        const draws = a.draws;
        const zoomQuality = data.quality.length;
        const zoomNavigation = data.navigation.length;
        input("move", 720, 495, 0, -1);
        await frame();
        wheel(-config.wheelAmount);
        await until(() => a.draws > draws);
        await settle(2800);
        input("move", 500, 112, 0, -1);
        await settle(500);
        // GL counts offscreen UI draws even when the camera sleeps. Wait for
        // the zoom's full-quality redraw and any pending re-batch before
        // measuring the idle ceiling. Never discard frames inside a sample.
        if (config.backend === "webgl2" && config.diag) {
          const zoomEvents = () => data.quality.slice(zoomQuality);
          if (zoomEvents().some(e => e.event === "start")) {
            await until(() => zoomEvents().some(e => e.event === "restored"), config.timeout);
            data.zoomRestore = performance.now();
          }
          const nav = () => data.navigation.slice(zoomNavigation);
          if (nav().some(e => e.event === "resume")) {
            await until(() => {
              const events = nav();
              const last = events.at(-1);
              return last?.event === "batched" ||
                (last?.event === "coverage" && last.batches === 0);
            }, Math.min(config.timeout, 60_000));
          }
        }
        await capture("zoomed");
      }
      for (let round = 0; round < config.repeats; round++) await measure(round);
      if (config.hide) {
        stage = "hide";
        if (!state()?.selected) await act("toggle");
        await until(() => state()?.selected && window.snap.canAct);
        await act("hide");
        await until(() => state()?.state === "已隐藏" && window.snap.canAct, config.timeout);
        await settle(1800);
        await capture("hidden");
        stage = "reshow";
        await act("show");
        await until(() => state()?.state === "已显示" && window.snap.canAct, config.timeout);
        await settle(1800);
        await capture("reshown");
      }
      stage = "done";
    } catch (error) {
      a.errors.push(String(error).slice(0, 500));
      try { await capture("failed"); } catch {}
    } finally {
      clearInterval(ping);
      const { frames, ...info } = a;
      await send({ ...data, info, stage, lastState: state()?.state, hidden: document.hidden });
    }
  });
}

function summarize(frames, index, floor = 0) {
  const seq = frames.filter(f => f[index] > floor);
  const gaps = seq.slice(1).map((v, i) => v[0] - seq[i][0]);
  const sorted = gaps.slice().sort((a, b) => a - b);
  const ms = seq.length > 1 ? seq.at(-1)[0] - seq[0][0] : 0;
  return {
    ticks: frames.length, drawn: seq.length, ms, fps: ms ? 1000 * gaps.length / ms : 0,
    p95: sorted[Math.ceil(sorted.length * .95) - 1] ?? null, max: sorted.at(-1) ?? null,
    over20ms: gaps.filter(gap => gap > 20).length, frames,
  };
}

function percentile(frames, floor, fraction) {
  const seq = frames.filter(f => f[2] > floor);
  const gaps = seq.slice(1).map((f, i) => f[0] - seq[i][0]).sort((a, b) => a - b);
  return gaps[Math.ceil(gaps.length * fraction) - 1] ?? null;
}

function verify(data) {
  status.errors.push(...data.errors);
  status.warnings.push(...data.warnings);
  delete data.errors;
  delete data.warnings;
  Object.assign(status, data);
  status.uniqueRequests = loaded.size;
  status.metric = backend === "webgpu" ? "main_opaque_pass_3d" : "offscreen triangle draws above idle maximum";
  for (const seg of status.samples) {
    if (!seg.motion || !seg.warm) continue;
    seg.idle = summarize(seg.idle, 1);
    const floor = backend === "webgpu" ? 0 : Math.max(...seg.idle.frames.map(f => f[2]));
    seg.idle.threeD = backend === "webgpu" ? seg.idle.frames.filter(f => f[2]).length : null;
    seg.motion = summarize(seg.motion, 2, floor);
    seg.motion.drawFloor = floor;
    const gpu = new Map();
    for (const frame of seg.motion.frames) {
      if (frame[5] && frame[6] > 0) gpu.set(frame[5], frame[6]);
    }
    const times = [...gpu.values()].sort((a, b) => a - b);
    seg.gpuSamples = times.length;
    seg.gpuMedianMs = times.length ? times[Math.floor(times.length / 2)] : null;
    seg.motion.p99 = percentile(seg.motion.frames, floor, 0.99);
    const first = seg.warm.find(f => f[2] > floor);
    seg.firstMotionMs = first ? first[0] - seg.pressed : null;
    seg.pointerToMotionMs = first ? first[0] - seg.start : null;
    seg.motion.ui = summarize(seg.motion.frames, 1).fps;
    console.log("idle", seg.idle.fps, "3D", seg.idle.threeD, "motion", seg.motion.fps,
      seg.motion.p95, seg.motion.drawn, "queue drained", seg.queueDrainedMs);
  }
  assert.equal(status.stage, "done", status.errors.join("\n") || status.stage);
  assert.deepEqual(status.errors, []);
  assert.equal(status.hidden, false);
  assert.equal(status.lastState, "已显示");
  assert.equal(status.info.backend, backend);
  if (backend === "webgpu") assert.equal(status.info.adapter?.fallback, false, "Hardware WebGPU required");
  else {
    assert.ok(status.info.renderer);
    assert.doesNotMatch(status.info.renderer, /swiftshader|llvmpipe|software/i);
  }
  assert.equal(status.rows, records.length);
  assert.equal(loaded.size, meshes.size);
  if (options.diag) {
    const load = status.loads[0];
    assert.equal(load?.records, summary.rows);
    assert.equal(load.instances_created, summary.instances);
    assert.equal(load.completed_assets, summary.unique);
    assert.equal(load.mesh_upload_backlog, 0);
    assert.ok(load.settled_ms > 0);
  }
  assert.equal(status.samples.length, options.repeats);
  assert.deepEqual(status.viewport, [status.size.width, status.size.height]);
  assert.ok(status.images.loaded.dark > 100, "Empty initial image");
  if (options.near) assert.ok(status.images.zoomed.changed > 100, "Wheel did not change the scene");
  if (options.hide) {
    assert.ok(status.images.hidden.changed > 100 && status.images.hidden.dark < status.images.reshown.dark, "Hide did not remove the scene");
    assert.ok(status.images.reshown.changed > 100 && status.images.reshown.dark > 100, "Scene not restored after hide");
    assert.ok(status.redraw && status.redraw.mae < 1, "Same-pose full redraw differs from the restored scene");
  }
  for (const seg of status.samples) {
    assert.deepEqual(seg.viewport, status.viewport);
    assert.equal(seg.motion.ticks, options.count - 1);
    assert.equal(seg.motion.drawn, seg.motion.ticks, "Missing active frames");
    assert.ok(seg.idle.drawn > 3, "No UI frames");
    if (backend === "webgpu") {
      assert.equal(seg.idle.threeD, 0, "3D passes during idle");
      assert.ok(seg.motion.frames.every(f => !f[2] || f[4] > 0), "Pass with no submission");
      assert.ok(seg.queueDrainedMs >= seg.queueWaitMs);
    }
    const moving = status.images["moving-" + seg.round];
    const restored = status.images["restored-" + seg.round];
    assert.ok(moving.dark > 100 && moving.changed > 100, "No visible camera motion");
    assert.ok(restored.dark > 100, "Empty restored frame");
    if (options.diag && status.navigation.some(item => item.event === "moving")) {
      assert.ok(seg.lastQuality, "Missing restoration event");
    }
    if (seg.lastQuality && (seg.lastQuality.event === "restored" || status.quality.some(q => q.event === "start"))) {
      assert.equal(seg.lastQuality.event, "restored");
      assert.equal(seg.lastQuality.level, 0);
      assert.ok(seg.lastQuality.objects > 0 && seg.lastQuality.triangles > 0);
      if (!options.multi && !options.near && !options.pan && !options.steps
          && options.count === 166 && options.warm === 24 && options.orbitRadius === 102) {
        assert.equal(seg.lastQuality.objects, summary.instances);
        assert.equal(seg.lastQuality.triangles, summary.triangles);
      }
    }
  }
  status.ok = true;
}

function checkTree(dir) {
  assert.ok(!lstatSync(dir).isSymbolicLink(), "Refusing to traverse a link");
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    assert.ok(!entry.isSymbolicLink(), "Unexpected link in temporary Chrome data");
    if (entry.isDirectory()) checkTree(join(dir, entry.name));
  }
}

async function benchmark() {
  await new Promise((resolve, reject) => server.once("error", reject).listen(0, "127.0.0.1", resolve));
  origin = "http://127.0.0.1:" + server.address().port;
  const url = origin + "/?look=e3d&" + (options.diag ? "load_timing=1&" : "")
    + (backend === "webgl2" ? "renderer=webgl2&" : "") + query;
  const scratch = mkdtempSync(join(temp, "ams-fps-"));
  const width = integer("AMS_WINDOW_WIDTH", 1462, 1200);
  const height = integer("AMS_WINDOW_HEIGHT", 998, 900);
  const args = [
    "--headless=new", "--no-first-run", "--no-default-browser-check", "--disable-sync", "--disable-extensions",
    "--disable-breakpad", "--disable-crash-reporter", "--disable-crashpad", "--disable-gpu-shader-disk-cache",
    "--enable-gpu", "--disable-background-networking", "--disable-component-update", "--no-proxy-server",
    "--disable-background-timer-throttling", "--disable-renderer-backgrounding", "--disable-backgrounding-occluded-windows",
    "--force-device-scale-factor=1", "--window-size=" + width + "," + height, "--disable-features=OptimizationHints,MediaRouter",
    "--user-data-dir=" + join(scratch, "profile"), "--disk-cache-dir=" + join(scratch, "cache"),
    "--media-cache-dir=" + join(scratch, "media"), "--crash-dumps-dir=" + join(scratch, "dumps"), url,
  ];
  let stderr = "", timer, proc, ended;
  try {
    console.log("start", scene, backend, status.wasm, query);
    const browserEnv = { ...env, TMP: scratch, TEMP: scratch, TMPDIR: scratch,
      HOME: scratch, USERPROFILE: scratch, APPDATA: scratch, LOCALAPPDATA: scratch,
      CHROME_LOG_FILE: join(scratch, "chrome.log"), BREAKPAD_DUMP_LOCATION: scratch,
      XDG_CACHE_HOME: scratch, AMD_SHADER_CACHE_DISABLED: "1", AMD_SHADER_CACHE_PATH: scratch,
      D3DSCACHE_PATH: scratch, DAWN_CACHE_DIR: scratch, MESA_SHADER_CACHE_DIR: scratch };
    if (process.platform === "win32") {
      browserEnv.HOMEDRIVE = scratch.slice(0, 2);
      browserEnv.HOMEPATH = scratch.slice(2);
    }
    proc = spawn(env.PLANT_UI_CHROME, args, { cwd: scratch, windowsHide: true, env: browserEnv,
      stdio: ["ignore", "ignore", "pipe"] });
    proc.stderr.on("data", d => { stderr = (stderr + String(d)).slice(-4096); });
    ended = once(proc, "exit");
    const data = await Promise.race([
      received,
      ended.then(([code]) => { throw Error("Chrome exited " + code); }),
      new Promise((_, reject) => { timer = setTimeout(() => reject(Error("Deadline")), options.timeout + 180000); }),
    ]);
    verify(data);
  } finally {
    clearTimeout(timer);
    if (proc?.exitCode === null && proc.pid) proc.kill();
    await ended?.catch(() => {});
    if (!status.ok && stderr) console.error(stderr.slice(-1000));
    checkedDirectory(scratch);
    assert.equal(dirname(scratch), temp);
    checkTree(scratch);
    rmSync(scratch, { recursive: true, maxRetries: 20, retryDelay: 150 });
  }
}

let origin;
try {
  await benchmark();
} catch (error) {
  status.ok = false;
  status.errors.push(String(error));
  console.error(error);
  process.exitCode = 1;
} finally {
  server.closeAllConnections();
  server.close();
  save("result.json", JSON.stringify(status, null, 2));
  console.log("done", status.ok, status.errors.length, loaded.size, status.rows);
}
