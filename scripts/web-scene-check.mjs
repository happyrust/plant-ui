// node scripts/web-scene-check.mjs [--by-type | --silver-recovery | --design-reference | --design-parity | --design-colours | --palette-editor | --engineering | --motion-quality | --dtx | --dtx-compact | --draws | --blocks | --pipeline | --worker | --adaptive | --upload | --camera]，依赖 Chrome、playwright-core 和双后端发布包。
// 只启动回环服务器，使用本地模拟数据。要求测试机能够提供 WebGPU 和 WebGL 2.0。
import { strict as assert } from "node:assert";
import { createServer } from "node:http";
import { createReadStream, readFileSync, statSync } from "node:fs";
import { extname, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { cuboid } from "./measurement-fixture.mjs";

const root = fileURLToPath(new URL("../web/public/", import.meta.url));
const pkg = resolve(process.env.PLANT_UI_PKG || root + "pkg");
// 仅使用合成的工作台、SITE 和网格。
const transform = (translation, scale = [1, 1, 1]) => ({
  translation,
  scale,
  rotation: [0, 0, 0, 1],
});
const tube = {
  refno: "7_4",
  owner: "7_3",
  old_refno: null,
  world_aabb: { mins: [-1.25, 0, 1], maxs: [120.75, 1, 3] },
  world_trans: transform([-1.25, 0, 1], [1, 1, 2]),
  insts: [{ geo_hash: "tube01", is_tubi: true, is_invalid_tubi: false }],
  generic: "TUBI",
  has_neg: false,
  pts: null,
  date: null,
  tube: { ordinal: 7, from: "7_1", to: "7_2" },
};
const records = {
  health: {
    version: "test",
    build_id: "test",
    project: "DEMO",
    namespace: "plant",
    mdb: "/ALL",
    started_at: new Date().toISOString(),
    status: "ok",
    data_face: "read-through",
  },
  roots: {
    source: "direct",
    nodes: [
      {
        refno: "77_101",
        owner: "77_100",
        name: "/TEST-SCENE",
        noun: "SITE",
        children_count: 1,
        dbnum: 7,
        order: 1,
        op: 1,
        mod_cnt: null,
        children_updated: null,
        status_code: null,
      },
    ],
  },
  dbs: {
    dbnums: [
      {
        dbnum: 7,
        db_type: "DESI",
        file_name: "mock",
        initialized: true,
        ref0s: [7],
        not_in_project: false,
      },
    ],
  },
  legacy: [tube, tube],
};
const original = readFileSync(
  new URL("../crates/plant-ui-app/src/fixtures/scene-tubes.psc1", import.meta.url),
);
// 第一叶采用后端 golden fixture。第二叶复用其两条重合管段，快照序号改为 2 和 3。
const part0 = original.subarray(16, original.length - 4);
const part1 = Buffer.from(part0);
if (part1[4] !== 7 || part1[9] !== 3) throw Error("unexpected fixture layout");
part1.writeBigUInt64LE(2n, 10);
let second = -1;
for (let i = 18; i < part1.length - 16; i++) {
  if (
    part1[i] === 7 &&
    part1.readUInt32LE(i + 1) === 2 &&
    part1[i + 5] === 3 &&
    part1.readBigUInt64LE(i + 6) === 1n &&
    part1[i + 14] === 8
  ) {
    second = i;
    break;
  }
}
if (second === -1) throw Error("missing second ordinal");
part1.writeBigUInt64LE(3n, second + 6);
const frame1 = Buffer.from(original.subarray(0, 16));
frame1.writeUInt32LE(1, 8);
const secondPacket = Buffer.concat([frame1, part1, Buffer.from("PSCE")]);
let loadedBeforeLast = false;
// 6 个细分面构成一个立方体。96 份独立网格覆盖 Worker 并发、主线程分片与受限环境回退。
if (process.argv.includes("--mixed-mesh") && process.argv.includes("--large-mesh")) {
  throw new Error("混合样例和大文件样例应分开采样");
}
if (process.argv.includes("--mixed-mesh") && !process.argv.includes("--adaptive")) {
  throw new Error("混合样例需要 --adaptive");
}
// 工程件故意置于末尾。请求日志验证它们能前移，最后的回执仍须覆盖全部网格。
const parity = process.argv.includes("--design-parity");
const checkReference = process.argv.includes("--design-reference");
let colourScenario = "", colourBatches = [];
const legacyDesign = process.argv.includes("--design-colours");
const designColours = parity || legacyDesign;
const byType = process.argv.includes("--by-type");
const silverRecovery = process.argv.includes("--silver-recovery");
const paletteEditor = process.argv.includes("--palette-editor");
const colourModes = [byType, silverRecovery, legacyDesign, parity, checkReference, paletteEditor, process.argv.includes("--engineering")];
if (colourModes.filter(Boolean).length > 1) throw new Error("请单独运行各配色用例");
const engineering = colourModes.some(Boolean)
  ? await import("./web-engineering-colour-check.mjs") : null;
const checkQuality = process.argv.includes("--motion-quality");
const checkSparse = process.argv.includes("--dtx-compact");
const checkDtx = process.argv.includes("--dtx") || checkSparse || checkQuality;
if (
  checkDtx &&
  [
    "--camera",
    "--worker",
    "--upload",
    "--blocks",
    "--pipeline",
    "--adaptive",
    "--draws",
    "--draws-only",
  ].some((k) => process.argv.includes(k))
)
  throw new Error("请单独运行 --dtx");
const checkCamera = process.argv.includes("--camera");
const movingCamera = process.argv.includes("--camera-motion");
const cameraUpload = !process.argv.includes("--camera-no-upload");
if (!cameraUpload && !checkCamera) throw new Error("--camera-no-upload 需要与 --camera 一起使用");
if (movingCamera && !checkCamera) throw new Error("--camera-motion 需要与 --camera 一起使用");
if (
  checkCamera &&
  ["--pipeline", "--adaptive", "--upload", "--blocks", "--draws", "--draws-only", "--worker"].some((x) =>
    process.argv.includes(x),
  )
)
  throw new Error("请单独运行相机调度用例");
const cameraCount = movingCamera ? 4096 : 1536;
const majorCount = 64;
const requests = [];
function cameraRows() {
  return Array.from({ length: cameraCount }, (_, i) => {
    const major = i >= cameraCount - majorCount;
    const x = ((i % 48) - 24) * 350,
      y = (Math.floor(i / 48) - 16) * 350;
    const half = major ? 95 : 12;
    const kind = major ? ["EQUI", "PIPE", "SCTN", "WALL"][i % 4] : "BOX";
    return {
      ...tube,
      refno: "7_" + (2000 + i),
      owner: "7_11",
      generic: kind,
      tube: null,
      world_aabb: { mins: [x - half, y - half, -half], maxs: [x + half, y + half, half] },
      world_trans: transform([x, y, 0], [half / 95, half / 95, half / 95]),
      insts: [{ geo_hash: (major ? "key" : "part") + i, is_tubi: false, is_invalid_tubi: false }],
    };
  });
}
// 三条上传路径使用相同的回包、解码方式和 Bevy 通用软限制。
const checkUpload = process.argv.includes("--upload");
const uploadModes = ["copy", "share", "budget"];
const isUploadTest = () => checkUpload && uploadModes.includes(scenario);
const checkAdaptive = process.argv.includes("--adaptive");
const mixed = process.argv.includes("--mixed-mesh");
const checkWorker = checkCamera || checkUpload || checkAdaptive || process.argv.includes("--worker");
const workerModes = ["main-thread", "worker", "blocked-worker", "no-worker", "small-mesh"];
const isWorkerTest = () =>
  checkCamera ||
  isUploadTest() ||
  workerModes.includes(scenario) ||
  scenario === "auto" ||
  scenario === "auto-blocked";
const workerSize = process.argv.includes("--large-mesh") ? 48 : 20;
const workerCount = workerSize === 48 ? 32 : 96;
function tessellatedCube(n) {
  const count = 6 * (n + 1) * (n + 1);
  const indexCount = 36 * n * n;
  const root = count * 24 + indexCount * 4;
  const bytes = Buffer.alloc(root + 60);
  let v = 0,
    i = 0;
  for (let axis = 0; axis < 3; axis++)
    for (const sign of [-1, 1]) {
      const start = v;
      for (let y = 0; y <= n; y++)
        for (let x = 0; x <= n; x++) {
          const position = [0, 0, 0],
            normal = [0, 0, 0];
          normal[axis] = sign;
          position[axis] = sign * 95;
          position[(axis + 1) % 3] = sign * 95 * ((2 * x) / n - 1);
          position[(axis + 2) % 3] = 95 * ((2 * y) / n - 1);
          for (let k = 0; k < 3; k++) {
            const offset = indexCount * 4 + v * 12 + k * 4;
            bytes.writeFloatLE(position[k], offset);
            bytes.writeFloatLE(normal[k], offset + count * 12);
          }
          v++;
          if (x < n && y < n) {
            const base = start + y * (n + 1) + x;
            for (const j of [0, 1, n + 2, 0, n + 2, n + 1]) bytes.writeUInt32LE(base + j, i++ * 4);
          }
        }
    }
  assert.equal(v, count);
  assert.equal(i, indexCount);
  for (const [at, offset, len] of [
    [28, 0, indexCount],
    [36, indexCount * 4, count],
    [44, indexCount * 4 + count * 12, count],
    [52, 0, 0],
  ]) {
    bytes.writeInt32LE(offset - root - at, root + at);
    bytes.writeUInt32LE(len, root + at + 4);
  }
  return bytes;
}
let largeMesh;
const tinyMesh = cuboid(1);
const testMesh = cuboid(95);
// 8192 件可由同一网格实例化。四分之一为必须保留的微小管段。
const rowCount = checkQuality ? 8192 : 256;
const shapes = (repeated) =>
  Array.from({ length: rowCount }, (_, i) => {
    if (checkQuality) {
      const x = ((i % 128) - 64) * 500;
      const y = (Math.floor(i / 128) - 32) * 500;
      const size = i % 4 === 1 ? 2 : 0.001;
      const h = size * 95;
      return {
        ...tube, refno: "7_" + (i + 5100), owner: "7_11", tube: null,
        generic: i % 4 === 0 ? "PIPE" : "BOX",
        world_trans: transform([x, y, 0], [size, size, size]),
        world_aabb: { mins: [x - h, y - h, -h], maxs: [x + h, y + h, h] },
        insts: [{ geo_hash: "geoShared", is_tubi: false, is_invalid_tubi: false }],
      };
    }
    const x = 200 + (i % 16) * 500,
      y = 200 + Math.floor(i / 16) * 500;
    return {
      ...tube,
      refno: "7_" + (100 + i),
      owner: "7_11",
      generic: checkDtx ? ["PIPE", "EQUI", "SCTN", "BOX"][i % 4] : "BOX",
      tube: null,
      world_aabb: { mins: [x - 95, y - 95, -95], maxs: [x + 95, y + 95, 95] },
      world_trans: transform([x, y, 0]),
      insts: [{ geo_hash: repeated ? "geoShared" : "geo" + i, is_tubi: false, is_invalid_tubi: false }],
    };
  });
let largeMixed;
function sampleMesh(key, normal) {
  if (!checkAdaptive || !mixed) return normal;
  const i = Number(key.replace(/^geo/, "")) % 8;
  if (i < 2) return testMesh;
  if (i === 7) return (largeMixed ??= tessellatedCube(48));
  return normal;
}
function meshPacket(keys, normal) {
  const header = Buffer.alloc(8);
  header.write("PMB1");
  header.writeUInt32LE(keys.length, 4);
  const result = [header];
  for (const key of keys) {
    const data = sampleMesh(key, normal);
    const f = Buffer.alloc(8);
    f[1] = key.length;
    f.writeUInt32LE(data.length, 4);
    const name = Buffer.alloc(Math.ceil(key.length / 8) * 8);
    name.write(key);
    result.push(f, name, data, Buffer.alloc((8 - (data.length % 8)) % 8));
  }
  const end = Buffer.from(header);
  end[3] = 69;
  return Buffer.concat([...result, end]);
}
// 四类空间块分别放置正常、微小、混合尺寸构件和不能省略的管段。
const blockCount = 2048;
function blockRows() {
  return Array.from({ length: blockCount }, (_, i) => {
    const group = Math.floor(i / 64),
      local = i % 64;
    const x = 500 + (group % 8) * 10000 + (local % 8) * 1000;
    const y = 500 + Math.floor(group / 8) * 10000 + Math.floor(local / 8) * 1000;
    const small = group % 4 === 1 || (group % 4 === 2 && local % 2 === 0);
    const scale = small ? 0.001 : 3;
    const h = scale * 95;
    return {
      ...tube,
      refno: "7_" + (1000 + i),
      owner: "7_11",
      generic: group % 4 === 3 ? "PIPE" : "BOX",
      tube: null,
      world_aabb: { mins: [x - h, y - h, -h], maxs: [x + h, y + h, h] },
      world_trans: transform([x, y, 0], [scale, scale, scale]),
      insts: [{ geo_hash: "geoShared", is_tubi: false, is_invalid_tubi: false }],
    };
  });
}
// 同一份 PSC1 叶含两个共用字典的重合实例，后续行复用第二条记录的字典索引。
const pipelineTest = process.argv.includes("--pipeline");
const pipelineModes = ["serial", "parallel", "sliced", "timer", "preview-priority", "damaged"];
const isPipeline = () => pipelineModes.includes(scenario);
const leaves = 33;
const rowsPerLeaf = 64;
const rowTotal = leaves * rowsPerLeaf;

function pipelineFixture() {
  const parts = [];
  const nodes = [];
  function build(start, end) {
    const index = nodes.length;
    const n = (end - start) * rowsPerLeaf;
    const node = {
      bounds: [-1.25, 0, 1, 120.75, 1, 3],
      records: n,
      instances: n,
      estimated_bytes: tinyMesh.length * (end - start),
    };
    nodes.push(node);
    if (end - start === 1) node.tile = start;
    else {
      const mid = (start + end) >> 1;
      node.children = [build(start, mid), build(mid, end)];
    }
    return index;
  }
  build(0, leaves);
  for (let tile = 0; tile < leaves; tile++) {
    const count = Buffer.alloc(4);
    count.writeUInt32LE(rowsPerLeaf);
    const chunks = [count];
    for (let slot = 0; slot < rowsPerLeaf; slot++) {
      const row = Buffer.from(slot === 0 ? part0.subarray(4, second) : part0.subarray(second));
      assert.equal(row[0], 7);
      assert.equal(row[5], 3);
      // 故意使记录的最终次序和网络顺序相反。
      row.writeBigUInt64LE(BigInt(rowTotal - 1 - tile * rowsPerLeaf - slot), 6);
      chunks.push(row);
    }
    parts.push(Buffer.concat(chunks));
  }
  return { nodes, parts };
}
let generated;
let transport;
function streamPacket(tiles) {
  const h = Buffer.alloc(8);
  h.write("PSC1");
  h.writeUInt32LE(tiles.length, 4);
  const buffers = [h];
  for (const id of tiles) {
    const header = Buffer.alloc(8);
    header.writeUInt32LE(id, 0);
    header.writeUInt32LE(generated.parts[id].length, 4);
    buffers.push(header, generated.parts[id]);
  }
  buffers.push(Buffer.from("PSCE"));
  return Buffer.concat(buffers);
}

const checkBlocks = process.argv.includes("--blocks");
const isBlockTest = () => scenario === "blocks" || scenario === "scalar";
const checkDraws = process.argv.includes("--draws");
const drawResults = [];
const isDrawTest = () => !!engineering || isBlockTest() || ["unique", "merged", "repeat", "dtx"].includes(scenario);
let seen = [],
  scenario = "normal";
const server = createServer(async (request, response) => {
  const path = new URL(request.url, "http://localhost").pathname;
  const origin = "http://127.0.0.1:" + server.address().port;
  const json = (value) => {
    response.writeHead(200, { "Content-Type": "application/json" });
    response.end(JSON.stringify(value));
  };
  const input = [];
  for await (const part of request) input.push(part);
  const payload = Buffer.concat(input).toString();
  let body;
  try {
    body = JSON.parse(payload);
  } catch {}
  if (path.startsWith("/api/") || path.endsWith(".mesh")) seen.push(path);
  const binary = (bytes) => {
    response.writeHead(200, { "Content-Type": "application/octet-stream", "Cache-Control": "no-store" });
    response.end(bytes);
  };
  if (path === "/config.json") {
    const config = JSON.parse(readFileSync(root + "config.example.json", "utf8"));
    if (silverRecovery) config.look = { mode: "pbr", colour_scheme: "by_type" };
    else if (engineering && !byType) config.look = { colour_scheme: "engineering" };
    const { project, mdb, namespace } = records.health;
    return json({
      ...config,
      db: { ...config.db, username: "", password: "", database: project, mdb, namespace },
      model_api_url: origin,
      data_api_url: origin,
      asset_root: "assets",
      read_face: "service",
    });
  }
  if (path === "/api/v1/health")
    return json({
      ...records.health,
      capabilities: {
        scene_manifest_version: isDrawTest() || isWorkerTest() ? undefined : 1,
        mesh_batch_max_keys: 128,
        mesh_batch_max_bytes: 33554432,
        mesh_batch_lod_version: 1,
        model_lines: false,
        colour_facts_max_keys: designColours ? (colourScenario === "mixed" ? 1 : 512) : undefined,
        colour_facts_version: designColours ? 2 : undefined,
      },
    });
  if (path === "/api/v1/tree/roots") {
    const filter = new URL(request.url, "http://localhost").searchParams.get("nouns");
    return json({
      ...records.roots,
      nodes: filter && !filter.includes("SITE") ? [] : records.roots.nodes,
    });
  }
  if (path === "/api/v1/dbnums") return json(records.dbs);
  if (path === "/api/v1/queue") return json({ paused: false, rows: [] });
  if (path === "/api/v1/tasks") return json({ tasks: [], has_more: false });
  if (path.endsWith("/model/roots")) {
    response.writeHead(503, { "Content-Type": "application/json" });
    return response.end(JSON.stringify({ code: "unavailable", message: "test" }));
  }
  if (path === "/api/v1/scene/manifest" && isPipeline()) {
    return json({
      version: 1,
      generation_root: body.generation_root,
      snapshot: "order-test",
      lod_version: 1,
      origin: { source: "model-database", dbnum: 7 },
      nodes: generated.nodes,
      assets: { tube01: [tinyMesh.length, false] },
    });
  }
  if (path === "/api/v1/scene/instances/batch" && isPipeline()) {
    const counts = transport;
    const ids = body.tiles;
    if (
      body.snapshot !== "order-test" ||
      !Array.isArray(ids) ||
      ids.length === 0 ||
      ids.length > 8 ||
      ids.some((id) => !Number.isInteger(id) || id < 0 || id >= leaves)
    ) {
      response.writeHead(400);
      response.end();
      return;
    }
    const bad = scenario === "damaged" && ids[0] === 9;
    counts.requested.push(...ids);
    counts.active++;
    counts.peak = Math.max(counts.peak, counts.active);
    const packet = streamPacket(ids);
    // 首包延迟高于第二和第三包，要求乱序返回时仍按空间优先级解码。
    // 预览路径给首叶取景留出时间，让最后一个窗口能看到已发布的相机。
    const delay =
      scenario === "preview-priority" && ids[0] === 1
        ? 420
        : ids[0] === 0
          ? 160
          : ids[0] === 1
            ? 95
            : 60;
    await new Promise((resolve) => setTimeout(resolve, delay));
    counts.arrived.push(ids[0]);
    counts.active--;
    if (!response.destroyed) return binary(bad ? packet.subarray(0, packet.length - 1) : packet);
    return;
  }
  if (path === "/api/v1/scene/manifest") {
    return json({
      version: 1,
      generation_root: body.generation_root,
      snapshot: "one",
      lod_version: 1,
      origin: { source: "model-database", dbnum: records.roots.nodes[0].dbnum },
      nodes: [
        {
          children: [1, 2],
          bounds: [-1.25, 0, 1, 120.75, 1, 3],
          records: 4,
          instances: 4,
          estimated_bytes: tinyMesh.length * 2,
        },
        ...[0, 1].map((tile) => ({
          tile,
          bounds: [-1.25, 0, 1, 120.75, 1, 3],
          records: 2,
          instances: 2,
          estimated_bytes: tinyMesh.length,
        })),
      ],
      assets: { tube01: [tinyMesh.length, false] },
    });
  }
  if (path === "/api/v1/scene/instances/batch") {
    if (body.tiles[0] === 0) return binary(original);
    await new Promise((resolve) => setTimeout(resolve, 750));
    const fixture = secondPacket;
    loadedBeforeLast = seen.some((p) => p.endsWith("tube01.mesh") || p.endsWith("/meshes/batch"));
    if (scenario === "fallback") return binary(fixture.subarray(0, fixture.length - 1));
    return binary(fixture);
  }
  if (path === "/api/v1/tree/children") return json({ source: records.roots.source, nodes: [] });
  if (designColours && path === "/api/v1/model/colour-facts") {
    if (!parity) return json(engineering.designFacts(body));
    colourBatches.push(body);
    return json(engineering.parityFacts(body, colourScenario, colourBatches.length));
  }
  if (path === "/api/v1/model/records") {
    const items = parity ? engineering.parityRows(tube) : designColours ? engineering.designRows(tube) : engineering ? engineering.engineeringRows(tube) : checkCamera
      ? cameraRows()
      : isWorkerTest()
        ? shapes(false).slice(0, workerCount)
        : isBlockTest()
          ? blockRows()
          : isDrawTest()
            ? shapes(scenario === "repeat")
            : records.legacy;
    return json({
      source: "model-database",
      dbnum: designColours ? 7 : records.roots.nodes[0].dbnum,
      model_sessions: designColours && colourScenario !== "unknown" ? {7: 40} : undefined,
      items,
      generation_root: body.generation_root,
      total: items.length,
      next_cursor: null,
      truncated: false,
      complete: true,
    });
  }
  const data = checkCamera
    ? testMesh
    : isWorkerTest()
      ? scenario === "small-mesh"
        ? testMesh
        : (largeMesh ??= tessellatedCube(workerSize))
      : isDrawTest()
        ? testMesh
        : tinyMesh;
  if (checkCamera && (path.endsWith(".mesh") || path === "/api/v1/meshes/batch")) {
    const keys = path.endsWith(".mesh") ? [path.split("/").at(-1).slice(0, -5)] : body.keys;
    requests.push(...keys);
    await new Promise((resolve) => setTimeout(resolve, 24));
  }
  if (path.endsWith(".mesh")) return binary(sampleMesh(path.split("/").at(-1).slice(0, -5), data));
  if (path === "/api/v1/meshes/batch") return binary(meshPacket(body.keys, data));
  if (path.startsWith("/assets/") && !path.includes("..")) {
    const f = resolve(root, "." + path);
    if (f.startsWith(root) && statSync(f, { throwIfNoEntry: false })?.isFile())
      return binary(readFileSync(f));
  }
  const file = path === "/" ? root + "index.html" : resolve(pkg, path.slice(5));
  if (
    (path !== "/" && (!path.startsWith("/pkg/") || !file.startsWith(pkg + sep))) ||
    !statSync(file, { throwIfNoEntry: false })?.isFile()
  ) {
    response.writeHead(404).end();
    return;
  }
  const mime = {
    ".wasm": "application/wasm",
    ".js": "text/javascript",
    ".html": "text/html; charset=utf-8",
  };
  response.writeHead(200, { "Content-Type": mime[extname(file)] || "application/octet-stream" });
  createReadStream(file).pipe(response);
});

// 仅测试页注入设备限制或故障。记录真实绑定和队列写入，避免开关生效但仍在用纹理。
function observeDtx(scenario) {
  const stats = (window.dtxProbe = { buffers: 0, groups: 0, maskWrites: 0, invalid: 0, failures: 0 });
  stats.indexWrites = 0;
  stats.indexBytes = 0;
  stats.compactDraws = 0;
  if (!globalThis.GPUDevice) return;
  if (scenario === "limited") {
    Object.defineProperty(GPUSupportedLimits.prototype, "maxStorageBuffersInVertexStage", {
      configurable: true,
      get: () => 5,
    });
  }
  const layouts = new WeakSet();
  const masks = new WeakSet();
  const device = GPUDevice.prototype;
  const layout = device.createBindGroupLayout;
  device.createBindGroupLayout = function (desc) {
    const value = layout.call(this, desc);
    if (desc.label === "DtxBufferMaterial") {
      layouts.add(value);
      for (const slot of [3, 4, 5]) {
        const e = desc.entries.find((entry) => entry.binding === slot);
        if (e?.buffer?.type !== "read-only-storage" || e.visibility !== GPUShaderStage.VERTEX)
          stats.invalid++;
      }
    }
    return value;
  };
  const create = device.createBuffer;
  device.createBuffer = function (desc) {
    if (desc.label === "DTX page data") {
      stats.buffers++;
      if (scenario === "failed" && stats.buffers === 1) {
        // 去掉 COPY_DST，让本次 writeBuffer 触发真实的 GPUValidationError。
        stats.failures++;
        return create.call(this, { ...desc, usage: GPUBufferUsage.STORAGE });
      }
    }
    return create.call(this, desc);
  };
  const bind = device.createBindGroup;
  device.createBindGroup = function (desc) {
    const group = bind.call(this, desc);
    if (layouts.has(desc.layout)) {
      stats.groups++;
      for (const slot of [3, 4, 5]) {
        const buffer = desc.entries.find((entry) => entry.binding === slot)?.resource.buffer;
        if (buffer?.label !== "DTX page data") stats.invalid++;
        else if (slot === 5) masks.add(buffer);
      }
    }
    return group;
  };
  const bound = new WeakMap();
  const pass = GPURenderPassEncoder.prototype;
  const setIndex = pass.setIndexBuffer;
  pass.setIndexBuffer = function (buffer, ...args) {
    bound.set(this, buffer?.label === "DTX visible indices");
    return setIndex.call(this, buffer, ...args);
  };
  const indexed = pass.drawIndexed;
  pass.drawIndexed = function (...args) {
    if (bound.get(this)) {
      stats.compactDraws++;
      if (args[0] % 3 || args[0] === 0) stats.invalid++;
    }
    return indexed.apply(this, args);
  };
  const write = GPUQueue.prototype.writeBuffer;
  GPUQueue.prototype.writeBuffer = function (...args) {
    if (args[0]?.label === "DTX visible indices") {
      const unit = args[2].BYTES_PER_ELEMENT ?? 1;
      const bytes = args[4] === undefined
        ? args[2].byteLength - (args[3] ?? 0) * unit
        : args[4] * unit;
      stats.indexWrites++;
      stats.indexBytes += bytes;
      if (args[1] % 4 || bytes % 4 || args[1] + bytes > args[0].size ||
          args[0].size > 4 * 1024 * 1024) stats.invalid++;
    }
    if (masks.has(args[0])) {
      stats.maskWrites++;
      if (args[0].size % 4 !== 0 || args[0].size > 2048) stats.invalid++;
    }
    return write.apply(this, args);
  };
}

async function verifyMotion(page, quality, dtx, mode, backend) {
  const waitFor = async (predicate, message) => {
    const deadline = Date.now() + 8000;
    while (!predicate() && Date.now() < deadline) await page.waitForTimeout(40);
    assert.ok(predicate(), message);
  };
  const rounds = [];
  for (const button of ["right", "middle"]) {
    const begin = quality.length;
    await page.mouse.move(696, 412);
    await page.mouse.down({ button });
    try {
      for (let i = 0; i < 170; i++) {
        await page.mouse.move(696 + 32 * Math.sin(i / 6), 412 + 14 * Math.cos(i / 5));
        await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => done())));
        if (quality.slice(begin).some((q) => q.event === "window")) break;
      }
    } finally {
      await page.mouse.up({ button });
    }
    const slice = () => quality.slice(begin);
    await waitFor(() => slice().some((q) => q.event === "restored"), "停手后没有恢复回执");
    const movement = slice().find((q) => q.event === "window");
    assert.ok(movement, "没有活动三维帧窗口");
    assert.equal(movement.level, 1);
    assert.ok(movement.hidden > 0 && movement.hidden <= rowCount / 2, "工程件或大构件被误裁");
    assert.equal(movement.hidden_triangles, movement.hidden * 12);
    assert.ok(movement.frames >= 6);
    const after = slice().findLast((q) => q.event === "restored");
    assert.equal(after.level, 0);
    assert.equal(after.objects, rowCount);
    assert.equal(after.triangles, rowCount * 12);
    rounds.push({ button, hidden: movement.hidden, ms: after.ms });
  }
  const start = quality.length;
  await page.mouse.move(695, 420);
  for (const delta of [-60, -60, 60, 60]) {
    await page.mouse.wheel(0, delta);
    await page.waitForTimeout(55);
  }
  await page.mouse.move(540, 135);
  await waitFor(() => quality.slice(start).some((q) => q.event === "restored"), "滚轮后没有恢复");
  const restored = quality.slice(start).findLast((q) => q.event === "restored");
  assert.equal(restored.objects, rowCount);
  assert.equal(restored.triangles, rowCount * 12);
  assert.equal(dtx.filter((v) => v.event === "reset").length, 0);
  if (mode === "dtx") {
    assert.ok(dtx.some((v) => v.event === "draw" && v.replaced < rowCount && v.replaced > 0));
    // 悬停时该构件使用原件绘制，移出后再核对所有行恢复。
    await waitFor(() => dtx.findLast((v) => v.event === "draw")?.replaced === rowCount,
      "移出鼠标后代理没有恢复全部行");
    assert.equal(dtx.findLast((v) => v.event === "draw").visible_triangles, rowCount * 12);
  }
  return { rounds, backend, restored: true };
}

async function checkScene(browser, mode, backend, storage = "default") {
  scenario = mode;
  requests.length = 0;
  transport = { active: 0, peak: 0, requested: [], arrived: [] };
  if (isPipeline()) generated ??= pipelineFixture();
  const streams = [];
  const dtx = [];
  const quality = [];
  loadedBeforeLast = false;
  seen = [];
  const page = await browser.newPage({ viewport: { width: 1300, height: 810 } });
  if (checkDtx) await page.addInitScript(observeDtx, storage);
  await page.route("**/*", (route) => {
    const u = new URL(route.request().url());
    if (u.origin === "http://127.0.0.1:" + server.address().port) return route.continue();
    return route.abort();
  });
  const failures = [],
    reports = [],
    warnings = [],
    snapshots = [],
    culling = [];
  page.on("pageerror", (e) => failures.push(e.message.slice(0, 170)));
  page.on("console", (m) => {
    const s = m.text();
    if (
      process.env.PLANT_SCENE_DEBUG &&
      (s.includes("[scene]") || s.includes("plant-stream") || s.includes("plant-load"))
    )
      console.error(s.slice(0, 500));
    if (s.startsWith("[plant-quality]")) {
      quality.push(JSON.parse(s.slice(s.indexOf("{"))));
      if (process.env.PLANT_SCENE_DEBUG) console.error(s);
    }
    if (s.startsWith("[plant-batch]")) {
      dtx.push(JSON.parse(s.slice(s.indexOf("{"))));
      if (process.env.PLANT_SCENE_DEBUG) console.error(s);
    }
    if (s.startsWith("[plant-cull]")) culling.push(JSON.parse(s.slice(s.indexOf("{"))));
    if (s.startsWith("[plant-stream]")) streams.push(JSON.parse(s.slice(s.indexOf("{"))));
    if (s.startsWith("[plant-frame]")) snapshots.push(JSON.parse(s.slice(s.indexOf("{"))));
    if (/panic|GL_INVALID|validation error|shader compilation error|wgpu error/i.test(s))
      failures.push(s.slice(0, 190));
    if (s.includes("[plant-load]")) {
      try {
        reports.push(JSON.parse(s.slice(s.indexOf("{"))));
      } catch {}
    }
    if (s.includes("[scene]")) warnings.push(s.slice(0, 122));
  });
  await page.addInitScript(() => {
    document.addEventListener(
      "workbench-update",
      (evt) => {
        const p = JSON.parse(evt.detail);
        window.snap = { ...p.data, version: p.version };
      },
      true,
    );
    const old = HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext = function (type, ...args) {
      const ctx = old.call(this, type, ...args);
      if (ctx && this.id === "rs-plant") window.backend = type;
      return ctx;
    };
  });
  try {
    if (isPipeline() || isWorkerTest()) {
      // 不依赖真实项目。每轮在页面内记录显示请求到装载落定期间的主线程任务间隔。
      await page.addInitScript(() => {
        let active = false;
        let last = 0;
        const ms = [];
        const pulse = () => {
          if (!active) return;
          const now = performance.now();
          ms.push(now - last);
          last = now;
        };
        let timer;
        window.startScenePulse = () => {
          active = true;
          last = performance.now();
          timer = setInterval(pulse, 8);
        };
        window.stopScenePulse = () => {
          clearInterval(timer);
          pulse();
          active = false;
          ms.sort((a, b) => a - b);
          return {
            ticks: ms.length,
            taskGapP95Ms: ms[Math.ceil(ms.length * 0.95) - 1],
            taskGapMaxMs: ms.at(-1),
          };
        };
      });
    }
    if (mode === "timer")
      await page.addInitScript(() =>
        Object.defineProperty(window, "scheduler", { value: undefined, configurable: true }),
      );
    if (isWorkerTest()) {
      await page.addInitScript((mode) => {
        window.createdDecoders = 0;
        if (mode === "no-worker") {
          Object.defineProperty(window, "Worker", { value: undefined, configurable: true });
        } else {
          const NativeWorker = window.Worker;
          window.Worker = class extends NativeWorker {
            constructor(url, options) {
              if (options?.name === "plant-mesh-decoder") {
                window.createdDecoders++;
                if (mode === "blocked-worker" || mode === "auto-blocked")
                  throw new DOMException("Worker disabled in test", "SecurityError");
              }
              super(url, options);
            }
          };
        }
        const entries = [];
        const observe = PerformanceObserver.supportedEntryTypes?.includes("longtask");
        const observer = observe
          ? new PerformanceObserver((list) => entries.push(...list.getEntries()))
          : null;
        observer?.observe({ type: "longtask" });
        window.workerStart = () => {
          window.measureStart = performance.now();
        };
        window.workerEnd = () => {
          window.measureEnd = performance.now();
        };
        window.workerReport = () => {
          if (observer) entries.push(...observer.takeRecords());
          observer?.disconnect();
          const spans = entries
            .filter((t) => t.startTime >= window.measureStart && t.startTime < window.measureEnd)
            .map((t) => t.duration);
          return {
            workers: window.createdDecoders,
            stats: window.__plantMeshStats ?? null,
            longTasks: observe ? spans.length : null,
            blockingMs: observe ? spans.reduce((s, v) => s + Math.max(v - 50, 0), 0) : null,
            longestTask: observe ? Math.max(0, ...spans) : null,
          };
        };
      }, mode);
    }
    const flags = checkQuality
      ? "scene_stream=0&scene_batch=0&scene_cull=auto&scene_target_fps=45&scene_quality_max=1" +
        "&scene_dtx=" + Number(mode === "dtx") +
        (storage === "buffer" ? "&scene_dtx_buffer=1" : "")
      : checkDtx
      ? "scene_stream=0&scene_cull=0&scene_batch=0&scene_dtx=" +
        Number(mode === "dtx") +
        (storage === "default" ? "" : "&scene_dtx_buffer=1") +
        (checkSparse && mode === "dtx" && storage === "default" ? "&scene_dtx_compact=0" : "")
      : checkCamera
        ? "scene_stream=0&scene_upload=" +
          Number(cameraUpload) +
          "&scene_priority=" +
          Number(mode === "priority")
        : isUploadTest()
          ? "scene_stream=0&scene_yield=1&scene_worker=0&scene_share=" +
            (mode === "copy" ? 0 : 1) +
            "&scene_upload=" +
            (mode === "budget" ? 1 : 0)
          : isWorkerTest()
            ? "scene_stream=0&scene_yield=1&scene_worker=" +
              (mode === "main-thread" ? 0 : mode.startsWith("auto") ? "auto" : 1)
            : isPipeline()
              ? "scene_stream=1&scene_parallel=" +
                (mode === "serial" ? 0 : 1) +
                "&scene_yield=" +
                (["serial", "parallel"].includes(mode) ? 0 : 1) +
                (mode === "preview-priority" ? "&scene_priority=1" : "")
              : isBlockTest()
                ? "scene_stream=0&scene_batch=0&scene_cull=1&scene_blocks=" + (mode === "blocks" ? 1 : 0)
                : isDrawTest()
                  ? "scene_stream=0&scene_cull=0&scene_batch=" + (mode === "merged" ? "1" : "0")
                  : "scene_stream=1&scene_cull=1&scene_batch=1&mesh_lod=1";
    await page.goto(
      "http://127.0.0.1:" +
        server.address().port +
        (parity ? "/?load_timing=1&look_colours=e3d_design&look_background=e3d_grey&look_gradient=1&" :
          engineering ? "/?load_timing=1&" : "/?look=e3d&load_timing=1&") +
        flags +
        (checkDtx ? "" : "&scene_dtx=0") +
        (backend === "webgl2" ? "&renderer=webgl2" : ""),
    );
    await page.waitForFunction(
      () => window.snap?.rows?.some((r) => r.name.includes("TEST-SCENE")) && !window.snap.blocked,
      null,
      { timeout: 30000 },
    );
    const act = async (op) => {
      await page.waitForFunction(
        (op) => {
          const s = window.snap;
          const host = document.getElementById("wb-access");
          return (
            s?.connected && !s.blocked && (op !== "show" || s.canAct) && host && !host.dataset.intent
          );
        },
        op,
        { timeout: 15000 },
      );
      await page.evaluate((op) => {
        const s = window.snap;
        const r = s.rows.find((r) => r.name.includes("TEST-SCENE"));
        const host = document.getElementById("wb-access");
        if (!r || !s.connected || s.blocked || (op === "show" && !s.canAct) || host.dataset.intent)
          throw new Error("工作台状态在派发前变化");
        host.dataset.intent = s.version + "|" + op + (op === "show" ? "" : ":" + r.id);
      }, op);
    };
    await page.waitForFunction(
      () =>
        window.snap.connected &&
        !window.snap.blocked &&
        window.snap.rows.some((r) => r.name.includes("TEST-SCENE")),
      null,
      { timeout: 15000 },
    );
    await page.evaluate(
      () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))),
    );
    await act("toggle");
    await page.waitForFunction(
      () =>
        window.snap?.rows?.some((r) => r.selected) &&
        !document.getElementById("wb-access").dataset.intent,
      null,
      { timeout: 3000 },
    );
    await page.waitForFunction(() => window.snap?.canAct && !window.snap.blocked, null, {
      timeout: 15000,
    });
    if (isPipeline()) await page.evaluate(() => window.startScenePulse());
    if (isWorkerTest()) {
      // 等初始布局和首帧着色器预热结束，再记录装载窗口。
      await page.waitForFunction(() => globalThis.__plantFrameStats?.latest != null, null, {
        timeout: 15000,
      });
      await page.evaluate(() => {
        window.startScenePulse();
        window.workerStart();
      });
    }
    if (movingCamera) {
      // 引导卡遮住视口中央。首个网格请求发出后在页面内逐帧缩放，避免跨进程输入错过创建窗口。
      const x = 630,
        y = 270;
      await page.mouse.move(x, y);
      await page.evaluate(
        ({ x, y }) => {
          const canvas = document.getElementById("rs-plant");
          const original = window.fetch;
          window.fetch = function (input, ...args) {
            const result = original.call(this, input, ...args);
            const url = new URL(input.url ?? input, location.href);
            if (url.pathname.endsWith(".mesh") || url.pathname === "/api/v1/meshes/batch") {
              window.fetch = original;
              window.cameraWheels = 0;
              const zoom = () => {
                canvas.dispatchEvent(
                  new WheelEvent("wheel", {
                    bubbles: true,
                    cancelable: true,
                    clientX: x,
                    clientY: y,
                    deltaY: -145,
                  }),
                );
                if (++window.cameraWheels < 8) requestAnimationFrame(zoom);
              };
              requestAnimationFrame(zoom);
            }
            return result;
          };
        },
        { x, y },
      );
    }
    await act("show");
    await page.waitForFunction(() => window.snap?.rows?.some((r) => r.state === "已显示"), null, {
      timeout: 40000,
    });
    if (isWorkerTest()) await page.evaluate(() => window.workerEnd());
    const responsiveness =
      isPipeline() || isWorkerTest() ? await page.evaluate(() => window.stopScenePulse()) : null;
    await page.waitForFunction(() => globalThis.__plantFrameStats?.latest != null, null, {
      timeout: 12000,
    });
    await page.evaluate(
      () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))),
    );
    assert.equal(await page.evaluate(() => window.backend), backend);
    if (engineering) {
      if (checkReference) await engineering.verifyDesignReference(page,backend,failures);
      else if (parity) await engineering.verifyParity(page, backend, failures, seen, colourBatches, colourScenario);
      else if (designColours) await engineering.verifyDesign(page, backend, failures, seen);
      else if (byType || silverRecovery || paletteEditor) {
        await engineering.verifyPaletteEditor(page, backend, failures, paletteEditor ? null : act);
      } else await engineering.verifyEngineering(page, backend, failures, reports);
      return;
    }
    if (checkCamera) {
      if (movingCamera) assert.equal(await page.evaluate(() => window.cameraWheels), 8);
      assert.deepEqual(failures, []);
      assert.equal(reports.length, 1);
      const report = reports[0];
      assert.equal(report.records, cameraCount);
      assert.equal(report.instances_created, cameraCount);
      assert.equal(report.completed_assets, cameraCount);
      assert.equal(report.mesh_upload_count, cameraCount);
      assert.equal(report.mesh_upload_discarded, 0);
      assert.ok(Number.isFinite(report.first_visible_ready_ms) && report.first_visible_ready_ms > 0);
      assert.equal(report.mesh_upload_backlog, 0);
      assert.equal(requests.length, cameraCount);
      assert.equal(new Set(requests).size, cameraCount);
      assert.equal(requests.filter((k) => k.startsWith("key")).length, majorCount);
      const firstKey = requests.findIndex((k) => k.startsWith("key")) + 1;
      if (mode === "priority") {
        assert.ok(firstKey > 0 && firstKey <= 500, "关键网格没有进入首批请求");
        assert.ok(report.priority_passes > 0);
        if (cameraUpload) {
          assert.ok(report.upload_priority_passes > 0);
          assert.ok(report.upload_priority_assets >= cameraCount);
          assert.ok(report.upload_priority_assets <= cameraCount * report.upload_priority_passes);
        } else {
          assert.equal(report.upload_priority_passes, 0);
          assert.equal(report.upload_priority_assets, 0);
        }
        if (movingCamera) {
          assert.ok(report.priority_passes >= 2, "未在加载期间响应相机变化");
          if (cameraUpload)
            assert.ok(report.upload_priority_passes >= 2, "上传队列未对视野变化作出响应");
          assert.ok(report.background_records > 0, "视野缩放后没有记录转入后台");
          assert.ok(report.background_slots > 0, "未使用后台保底名额");
        }
        assert.equal(report.foreground_records + report.background_records, cameraCount);
        assert.ok(report.first_major_rank <= majorCount);
      } else {
        assert.ok(firstKey > 500, "对照组没有按原顺序创建");
        assert.equal(report.priority_passes, 0);
        assert.equal(report.upload_priority_passes, 0);
        assert.equal(report.upload_priority_assets, 0);
        assert.equal(report.first_major_rank, cameraCount - majorCount + 1);
      }
      assert.ok(report.first_major_ready_ms > 0 && report.first_major_ready_ms <= report.settled_ms);
      console.log(
        JSON.stringify({
          backend,
          mode,
          firstKey,
          movingCamera,
          cameraUpload,
          firstMajor: report.first_major_rank,
          majorReady: report.first_major_ready_ms,
          settled: report.settled_ms,
          passes: report.priority_passes,
          uploadPasses: report.upload_priority_passes,
          scoredAssets: report.upload_priority_assets,
          firstVisible: report.first_visible_ready_ms,
          fair: report.background_slots,
          foreground: report.foreground_records,
          background: report.background_records,
          slices: report.scene_slices,
          spawnCpu: report.spawn_cpu_ms,
          uploadFrames: report.mesh_upload_frames,
          uploadBacklogPeak: report.mesh_upload_session_peak_backlog,
          frameP95: report.load_p95_ms,
          instances: report.instances_created,
          assets: report.completed_assets,
          backlog: report.mesh_upload_backlog,
        }),
      );
      return;
    }
    if (isWorkerTest()) {
      const result = await page.evaluate(() => window.workerReport());
      if (process.env.PLANT_SCENE_DEBUG) console.log(JSON.stringify({ result, reports }));
      assert.equal(reports.length, 1);
      const load = reports[0];
      assert.equal(load.records, workerCount);
      assert.equal(load.instances_created, workerCount);
      assert.equal(load.completed_assets, workerCount);
      assert.ok(load.settled_ms >= load.first_spawn_ms);
      assert.ok(Number.isFinite(load.first_visible_ready_ms));
      assert.ok(responsiveness?.ticks >= 1);
      assert.deepEqual(failures, []);
      if (isUploadTest()) {
        const geometry = workerCount * (largeMesh.length - 60);
        assert.equal(result.workers, 0);
        assert.ok(seen.includes("/api/v1/meshes/batch"));
        const wire = workerCount * largeMesh.length;
        assert.equal(load.batch_payload_bytes, wire, "只统计实际网格载荷");
        assert.equal(load.shared_payload_bytes, mode === "copy" ? 0 : wire);
        assert.equal(load.reader_copy_bytes, wire, "批量路径最多做一次载荷复制");
        assert.equal(load.moved_payload_bytes, mode === "copy" ? wire : 0);
        assert.equal(load.mesh_upload_count, workerCount, "所有网格必须从分配器前通过");
        assert.equal(load.mesh_upload_bytes, geometry, "顶点和索引字节应与合成几何一致");
        assert.equal(load.mesh_upload_backlog, 0, "精模结算时上传队列须为空");
        assert.equal(load.mesh_upload_discarded, 0);
        assert.equal(load.mesh_upload_oversized, 0);
        assert.ok(load.mesh_upload_frames > 0);
        if (mode === "budget") {
          assert.ok(load.mesh_upload_session_peak <= 4194304, "网格准入超出静止帧上限");
          assert.ok(load.mesh_upload_frames >= Math.ceil(geometry / 4194304));
        }
      } else if (mode === "auto") {
        const st = result.stats;
        assert.equal(result.workers, 1);
        assert.equal(st.errors, 0);
        assert.equal(st.fallback, 0);
        assert.equal(st.sent, st.decoded);
        assert.ok(st.peak >= 1 && st.peak <= 8);
        assert.equal(st.decoded + st.direct, mixed ? 72 : workerCount);
        assert.equal(st.large, mixed ? 12 : workerSize === 48 ? 32 : 0);
        assert.equal(st.medium, mixed ? 60 : workerSize === 48 ? 0 : workerCount);
        assert.ok(st.decoded >= st.large);
        if (st.medium) {
          assert.ok(st.direct > 0 && st.batches > 0 && st.messages < st.decoded);
          assert.ok(st.maxBatch <= 4 && st.maxBatchBytes <= 1048576);
        }
      } else if (mode === "worker") {
        assert.equal(result.workers, 1);
        assert.equal(result.stats.decoded, mixed ? 72 : workerCount);
        assert.equal(result.stats.sent, mixed ? 72 : workerCount);
        assert.equal(
          result.stats.bytes,
          mixed ? 60 * largeMesh.length + 12 * largeMixed.length : workerCount * largeMesh.length,
        );
        assert.equal(result.stats.errors, 0);
        assert.equal(result.stats.fallback, 0);
        assert.ok(result.stats.peak <= 8 && result.stats.peak >= 1);
      } else if (mode === "blocked-worker" || mode === "auto-blocked") {
        assert.equal(result.workers, 1);
        assert.equal(result.stats.errors, 1);
        assert.equal(result.stats.decoded, 0);
      } else assert.equal(result.workers, 0);
      console.log(
        JSON.stringify({
          backend,
          mode,
          meshes: load.completed_assets,
          ...(isUploadTest()
            ? {
                uploadCount: load.mesh_upload_count,
                payloadBytes: load.batch_payload_bytes,
                sharedBytes: load.shared_payload_bytes,
                readerCopyBytes: load.reader_copy_bytes,
                movedBytes: load.moved_payload_bytes,
                uploadBytes: load.mesh_upload_bytes,
                uploadFrames: load.mesh_upload_frames,
                uploadPeak: load.mesh_upload_session_peak,
                queuePeak: load.mesh_upload_session_peak_backlog,
                backlog: load.mesh_upload_backlog,
                oversized: load.mesh_upload_oversized,
                discarded: load.mesh_upload_discarded,
              }
            : {}),
          subdivisions: mixed ? "mixed" : workerSize,
          settled: load.settled_ms,
          frameP95: load.load_p95_ms,
          maxFrame: load.max_ms,
          ...responsiveness,
          ...result,
        }),
      );
      return;
    }
    if (isPipeline()) {
      assert.equal(reports.length, 1);
      assert.ok(responsiveness.ticks > 1 && Number.isFinite(responsiveness.taskGapP95Ms));
      assert.equal(
        seen.filter((p) => p.endsWith("/tube01.mesh") || p.endsWith("/meshes/batch")).length,
        1,
        "跨创建帧共享一个网格源请求",
      );
      const loaded = reports[0];
      assert.equal(loaded.records, mode === "damaged" ? 2 : rowTotal);
      assert.equal(loaded.instances_created, loaded.records);
      assert.equal(loaded.completed_assets, 1);
      assert.ok(loaded.settled_ms >= loaded.first_spawn_ms);
      assert.ok(Number.isFinite(loaded.first_visible_ready_ms));
      assert.deepEqual(failures, []);
      assert.ok(transport.peak <= 3);
      if (mode === "damaged") {
        assert.equal(streams.length, 0);
        assert.equal(warnings.length, 1);
        assert.ok(seen.includes("/api/v1/model/records"));
      } else {
        assert.equal(streams.length, 1);
        assert.equal(warnings.length, 0);
        assert.ok(!seen.includes("/api/v1/model/records"));
        assert.equal(transport.peak, mode === "serial" ? 1 : 3);
        assert.deepEqual(
          transport.requested.slice().sort((a, b) => a - b),
          Array.from({ length: leaves }, (_, i) => i),
        );
        if (mode !== "serial") assert.notEqual(transport.arrived[0], 0);
        const info = streams[0];
        assert.equal(info.records, rowTotal);
        assert.equal(info.tiles, leaves);
        assert.equal(info.packets, 5);
        assert.equal(info.lanes, transport.peak);
        assert.equal(info.yielding, ["sliced", "timer", "preview-priority"].includes(mode));
        if (mode === "preview-priority") {
          assert.ok(info.tile_priority_passes > 0, "首批预览取景后，未发送的叶仍未使用相机");
          assert.ok(loaded.priority_passes > 0);
          assert.equal(loaded.foreground_records + loaded.background_records, rowTotal);
          assert.equal(loaded.upload_priority_assets, 0);
        } else {
          assert.equal(info.tile_priority_passes, 0);
        }
        assert.equal(info.yields > 0, info.yielding);
      }
      console.log(
        JSON.stringify({
          backend,
          mode,
          peak: transport.peak,
          order: transport.arrived,
          records: loaded.records,
          first: loaded.first_visible_ready_ms,
          settled: loaded.settled_ms,
          p95: loaded.load_p95_ms,
          max: loaded.max_ms,
          ...responsiveness,
          ...streams[0],
        }),
      );
      return;
    }
    if (isDrawTest()) {
      assert.ok(!seen.includes("/api/v1/scene/manifest"));
      assert.equal(reports[0]?.instances_created, isBlockTest() ? blockCount : rowCount);
      assert.equal(reports[0]?.completed_assets, isBlockTest() || mode === "repeat" || checkQuality ? 1 : rowCount);
      if (checkDtx && mode === "dtx") {
        const deadline = Date.now() + 15000;
        while (
          !dtx.some((v) => v.event === "draw" && v.replaced === rowCount) &&
          Date.now() < deadline
        ) {
          await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => resolve())));
        }
        const ready = dtx.find((v) => v.objects === rowCount && v.pages > 0 && v.ready === v.pages);
        assert.ok(ready, "未确认主通道和深度通道已完成准备");
        assert.equal(ready.triangles, rowCount * 12);
        assert.equal(ready.spatial, true);
        assert.equal(ready.compact, !checkSparse || storage !== "default");
        assert.ok(ready.compact_source_bytes >= 0 && ready.compact_source_bytes <= 8 * 1024 * 1024);
        assert.ok(ready.spatial_pages >= 0 && ready.spatial_pages <= ready.pages);
        assert.ok(Number.isFinite(ready.planning_us) && ready.planning_us >= 0);
        const full = dtx.find((v) => v.event === "draw" && v.replaced === rowCount);
        assert.equal(full.submitted_pages, ready.pages);
        assert.equal(full.submitted_triangles, ready.triangles);
        assert.equal(full.visible_triangles, ready.triangles);
        assert.equal(ready.buffer_requested, storage !== "default");
        const expected = backend === "webgpu" && storage === "buffer" ? "buffer" : "texture";
        assert.equal(ready.storage, expected);
        const reason = storage === "default" ? "" : backend === "webgl2" ? "backend" :
          ({ limited: "vertex_storage", failed: "buffer_upload" }[storage] ?? "");
        assert.equal(ready.fallback_reason, reason);
        assert.equal(ready.backlog, 0);
        // 已就绪的旧页保留在缓存中。每个上传窗口仅应覆盖此窗口的新增页。
        let cachedBytes = 0;
        for (const batch of dtx.filter((v) => v.objects && v.pages === v.ready)) {
          assert.ok(batch.bytes >= cachedBytes);
          assert.ok(batch.render_upload_bytes >= batch.bytes - cachedBytes, "上传预算遗漏 DTX 资产");
          cachedBytes = batch.bytes;
        }
        assert.equal(dtx.filter((v) => v.event === "fallback").length, Number(storage === "failed"));
        if (storage === "failed") {
          const failed = dtx.findIndex((v) => v.event === "fallback");
          assert.ok(dtx.slice(0, failed).every((v) => !v.replaced), "失效缓冲区不应替换原件");
        }
        assert.ok(dtx.some((v) => v.event === "draw" && v.replaced === rowCount));
        if (checkSparse) {
          // 相同索引网格，先看全景，再放大到仅有部分行可见，最后缩回。
          const baseline = await page.evaluate(() => window.dtxProbe.indexWrites);
          assert.equal(baseline, 0);
          const start = dtx.length;
          await page.mouse.move(650, 469);
          for (let step = 0; step < 3; step++) {
            await page.mouse.wheel(0, -390);
            await page.waitForTimeout(550);
          }
          const zoom = dtx.slice(start);
          const compact = zoom.filter((v) => v.event === "compact" && v.pages_used > 0);
          const masks = zoom.filter((v) => v.event === "draw" && v.replaced < rowCount);
          assert.ok(masks.length, "放大后未更新可见行");
          if (ready.compact) {
            assert.ok(compact.some((v) => v.saved_triangles >= 512), "未触发稀疏页压缩");
            for (const event of compact) {
              assert.ok(event.index_bytes <= event.gpu_bytes && event.gpu_bytes <= 4194304);
              assert.ok(event.written <= event.index_bytes);
            }
          } else {
            assert.equal(compact.length, 0);
          }
          const end = dtx.length;
          for (let step = 0; step < 4; step++) {
            await page.mouse.wheel(0, 390);
            await page.waitForTimeout(480);
          }
          await page.mouse.move(540, 135);
          await page.waitForTimeout(700);
          assert.ok(dtx.slice(end).some((v) => v.event === "draw" && v.replaced === rowCount),
            "缩回后未恢复全部原件的代理绘制");
          assert.equal(dtx.filter((v) => v.event === "reset").length, 0);
          const probe = await page.evaluate(() => window.dtxProbe);
          if (backend === "webgpu" && ready.compact) {
            assert.ok(probe.indexWrites > 0 && probe.compactDraws > 0,
              "未在真实 WebGPU 调用中观测到可见索引");
          } else if (!ready.compact) {
            assert.equal(probe.indexWrites + probe.compactDraws, 0);
          }
        }
      }
      if (checkQuality) {
        await page.waitForTimeout(750);
        const info = await verifyMotion(page, quality, dtx, mode, backend);
        assert.deepEqual(failures, []);
        console.log(JSON.stringify({ backend, mode, storage, ...info }));
        return;
      }
      await page.mouse.move(760, 425);
      await page.mouse.down({ button: "right" });
      snapshots.length = 0;
      for (let step = 0; snapshots.length < 3 && step < 320; step++) {
        await page.mouse.move(760 + Math.sin(step / 13) * 140, 425 + Math.cos(step / 13) * 60);
        await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => done())));
      }
      await page.mouse.up({ button: "right" });
      assert.ok(snapshots.length >= 3, "没有足够的拖动采样");
      // 舍弃包含开始拖动和切换画质的第一窗，另外两窗按实际帧数加权。
      const windows = snapshots.slice(1, 3);
      assert.ok(windows.every((w) => w.frames > 0 && Number.isFinite(w.meanDraws) && w.meanDraws > 0));
      const result = {
        backend,
        mode,
        windows: windows.map((r) => ({
          frames: r.frames,
          draws: r.meanDraws,
          intervalP95Ms: r.intervalP95Ms,
        })),
        meanDraws:
          windows.reduce((sum, r) => sum + r.meanDraws * r.frames, 0) /
          windows.reduce((sum, r) => sum + r.frames, 0),
      };
      await page.waitForTimeout(350);
      if (isBlockTest()) {
        assert.ok(culling.length > 0, "拖动结束后没有收到空间裁剪报告");
        const totals = Object.fromEntries(
          Object.keys(culling[0]).map((k) => [k, culling.reduce((n, row) => n + row[k], 0)]),
        );
        const samples = totals.tested + totals.tiny + totals.shown + totals.outside;
        if (process.env.PLANT_SCENE_VERBOSE) console.log("裁剪回执", JSON.stringify(totals));
        assert.equal(totals.protected, (totals.frames * blockCount) / 4, "每帧必须保护 512 件管段");
        assert.ok(
          totals.hovered >= 0 && totals.hovered <= totals.frames,
          "本场景每帧至多命中一个普通件",
        );
        assert.equal(
          samples + totals.protected + totals.hovered,
          totals.frames * blockCount,
          "逐帧分类后仍须覆盖所有实例",
        );
        assert.ok(totals.hidden > 0 && totals.hidden <= samples, "暂缓数量不得超过普通件数量");
        assert.ok(totals.frames > totals.rebuilds, "未复用空间块");
        if (mode === "blocks") {
          assert.ok(totals.tiny > 0 && totals.shown > 0 && totals.tested > 0, "没有覆盖三种尺寸判定");
          assert.ok(totals.tested < samples, "没有跳过任何逐件投影");
        } else assert.equal(totals.tested, samples);
        result.cull = {
          ...totals,
          perFrame: totals.tested / totals.frames,
          skipped: 1 - totals.tested / samples,
          steadyMeanUs: totals.steady_us / (totals.frames - totals.rebuilds),
          filterMeanUs: totals.filter_us / Math.max(1, totals.filters),
        };
      }
      assert.ok(await page.evaluate(() => window.snap.rows.some((r) => r.state === "已显示")));
      await page.evaluate(() => {
        const host = document.getElementById("wb-access");
        host.dataset.intent = window.snap.version + "|hide";
      });
      await page.waitForFunction(() => window.snap.rows.some((r) => r.state === "已隐藏"), null, {
        timeout: 12000,
      });
      await act("show");
      await page.waitForFunction(() => window.snap.rows.some((r) => r.state === "已显示"), null, {
        timeout: 12000,
      });
      if (checkDtx && mode === "dtx") {
        await page.waitForFunction(
          () => window.snap.rows.some((r) => r.state === "已显示") && !window.snap.busy,
        );
        for (let i = 0; i < 6; i++)
          await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => r())));
        assert.equal(dtx.filter((v) => v.event === "reset").length, Number(storage === "failed"),
          "转动、松手和显隐不应重建 DTX");
        result.dtx = dtx.filter((v) => v.pages && v.ready === v.pages).at(-1);
        assert.equal(result.dtx.objects, rowCount);
        for (const draw of dtx.filter((v) => v.event === "draw")) {
          assert.ok(draw.submitted_pages <= draw.in_view && draw.in_view <= draw.ready);
          assert.equal(draw.visible_triangles, draw.replaced * 12);
          assert.ok(draw.visible_triangles <= draw.submitted_triangles);
          if (!draw.replaced) assert.equal(draw.submitted_pages, 0);
        }
        assert.ok(dtx.some((v) => v.event === "mask" && v.writes > 0 && v.bytes > 0));
      }
      if (checkDtx) {
        result.storageScenario = storage;
        const probe = (result.probe = await page.evaluate(() => window.dtxProbe));
        assert.equal(probe.invalid, 0);
        if (mode === "unique") assert.equal(dtx.length, 0);
        if (result.dtx?.storage === "buffer") {
          assert.equal(probe.buffers, result.dtx.pages * 3);
          assert.ok(probe.groups >= result.dtx.pages && probe.maskWrites > 0);
        } else if (storage === "failed") {
          assert.equal(probe.failures, 1);
          assert.ok(probe.buffers > 0);
        } else {
          assert.equal(probe.buffers, 0);
          assert.equal(probe.groups, 0);
        }
      }
      assert.deepEqual(failures, []);
      drawResults.push(result);
      console.log(JSON.stringify(result));
      return;
    }
    assert.ok(seen.includes("/api/v1/scene/manifest"));
    assert.ok(seen.includes("/api/v1/scene/instances/batch"));
    assert.equal(seen.includes("/api/v1/model/records"), mode === "fallback");
    assert.ok(seen.some((p) => p.endsWith("tube01.mesh") || p.endsWith("/meshes/batch")));
    assert.equal(warnings.length, mode === "fallback" ? 1 : 0);
    const expected = mode === "fallback" ? 2 : 4;
    assert.equal(reports.length, 1);
    const report = reports[0];
    assert.equal(report.instances_created, expected);
    assert.equal(report.records, expected);
    assert.equal(report.completed_assets, 1);
    assert.ok(report.settled_ms >= report.first_spawn_ms);
    assert.ok(
      Number.isFinite(report.first_visible_ready_ms) &&
        report.first_visible_ready_ms >= report.first_spawn_ms,
    );
    assert.ok(report.first_spawn_ms >= report.all_records_ms);
    assert.ok(loadedBeforeLast, "网格应在第二个分块交付前开始读取");
    assert.equal(failures.length, 0);
    console.log("通过", mode, backend, "两批记录提前预览，模型树已显示", report.first_visible_ready_ms);
  } catch (e) {
    console.log(
      "异常",
      mode,
      backend,
      e.message.slice(0, 200),
      Object.fromEntries(
        [...new Set(seen)].slice(0, 20).map((x) => [x, seen.filter((v) => v === x).length]),
      ),
      failures.slice(0, 3),
      warnings.slice(0, 2),
      reports.slice(-1),
      await page
        .evaluate(() => ({
          rows: window.snap?.rows?.map((r) => [r.selected, r.state]),
          busy: window.snap?.busy,
          blocked: window.snap?.blocked,
          backend: window.backend,
        }))
        .catch(() => null),
    );
    throw e;
  } finally {
    await page.close();
  }
}
const browser = await chromium.launch({ executablePath: process.env.PLANT_UI_CHROME, headless: true });
try {
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  if (engineering) {
    for (const backend of ["webgpu", "webgl2"]) {
      for (const scenario of parity ? ["matched", "mixed", "unknown"] : [""]) {
        colourScenario = scenario;
        colourBatches = [];
        await checkScene(browser, "engineering", backend);
      }
    }
  } else if (checkWorker) {
    const round = Number(process.env.PLANT_SCENE_ROUND || 1);
    if (!Number.isSafeInteger(round) || round < 1) throw new Error("轮次应为正整数");
    let modes = checkCamera
      ? ["fifo", "priority"]
      : checkUpload
        ? uploadModes.slice()
        : checkAdaptive
          ? ["main-thread", "worker", "auto"]
          : process.argv.includes("--measure")
            ? workerModes.slice(0, 2)
            : workerModes.slice();
    if (checkAdaptive || checkUpload) {
      const start = (round - 1) % 3;
      modes = modes.slice(start).concat(modes.slice(0, start));
      if (!checkUpload && !process.argv.includes("--measure")) modes.push("auto-blocked");
    } else if (round % 2 === 0) modes.reverse();
    for (const backend of round % 2 ? ["webgpu", "webgl2"] : ["webgl2", "webgpu"]) {
      for (const mode of modes) await checkScene(browser, mode, backend);
    }
  }
  if (pipelineTest) {
    const modes = process.argv.includes("--measure") ? ["serial", "parallel", "sliced"] : pipelineModes;
    const round = Number(process.env.PLANT_SCENE_ROUND || 1);
    const offset = (Math.max(round, 1) - 1) % modes.length;
    const order = modes.slice(offset).concat(modes.slice(0, offset));
    for (const backend of round % 2 ? ["webgpu", "webgl2"] : ["webgl2", "webgpu"]) {
      for (const mode of order) await checkScene(browser, mode, backend);
    }
  }
  if (checkBlocks) {
    for (const backend of ["webgpu", "webgl2"]) {
      for (const mode of ["scalar", "blocks"]) await checkScene(browser, mode, backend);
    }
  }
  if (checkQuality) {
    for (const backend of ["webgpu", "webgl2"]) {
      await checkScene(browser, "repeat", backend);
      await checkScene(browser, "dtx", backend);
      await checkScene(browser, "dtx", backend, "buffer");
    }
  } else if (checkDtx) {
    for (const backend of ["webgpu", "webgl2"]) {
      await checkScene(browser, "unique", backend, "buffer");
      const original = drawResults.at(-1);
      assert.ok(original.meanDraws > rowCount);
      const scenarios = backend === "webgpu" && !checkSparse
        ? ["default", "buffer", "limited", "failed"]
        : ["default", "buffer"];
      for (const storage of scenarios) {
        await checkScene(browser, "dtx", backend, storage);
        assert.ok(drawResults.at(-1).meanDraws < original.meanDraws * 0.5,
          "DTX 未达到独立网格对照一半以下的提交次数");
      }
    }
  }
  if (
    !checkDtx &&
    !engineering &&
    !checkWorker &&
    !pipelineTest &&
    !checkBlocks &&
    !process.argv.includes("--draws-only")
  ) {
    for (const mode of ["normal", "fallback"]) {
      for (const backend of ["webgpu", "webgl2"]) await checkScene(browser, mode, backend);
    }
  }
  if (checkDraws || process.argv.includes("--draws-only")) {
    for (const backend of ["webgpu", "webgl2"]) {
      for (const mode of ["repeat", "unique", "merged"]) await checkScene(browser, mode, backend);
      const [repeat, unique, merged] = drawResults.slice(-3);
      // 这项检查只验证合批确实发生。机器和浏览器会改变绝对帧率。
      assert.ok(unique.meanDraws > rowCount, "独立网格没有出现在绘制样本中");
      assert.ok(merged.meanDraws < unique.meanDraws, "旋转期间合批未减少绘制调用");
      assert.ok(repeat.meanDraws < unique.meanDraws, "重复网格的实例化未生效");
      console.log(
        backend,
        "重复 / 独立 / 合批每帧平均调用",
        ...[repeat, unique, merged].map((r) => r.meanDraws.toFixed(1)),
      );
    }
  }
} finally {
  await browser.close();
  server.close();
}
