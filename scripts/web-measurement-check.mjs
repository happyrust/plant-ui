// 在本机 Chromium 与合成模型上检查两个渲染后端。无外部服务或账号依赖。
import { chromium } from "playwright-core";
import { createServer } from "node:http";
import { createReadStream, readFileSync, statSync, mkdirSync } from "node:fs";
import { extname, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { strict as assert } from "node:assert";
import { cuboid, fixture } from "./measurement-fixture.mjs";
const root=fileURLToPath(new URL("../web/public/",import.meta.url));
const pkg=resolve(process.env.PLANT_UI_PKG||root+"pkg");
const dest=process.env.PLANT_MEASURE_SHOTS;
if(dest)mkdirSync(dest,{recursive:true});
const server=createServer(async(req,res)=>{
  const origin="http://127.0.0.1:"+server.address().port;
  const {pathname:path,searchParams}=new URL(req.url,origin);
  const json=data=>res.writeHead(200,{"Content-Type":"application/json"}).end(JSON.stringify(data));
  const body=[];for await(const chunk of req)body.push(chunk);
  let data;try{data=JSON.parse(Buffer.concat(body))}catch{}
  if(path==="/config.json"){
    const config=JSON.parse(readFileSync(root+"config.example.json"));
    return json({...config,db:{...config.db,username:"",password:"",database:"DEMO",mdb:"/ALL",namespace:"plant"},
      model_api_url:origin,data_api_url:origin,asset_root:"assets",read_face:"service"});
  }
  if(process.env.PLANT_MEASURE_DEBUG && path.startsWith("/api/"))console.log(req.method,req.url);
  if(path.endsWith(".mesh"))return res.writeHead(200,{"Content-Type":"application/octet-stream"}).end(cuboid(180));
  const value=fixture(path,searchParams,data);
  if(value)return json(value);
  const file=path==="/"?root+"index.html":resolve(pkg,path.slice(5));
  if((path!=="/"&&(!path.startsWith("/pkg/")||!file.startsWith(pkg+sep)))||!statSync(file,{throwIfNoEntry:false})?.isFile()){
    res.writeHead(404).end();return;
  }
  res.writeHead(200,{"Content-Type":{".wasm":"application/wasm",".js":"text/javascript",".html":"text/html; charset=utf-8"}[extname(file)]||"application/octet-stream"});
  createReadStream(file).pipe(res);
});
server.on("upgrade",(_request,socket)=>socket.destroy());
async function test(browser,backend){
  const page=await browser.newPage({viewport:{width:1600,height:990}});
  const errors=[];
  const calls=[];
  page.on("request",r=>{const url=new URL(r.url());if(url.pathname.startsWith("/api/v1/spatial/"))calls.push(url.pathname);});
  const snap=async name=>{if(dest)await page.screenshot({path:resolve(dest,backend+"-"+name+".png")})};
  page.on("pageerror",e=>errors.push(e.message));
  page.on("console",m=>{
    const text=m.text();
    if(process.env.PLANT_MEASURE_DEBUG&&/panic|error|plant-load|渲染|scene/i.test(text))console.log(text.slice(0,250));
    if(/panicked at|GL_INVALID|validation error|shader compilation error|wgpu error/i.test(text))errors.push(text.slice(0,180));
  });
  await page.route("**/*",route=>new URL(route.request().url()).hostname==="127.0.0.1"?route.continue():route.abort());
  await page.addInitScript(()=>{
    document.addEventListener("workbench-update",e=>{
      const p=JSON.parse(e.detail);window.snap={...p.data,version:p.version}
    },true);
    const get=HTMLCanvasElement.prototype.getContext;
    HTMLCanvasElement.prototype.getContext=function(type,...args){
      const ctx=get.call(this,type,...args);
      if(ctx&&this.id==="rs-plant")window.backend=type;
      return ctx;
    };
    window.readMeasures=()=>JSON.parse(Object.entries(localStorage).find(([k])=>k.endsWith("-measure"))?.[1]||'{"records":[]}').records;
  });
  try{
    await page.goto("http://127.0.0.1:"+server.address().port+"/?look=e3d&load_timing=1&scene_stream=0&scene_dtx=0&renderer="+backend);
    await page.waitForFunction(()=>window.snap?.connected&&!window.snap.blocked&&window.snap.rows.some(r=>r.name.includes("MEASURE-SCENE")),null,{timeout:60000});
    assert.equal(await page.evaluate(()=>window.backend),backend);
    const act=async op=>page.evaluate(op=>{
      const r=window.snap.rows.find(r=>r.name.includes("MEASURE-SCENE"));
      document.getElementById("wb-access").dataset.intent=window.snap.version+"|"+op+(op==="show"?"":":"+r.id);
    },op);
    await act("toggle");
    await page.waitForFunction(()=>window.snap?.canAct&&window.snap.rows.some(r=>r.selected)&&!document.getElementById("wb-access").dataset.intent);
    await act("show");
    await page.waitForFunction(()=>window.snap?.rows?.some(r=>r.state==="已显示"),null,{timeout:40000});
    await act("toggle");
    await page.waitForFunction(()=>window.snap?.rows?.every(r=>!r.selected)&&!document.getElementById("wb-access").dataset.intent);
    const settle=async (ms=320)=>page.waitForTimeout(ms);
    const click=async(x,y)=>{await page.mouse.click(x,y,{delay:65});await settle()};
    await settle(1000);
    await snap("home");
    await click(264,57);
    await click(148,99);
    await snap("tool");
    await click(690,546);
    await click(800,556);
    await snap("result");
    await page.waitForFunction(()=>window.readMeasures().some(r=>r.tool==="Distance"),null,{timeout:6000});
    const [distance]=await page.evaluate(()=>window.readMeasures());
    assert.equal(distance.value,500);
    const verify=async(tool,method,value)=>{
      await page.waitForFunction(tool=>window.readMeasures().some(r=>r.tool===tool),tool,{timeout:8000});
      const row=await page.evaluate(tool=>window.readMeasures().findLast(r=>r.tool===tool),tool);
      assert.equal(row.method,method);
      if(value!==undefined)assert.ok(Math.abs(row.value-value)<0.01,JSON.stringify(row));
      assert.ok(Number.isFinite(row.value));
      console.log(backend,tool,method,row.value);
      await snap(tool);
    };
    const at=async (x,y)=>{await click(x,y);await settle(100)};
    const left=()=>at(628,510), middle=()=>at(796,549);
    await click(215,98);await left();await verify("Elevation","Direct",0);
    await click(280,98);await left();await middle();await verify("Delta","Direct",0);
    await click(346,98);await click(1066,316);await left();await middle();await at(603,455);await verify("Angle","Angle");
    await click(430,98);await left();await at(770,582);await verify("Shortest","Shortest",500);
    await click(495,98);await left();await middle();await verify("Surface","Mesh");
    await click(560,98);await left();await middle();await verify("Objects","Sample",140);
    await click(643,98);await left();await verify("PipeWall","Sample",140);
    await click(708,98);await left();await middle();await verify("Centers","Center",500);
    await click(775,98);
    await left();await middle();
    await page.keyboard.press("Enter");await settle(600);
    await snap("wall");
    await verify("Wall","Surface",140);
    const measurePair=async(name,y)=>{
      await left();await middle();await settle();
      await snap(name+"Entry");
      await click(985,y);await settle(600);await snap(name+"Calculation");
    };
    await click(858,98);await measurePair("row",621);
    await click(1080,685);await verify("Rows","Gap",140);
    await click(923,98);await measurePair("pipe",628);
    await click(1080,692);await verify("Pipes","Surface",140);
    await click(986,98);await left();await settle();await snap("structureEntry");
    await click(985,607);await settle(700);await snap("structureCalculation");
    await click(985,673);await settle(650);await snap("refined");
    await click(1080,704);await verify("Structure","Surface",140);
    await page.keyboard.press("Escape");await settle();
    await snap("retained");
    await click(1067,97);await settle();await snap("history");
    await page.keyboard.press("Escape");await settle();
    await snap("tabs");
    await page.setViewportSize({width:536,height:328});await settle(600);
    await snap("small");
    await page.setViewportSize({width:1600,height:990});await settle(550);
    await page.reload();
    await page.waitForFunction(()=>window.snap?.connected&&!window.snap.blocked,null,{timeout:30000});
    assert.equal(await page.evaluate(()=>window.readMeasures().length),13);
    assert.ok(calls.filter(v=>v.endsWith("/centerline")).length>=6,"未发起选管查询");
    assert.ok(calls.filter(v=>v.endsWith("/nearest-clearance")).length>=2,"未发起整管查询");
    assert.ok(calls.filter(v=>v.endsWith("/surface-clearance")).length>=3,"未发起管道距离和结构精算查询");
    assert.deepEqual(errors,[]);
    console.log(backend,"距离",distance.value,"mm");
  }catch(e){
    await snap("failed");
    console.error(backend,errors,await page.evaluate(()=>({backend:window.backend,rows:window.snap?.rows?.length,records:window.readMeasures().map(r=>[r.tool,r.value])})));
    throw e;
  }finally{await page.close()}
}
const browser=await chromium.launch({executablePath:process.env.PLANT_UI_CHROME,headless:true});
try{
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  for(const backend of process.argv.length>2?process.argv.slice(2):["webgl2","webgpu"])await test(browser,backend);
}finally{server.close();server.closeAllConnections();await browser.close()}
