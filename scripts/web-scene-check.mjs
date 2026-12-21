// node scripts/web-scene-check.mjs [--draws | --blocks]，依赖 Chrome、playwright-core 和双后端发布包。
// 只启动回环服务器，使用本地模拟数据。要求测试机能够提供 WebGPU 和 WebGL 2.0。
import { strict as assert } from "node:assert";
import { createServer } from "node:http";
import { createReadStream, readFileSync, statSync } from "node:fs";
import { extname, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";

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
// 与 PlantMesh 现有二进制布局一致。六个面独立法线，全部顶点由测试生成。
function cuboid(half) {
  const vertices = [],
    normals = [],
    indices = [];
  for (let axis = 0; axis < 3; axis++) {
    for (const sign of [-1, 1]) {
      const start = vertices.length / 3;
      for (const [x, y] of [
        [-1, -1],
        [1, -1],
        [1, 1],
        [-1, 1],
      ]) {
        const pos = [0, 0, 0],
          normal = [0, 0, 0];
        pos[axis] = sign * half;
        pos[(axis + 1) % 3] = sign * x * half;
        pos[(axis + 2) % 3] = y * half;
        normal[axis] = sign;
        vertices.push(...pos);
        normals.push(...normal);
      }
      indices.push(...[0, 1, 2, 0, 2, 3].map((i) => start + i));
    }
  }
  const root = 4 * (indices.length + vertices.length + normals.length);
  const bytes = Buffer.alloc(root + 60);
  let cursor = 0;
  for (const [values, offset, stride] of [
    [indices, 28, 1],
    [vertices, 36, 3],
    [normals, 44, 3],
    [[], 52, 1],
  ]) {
    bytes.writeInt32LE(cursor - root - offset, root + offset);
    bytes.writeUInt32LE(values.length / stride, root + offset + 4);
    for (const v of values) {
      if (stride === 1) bytes.writeUInt32LE(v, cursor);
      else bytes.writeFloatLE(v, cursor);
      cursor += 4;
    }
  }
  return bytes;
}
const tinyMesh = cuboid(1);
const testMesh = cuboid(95);
const rowCount = 256;
const shapes = (repeated) =>
  Array.from({ length: rowCount }, (_, i) => {
    const x = 200 + (i % 16) * 500,
      y = 200 + Math.floor(i / 16) * 500;
    return {
      ...tube,
      refno: "7_" + (100 + i),
      owner: "7_11",
      generic: "BOX",
      tube: null,
      world_aabb: { mins: [x - 95, y - 95, -95], maxs: [x + 95, y + 95, 95] },
      world_trans: transform([x, y, 0]),
      insts: [{ geo_hash: repeated ? "geoShared" : "geo" + i, is_tubi: false, is_invalid_tubi: false }],
    };
  });
function meshPacket(keys, data) {
  const header = Buffer.alloc(8);
  header.write("PMB1");
  header.writeUInt32LE(keys.length, 4);
  const result = [header];
  for (const key of keys) {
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
const checkBlocks = process.argv.includes("--blocks");
const isBlockTest = () => scenario === "blocks" || scenario === "scalar";
const checkDraws = process.argv.includes("--draws");
const drawResults = [];
const isDrawTest = () => isBlockTest() || ["unique", "merged", "repeat"].includes(scenario);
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
        scene_manifest_version: isDrawTest() ? undefined : 1,
        mesh_batch_max_keys: 128,
        mesh_batch_max_bytes: 33554432,
        mesh_batch_lod_version: 1,
        model_lines: false,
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
  if (path === "/api/v1/model/records") {
    const items = isBlockTest()
      ? blockRows()
      : isDrawTest()
        ? shapes(scenario === "repeat")
        : records.legacy;
    return json({
      source: "model-database",
      dbnum: records.roots.nodes[0].dbnum,
      items,
      generation_root: body.generation_root,
      total: items.length,
      next_cursor: null,
      truncated: false,
      complete: true,
    });
  }
  const data = isDrawTest() ? testMesh : tinyMesh;
  if (path.endsWith(".mesh")) return binary(data);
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

async function checkScene(browser, mode, backend) {
  scenario = mode;
  loadedBeforeLast = false;
  seen = [];
  const page = await browser.newPage({ viewport: { width: 1300, height: 810 } });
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
    if (s.startsWith("[plant-cull]")) culling.push(JSON.parse(s.slice(s.indexOf("{"))));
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
    const flags = isBlockTest()
      ? "scene_stream=0&scene_batch=0&scene_cull=1&scene_blocks=" + (mode === "blocks" ? 1 : 0)
      : isDrawTest()
        ? "scene_stream=0&scene_cull=0&scene_batch=" + (mode === "merged" ? "1" : "0")
        : "scene_stream=1&scene_cull=1&scene_batch=1&mesh_lod=1";
    await page.goto(
      "http://127.0.0.1:" +
        server.address().port +
        "/?look=e3d&load_timing=1&" +
        flags +
        (backend === "webgl2" ? "&renderer=webgl2" : ""),
    );
    await page.waitForFunction(
      () => window.snap?.rows?.some((r) => r.name.includes("TEST-SCENE")) && !window.snap.blocked,
      null,
      { timeout: 30000 },
    );
    const act = async (op) =>
      page.evaluate((op) => {
        const s = window.snap;
        const r = s.rows.find((r) => r.name.includes("TEST-SCENE"));
        document.getElementById("wb-access").dataset.intent =
          s.version + "|" + op + (op === "show" ? "" : ":" + r.id);
      }, op);
    await act("toggle");
    await page.waitForFunction(
      () =>
        window.snap?.rows?.some((r) => r.selected) &&
        !document.getElementById("wb-access").dataset.intent,
      null,
      { timeout: 3000 },
    );
    await act("show");
    await page.waitForFunction(() => window.snap?.rows?.some((r) => r.state === "已显示"), null, {
      timeout: 14000,
    });
    await page.waitForFunction(() => globalThis.__plantFrameStats?.latest != null, null, {
      timeout: 4000,
    });
    await page.evaluate(
      () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))),
    );
    assert.equal(await page.evaluate(() => window.backend), backend);
    if (isDrawTest()) {
      assert.ok(!seen.includes("/api/v1/scene/manifest"));
      assert.equal(reports[0]?.instances_created, isBlockTest() ? blockCount : rowCount);
      assert.equal(reports[0]?.completed_assets, isBlockTest() || mode === "repeat" ? 1 : rowCount);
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
        timeout: 4500,
      });
      await act("show");
      await page.waitForFunction(() => window.snap.rows.some((r) => r.state === "已显示"), null, {
        timeout: 4500,
      });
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
  if (checkBlocks) {
    for (const backend of ["webgpu", "webgl2"]) {
      for (const mode of ["scalar", "blocks"]) await checkScene(browser, mode, backend);
    }
  }
  if (!checkBlocks && !process.argv.includes("--draws-only")) {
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
