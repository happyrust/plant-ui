//! Reproduce the PlantUI version menu, inclusive time range and bounded growth playback.
// Run against an isolated AMS service. The output folder must be new.
import { openHistoryBrowser, recordHistory } from "./web-history-browser.mjs";
import { parseArgs } from "node:util";
import fs from "node:fs";
import path from "node:path";
import assert from "node:assert/strict";

const {values}=parseArgs({options:{
 url:{type:"string"},chrome:{type:"string"},out:{type:"string"},mode:{type:"string",default:"flow"},layout:{type:"string",default:"floating"},
 renderer:{type:"string",default:"webgpu"},args:{type:"string",multiple:true}
}});
const {url,chrome,out,mode,renderer:backend}=values;
assert(url&&chrome&&out&&path.isAbsolute(out)&&path.isAbsolute(chrome));
assert(["webgpu","webgl2"].includes(backend));
assert(["site","bounds","single","loop","flow","start","compare","date","points","tree","tree-direct","compact","full-link"].includes(mode));
const origin=new URL(url);
assert(["127.0.0.1","localhost"].includes(origin.hostname));
const tag=mode+"-"+backend;
assert(["floating","hybrid","docked"].includes(values.layout));
const sleep=ms=>new Promise(r=>setTimeout(r,ms));
const browser=await openHistoryBrowser(values);
const {page, state, wait, click, key, hit, control, errors, liveClick, liveControl, painted}=browser;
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
 if(mode==='site'){
  await nav(site+'&growth=1&from_save=626&to_save=630&speed=2');
  let s=await wait(v=>v.confirm||v.frames||v.phase==='ended');
  assert.equal(s.windowCount,3);
  await snap('confirm');if(s.confirm)await hit('confirm');
  await wait(s=>s.phase==='ended',400000);await snap('end');
  let trace=await page.evaluate(()=>window.records);const rows=trace.filter((v,i)=>v.frames>0&&v.frames!==trace[i-1]?.frames);
  assert.deepEqual(rows.map(v=>v.displayed),[626,628,630]);
  assert(rows.every(v=>v.displayed===v.b&&v.b===v.tree));
  assert(!trace.some(v=>v.phase==='empty'||v.phase==='reveal'));
  assert(reads.filter(v=>v[1]).every(v=>[626,628,630].includes(+v[1])));
  await key('ArrowRight');assert.equal((await state()).displayed,630);
  await key('ArrowLeft');await wait(v=>v.displayed===628&&!v.loading);await snap('step');
 }else if(mode==='bounds'){
  await nav(branch+'&growth=1&from_save=221&to_save=224&speed=2');
  await wait(s=>s.phase==='ended');await snap('end');
  let trace=await page.evaluate(()=>window.records);const rows=trace.filter((v,i)=>v.frames>0&&v.frames!==trace[i-1]?.frames);
  console.log('rows',rows.map(r=>r.displayed));
  assert.deepEqual(rows.map(r=>r.displayed),[221,222,223,224]);
  await key('ArrowLeft');await wait(s=>s.displayed===223&&!s.loading);await snap('prev');
  await hit('range');await wait(s=>s.rangePicker);await snap('range');
  await page.setViewportSize({width:390,height:820});await snap('small',1400);
 }else if(mode==='single'){
  await nav(branch+'&growth=1&from_save=222&to_save=222&speed=8');
  const last=await wait(s=>s.phase==='ended');assert.equal(last.frames,1);assert.equal(last.displayed,222);assert.equal(last.windowCount,1);
  await key('ArrowLeft');await key('ArrowRight');assert.equal((await state()).displayed,222);await snap('single');
  await key('Space');await wait(s=>s.playing||s.phase==='ended');await sleep(1000);assert.equal((await state()).displayed,222);
  assert(reads.filter(a=>a[1]).every(a=>a[1]==='222'));
 }else if(mode==='loop'){
  await nav(branch+'&growth=1&from_save=221&to_save=224&speed=4');
  await wait(s=>s.phase==='ended');

   await hit('loop');await wait(s=>s.loop);await key('Space');
   await page.waitForFunction(()=>window.records.filter((v,i,a)=>v.frames&&v.frames!==a[i-1]?.frames).length>=7,null,{timeout:45000});
   await snap('loop');
   let trace=await page.evaluate(()=>window.records);let commits=trace.filter((v,i)=>v.frames&&v.frames!==trace[i-1]?.frames).map(x=>x.displayed);
   console.log('loop commits',commits);assert(commits.length>=6);assert(commits.every((s,i)=>s===[221,222,223,224][i%4]));
   assert(reads.filter(v=>v[1]).every(v=>[221,222,223,224].includes(+v[1])));
 }else if(mode==='flow'||mode==='start'||mode==='compare'){
  await nav(branch+'&playback=1&cursor=222&compare_a=221&compare_b=222');
  await wait(s=>s.displayed===222&&!s.loading);
  await key('Escape');await browser.exitHistory();
  assert.equal(await state(),null);
  await liveClick("versions-menu");
  await type(...await liveControl("versions-input"),'24384_22402');await snap('menu',backend==='webgl2'?1250:500);
  if(mode==='start'){
   await liveClick("versions-play");
   await wait(s=>s.growth&&s.saves===10);
   await wait(s=>s.phase==='reveal'||s.frames===1);
   await snap('opening');
   await wait(s=>s.frames>=1);await key('Space');
   assert((await state()).growth);
  }else if(mode==='compare'){
   await liveClick("versions-compare");
   const s=await wait(s=>!s.growth&&s.saves===10&&!s.loading);
   assert.equal(s.root,'24384_22402');await snap('compare');
  }else{
   await liveClick("versions-records");
   const list=await wait(s=>!s.growth&&s.displayed===5&&!s.loading);
   assert.equal(list.windowCount,10);assert.equal(list.root,'24384_22402');await snap('list',1300);
   await hit('range');await wait(s=>s.rangePicker,16000);await snap('range');
   await hit('dates');
   await snap('date-empty');
   await fill('dateStart','2026-08-14 09:27:51');
   await fill('dateEnd','2026-08-14 10:41:08');
   await snap('date',1000);
   await hit('applyRange');
   await wait(s=>!s.rangePicker&&s.displayed===221&&s.windowCount===4&&!s.loading,30000);await snap('filtered',700);
   await hit('play');
   await wait(s=>s.growth&&s.windowCount===4&&s.playing,20000);
   const end=await wait(s=>s.growth&&s.phase==='ended',55000);assert.equal(end.displayed,224);
   await snap('end',700);
   const trace=await page.evaluate(()=>window.records);
   assert.deepEqual([...new Set(trace.filter(v=>v.growth&&v.displayed).map(v=>v.displayed))],[221,222,223,224]);
   assert(!trace.some(s=>s.growth&&(s.phase==='empty'||s.phase==='reveal')));
   await hit('records');const back=await wait(s=>s.growth&&s.records&&!s.loading,18000);
   assert.equal(back.displayed,224);assert.deepEqual(back.range,[221,224]);assert.equal(back.windowCount,4);
   await snap('back',800);
   await hit('range');await wait(s=>s.rangePicker,6000);
   await hit('allTime');const reset=await wait(s=>!s.rangePicker&&s.windowCount===10&&!s.loading,45000);
   assert.equal(reset.range,null);await snap('reset');
  }
 }else if(mode==='date'){
  await nav(branch+'&growth=1&from_save=221&to_save=224&speed=4');
  await wait(s=>s.phase==='ended');await hit('range');await wait(s=>s.rangePicker);
  await hit('dates');
  await fill('dateStart','2026-09-06');await fill('dateEnd','2026-09-05');await hit('applyRange');await snap('invalid');assert((await state()).rangePicker);
  await fill('dateStart','2026-09-05');await snap('by-date');await hit('applyRange');
  await wait(s=>s.windowCount===2&&s.phase==='ended',35000);let s=await state();assert.deepEqual(s.range,[286,287]);assert.equal(s.frames,2);assert.equal(s.displayed,287);
  await snap('two');await hit('range');await wait(v=>v.rangePicker);await hit('allTime');
  await wait(v=>v.range===null&&v.windowCount===10,15000);
  await wait(v=>v.phase==='reveal'||v.displayed===5);await snap('reset');
 }else if(mode==='points'){
  await nav(branch+'&growth=1&from_save=221&to_save=224&speed=4');
  await wait(s=>s.phase==='ended');
  await hit('range');await wait(s=>s.rangePicker);
  await snap('picker');
  await hit('rangeStart',.31);await snap('picked');
  await hit('applyRange');await wait(s=>s.windowCount===3&&s.phase==='ended',50000);
  const v=await state();assert.deepEqual(v.range,[222,224]);assert.equal(v.displayed,224);assert.equal(v.frames,3);
  await snap('applied');
  await hit('range');await wait(v=>v.rangePicker);await key('Escape');
  // The canvas may still expose the last painted WebGL2 frame after Escape.
  const closed=await wait(s=>!s.rangePicker&&!s.inline.bounds.popover,16000);
  assert.equal(closed.rangePicker,false);assert.deepEqual(closed.range,[222,224]);
  assert.equal(closed.displayed,224);assert.equal(closed.windowCount,3);
 }else if(mode==='tree'||mode==='tree-direct'||mode==='compact'){
  await nav(branch+'&playback=1&cursor=222');
  await wait(s=>s.displayed===222&&!s.loading);
  await key('Escape');await browser.exitHistory();assert.equal(await state(),null);
  if(mode==='compact'){
    await page.setViewportSize({width:510,height:870});
    // The canvas resizes before egui publishes hit targets for the compact toolbar.
    await page.waitForFunction(() => {
      const canvas = document.querySelector("canvas");
      if (canvas?.getBoundingClientRect().width !== 510) return false;
      const targets = JSON.parse(canvas.dataset.historyTargets || "{}");
      const menu = targets["project-menu"];
      return menu && menu[0] >= 0 && menu[2] > 0 && menu[0] + menu[2] <= 510
        && !targets["versions-menu"];
    });
    await liveClick("project-menu");
    await page.mouse.move(...await liveControl("versions-menu"));
    await liveControl("versions-records");
    await snap('compact-menu');
  }else{
    await liveClick("layout-"+values.layout);
    await liveControl("active-layout-"+values.layout);
    await liveControl("row-9304_2");
    await liveClick("other-site");
    await liveControl("selected-other");
    await liveClick("row-9304_2","right");
    if(mode==='tree-direct'){
      await liveControl("tree-history");
      await snap("direct-menu");
      await liveClick("tree-history");
    }else{
      const [x,y]=await liveControl("tree-versions");
      await page.mouse.move(x,y);
      await liveControl("versions-records");
      await snap("context-menu");
      const [cx,cy]=await liveControl("versions-records");
      await page.mouse.move(cx,cy,{steps:12});
      await liveClick("versions-records");
    }
    const s=await wait(s=>!s.growth&&s.root==='9304_2'&&s.saves>0,65000);
    assert.equal(s.windowCount,s.saves);
    assert.equal(s.saves,47);
    assert.equal(s.playing,false);
    assert.equal(s.range,null);
    await snap('context-records',850);
    await key("Escape");await browser.exitHistory();
    assert.equal(await state(),null);
  }
 }else if(mode==='full-link'){
  await nav(branch+'&growth=1&speed=8');
  const last=await wait(s=>s.phase==='ended',180000);
  assert.equal(last.frames,10);assert.equal(last.range,null);
  const rows=await page.evaluate(()=>window.records);
  assert.deepEqual([...new Set(rows.map(v=>v.displayed).filter(Boolean))],[5,10,221,222,223,224,229,230,286,287]);
  assert(rows.some(v=>v.phase==='empty'&&v.frames===0));
  assert(rows.some(v=>v.phase==='reveal'&&v.frames===0));
  await snap('end');
 }else{throw Error('unknown scenario '+mode)}
 assert.equal(browser.gpu,backend==='webgpu');assert.deepEqual(errors,[]);
 pass=true;console.log("PASS",tag)
 }catch(e){console.error(e);if(page)await snap("error").catch(()=>{});process.exitCode=1}
 finally{
 try{const frames=await page?.evaluate(()=>window.records).catch(()=>[]);if(fs.existsSync(out))fs.writeFileSync(path.join(out,"results.json"),JSON.stringify({mode,backend,pass,gpu:browser.gpu,frames,shots,reads,errors}));}
 finally{await browser.close()}
}
