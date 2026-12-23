import { openHistoryBrowser } from "./web-history-browser.mjs";
import {readFileSync,writeFileSync} from "node:fs";
import {join,isAbsolute} from "node:path";
import {strict as assert} from "node:assert";
import {parseArgs} from "node:util";
const {values}=parseArgs({options:{
  url:{type:"string"},out:{type:"string"},chrome:{type:"string"},mode:{type:"string",default:"pair"},
  renderer:{type:"string",default:"webgl2"},expected:{type:"string"},args:{type:"string",multiple:true}
}});
const {url,out,chrome,mode,renderer,expected}=values;
assert(url&&out&&chrome&&isAbsolute(out),"Provide --url, --chrome and an absolute --out");
const origin=new URL(url);
assert(["localhost","127.0.0.1"].includes(origin.hostname),"Use an isolated local history server");
assert(["pair","playback","soak","recovery"].includes(mode));
assert(["webgl2","webgpu"].includes(renderer));
const target=mode==="playback"?"24384_22399":"24384_22402";
origin.search=new URLSearchParams({unit_refno:target,scope:"subtree",cursor:mode==="playback"?"5":"222",
  playback:"1",compare_a:"221",compare_b:"222",renderer});
const browser=await openHistoryBrowser(values);
const {page,errors,state,hit:control,click,shot}=browser;
const history=[],reads=[];
page.on("response",res=>{
  const u=new URL(res.url());
  if(/\/(history-tree|history-manifest|attributes-at|attribute-diff|history\/geometry)$/.test(u.pathname)){
    reads.push([u.pathname,u.searchParams.get("sesno"),res.status()]);
  }
});
const wait=(predicate,ms=180000)=>browser.wait(predicate,ms,mode==="recovery");
// Reparenting can leave only a thin tube in one pane. Use the actual
// rendered pixels so both picks exercise geometry rather than the background.
async function geometryPixel(side) {
  const {inline}=await state();
  const bounds=inline.bounds["view"+side];
  const png=await page.screenshot();
  return page.evaluate(async ({png,bounds})=>{
    const img=await createImageBitmap(await (await fetch("data:image/png;base64,"+png)).blob());
    const c=new OffscreenCanvas(img.width,img.height);
    const ctx=c.getContext("2d");ctx.drawImage(img,0,0);
    const {data}=ctx.getImageData(0,0,img.width,img.height);
    const [x,y,w,h]=bounds;
    let best=null;
    for(let j=Math.round(y+h*.25);j<y+h*.70;j++){
      for(let i=Math.round(x+0.15*w);i<x+.85*w;i++){
        const offset=4*(j*img.width+i);
        const [r,g,b]=[data[offset],data[offset+1],data[offset+2]];
        if(Math.max(r,g,b)-Math.min(r,g,b)<35||Math.min(r,g,b)>165)continue;
        const score=(i-x-w*.5)**2+(j-y-h*.43)**2;
        if(!best||score<best.score)best={score,x:i,y:j};
      }
    }
    if(!best)throw new Error("No rendered geometry in the requested side");
    return [best.x,best.y];
  },{png:png.toString("base64"),bounds});
}
try{
  await page.goto(origin.toString(),{waitUntil:"domcontentloaded",timeout:90000});
  const first=await wait(s=>s.confirm||s.displayed);
  if(first.confirm){await control("confirm");}
  await wait(s=>s.displayed&&!s.loading,250000);
  await page.waitForTimeout(2500);
  await shot("loaded");
  assert.equal(browser.gpu,renderer==="webgpu","unexpected renderer fallback");
  if(mode==="pair"){
    await control("savesTab");await control("compare");
    await wait(s=>s.split&&s.a===221&&s.b===222&&!s.loading);
    await page.waitForTimeout(2000);await shot("split");
    for(const [side,sesno] of [["A",221],["B",222]]){
      await click(...await geometryPixel(side));
      const s=await wait(s=>s.side===side&&s.properties===sesno,20000);
      assert.equal(s.tree,sesno);history.push(s);await shot(side);
    }
    await page.setViewportSize({width:780,height:880});await page.waitForTimeout(2000);await shot("narrow");
    await page.setViewportSize({width:1440,height:900});await page.waitForTimeout(1200);
    await control("return");await wait(s=>s.b===222&&s.layerCount===1&&!s.loading);
  }else if(mode==="playback"){
    assert(expected,"Use --expected=<verified node/versions response>");
    const baseline=JSON.parse(readFileSync(expected,"utf8").replace(/^\uFEFF/,"")).versions.map(v=>v.sesno);
    const first=await state();assert.equal(first.saves,baseline.length);assert.equal(first.displayed,baseline[0]);
    await page.evaluate(()=>{
      const canvas=document.querySelector("canvas");window.historyFrames=[];
      const capture=()=>{
        const s=JSON.parse(canvas.dataset.history||"null");
        if(!s?.frames){window.historyFrames=[];return;}
        if(s.frames!==window.historyFrames.at(-1)?.frames)window.historyFrames.push(s);
      };
      capture();new MutationObserver(capture).observe(canvas,{attributes:true,attributeFilter:["data-history"]});
    });
    await control("play");await wait(s=>s.growth&&s.frames>0,240000);
    let seen=0;
    while(seen<baseline.length){
      const next=await wait(s=>s.frames>seen,120000);
      const batch=await page.evaluate(i=>window.historyFrames.slice(i),seen);
      for(const row of batch){
        assert.equal(row.displayed,baseline[seen]);assert.equal(row.tree,row.displayed);
        assert.equal(row.b,row.displayed);assert.equal(row.layerCount,1);
        history.push(row);seen++;
      }
      if(next.frames%25===0)console.log("verified",seen);
    }
    assert.equal(seen,baseline.length);await shot("last");
  }else if(mode==="recovery"){
    await page.route("**/api/v1/node/history-manifest?**",route=>route.abort("failed"));
    await control("first");
    const failed=await wait(s=>s.error,20000);
    assert.equal(failed.displayed,222);assert.equal(failed.tree,222);
    await shot("failed");await page.unroute("**/api/v1/node/history-manifest?**");
    await control("first");await page.waitForTimeout(500);
    await wait(s=>s.displayed===5&&!s.error);await shot("recovered");
  }else{
    const start=Date.now();
    for(let i=0;Date.now()-start<605000;i++){
      await control("track",((i*7)%10)/9);
      await page.waitForTimeout(750);const s=await state();
      assert(s&&!s.error);assert.equal(s.tree,s.displayed);history.push(s);
    }
    assert(new Set(history.map(s=>s.displayed)).size>=3);
  }
  await page.keyboard.press("Escape");await browser.exitHistory();
  assert.equal(await state(),null);assert.deepEqual(errors,[]);
  await shot("exit");console.log("PASS",mode,renderer,history.length);
}finally{
  try {writeFileSync(join(out,"history.json"),JSON.stringify({mode,renderer,gpu:browser.gpu,history,reads,errors}));}
  finally {await browser.close();}
}
