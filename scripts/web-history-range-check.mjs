//! Reproduce the PlantUI version menu, inclusive time range and bounded growth playback.
// Run against an isolated AMS service. The output folder must be new.
import { createRequire } from "node:module";
import { parseArgs } from "node:util";
import { tmpdir } from "node:os";
import fs from "node:fs";
import path from "node:path";
import assert from "node:assert/strict";

const {chromium}=createRequire(import.meta.url)("playwright-core");
const {values}=parseArgs({options:{
 url:{type:"string"},chrome:{type:"string"},out:{type:"string"},mode:{type:"string",default:"flow"},
 renderer:{type:"string",default:"webgpu"},args:{type:"string",multiple:true}
}});
const {url,chrome,out,mode,renderer:backend}=values;
assert(url&&chrome&&out&&path.isAbsolute(out)&&path.isAbsolute(chrome));
assert(["webgpu","webgl2"].includes(backend));
assert(["site","bounds","single","loop","flow","start","compare","date","points","tree","tree-direct","compact","full-link"].includes(mode));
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

   await hit('loop');await key('Space');await sleep(7100);await snap('loop');
   let trace=await page.evaluate(()=>window.records);let commits=trace.filter((v,i)=>v.frames&&v.frames!==trace[i-1]?.frames).map(x=>x.displayed);
   console.log('loop commits',commits);assert(commits.length>=6);assert(commits.every((s,i)=>s===[221,222,223,224][i%4]));
   assert(reads.filter(v=>v[1]).every(v=>[221,222,223,224].includes(+v[1])));
 }else if(mode==='flow'||mode==='start'||mode==='compare'){
  await nav(branch+'&playback=1&cursor=222&compare_a=221&compare_b=222');
  await wait(s=>s.displayed===222&&!s.loading);
  await key('Escape',backend==='webgl2'?3200:1850);
  assert.equal(await state(),null);
  await click(1275,52,backend==='webgl2'?1100:520);
  await type(1170,82,'24384_22402');await snap('menu',backend==='webgl2'?1250:500);
  if(mode==='start'){
   await click(1164,159);
   await wait(s=>s.growth&&s.saves===10);
   await wait(s=>s.phase==='reveal'||s.frames===1);
   await snap('opening');
   await wait(s=>s.frames>=1);await key('Space');
   assert((await state()).growth);
  }else if(mode==='compare'){
   await click(1164,193);
   const s=await wait(s=>!s.growth&&s.saves===10&&!s.loading);
   assert.equal(s.root,'24384_22402');await snap('compare');
  }else{
   await click(1160,127);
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
  assert(!(await state()).rangePicker);assert.deepEqual((await state()).range,[222,224]);
 }else if(mode==='tree'||mode==='tree-direct'||mode==='compact'){
  await nav(branch+'&playback=1&cursor=222');
  await wait(s=>s.displayed===222&&!s.loading);
  await key('Escape',2400);assert.equal(await state(),null);
  if(mode==='compact'){
    await page.setViewportSize({width:510,height:870});await sleep(1350);
    await click(494,52,730);await page.mouse.move(390,411);await snap('compact-menu',900);
  }else{
    // These menu hit coordinates are for the docked workspace. The user's
    // default may be floating, so select the preset in this disposable profile.
    await click(1267,98,backend==='webgl2'?2000:1100);
    await snap('docked',500);
    // Select a different row first. The command must target the right-clicked SITE.
    await click(99,296,750);
    await page.mouse.click(114,266,{button:'right'});
    await sleep(800);
    if(mode==='tree-direct'){
      await page.mouse.move(191,514);
      await snap('direct-menu',500);
      await click(191,514);
    }else{
      // The version submenu follows the direct shortcut by one row.
      await page.mouse.move(212,544);
      await snap('context-menu',900);
      await page.mouse.move(288,584,{steps:12});
      await click(315,584);
    }
    const s=await wait(s=>!s.growth&&s.root==='9304_2'&&s.saves>0,65000);
    assert.equal(s.windowCount,s.saves);
    assert.equal(s.playing,false);
    assert.equal(s.range,null);
    await snap('context-records',850);
    await key('Escape',1250);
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
 assert.equal(gpu,backend==='webgpu');assert.deepEqual(errors,[]);
 pass=true;console.log("PASS",tag)
 }catch(e){console.error(e);if(page)await snap("error").catch(()=>{});process.exitCode=1}
 finally{
 try{const frames=await page?.evaluate(()=>window.records).catch(()=>[]);if(fs.existsSync(out))fs.writeFileSync(path.join(out,"results.json"),JSON.stringify({mode,backend,pass,gpu,frames,shots,reads,errors}));}
 finally{try{await browser?.close()}finally{cleanup()}}
 }
})().catch(e=>{console.error(e);process.exitCode=1});
