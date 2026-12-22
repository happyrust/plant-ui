// node --test scripts/mesh-worker.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { readFile } from "node:fs/promises";
const code = await readFile(
  new URL("../crates/plant-ui-view3d/src/mesh_worker.js", import.meta.url),
  "utf8",
);
const { plantWorkerMain, plantCreateMeshWorker, plantMeshPolicy } = await import(
  "data:text/javascript;base64," + Buffer.from(code).toString("base64")
);

function triangle() {
  const bytes = new Uint8Array(144);
  const root = 84;
  new Uint32Array(bytes.buffer, 0, 3).set([0, 1, 2]);
  new Float32Array(bytes.buffer, 12, 9).set([0, 0, 0, 1, 0, 0, 0, 1, 0]);
  new Float32Array(bytes.buffer, 48, 9).set([0, 0, 1, 0, 0, 1, 0, 0, 1]);
  const view = new DataView(bytes.buffer);
  for (const [at, offset, count] of [
    [28, 0, 3],
    [36, 12, 3],
    [44, 48, 3],
    [52, 84, 0],
  ]) {
    view.setInt32(root + at, offset - root - at, true);
    view.setUint32(root + at + 4, count, true);
  }
  return bytes;
}
function decode(bytes) {
  let result;
  const scope = {
    postMessage(data, transfer) {
      result = structuredClone(data, { transfer });
    },
  };
  plantWorkerMain(scope);
  scope.onmessage({ data: { id: 22, buffer: bytes.buffer } });
  assert.equal(result.id, 22);
  return result.data;
}
test("规范三角网格保留索引、坐标、法线并共用一个可转移缓冲", () => {
  const bytes = triangle();
  const [i, p, n] = decode(bytes);
  assert.equal(bytes.byteLength, 0);
  assert.equal(i.buffer, p.buffer);
  assert.equal(i.buffer, n.buffer);
  assert.deepEqual([...i], [0, 1, 2]);
  assert.deepEqual([...p], [0, 0, 0, 1, 0, 0, 0, 1, 0]);
  assert.deepEqual([...n], [0, 0, 1, 0, 0, 1, 0, 0, 1]);
});
test("截断、越界、错位、非有限数、线框扩展均要求原路径验证", () => {
  for (const len of [0, 1, 59, 60, 64, 140, 143]) assert.equal(decode(triangle().slice(0, len)), null);
  for (const [at, value] of [
    [4, 4],
    [12, 0x7fc00000],
    [52, 0x7f800000],
    [84, 3],
    [112, 0],
    [116, 0xffffffff],
    [124, 7],
    [132, 4],
    [140, 2],
  ]) {
    const bytes = triangle();
    new DataView(bytes.buffer).setUint32(at, value, true);
    assert.equal(decode(bytes), null, at.toString());
  }
});
function harness(mode) {
  let current, timeout, close;
  let terminated = 0,
    revoked = 0;
  const host = {
    location: { search: "?load_timing=1" },
    Blob,
    URL: { createObjectURL: () => "blob:mock", revokeObjectURL: () => revoked++ },
    setTimeout: (fn) => {
      timeout = fn;
      return 1;
    },
    clearTimeout: () => {},
    addEventListener: (event, fn) => {
      if (event === "pagehide") close = fn;
    },
    Worker: class {
      constructor() {
        if (mode === "blocked") throw Error("policy");
        current = this;
      }
      postMessage(data) {
        if (mode === "throw") throw Error("post");
        this.last = data;
      }
      terminate() {
        terminated++;
      }
    },
  };
  return {
    host,
    pool: plantCreateMeshWorker(host),
    current: () => current,
    timeout: () => timeout(),
    close: () => close(),
    counts: () => [terminated, revoked],
  };
}
for (const mode of ["blocked", "throw", "timeout", "crash", "messageerror", "close", "wrong-format"]) {
  test("后台不可用时释放所有排队任务并停用当前实例 " + mode, async () => {
    const h = harness(mode);
    const results = [h.pool.submit(triangle()), h.pool.submit(triangle())];
    if (mode === "timeout") h.timeout();
    if (mode === "crash") h.current().onerror({});
    if (mode === "messageerror") h.current().onmessageerror();
    if (mode === "close") h.close();
    if (mode === "wrong-format") h.current().onmessage({ data: { id: 1, data: [true] } });
    assert.deepEqual(await Promise.all(results), [null, null]);
    assert.equal(h.pool.available, false);
    assert.deepEqual(h.counts(), [mode === "blocked" ? 0 : 1, 1]);
    assert.equal(await h.pool.submit(triangle()), null);
  });
}
test("晚到或重复消息不覆盖其他网格，单个不支持的归档不关闭通道", async () => {
  const h = harness("normal");
  const a = h.pool.submit(triangle()),
    b = h.pool.submit(triangle());
  const respond = (id, data) => h.current().onmessage({ data: { id, data } });
  respond(33, null);
  respond(2, null);
  respond(2, null);
  respond(1, decode(triangle()));
  assert.equal(await b, null);
  assert.equal((await a)[0][2], 2);
  assert.equal(h.pool.available, true);
  assert.equal(h.pool.stats.peak, 2);
  assert.equal(h.pool.stats.decoded, 1);
  assert.equal(h.pool.stats.fallback, 1);
  h.close();
  assert.deepEqual(h.counts(), [1, 1]);
});

test("空线框向量兼容数据起点与归档根，拒绝越界和错位偏移", () => {
  for (const [offset, valid] of [
    [-136, true],
    [-52, true],
    [-140, false],
    [-135, false],
    [-48, false],
  ]) {
    const bytes = triangle();
    new DataView(bytes.buffer).setInt32(136, offset, true);
    assert.equal(Boolean(decode(bytes)), valid, String(offset));
  }
});
test("在途任务上限以及失效后的迟到消息", async () => {
  const h = harness("normal");
  const jobs = Array.from({ length: 8 }, () => h.pool.submit(triangle()));
  const ninth = h.pool.submit(triangle());
  const worker = h.current();
  assert.equal(h.pool.stats.peak, 8);
  assert.equal(await ninth, null);
  h.timeout();
  assert.deepEqual(await Promise.all(jobs), Array(8).fill(null));
  worker.onmessage({ data: { id: 1, data: decode(triangle()) } });
  assert.equal(h.pool.stats.decoded, 0);
  assert.equal(h.pool.stats.errors, 1);
});

test("连续慢帧提高分派占比，恢复滞回且大小边界不受比例影响", () => {
  const p = plantMeshPolicy();
  const quota = () => Array.from({ length: 16 }, () => p.route(100000)).filter(Boolean).length;
  assert.equal(p.route(65535), false);
  assert.equal(p.route(524288), true);
  assert.equal(p.route(4 * 1024 * 1024), true);
  assert.equal(p.route(4 * 1024 * 1024 + 1), false);
  assert.equal(quota(), 4);
  p.frame(32);
  assert.equal(p.level, 0);
  p.frame(30);
  assert.equal(quota(), 8);
  p.frame(60);
  assert.equal(quota(), 12);
  for (let i = 0; i < 5; i++) p.frame(16);
  assert.equal(p.level, 2);
  p.frame(17);
  assert.equal(p.level, 1);
  p.reset();
  assert.equal(quota(), 4);
});
function batchPool() {
  const replies = [],
    sent = [],
    timers = new Map(),
    events = new Map(),
    frames = new Map();
  let id = 0,
    instance;
  const host = {
    location: { search: "?load_timing=1" },
    Blob,
    URL: { createObjectURL: () => "blob:example", revokeObjectURL() {} },
    performance: { now: () => 0 },
    setTimeout(fn, delay) {
      timers.set(++id, { fn, delay });
      return id;
    },
    clearTimeout(key) {
      timers.delete(key);
    },
    addEventListener(name, fn) {
      events.set(name, fn);
    },
    requestAnimationFrame(fn) {
      frames.set(++id, fn);
      return id;
    },
    cancelAnimationFrame(k) {
      frames.delete(k);
    },
    Worker: class {
      constructor() {
        instance = this;
      }
      postMessage(data, transfer) {
        sent.push(structuredClone(data, { transfer }));
      }
      terminate() {}
    },
  };
  const worker = {
    postMessage(data, transfer) {
      replies.push(structuredClone(data, { transfer }));
    },
  };
  plantWorkerMain(worker);
  return {
    pool: plantCreateMeshWorker(host, true),
    sent,
    timers,
    events,
    frames,
    deliver(index, change = () => {}) {
      worker.onmessage({ data: sent[index] });
      const data = replies.shift();
      change(data);
      instance.onmessage({ data });
    },
    trigger(delay) {
      const [k, t] = [...timers].find(([, t]) => t.delay === delay);
      timers.delete(k);
      t.fn();
    },
  };
}
function bigTriangle(marker, n = 2600) {
  const root = 12 + n * 24,
    bytes = new Uint8Array(root + 60),
    v = new DataView(bytes.buffer);
  v.setUint32(4, 1, true);
  v.setUint32(8, 2, true);
  v.setFloat32(12, marker, true);
  for (const [at, offset, count] of [
    [28, 0, 3],
    [36, 12, n],
    [44, 12 + 12 * n, n],
    [52, root, 0],
  ]) {
    v.setInt32(root + at, offset - root - at, true);
    v.setUint32(root + at + 4, count, true);
  }
  return bytes;
}
test("合包与大文件乱序返回时按标识交付，单件损坏不影响同包其他网格", async () => {
  const h = batchPool();
  const medium = [1, 2, 3, 4].map((i) => bigTriangle(i, 3000));
  new DataView(medium[2].buffer).setUint32(0, 7000, true);
  const jobs = medium.map((b) => h.pool.submit(b));
  const large = h.pool.submit(bigTriangle(5, 24000));
  assert.equal(h.sent.length, 2);
  assert.equal(h.sent[0].items.length, 4);
  h.deliver(1);
  assert.equal((await large)[1][0], 5);
  h.deliver(0);
  assert.deepEqual(
    (await Promise.all(jobs)).map((v) => v?.[1][0] ?? null),
    [1, 2, null, 4],
  );
  assert.equal(h.pool.stats.decoded, 4);
  assert.equal(h.pool.stats.fallback, 1);
  assert.equal(h.timers.size, 0);
  h.pool.stop();
});
test("合包受字节预算和尾包等待限制，页面退出清空所有未完成的任务", async () => {
  const h = batchPool();
  h.pool.accepts(400000);
  const jobs = [1, 2, 3].map((n) => h.pool.submit(bigTriangle(n, 18000)));
  assert.equal(h.sent.length, 1);
  assert.equal(h.sent[0].items.length, 2);
  h.trigger(1);
  assert.equal(h.sent.length, 2);
  assert.equal(h.sent[1].items.length, 1);
  assert.ok(h.pool.stats.maxBatchBytes <= 1048576);
  h.events.get("pagehide")();
  assert.deepEqual(await Promise.all(jobs), [null, null, null]);
  assert.equal(h.timers.size, 0);
  assert.equal(h.frames.size, 0);
});
test("错误的批次身份和超时均能解除等待，避免返回错误网格", async () => {
  for (const mode of ["identity", "timeout"]) {
    const h = batchPool();
    const jobs = [1, 2, 3, 4].map((i) => h.pool.submit(bigTriangle(i, 3000)));
    if (mode === "timeout") h.trigger(3000);
    else h.deliver(0, (data) => data.items.reverse());
    assert.deepEqual(await Promise.all(jobs), [null, null, null, null]);
    assert.equal(h.pool.available, false);
  }
});

test("自适应采样仅在读网格期间启动，并随连续帧调整分派比例", () => {
  const h = batchPool();
  const amount = () => Array.from({ length: 16 }, () => h.pool.accepts(121164)).filter(Boolean).length;
  const fire = (ms) => {
    const [id, cb] = [...h.frames][0];
    h.frames.delete(id);
    cb(ms);
    assert.equal(h.frames.size, 1);
  };
  assert.equal(h.frames.size, 0);
  assert.equal(h.pool.accepts(1024), false);
  assert.equal(h.frames.size, 0);
  assert.equal(amount(), 4);
  fire(0);
  fire(31);
  fire(65);
  assert.equal(amount(), 8);
  fire(128);
  assert.equal(amount(), 12);
  for (let i = 1; i <= 12; i++) fire(128 + 16 * i);
  assert.equal(amount(), 4);
  assert.equal(h.pool.stats.pressurePeak, 2);
  h.pool.stop();
  assert.equal(h.frames.size, 0);
});
test("单件尾包在合包等待结束后也会返回精确几何", async () => {
  const h = batchPool();
  const item = bigTriangle(13.5, 3000);
  const promise = h.pool.submit(item);
  assert.equal(h.sent.length, 0);
  h.trigger(1);
  assert.equal(h.sent.length, 1);
  assert.equal(h.sent[0].items.length, 1);
  h.deliver(0);
  const [indices, vertices] = await promise;
  assert.deepEqual([...indices], [0, 1, 2]);
  assert.equal(vertices[0], 13.5);
  assert.equal(h.timers.size, 0);
  h.pool.stop();
});
