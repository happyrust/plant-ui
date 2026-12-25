// Browser acceptance on a fresh on-demand directory. Each run owns one empty cache.
import { parseArgs } from "node:util";
import { join } from "node:path";
import { writeFileSync } from "node:fs";
import assert from "node:assert/strict";
import { openHistoryBrowser } from "./web-history-browser.mjs";

const { values } = parseArgs({ options: {
  url: {type:"string"}, chrome:{type:"string"}, out:{type:"string"},
  args:{type:"string",multiple:true}, renderer:{type:"string",default:"webgl2"},
  mode:{type:"string",default:"direct"}, a:{type:"string",default:"709"},
  b:{type:"string",default:"711"}, unit:{type:"string",default:"24384/2506"},
}});
const {url, mode, a, b, unit, out, renderer} = values;
const site = new URL(url);
assert(["localhost","127.0.0.1"].includes(site.hostname));
assert(["direct","replay","self","equipment","time"].includes(mode));
assert(Number(a)>0 && Number(a)<Number(b));
const read = async path => {
  const r = await fetch(new URL("/api/v1/history-archive/"+path, site), {redirect:"error"});
  assert.equal(r.status,200);
  return r.json();
};
const catalog = await read("catalog");
assert(catalog.on_demand && !catalog.offline);
const g = catalog.generations.find(x=>x.current);
assert(g && g.sites.length===1);
const initial = await read("status");
assert.deepEqual(initial.jobs, []);
assert.deepEqual(initial.on_demand.routes, [], "Use a fresh on-demand directory");
const browser = await openHistoryBrowser(values);
const {page,wait,hit,shot,errors,key} = browser;
const requests=[], failures=[], frames=[];
page.on("response",res=>{
  const u=new URL(res.url()), q=u.searchParams;
  if (res.status()>=400 && u.pathname!=="/favicon.ico") failures.push([u.pathname,res.status()]);
  if (u.pathname.startsWith("/api/v1/")) requests.push({
    path:u.pathname, sesno:q.get("sesno"), unit:q.get("unit_refno"), a:q.get("a"), b:q.get("b"),
    status:res.status(), cache:res.headers()["x-history-cache"],
  });
});
await page.route("**/*",route=>{
  const req=route.request(), u=new URL(req.url());
  if (!["http:","https:"].includes(u.protocol)) return route.continue();
  const history=/^\/api\/v1\/(element|node|model\/history)\//.test(u.pathname);
  if (u.origin!==site.origin || req.method()!=="GET" || (history &&
      (u.searchParams.get("archive_revision")!==g.revision ||
       u.searchParams.get("generation")!==g.generation))) {
    failures.push(["unexpected",u.pathname]);
    return route.abort();
  }
  return route.continue();
});
const capture = async (name,s) => {
  await browser.painted();
  await shot(name);
  frames.push({name,saves:s.saves,units:s.units,nodes:s.nodes,meshes:s.meshCount,displayed:s.displayed,
    previous:s.previous,tree:s.tree,side:s.side,summary:s.summary,split:s.split,a:s.a,b:s.b,cache:(await read("status")).on_demand});
};
let passed=false;
try {
  site.search=new URLSearchParams({renderer,history_source:"archive",generation:g.generation,
    dbnum:String(g.dbnum),unit_refno:g.sites[0].refno,scope:mode==="self"?"self":"subtree",compare_a:a,compare_b:b,
    ...(["direct","equipment","time"].includes(mode)?{compare_autorun:"1"}:{playback:"1",cursor:mode==="self"?"6":b})});
  await page.goto(site.href,{waitUntil:"domcontentloaded",timeout:90000});
  if (mode==="self") {
    const own=await wait(s=>s.confirm||(s.displayed===6&&s.tree===6&&!s.loading),200000);
    await capture("own",own);
    assert(!own.confirm);
    assert.equal(own.units,0);
    assert.equal(own.nodes,1);
    assert.equal(own.meshCount,0);
    assert(!requests.some(r=>r.path.endsWith("/geometry")));
    await hit("showSubtree");
    const confirm=await wait(s=>s.confirm||s.units===110,150000);
    if(confirm.confirm){
      assert.equal(confirm.confirm,110);
      assert(!requests.some(r=>r.path.endsWith("/geometry")));
      await hit("confirm");
    }
    const full=await wait(s=>s.tree===6&&s.units===110&&!s.loading,200000);
    await capture("subtree",full);
    assert.equal(full.previous,5);
    assert.equal(full.nodes,3265);
    const geo=requests.filter(r=>r.path.endsWith("/geometry"));
    assert.equal(geo.length,110);
    assert(geo.every(r=>r.sesno==="6"));
  } else if(mode==="equipment") {
    assert.equal(a,"644");
    assert.equal(b,"645");
    await wait(s=>s.split&&!s.loading&&s.a===644&&s.b===645,200000);
    for(const [side,saved,total] of [["A",644,2585],["B",645,2575]]){
      await hit(side);
      const frame=await wait(s=>!s.split&&s.side===side&&s.tree===saved,90000);
      await capture("equipment-"+side,frame);
      assert.equal(frame.inline.save,saved);
      assert.equal(frame.nodes,total);
      assert.equal(frame.previous,saved-1);
    }
  } else if(mode==="time") {
    await wait(s=>s.split&&!s.loading&&s.a===Number(a)&&s.b===Number(b),200000);
    await hit("savesTab");
    const fields=await wait(s=>s.records&&s.inline?.bounds?.compare,20000);
    if(fields.inline.bounds.timeInput) await hit("timeInput");
    else {
      const [,top,,height]=fields.inline.bounds.compare;
      await browser.click(fields.inline.bounds.historyPane[0]+73,top+height+16);
    }
    await page.keyboard.type("2026-08-11T03:49:16Z",{delay:35});
    await page.keyboard.press("Enter");
    const change=await wait(s=>s.confirm||s.tree===201,180000);
    if(change.confirm) await hit("confirm");
    const frame=await wait(s=>s.tree===201&&!s.split&&!s.loading,200000);
    await capture("single",frame);
    assert(!frame.summary&&frame.a==null);
    assert.equal(frame.previous,200);
    assert.equal(frame.inline.save,201);
    assert(requests.some(r=>r.path.endsWith("/resolve")&&r.status===200));
  } else if (mode==="direct") {
    const ready=await wait(s=>s.split&&!s.loading&&s.a===Number(a)&&s.b===Number(b),200000);
    await capture("compare",ready);
    assert.equal(ready.units,1);
    assert(ready.meshCount>0);
    assert(requests.some(r=>r.path.endsWith("/diff-summary")&&r.a===a&&r.b===b));
    const geo=requests.filter(r=>r.path.endsWith("/geometry"));
    assert.deepEqual(geo.map(r=>[r.sesno,r.unit.replace("_","/"),r.cache]),
      [[a,unit,"miss"],[b,unit,"miss"]]);
  } else {
    const start=await wait(s=>s.confirm||s.displayed,200000);
    if(start.confirm){
      assert(!requests.some(r=>r.path.endsWith("/geometry")));
      await capture("confirm",start);
      await hit("confirm");
    }
    const loaded=await wait(s=>s.displayed===Number(b)&&!s.loading&&s.tree===s.displayed,200000);
    assert(loaded.units>0&&loaded.nodes>0&&loaded.meshCount>0);
    await capture("scene",loaded);
    const geo=requests.filter(r=>r.path.endsWith("/geometry"));
    assert.equal(geo.length,loaded.units);
    assert(geo.every(r=>r.sesno===b&&r.cache==="miss"));
    await key("Home");
    const first=await wait(s=>!s.loading&&s.displayed&&s.displayed<Number(b)&&s.tree===s.displayed,180000);
    await capture("first",first);
    await hit("play");
    const next=await wait(s=>s.displayed>first.displayed&&!s.loading&&s.tree===s.displayed,180000);
    if(next.playing) await key("Space");
    await capture("playing",next);
  }
  assert.equal(browser.gpu,renderer==="webgpu");
  assert.deepEqual((await read("status")).jobs,[]);
  assert.deepEqual(errors,[]);
  assert.deepEqual(failures,[]);
  passed=true;
} finally {
  writeFileSync(join(out,"demand-report.json"),JSON.stringify({passed,mode,renderer,
    before:initial.on_demand,requests,failures,errors,frames},null,2));
  await browser.close();
}
