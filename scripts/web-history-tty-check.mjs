import { strict as assert } from "node:assert";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve, isAbsolute } from "node:path";
import { parseArgs } from "node:util";
import { chromium } from "playwright-core";

const { values } = parseArgs({ options: {
  url: { type: "string" }, chrome: { type: "string" }, out: { type: "string" },
  renderer: { type: "string", default: "webgl2" }, args: { type: "string", multiple: true },
}});
const { url, chrome, out, renderer } = values;
assert(url && chrome && out && isAbsolute(out), "Supply --url, --chrome and an absolute --out");
assert(["webgl2", "webgpu"].includes(renderer));
if (process.platform === "win32") {
  for (const p of [out, process.env.TEMP, process.env.TMP, process.env.TMPDIR]) {
    assert(p && isAbsolute(p) && !/^C:/i.test(resolve(p)), "Use non-system drive output and temp directories");
  }
}
const site = new URL(url);
assert(["127.0.0.1", "localhost"].includes(site.hostname), "Use an isolated local AMS fixture");
site.search = new URLSearchParams({ renderer, unit_refno: "24384_26731", scope: "subtree",
  cursor: "1215", playback: "1", compare_a: "1217", compare_b: "1219" });
mkdirSync(out, { recursive: true });
const context = await chromium.launchPersistentContext(join(out, "profile"), {
  executablePath: chrome, headless: true, viewport: { width: 1440, height: 900 },
  args: ["--disable-background-networking", "--no-first-run", "--disable-breakpad",
    "--disable-crash-reporter", "--disk-cache-dir=" + join(out, "cache"),
    "--crash-dumps-dir=" + join(out, "crashes"), ...(values.args || [])],
});
const errors = [], frames = [], picks = [], queries = [];
const page = context.pages()[0] ?? await context.newPage();
let gpu = false, passed = false;
page.on("console", m => {
  if (m.text().includes("BrowserWebGpu")) gpu = true;
  if (/Caught rendering error|Quitting the application due to|panicked at/.test(m.text())) errors.push(m.text().slice(0, 200));
});
page.on("pageerror", err => errors.push(String(err)));
page.on("response", response => {
  const u = new URL(response.url());
  if (u.pathname.endsWith("/element/attributes-at")) {
    queries.push({ session: Number(u.searchParams.get("sesno")), ref: u.searchParams.get("refno"), status: response.status() });
  }

});
async function state() {
  return page.evaluate(() => JSON.parse(document.querySelector("canvas")?.dataset.history || "null"));
}
async function expectState(predicate, timeout = 120000) {
  const deadline = Date.now() + timeout;
  let v;
  while (Date.now() < deadline) {
    v = await state();
    assert.equal(errors.length, 0, errors.join("\n"));
    if (v?.error) throw Error("History load failed " + JSON.stringify(v));
    if (v && predicate(v)) return v;
    await page.waitForTimeout(160);
  }
  throw Error("History timed out " + JSON.stringify(v));
}
async function snap(name) {
  await page.waitForTimeout(1250);
  return page.screenshot({ path: join(out, name + ".png"), timeout: 40000 });
}
async function step(n) {
  const s = await expectState(v => !v.loading && v.displayed === n && v.layerCount === 1);
  assert.equal(s.saves, 4);
  assert.equal(s.tree, n);
  assert.equal(s.b, n);
  frames.push(n);
  await snap("session-" + n);
}
async function pixels(png, side) {
  return page.evaluate(async ({ png, side }) => {
    const image = await createImageBitmap(await (await fetch("data:image/png;base64," + png)).blob());
    const canvas = new OffscreenCanvas(image.width, image.height);
    const ctx = canvas.getContext("2d");
    ctx.drawImage(image, 0, 0);
    const data = ctx.getImageData(0, 0, image.width, image.height).data;
    const pts = [];
    for (let y = 150; y < 695; y++) {
      for (let x = side === "A" ? 311 : 670; x < (side === "A" ? 662 : 1022); x++) {
        const i = (image.width * y + x) * 4;
        const r = data[i], g = data[i + 1], b = data[i + 2];
        if (r > 100 && r > g * 1.15 && g > b * 1.25 && r - b > 60) pts.push([x,y]);
      }
    }
    if (pts.length < 80) throw Error("No moving column in view " + side);
    const mean = pts.reduce(([a,b],[x,y]) => [a+x,b+y], [0,0]).map(n => n/pts.length);
    const distance = p => (p[0]-mean[0]) ** 2 + (p[1]-mean[1]) ** 2;
    return pts.reduce((best,p) => distance(p) < distance(best) ? p : best);
  }, { png: png.toString("base64"), side });
}
try {
  await page.goto(site.toString(), { waitUntil: "domcontentloaded", timeout: 90000 });
  for (const n of [1215,1217,1219,1221]) {
    if (n !== 1215) await page.keyboard.press("ArrowRight");
    await step(n);
  }
  assert.equal(gpu, renderer === "webgpu", "Unexpected renderer fallback");
  await page.keyboard.press("ArrowLeft");
  await expectState(v => v.displayed === 1219 && v.tree === 1219 && !v.loading);
  await page.mouse.click(292,850);
  await expectState(v => v.a === 1217 && v.b === 1219 && v.split && !v.loading);
  const image = await snap("split");
  for (const [side,session] of [["A",1217],["B",1219]]) {
    const [x,y] = await pixels(image,side);
    await page.mouse.click(x,y);
    const s = await expectState(v => v.side === side && v.properties === session, 20000);
    assert.equal(s.tree,session);
    assert.equal(s.selection,"24384_26735");
    assert(queries.some(q => q.status === 200 && q.session === session && q.ref?.replace("/","_") === s.selection));
    picks.push({ side,session,x,y,ref:s.selection });
    await snap("picked-" + side);
  }
  await page.mouse.click(125,22);
  await expectState(v => v.displayed === 1219 && v.layerCount === 1 && !v.loading);
  await snap("back");
  await page.keyboard.press("Escape");
  await page.waitForTimeout(2000);
  assert.equal(await state(),null);
  await snap("exit");
  assert.deepEqual(errors,[]);
  passed = true;
  console.log("Verified",renderer,frames,picks);
} catch (err) {
  await snap("failed").catch(() => {});
  throw err;
} finally {
  await context.close();
  writeFileSync(join(out,"acceptance.json"), JSON.stringify({renderer,gpu,frames,picks,queries,errors,passed}, null, 2));
}
