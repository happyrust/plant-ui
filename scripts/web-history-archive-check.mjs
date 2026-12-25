// Exercise the real offline service. A matching SITE and complete archived meshes are required.
import { parseArgs } from "node:util";
import assert from "node:assert/strict";
import { join } from "node:path";
import { writeFileSync } from "node:fs";
import { openHistoryBrowser } from "./web-history-browser.mjs";

const { values } = parseArgs({ options: {
  url: { type: "string" }, chrome: { type: "string" }, out: { type: "string" },
  renderer: { type: "string", default: "webgl2" }, args: { type: "string", multiple: true },
  dbnum: { type: "string", default: "8000" }, refno: { type: "string", default: "24384_22399" },
  cursor: { type: "string", default: "727" }, generation: { type: "string" },
}});
const { url, out, renderer, refno, cursor } = values;
const origin = new URL(url);
assert(["localhost", "127.0.0.1"].includes(origin.hostname));
const response = await fetch(new URL("/api/v1/history-archive/catalog", origin), { redirect: "error" });
assert.equal(response.status, 200);
const catalog = await response.json();
assert.equal(catalog.offline, true);
const selected = catalog.generations.filter(g => g.dbnum === Number(values.dbnum)
  && (values.generation ? g.generation === values.generation : g.current));
assert.equal(selected.length, 1, "Choose an archived generation");
const g = selected[0];
assert(g.sites.some(site => site.refno.replace("/", "_") === refno.replace("/", "_")));
assert(Number(cursor) >= g.first_sesno && Number(cursor) <= g.last_sesno);
const browser = await openHistoryBrowser(values);
const { page, wait, hit, painted, shot, errors } = browser;
const reads = [], violations = [], failed = [], frames=[];
await page.route("**/*", route => {
  const request = route.request();
  const u = new URL(request.url());
  if (!["http:","https:"].includes(u.protocol)) return route.continue();
  const api = u.pathname.startsWith("/api/v1/");
  const meta = ["/api/v1/history-archive/catalog", "/api/v1/health"].includes(u.pathname);
  const history = /^\/api\/v1\/(element|node|model\/history)\//.test(u.pathname);
  const invalid = u.origin !== origin.origin || request.method() !== "GET" ||
    (api && !meta && (!history || u.searchParams.get("history_source") !== "archive" ||
      u.searchParams.get("generation") !== g.generation ||
      u.searchParams.get("archive_revision") !== g.revision ||
      u.searchParams.get("archive_dbnum") !== String(g.dbnum)));
  if (invalid) {
    violations.push(u.pathname);
    return route.abort();
  }
  if (api || u.pathname.startsWith("/assets/meshes/")) reads.push(u.pathname);
  return route.continue();
});
page.on("websocket",()=>violations.push("WebSocket"));
page.on("response",res=>{
  const path=new URL(res.url()).pathname;
  if (!res.ok() && res.status()!==304 && (path.startsWith("/api/") || path.endsWith(".mesh")))
    failed.push([path,res.status()]);
});
let passed = false;
try {
  origin.search = new URLSearchParams({ renderer });
  const ready = page.waitForResponse(r => new URL(r.url()).pathname === "/api/v1/history-archive/catalog");
  await page.goto(origin.href);
  await ready;
  await painted(); await painted(); await shot("directory");
  origin.search = new URLSearchParams({renderer, history_source:"archive",dbnum: String(g.dbnum),
    generation:g.generation, unit_refno:refno,scope:"subtree",playback:"1",cursor});
  await page.goto(origin.href, { waitUntil: "domcontentloaded" });
  const first = await wait(s => s.confirm || s.displayed, 240000);
  if (first.confirm) await hit("confirm");
  const loaded = await wait(s => s.displayed === Number(cursor) && !s.loading && s.tree===s.displayed, 240000);
  assert(loaded.meshCount > 0 && loaded.units > 0 && loaded.nodes > 0, "expected an actual 3D frame");
  const snapshot = async (name,state) => {
    frames.push({name, displayed:state.displayed, nodes: state.nodes, units: state.units, meshCount:state.meshCount, saves:state.saves});
    await painted(); await shot(name);
  };
  await snapshot("scene",loaded);
  await hit("savesTab"); await shot("records");
  await hit("changesTab"); await shot("changes");
  if (loaded.saves>1 && Number(cursor)===g.last_sesno) {
    await browser.key("Home");
    const start = await wait(s => s.displayed && s.displayed < Number(cursor) && !s.loading && s.tree === s.displayed,150000);
    await snapshot("first",start);
    await hit("play");
    const progress = await wait(s => s.displayed > start.displayed && !s.loading && s.tree === s.displayed,150000);
    await snapshot("playing",progress);
    if (progress.playing) await browser.key("Space");
    await browser.key("End");
    const end = await wait(s => s.displayed === Number(cursor) && !s.loading && s.tree===s.displayed,150000);
    await snapshot("end",end);
  }
  assert.equal(browser.gpu, renderer === "webgpu");
  assert.deepEqual(errors, []); assert.deepEqual(failed, []); assert.deepEqual(violations, []);
  assert(reads.some(x=>x.endsWith(".mesh")) && reads.includes("/api/v1/model/history/geometry"));
  passed = true;
} finally {
  writeFileSync(join(out,"archive-report.json"),JSON.stringify({passed,renderer,dbnum:g.dbnum,
    generation:g.generation,cursor,frames,reads,violations,failed,errors},null,2));
  await browser.close();
}
