//! Read-only browser checks for the history player. Requires playwright-core and an isolated service.
import {strict as assert} from "node:assert";
import {createRequire} from "node:module";
import {mkdirSync, mkdtempSync, readFileSync, writeFileSync, realpathSync, lstatSync, readdirSync, rmSync} from "node:fs";
import {resolve, join, isAbsolute, sep, dirname} from "node:path";
import {tmpdir} from "node:os";
import {parseArgs} from "node:util";

const {chromium} = createRequire(import.meta.url)("playwright-core");
const {values} = parseArgs({options: {
  url: {type: "string"}, out: {type: "string"}, chrome: {type: "string"},
  mode: {type: "string", default: "full"}, renderer: {type: "string", default: "webgpu"},
  expected: {type: "string"}, capture: {type: "string"}, args: {type: "string", multiple: true},
  seconds: {type: "string", default: "1800"},
}});
const {url, out, chrome, mode, renderer, expected, capture} = values;
assert(url && out && chrome && isAbsolute(out) && isAbsolute(chrome), "Supply --url, --chrome and an absolute --out");
assert(["webgpu", "webgl2"].includes(renderer));
assert(["full", "controls", "soak", "intro", "tty", "cancel", "retry", "changes"].includes(mode));
const boot = new URL(url);
assert(["127.0.0.1","localhost"].includes(boot.hostname));
assert(Number.isFinite(+values.seconds) && +values.seconds > 0);
const root = mode === "tty" ? "24384_26731" : ["full","intro","cancel","changes"].includes(mode) ? "24384_22399" : "24384_22402";
const rate = mode === "full" || mode === "soak" ? "8" : mode === "intro" ? "1" : "0.5";
boot.search = new URLSearchParams({unit_refno: root, scope:"subtree", growth:"1", speed:rate, renderer});
function checked(p) {
  assert(p && isAbsolute(p));
  if(process.platform === "win32") {
    assert(/^[DE]:\\/i.test(resolve(p)) && /^[DE]:\\/i.test(realpathSync.native(p)));
    for(let item = resolve(p); dirname(item) !== item; item = dirname(item)) {
      assert(!lstatSync(item).isSymbolicLink(), "No junctions or symlinks in output paths");
    }
  }
  return p;
}
if(process.platform === "win32") {
  for(const dir of [process.env.TEMP, process.env.TMP, process.env.TMPDIR, tmpdir(), process.env.USERPROFILE,
      process.env.LOCALAPPDATA, process.env.APPDATA, dirname(out)]) checked(dir);
}
mkdirSync(out, {recursive:true});
checked(out);
assert.equal(readdirSync(out).length, 0, "Require an unused evidence directory");
const json = file => JSON.parse(readFileSync(file, "utf8").replace(/^\uFEFF/, ""));
const baseline = ["full","changes"].includes(mode) ? json(expected).versions.map(v => v.sesno) : undefined;
const scratch = mkdtempSync(join(checked(tmpdir()), "growth-browser-"));
const clean = () => {
  const base = checked(scratch);
  assert(dirname(resolve(base)) === resolve(tmpdir()));
  function verify(p) {
    const st = lstatSync(p);
    assert(!st.isSymbolicLink() && realpathSync.native(p).startsWith(realpathSync.native(base)+sep));
    if(st.isDirectory()) for(const item of readdirSync(p)) verify(join(p,item));
  }
  for(const item of readdirSync(base)) verify(join(base,item));
  rmSync(base,{recursive:true, maxRetries:5, retryDelay:300});
};
const errors = [], requests = [], pictures = [], samples = [], timeline = [];
let context, page, gpu = false, pass = false, trace = {}, started = Date.now();
const state = () => page.evaluate(() => JSON.parse(document.getElementById("rs-plant")?.dataset.history || "null"));
async function wait(fn, ms=90000, allowError=false) {
  const until = Date.now()+ms;
  let v;
  while(Date.now()<until) {
    v=await state();
    if(errors.length || (v?.error && !allowError)) throw Error(JSON.stringify({v,errors:errors.slice(-2)}));
    if(v && fn(v)) return v;
    await page.waitForTimeout(60);
  }
  throw Error("Timeout "+JSON.stringify(v));
}
async function shot(name) {
  const before = await state();
  await page.screenshot({path:join(out,name+".png"),timeout:60000});
  const after = await state();
  pictures.push({name,before,after});
}
const key = async k => {await page.keyboard.press(k);await page.waitForTimeout(160)};
const vTrack=s=>s.inline.bounds.track;
async function hit(key, fraction=.5){
  const r=(await state())?.inline?.bounds[key];
  assert(r, "Missing control "+key);
  await page.mouse.move(r[0]+r[2]*fraction, r[1]+r[3]/2);
  await page.waitForTimeout(renderer==="webgl2"?210:80);
  await page.mouse.down();await page.waitForTimeout(renderer==="webgl2"?180:50);
  await page.mouse.up();await page.waitForTimeout(renderer==="webgl2"?600:270);
}
const seek=(i,n=10)=>hit("track",i/(n-1));
async function skip(){
  if(!(await state()).frames) {
    if(!(await state()).inline.bounds.skip)await hit("more");
    if((await state()).inline.bounds.skip)await hit("skip");
    else {throw Error("Initial reveal control missing");}
  }
}
const stable = async (at) => wait(s=>!s.loading && !s.playing && s.displayed===at && s.tree===at && s.b===at && s.layerCount===1,160000);
async function pause() {
  if((await state()).playing) await key("Space");
  return wait(s=>!s.playing);
}
async function ttyRoutes() {
  if(!capture) return;
  const versions=json(join(capture,"versions.json"));
  const saves = [1215,1217,1219,1221];
  assert.deepEqual(versions.versions.map(v=>v.sesno),saves);
  const records = new Map(saves.map(at=>[at,json(join(capture,"frame-"+at+".json"))]));
  for (const [at,r] of records) {
    assert.equal(r.site,root);assert.equal(r.sesno,at);assert.equal(r.geometry.sesno,at);
    assert.equal(r.tree.revision,r.manifest.revision);
    const column=r.geometry.instances.find(p=>p.source_refno.replace("/","_")==="24384_26735");
    assert.equal(column?.world_transform.translation[0],({1217:498500,1219:501500,1221:498500})[at]);
  }
  await page.route("**/api/v1/**", async route=>{
    const u=new URL(route.request().url()), path=u.pathname.split("/api/v1/")[1], q=u.searchParams;
    const id=(q.get("refno")||"").replace("/","_"), at=Number(q.get("sesno")), r=records.get(at);
    const respond = data => route.fulfill({status:200, json:data});
    if(path==="node/versions" && id===root) return respond(versions);
    // Only the scoped version table was captured. Leave the optional root history empty.
    if(["element/versions","element/attribute-history"].includes(path) && id===root) {
      return respond({...versions,versions:[]});
    }
    if(id===root && r && path==="node/history-manifest"){
      // The captured responses had no base. Advertise no reuse and force every geometry read.
      assert(r.manifest.units.every(v=>!v.reuse_base));
      return respond({...r.manifest,base_sesno:Number(q.get("base_sesno"))||null});
    }
    if(id===root && r && path==="node/history-tree") return respond(r.tree);
    if(r && path==="model/history/geometry" && q.get("unit_refno")?.replace("/","_")===r.unit){
      assert.equal(q.get("manifest_revision"),r.manifest.revision);
      return respond(r.geometry);
    }
    if(id==="24384_26735" && r && r.properties && path==="element/attributes-at")return respond(r.properties);
    return route.continue();
  });
}
try {
  context = await chromium.launchPersistentContext(join(scratch,"profile"), {
    executablePath:chrome, headless:true, viewport:{width:1440,height:900}, downloadsPath:join(scratch,"downloads"),
    args:["--disable-background-networking","--no-first-run","--disable-breakpad","--disable-crash-reporter",
      "--disk-cache-dir="+join(scratch,"cache"), "--crash-dumps-dir="+join(scratch,"crashes"), ...(values.args||[])],
  });
  page=context.pages()[0]??await context.newPage();
  page.on("pageerror",e=>errors.push(String(e)));
  page.on("console",m=>{
    const msg=m.text();
    if(msg.includes("BrowserWebGpu"))gpu=true;
    if(/panicked at|validation error|quitting the application|caught rendering error/i.test(msg))errors.push(msg.slice(0,260));
  });
  page.on("response",r=>{
    const u=new URL(r.url());
    if(/\/(history-tree|history-manifest|attributes-at|attribute-diff|history\/geometry)$/.test(u.pathname))
      requests.push([u.pathname,u.searchParams.get("sesno"),r.status()]);
  });
  if(mode==="tty") await ttyRoutes();
  await page.addInitScript(()=>{
    const t=window.growthTrace={frames:[],changes:[],transitions:[],loops:0,syncErrors:0,empty:0,partial:0,seen:0,ready:0};
    let last,phase;
    const observe=()=>{
      const v=JSON.parse(document.getElementById("rs-plant")?.dataset.history||"null");
      if(!v?.growth)return;
      if(!v.inline?.active||v.inline.save!==v.displayed)t.syncErrors++;
      if(v.frames>0 && (v.displayed!==v.tree||v.displayed!==v.b||v.layerCount!==1))t.syncErrors++;
      if(v.readProgress?.[0]>0&&v.readProgress[0]<v.readProgress[1])t.ready++;
      if(v.phase==="empty"&&!v.visibleParts&&!v.frames)t.empty++;
      if(v.phase==="reveal"&&v.visibleParts>0&&v.visibleParts<v.totalParts&&!v.frames)t.partial++;
      if(v.frames===0&&last?.frames>0)t.loops++;
      if(v.frames>0 && v.frames!==last?.frames) {
        t.seen++;
        if(t.frames.length<1800)t.frames.push(v);
      }
      if(v.phase==="transition" && v.focusStart && v.focusPosition && t.transitions.length<3000)
        t.transitions.push([v.target,v.phaseProgress,v.focusPosition,v.focusStart]);
      if((phase!==v.phase || v.deltaReady&&!last?.deltaReady) && t.changes.length<3500)
        t.changes.push([v.phase,v.displayed,v.target,v.deltaReady,v.visibleParts,v.frames]);
      last=v;phase=v.phase;
    };
    new MutationObserver(observe).observe(document,{subtree:true,attributes:true,attributeFilter:["data-history"]});
  });
  await page.goto(boot.toString(),{waitUntil:"domcontentloaded", timeout:100000});
  const first=await wait(s=>s.confirm||s.phase==="empty"||s.phase==="reveal"||s.frames,260000);
  assert(first.growth && first.speed===Number(rate));
  assert.equal(gpu,renderer==="webgpu","backend fallback");
  if(first.confirm){
    assert.equal(first.confirm,521);
    await shot("confirm");await hit("confirm");
    await wait(s=>!s.confirm,10000);
  }
  if(mode==="full") {
    await wait(s=>s.frames>0,290000);
    let last=0,age=Date.now();
    for(;;){
      const v=await state();
      assert(v && !v.error && !errors.length);
      if(v.frames!==last){
        last=v.frames;age=Date.now();
        if(last%50===0)console.log("frame",last,v.displayed,v.reads);
      }
      if(v.phase==="ended")break;
      assert(Date.now()-age<150000,"playback stalled at "+last);
      await page.waitForTimeout(180);
    }
    trace=await page.evaluate(()=>window.growthTrace);
    const rows=trace.frames;
    assert.deepEqual(rows.map(v=>v.displayed),baseline);
    assert(rows.every(v=>v.inline.save===v.displayed));
    assert.equal(rows.length,499);assert.equal(trace.syncErrors,0);
    assert(rows.every((v,i)=>v.frames===i+1&&v.visibleParts===v.totalParts));
    assert(trace.partial>0 && trace.empty>0 && trace.ready>0);
    assert.equal(rows.reduce((n,v)=>n+v.units,0),261799);
    assert.equal(rows.at(-1).reads,1985);
    assert.equal(rows[0].nodes,2533);assert.equal(rows[0].totalParts,1982);
    const row=n=>rows.find(v=>v.displayed===n);
    for(const n of [10,15]){
      assert.equal(row(n).reads,521);
      assert(trace.changes.some(([phase,at,,ready])=>phase==="holding"&&at===n&&ready));
    }
    for(const n of [221,222]){assert.equal(row(n).changeKind,"reparented");assert.equal(row(n).spot,"24384_22403")}
    assert.deepEqual(row(221).owner,[...row(222).owner].reverse());
    assert(row(630).moved>0 && row(630).focusPosition);
    assert.equal(row(645).previous,644);
    assert(row(645).detail&&row(645).visibleParts<row(643).visibleParts);
    await shot("end");
  } else if(mode==="changes"){
    assert.equal(first.saves,499);
    await wait(s=>s.phase==="reveal"||s.frames,260000);
    await pause();
    if(!(await state()).frames)await skip();
    await stable(5);
    async function jump(at) {
      const i=baseline.indexOf(at);
      assert(i>0);
      await seek(i,baseline.length);
      const v=await stable(at);
      await page.waitForTimeout(500);
      return state();
    }
    const a=await jump(221);
    await shot("s221");
    await key("ArrowRight");
    const b=await stable(222);
    await page.waitForTimeout(420);
    await shot("s222");
    assert.equal(a.changeKind,"reparented");assert.equal(b.changeKind,"reparented");
    assert.deepEqual(a.owner,[...b.owner].reverse());
    await key("ArrowLeft");await stable(221);
    const prior=await jump(626);
    await shot("s626");
    for (const at of baseline.filter(n=>n>626 && n<=630)) {
      await key("ArrowRight");
      await stable(at);
    }
    const moved=await stable(630);
    assert(moved.moved>0 && moved.focusPosition);
    await page.waitForTimeout(480);await shot("s630");
    const before=await jump(643);
    await key("ArrowRight");
    await stable(645);
    await page.waitForTimeout(450);
    const deleted=await state();
    assert.equal(deleted.previous,644);assert(deleted.detail && deleted.visibleParts < before.visibleParts);
    await page.waitForTimeout(540);
    await shot("s645");
    timeline.push(a,b,prior,moved,before,deleted);
    await hit("change-24384_26496");
    await wait(s=>s.inline.ghost>0&&s.inline.previousGeometry===644,95000);
    await shot("deletion-ghost");await hit("previous");
    const split=await wait(s=>s.split && s.a===644 && s.b===645 && !s.loading,95000);
    assert.equal(split.tree,644);
    await page.waitForTimeout(600);await shot("before-removal");
    await hit("return");const restored=await stable(645);
    assert(restored.growth && !restored.split);
    assert(restored.detail && restored.spot===deleted.spot && restored.changeKind==="deleted");
    assert.equal(restored.spots,deleted.spots);
    await page.waitForTimeout(550);
    const shown=await state();
    assert(shown.marker && deleted.marker && shown.marker.every((v,i)=>Math.abs(v-deleted.marker[i])<0.002));
    trace=await page.evaluate(()=>window.growthTrace);
    assert.equal(trace.syncErrors,0,"an A/B scene was exposed as a movie save");
    await shot("restored");
    timeline.push(split,restored);
  } else if(mode==="intro") {
    await wait(s=>s.readProgress?.[0]>0&&s.readProgress[0]<s.readProgress[1]);await shot("loading");
    await wait(s=>s.phase==="empty"||s.phase==="reveal",250000);
    await wait(s=>s.phase==="reveal"&&s.visibleParts>100);
    await shot("early");
    await wait(s=>s.phase==="reveal"&&s.phaseProgress>0.42);
    const a=await pause();assert(!a.frames && a.visibleParts>0 && a.visibleParts<a.totalParts);
    await shot("middle");await page.waitForTimeout(1050);
    assert.equal((await state()).phaseProgress,a.phaseProgress);
    await skip();await stable(5);await shot("first");
    await key("ArrowRight");await stable(7);await key("ArrowRight");await stable(10);
    await wait(s=>s.deltaReady);await shot("s10");
    await key("ArrowRight");await stable(15);await wait(s=>s.deltaReady);await shot("s15");
    assert.equal((await state()).reads,521);
  } else if(mode==="tty"){
    assert.equal(first.saves,4);
    const rows=[1215,1217,1219,1221];
    for(const at of rows) {
      const v=await wait(v=>v.displayed===at&&!v.loading);
      assert.equal(v.tree,at);assert.equal(v.totalParts,at===1215?1:2);
      if(at!==1221)await pause();
      if(at>=1219){
        assert.equal(v.moved,1);assert.equal(v.spot,"24384_26735");
        assert.equal(v.focusPosition[0],at===1219?501500:498500);
        assert.equal(v.focusStart[0],at===1219?498500:501500);
      }
      await page.waitForTimeout(330);await shot("tty-"+at);timeline.push(v);
      if(at!==1221)await key("Space");
    }
    await wait(v=>v.phase==="ended");
    trace=await page.evaluate(()=>window.growthTrace);
    assert.deepEqual(trace.frames.map(v=>v.displayed),rows);
    for(const at of [1219,1221])assert(trace.transitions.some(([n,t,[x]])=>n===at&&t>0&&t<1&&x>498500&&x<501500));
  } else if(mode==="cancel"){
    await wait(s=>s.readProgress?.[0]>0 && s.readProgress[0]<s.readProgress[1]);
    await key("Escape");await page.waitForTimeout(1800);
    assert.equal(await state(),null);
  } else {
    await wait(s=>s.phase==="reveal"||s.frames>=1);
    if(mode!=="soak"){
      await pause();
      if(!(await state()).frames)await skip();
      await stable(5);
    } else {
      await wait(s=>s.frames>0);
      await pause();
    }
    assert.equal((await state()).saves,10);
    if(mode==="controls"){
      await key("Space");
      const transition=await wait(s=>s.phase==="transition" && s.target===10,90000);
      await pause();
      await seek(1);
      await stable(transition.target);
      await shot("paused-seek");
      await key("ArrowLeft");
      await stable(5);
    }
    if(mode==="retry"){
      const route="**/api/v1/node/history-manifest?**";
      await page.route(route,r=>r.abort("failed"));
      await seek(9);
      const failed=await wait(s=>s.error,30000,true);
      assert.equal(failed.displayed,5);assert.equal(failed.tree,5);await shot("failed");
      await page.unroute(route);await hit("retry");
      await wait(s=>s.displayed!==5&&!s.error&&!s.loading,40000,true);await shot("retried");
    } else {
      await hit("loop");await wait(s=>s.loop,12000);
      await seek(9);const last=await wait(s=>s.displayed!==5&&!s.loading&&!s.playing,140000);
      await shot("last");await key("Space");
      await wait(s=>!s.frames && (s.phase==="empty"||s.phase==="reveal"),30000);
      await wait(s=>s.displayed===5&&!s.loading,30000);
      await pause();
      await hit("full");
      await wait(s=>s.full,10000);
      await shot("fullscreen");await key("Escape");await wait(s=>!s.full);
      await seek(4);const mid=await wait(s=>s.displayed!==5&&!s.loading&&!s.playing);
      await shot("seek");await key("ArrowRight");const stepped=await wait(s=>s.displayed>mid.displayed&&!s.loading&&!s.playing);
      await key("ArrowLeft");await stable(mid.displayed);
      assert.equal((await state()).reads,stepped.reads,"adjacent frame should be reused");
      await page.setViewportSize({width:500,height:825});await page.waitForTimeout(1000);await shot("narrow");
      await page.setViewportSize({width:1440,height:900});await page.waitForTimeout(700);
      assert(last.displayed>mid.displayed);
      if(mode==="soak"){
        const cdp=await context.newCDPSession(page);
        const start=Date.now();let next=0;
        let lastHeapSample=0;
        for(let i=0;Date.now()-start<Number(values.seconds)*1000;i++){
          if(i%6===0){
            await pause();
            const [x,y,width,height]=vTrack(await state());
            await page.mouse.move(x+width*(i%8)/9,y+height/2);
            await page.mouse.down();
            await page.mouse.move(x+width*(1-(i%5)/10),y+height/2,{steps:7});
            await page.mouse.up();
            await wait(s=>!s.playing&&!s.loading);
            await key("Space");
          }
          await page.waitForTimeout(900);
          const v=await state();
          assert(v&&!v.error&&v.growth&&!errors.length);
          if(v.frames)assert(v.tree===v.displayed&&v.b===v.displayed);
          if(Date.now()-start>next) {
            // Independent post-collection samples distinguish live data from JS allocation churn.
            const gc = Date.now()-lastHeapSample >= 150000;
            if(gc){await cdp.send("HeapProfiler.collectGarbage");lastHeapSample=Date.now()}
            const mem=await cdp.send("Runtime.getHeapUsage");
            const dom=await cdp.send("Memory.getDOMCounters");
            samples.push({ms:Date.now()-start,gc,heap:mem.usedSize,backing:mem.backingStorageSize,nodes:dom.nodes,
              listeners:dom.jsEventListeners,frames:v.frames,session:v.displayed,parts:v.totalParts,cancelled:v.cancelled});
            console.log("sample",JSON.stringify(samples.at(-1)));next+=30000;
          }
        }
        trace=await page.evaluate(()=>window.growthTrace);
        assert.equal(trace.syncErrors,0);
        assert(trace.seen>10 && trace.loops>0);
        assert.equal(errors.length,0);
        await shot("soak-end");
      }
    }
  }
  if((await state())?.full)await key("Escape");
  if(await state())await key("Escape");
  await page.waitForTimeout(1500);assert.equal(await state(),null);assert.deepEqual(errors,[]);
  pass=true;console.log("PASS",mode,renderer,Date.now()-started);
} catch(e) {
  if(page)await shot("error").catch(()=>{});
  throw e;
} finally {
  try {
    if(page)trace=await page.evaluate(()=>window.growthTrace).catch(()=>trace);
    writeFileSync(join(out,"growth.json"),JSON.stringify({mode,renderer,gpu,pass,captured:!!capture,
      elapsed:Date.now()-started,root,pictures,trace,errors,requests,timeline,samples}));
  } finally {
    try {await context?.close()} finally {clean()}
  }
}
