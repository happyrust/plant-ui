//! Interaction checks on the real workbench, using the hit bounds reported by egui.
// Run against an isolated AMS service. The output folder must be new.
import { openHistoryBrowser, recordHistory } from "./web-history-browser.mjs";
import { parseArgs } from "node:util";
import fs from "node:fs";
import path from "node:path";
import assert from "node:assert/strict";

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
const tag=mode+"-"+backend;
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
const browser=await openHistoryBrowser(values);
const {page, state, wait, click, key, hit, control, errors, painted}=browser;
const shots=[],reads=[];
const snap=async(name,delay=0)=>{
 if(delay)await sleep(delay);
 await painted();
 const s=await state();
 shots.push([name,s]);
 await browser.shot(name);
 console.log(name,s?.displayed,s?.phase,s?.range,s?.windowCount,s?.rangePicker,s?.playing,s?.confirm);
};
const type=async(x,y,v)=>{
 await click(x,y);
 await key('Control+a');
 await page.keyboard.type(v,{delay:backend==="webgl2"?95:39});
 await painted();
};
const fill=async(name,value)=>type(...await control(name),value);
const nav=async query=>{
 origin.search='renderer='+backend+'&'+query;
 await page.goto(origin.toString(),{waitUntil:'domcontentloaded',timeout:90000});
};
let pass=false;
try{
 page.on('response',r=>{let u=new URL(r.url()); if(/history-manifest|history-tree|history\/geometry|node\/versions|attribute-diff/.test(u.pathname))reads.push([u.pathname,u.searchParams.get('sesno'),r.status()])});
 await recordHistory(page);
 const branch='unit_refno=24384_22402&scope=subtree',site='unit_refno=24384_22399&scope=subtree';
 const row="24384_22403";
 const rect=(s,name)=>{const r=s.inline.bounds[name];assert(r,"missing "+name);return r;};
 const stable=at=>wait(s=>s.displayed===at&&!s.loading&&s.tree===at&&s.b===at&&s.inline.save===at,180000);
 const inside=(r,inner)=>{assert(r[0]<=inner[0]+1&&r[1]<=inner[1]+1&&r[0]+r[2]+1>=inner[0]+inner[2]&&r[1]+r[3]+1>=inner[1]+inner[3],JSON.stringify([r,inner]))};
 const close=async()=>{await hit('close');await browser.exitHistory();assert.equal(await state(),null)};
 const split=async()=>{
   await hit('savesTab');await wait(v=>v.records&&v.inline.bounds.compare);await snap("records");await hit('compare');
   await wait(v=>v.a===221&&v.b===222&&v.split&&!v.loading);
   await snap('split');
   const before=await state();
   const [x,y]=await control('divider');
   const width=rect(before,'viewport')[2];
   const move=async fraction=>{
     await page.mouse.move(x+width*fraction,y,{steps:5});
     const next=await wait(s=>Math.abs(rect(s,'viewA')[2]+1-width*(.5+fraction))<2,15000);
     assert(Math.abs(rect(next,'viewB')[2]+1-width*(.5-fraction))<2);
     assert.deepEqual(next.inline.camera,before.inline.camera);
     assert.equal(next.selection,before.selection);
   };
   await page.mouse.move(x,y);await painted();await page.mouse.down();await painted();
   await move(-.12);await move(.12);await page.mouse.up();await painted();
   await snap('resized');
   await hit('A');const single=await wait(v=>v.side==='A'&&!v.split&&v.tree===221&&!v.inline.bounds.divider);
   assert.equal(rect(single,'viewA')[2],width);
   await hit('B');await wait(v=>v.side==='B'&&!v.split&&v.tree===222);
   await hit('split');await wait(v=>v.split&&v.inline.bounds.divider);
   assert(Math.abs((await control('divider'))[0]-x-width*.12)<2);
   const [gripX,gripY]=await control('divider');
   await page.mouse.move(gripX,gripY);await painted();
   await page.mouse.dblclick(gripX,gripY,{delay:50});
   await wait(v=>Math.abs(rect(v,'viewA')[2]-rect(v,'viewB')[2])<2,15000);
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
   await stable(222);await painted();await desktop();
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
     await key("Control+a");await key("Backspace");
     await wait(v=>v.inline.matched===v.inline.changes && v.inline.matched>0,20000);
     await key("Escape");await painted();
     assert(await state(),"Escape while editing should keep playback open");
     await hit("savesTab");await snap("saves");await hit("save-221");await stable(221);
     await hit("changesTab");await snap("changes");
     await hit("next");await stable(222);
     await hit("closePanel");await wait(v=>!v.inline.bounds.historyPane);
     await snap("collapsed");await hit("panel");await wait(v=>v.inline.bounds.historyPane);
     await hit("projection");await wait(v=>v.inline.projection);await snap("ortho");
     await hit("projection");await wait(v=>!v.inline.projection);
   } else if(mode==="narrow"){
      for(const width of [1600,1366,1000,780,390]){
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
 assert.equal(browser.gpu,backend==='webgpu');assert.deepEqual(errors,[]);
 pass=true;console.log("PASS",tag)
 }catch(e){console.error(e);if(page)await snap("error").catch(()=>{});process.exitCode=1}
 finally{
 try{const frames=await page?.evaluate(()=>window.records).catch(()=>[]);if(fs.existsSync(out))fs.writeFileSync(path.join(out,"results.json"),JSON.stringify({mode,backend,pass,gpu:browser.gpu,frames,shots,reads,errors}));}
 finally{await browser.close()}
}
