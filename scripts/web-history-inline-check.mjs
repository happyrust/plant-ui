//! Interaction checks on the real workbench, using the hit bounds reported by egui.
// Run against an isolated AMS service. The output folder must be new.
import { createRequire } from "node:module";
import { parseArgs } from "node:util";
import { tmpdir } from "node:os";
import fs from "node:fs";
import path from "node:path";
import assert from "node:assert/strict";

const {chromium}=createRequire(import.meta.url)("playwright-core");
const {values}=parseArgs({options:{
 url:{type:"string"},chrome:{type:"string"},out:{type:"string"},mode:{type:"string",default:"link"},
 renderer:{type:"string",default:"webgpu"},args:{type:"string",multiple:true}
}});
const {url,chrome,out,mode,renderer:backend}=values;
assert(url&&chrome&&out&&path.isAbsolute(out)&&path.isAbsolute(chrome));
assert(["webgpu","webgl2"].includes(backend));
assert(["link","narrow","delete","fields","timeline","desktop","pair","scrub"].includes(mode));
const origin=new URL(url);
assert(["127.0.0.1","localhost"].includes(origin.hostname));
assert(!fs.existsSync(out),"Use a fresh evidence folder");
if(process.platform==="win32"){
 for(const dir of [process.env.TEMP,process.env.TMP,process.env.TMPDIR,tmpdir(),process.env.USERPROFILE,process.env.LOCALAPPDATA,process.env.APPDATA,path.dirname(out)]){
  assert(dir&&path.isAbsolute(dir)&&/^[DE]:\\/i.test(fs.realpathSync.native(dir)));
  for(let item=path.resolve(dir);path.dirname(item)!==item;item=path.dirname(item)){
   assert(!fs.lstatSync(item).isSymbolicLink(),"No junctions in scratch paths");
  }
 }
}
const tag=mode+"-"+backend;
const tmp=fs.realpathSync.native(tmpdir());
const root=fs.mkdtempSync(path.join(tmp,'version-browser-'));
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
let browser, page, gpu=false;
const errors=[],shots=[],reads=[];
const state=async()=>page.evaluate(()=>JSON.parse(document.querySelector('canvas')?.dataset.history||'null'));
const snap=async(name,delay=450)=>{await sleep(delay);let s=await state();shots.push([name,s]);await page.screenshot({path:path.join(out,name+'.png')});console.log(name,s?.displayed,s?.phase,s?.range,s?.windowCount,s?.rangePicker,s?.playing,s?.confirm)};
const wait=async(fn,ms=105000)=>{const stop=Date.now()+ms;let s;while(Date.now()<stop){s=await state();if(errors.length||s?.error)throw Error('failure '+JSON.stringify([errors,s]));if(s&&fn(s))return s;await sleep(85)}throw Error('timeout '+JSON.stringify(s))};
const click=async(x,y,d=360)=>{
 await page.mouse.move(x,y);
 await sleep(backend==='webgl2'?250:70);
 await page.mouse.down();await sleep(backend==='webgl2'?145:55);await page.mouse.up();
 await sleep(backend==='webgl2'?Math.max(d,730):d);
};
const key=async(k,d=290)=>{await page.keyboard.press(k);await sleep(d)};
const type=async(x,y,v)=>{await click(x,y,backend==='webgl2'?690:360);await key('Control+a',backend==='webgl2'?420:150);await page.keyboard.type(v,{delay:backend==="webgl2"?95:39});await sleep(backend==="webgl2"?750:310)};
async function control(name,x=.5,y=.5){
 const b=(await state())?.inline.bounds[name];
 assert(b, "missing inline control "+name);
 return [b[0]+b[2]*x,b[1]+b[3]*y];
}
const hit=async(name,x,y)=>click(...await control(name,x,y));
const fill=async(name,value)=>type(...await control(name),value);
const nav=async query=>{
 origin.search='renderer='+backend+'&'+query;
 await page.goto(origin.toString(),{waitUntil:'domcontentloaded',timeout:90000});
};
function cleanup(){
 const real=fs.realpathSync.native(root);assert(path.dirname(real)===tmp&&real===root);
 const verify=p=>{const s=fs.lstatSync(p);assert(!s.isSymbolicLink());if(s.isDirectory())for(let name of fs.readdirSync(p))verify(path.join(p,name))};
 verify(real);fs.rmSync(real,{recursive:true,maxRetries:5,retryDelay:300});
}
(async()=>{
 let pass=false;
 try{
 fs.mkdirSync(out);
 browser=await chromium.launchPersistentContext(path.join(root,'profile'),{executablePath:chrome,headless:true,viewport:{width:1440,height:900},downloadsPath:path.join(root,'downloads'),args:['--disable-breakpad','--disable-crash-reporter','--disable-background-networking','--no-first-run','--disk-cache-dir='+path.join(root,'cache'),'--crash-dumps-dir='+path.join(root,'dumps'),...(values.args||[])]});
 page=browser.pages()[0]??await browser.newPage();
 page.on('pageerror',e=>errors.push(String(e)));
 page.on('console',m=>{const text=m.text(); if(text.includes('BrowserWebGpu'))gpu=true;if(/panicked at|quitting the application|validation error|caught rendering error/i.test(text))errors.push(text.slice(0,250))});
 page.on('response',r=>{let u=new URL(r.url()); if(/history-manifest|history-tree|history\/geometry|node\/versions|attribute-diff/.test(u.pathname))reads.push([u.pathname,u.searchParams.get('sesno'),r.status()])});
 await page.addInitScript(()=>{
  window.records=[];let last="";
  new MutationObserver(()=>{let s=JSON.parse(document.querySelector('canvas')?.dataset.history||'null');if(!s)return;
   let k=[s.displayed,s.phase,s.frames,s.playing,s.confirm,s.rangePicker,s.target,s.loop].join("/");
   if(last!==k){window.records.push(s);last=k}
  }).observe(document,{attributes:true,attributeFilter:['data-history'],subtree:true})
 });
 const branch='unit_refno=24384_22402&scope=subtree',site='unit_refno=24384_22399&scope=subtree';
 const row="24384_22403";
 const rect=(s,name)=>{const r=s.inline.bounds[name];assert(r,"missing "+name);return r;};
 const stable=at=>wait(s=>s.displayed===at&&!s.loading&&s.tree===at&&s.b===at&&s.inline.save===at,180000);
 const inside=(r,inner)=>{assert(r[0]<=inner[0]+1&&r[1]<=inner[1]+1&&r[0]+r[2]+1>=inner[0]+inner[2]&&r[1]+r[3]+1>=inner[1]+inner[3],JSON.stringify([r,inner]))};
 const close=async()=>{await hit('close');await sleep(1200);assert.equal(await state(),null)};
 const split=async()=>{
   await hit('savesTab');await wait(v=>v.records&&v.inline.bounds.compare);await sleep(600);await snap("records");await hit('compare');
   await wait(v=>v.a===221&&v.b===222&&v.split&&!v.loading);
   await snap('split');await hit('A');await wait(v=>v.side==='A'&&!v.split&&v.tree===221);
   await hit('B');await wait(v=>v.side==='B'&&!v.split&&v.tree===222);
   await hit('split');await wait(v=>v.split);
   await hit('return');await stable(222);await snap('returned');
 };
 const desktop=async()=>{
   const s=await state();
   assert(s.inline.active && s.inline.save===s.displayed);
   const work=rect(s,'workspace'),v=rect(s,'viewport'),side=rect(s,'historyPane'),tree=rect(s,'treePane');
   assert(work[1]>50 && work[3]+work[1]<page.viewportSize().height);
   inside(work,v);inside(v,rect(s,'transport'));inside(v,rect(s,'track'));
   assert(tree[0]+tree[2]<=v[0] && v[0]+v[2]<=side[0]);
   await snap("workbench");
 };
 if(mode==="delete" || mode==="fields"){
   const at=mode==="delete"?645:15;
   await nav(site+"&playback=1&cursor="+at);
   const first=await wait(s=>s.confirm||s.displayed,220000);
   if(first.confirm)await hit('confirm');
   await stable(at);await desktop();
   if(mode==="delete") {
     await hit("change-24384_26496");const ghost=await wait(v=>v.inline.ghost>0,95000);
     assert.equal(ghost.inline.previousGeometry,644);assert.equal(ghost.previous,644);
     assert.equal(ghost.selection,"24384_26496");assert.equal(ghost.tree,645);
     await snap("deleted");await hit("focus");await snap("located");
     await hit("previous");const pair=await wait(v=>v.a===644&&v.b===645&&v.split&&!v.loading);
     assert.equal(pair.tree,644);await snap("compare");await hit("return");const restored=await stable(645);
     assert.equal(restored.selection,"24384_26496");await wait(v=>v.inline.ghost>0,65000);
     await hit("deselect");await wait(v=>!v.selection&&!v.inline.ghost);await snap("restored");
   } else {
     await hit("change-24384_24776");await wait(v=>v.inline.detail==="24384_24776"&&v.deltaReady);
     await snap("attributes");
   }
 } else {
   await nav(branch+"&playback=1&cursor=222&compare_a=221&compare_b=222");
   await stable(222);await sleep(500);await desktop();
   if(mode==="link"){
     const before=await state();
     await hit("change-"+row);
     const selected=await wait(s=>s.selection===row && s.deltaReady && s.inline.detail===row,16000);
     assert(!selected.playing && !selected.records);
     assert.deepEqual(selected.inline.camera,before.inline.camera);
     await snap("selected");
     await hit("deselect");await wait(s=>!s.selection);
     const [vx,vy,vw,vh]=rect(await state(),"viewport");
     await click(vx+vw/2,vy+vh*.42);await wait(s=>s.selection===row&&s.inline.detail===row,25000);
     await snap("picked");await hit("deselect");await wait(s=>!s.selection);
     await hit("node-"+row);await wait(s=>s.selection===row&&s.deltaReady);await snap("tree-selected");
     await fill("changeFilter","no-match");
     const filtered=await wait(s=>s.inline.matched===0,12000);
     assert.equal(filtered.windowCount,10);
     await key("ArrowLeft");assert.equal((await state()).displayed,222,"text editing must not seek");
     await key("Control+a");await key("Backspace");await key("Escape");await sleep(500);
     assert(await state(),"Escape while editing should keep playback open");
     await hit("savesTab");await snap("saves");await hit("save-221");await stable(221);
     await hit("changesTab");await snap("changes");
     await hit("next");await stable(222);
     await hit("closePanel");await wait(v=>!v.inline.bounds.historyPane);
     await snap("collapsed");await hit("panel");await wait(v=>v.inline.bounds.historyPane);
     await hit("projection");await wait(v=>v.inline.projection);await snap("ortho");
     await hit("projection");await wait(v=>!v.inline.projection);
   } else if(mode==="narrow"){
      for(const width of [1366,1000,780,390]){
        await page.setViewportSize({width,height:820});
        // WebGL2 can present the previous canvas dimensions for several redraws.
        // Synchronize on layout, then independently assert panel visibility.
        const s=await wait(v=>Math.abs(v.inline.bounds.workspace[2]-width)<1,30000);
        inside(rect(s,"viewport"),rect(s,"transport"));
        await snap("w"+width);
        if(width<1000) {
          assert(!s.inline.bounds.treePane&&!s.inline.bounds.historyPane);
          await hit("panel");await wait(s=>s.inline.bounds.historyPane,8000);await snap("drawer"+width);
          await hit("closePanel");await wait(s=>!s.inline.bounds.historyPane,8000);
          await hit("tree");await wait(s=>s.inline.bounds.treePane,16000);await key("Escape");
          await wait(s=>!s.inline.bounds.treePane,16000);
          await hit("range");await wait(s=>s.rangePicker,16000);await snap("range"+width);await key("Escape");
          await wait(s=>!s.rangePicker,16000);
        }
      }
   } else if(mode==="pair") {await split();}
   else if(mode==="scrub"||mode==="timeline"){
     const before=await state();const start=await control("track",.01),end=await control("track",.995);
     await page.mouse.move(...start);await sleep(160);await page.mouse.down();await sleep(120);await page.mouse.move(...end,{steps:10});await page.mouse.up();
     const after=await stable(287);assert.deepEqual(after.inline.camera,before.inline.camera);assert(!after.playing);
     await snap("dragged");await key("Home");await stable(5);await key("End");await stable(287);
     await hit("track",3/9);await stable(222);await hit("speed");await hit("speed-4");
     await hit("play");await wait(s=>s.playing||s.displayed!==222);await wait(s=>s.phase==="ended",40000);
     await snap("end");
   }
 }
 const trace=await page.evaluate(()=>window.records);
 for(const s of trace)if(s.displayed && s.layerCount===1)assert(s.displayed===s.tree&&s.b===s.displayed&&s.inline.save===s.displayed);
 await close();
 assert.equal(gpu,backend==='webgpu');assert.deepEqual(errors,[]);
 pass=true;console.log("PASS",tag)
 }catch(e){console.error(e);if(page)await snap("error").catch(()=>{});process.exitCode=1}
 finally{
 try{const frames=await page?.evaluate(()=>window.records).catch(()=>[]);if(fs.existsSync(out))fs.writeFileSync(path.join(out,"results.json"),JSON.stringify({mode,backend,pass,gpu,frames,shots,reads,errors}));}
 finally{try{await browser?.close()}finally{cleanup()}}
 }
})().catch(e=>{console.error(e);process.exitCode=1});
