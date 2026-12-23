import { openHistoryBrowser } from "./web-history-browser.mjs";
import { strict as assert } from "node:assert";
import { writeFileSync } from "node:fs";
import { join, isAbsolute } from "node:path";
import { parseArgs } from "node:util";
const { values } = parseArgs({ options: {
  url: { type: "string" }, chrome: { type: "string" }, out: { type: "string" },
  renderer: { type: "string", default: "webgl2" }, args: { type: "string", multiple: true },
}});
const { url, chrome, out, renderer } = values;
assert(url && chrome && out && isAbsolute(out), "Supply --url, --chrome and an absolute --out");
assert(["webgl2", "webgpu"].includes(renderer));
const site = new URL(url);
assert(["127.0.0.1", "localhost"].includes(site.hostname), "Use an isolated local AMS fixture");
site.search = new URLSearchParams({ renderer, unit_refno: "24384_26731", scope: "subtree",
  cursor: "1215", playback: "1", compare_a: "1217", compare_b: "1219" });
const browser=await openHistoryBrowser(values);
const {page,errors,state,hit:control,wait:expectState}=browser;
const frames=[],picks=[],queries=[];
let passed=false;
page.on("response", response => {
  const u = new URL(response.url());
  if (u.pathname.endsWith("/element/attributes-at")) {
    queries.push({ session: Number(u.searchParams.get("sesno")), ref: u.searchParams.get("refno"), status: response.status() });
  }

});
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
  const bounds=(await state()).inline.bounds["view"+side];
  return page.evaluate(async ({ png, side, bounds }) => {
    const image = await createImageBitmap(await (await fetch("data:image/png;base64," + png)).blob());
    const canvas = new OffscreenCanvas(image.width, image.height);
    const ctx = canvas.getContext("2d");
    ctx.drawImage(image, 0, 0);
    const data = ctx.getImageData(0, 0, image.width, image.height).data;
    const pts = [];
    const [x0,y0,w,h]=bounds;
    for (let y = Math.ceil(y0+85); y < y0+h-140; y++) {
      for (let x = Math.ceil(x0+8); x < x0+w-8; x++) {
        const i = (image.width * y + x) * 4;
        const r = data[i], g = data[i + 1], b = data[i + 2];
        if (r > 100 && r > g * 1.15 && g > b * 1.25 && r - b > 60) pts.push([x,y]);
      }
    }
    if (pts.length < 80) throw Error("No moving column in view " + side);
    const mean = pts.reduce(([a,b],[x,y]) => [a+x,b+y], [0,0]).map(n => n/pts.length);
    const distance = p => (p[0]-mean[0]) ** 2 + (p[1]-mean[1]) ** 2;
    return pts.reduce((best,p) => distance(p) < distance(best) ? p : best);
  }, { png: png.toString("base64"), side, bounds });
}
try {
  await page.goto(site.toString(), { waitUntil: "domcontentloaded", timeout: 90000 });
  for (const n of [1215,1217,1219,1221]) {
    if (n !== 1215) await page.keyboard.press("ArrowRight");
    await step(n);
  }
  assert.equal(browser.gpu, renderer === "webgpu", "Unexpected renderer fallback");
  await page.keyboard.press("ArrowLeft");
  await expectState(v => v.displayed === 1219 && v.tree === 1219 && !v.loading);
  await control("savesTab");await control("compare");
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
  await control("return");
  await expectState(v => v.displayed === 1219 && v.layerCount === 1 && !v.loading);
  await snap("back");
  await page.keyboard.press("Escape");
  await browser.exitHistory();
  assert.equal(await state(),null);
  await snap("exit");
  assert.deepEqual(errors,[]);
  passed = true;
  console.log("PASS",renderer,frames,picks);
} catch (err) {
  await snap("failed").catch(() => {});
  throw err;
} finally {
  await browser.close();
  writeFileSync(join(out,"acceptance.json"), JSON.stringify({renderer,gpu:browser.gpu,frames,picks,queries,errors,passed}, null, 2));
}
