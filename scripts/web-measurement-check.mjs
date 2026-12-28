// 在本机 Chromium 与合成模型上检查两个渲染后端。无外部服务或账号依赖。
import { chromium } from "playwright-core";
import { createServer } from "node:http";
import { createReadStream, readFileSync, statSync, mkdirSync } from "node:fs";
import { extname, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { strict as assert } from "node:assert";
import { cuboid, fixture, supportFixture } from "./measurement-fixture.mjs";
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
  const result=supportFixture(path,searchParams);
  const value=(process.env.PLANT_SUPPORT_CHECK==="retain"?retentionFixture(path,result):result) ?? fixture(path,searchParams,data);
  if(value)return json(value);
  const file=path==="/"?root+"index.html":resolve(pkg,path.slice(5));
  if((path!=="/"&&(!path.startsWith("/pkg/")||!file.startsWith(pkg+sep)))||!statSync(file,{throwIfNoEntry:false})?.isFile()){
    res.writeHead(404).end();return;
  }
  res.writeHead(200,{"Content-Type":{".wasm":"application/wasm",".js":"text/javascript",".html":"text/html; charset=utf-8"}[extname(file)]||"application/octet-stream"});
  createReadStream(file).pipe(res);
});
server.on("upgrade",(_request,socket)=>socket.destroy());

// Two engineering pairs can share world coordinates. The mixed span is a
// separate branch from the first result, so the test must filter to retain it.
function retentionFixture(path, data) {
  const row=data?.results?.[0];
  if(!row)return data;
  if(path.endsWith("/support-panel-offset")){
    data.results.push({...row,section_refno:"7_4",anchor_refno:"7_5"});
  }
  if(path.endsWith("/support-span")){
    const pending={confidence:"review",reason_codes:["possible_neighbor"]};
    data.candidates.push({...row,...pending,bran_refno:"7_6",
      left:{...row.left,...pending,point:[-720,0,0],distance_mm:720},
      right:{...row.right,point:[950,0,0],distance_mm:950}});
  }
  return data;
}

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
    // The first connected event can precede the first rendered WebGPU frame.
    await page.waitForTimeout(1400);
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
    if(process.env.PLANT_SUPPORT_CHECK==="retain"){
      // Reuse the loaded example and select the same visible source for each query.
      await page.setViewportSize({width:1600,height:1540});
      await settle(830); await click(1040,90); await settle(520);
      const current = () => page.evaluate(()=>window.readMeasures());
      // The filter is a full-width field immediately below the save button row.
      const controlsY = async () => {
        const y = await page.evaluate(async image => {
          const im=new Image();
          im.src="data:image/png;base64,"+image;
          await im.decode();
          const canvas=document.createElement("canvas");
          canvas.width=im.width;canvas.height=im.height;
          const ctx=canvas.getContext("2d");ctx.drawImage(im,0,0);
          const buf=ctx.getImageData(1250,810,310,655).data;
          const border=(x,y)=>{
            let count=0;
            for(let j=x;j<x+52;j++){
              const i=((y-810)*310+j-1250)*4;
              const r=buf[i],g=buf[i+1],b=buf[i+2];
              if(r>=135 && r<246 && b-r>4 && b-r<70 && b>=g && g>=r)count++;
            }
            return count>42;
          };
          const edge=y=>[1267,1347,1454].every(x=>border(x,y));
          for(let j=855;j<1400;j++){
            if(!edge(j))continue;
            for(let k=j+24;k<j+33;k++)if(edge(k))return Math.round((j+k)/2);
          }
        },(await page.screenshot()).toString("base64"));
        assert.ok(y, "保留操作未出现");
        return y;
      };
      const save = async count => {
        await click(1380,await controlsY());
        await page.waitForFunction(n=>window.readMeasures().length>=n,count,{timeout:6000});
        await settle(400);
        const saved=await current();
        assert.equal(saved.length,count,backend+" persisted count");
        return saved;
      };
      const calculate = async (x,y,at,name) => {
        await click(x,y); await settle(400);
        if(name==="support-panel"){
          await click(721,805);
          await settle(480);
        }
        const reply=page.waitForResponse(r=>new URL(r.url()).pathname.endsWith("/"+name),{timeout:9000});
        await click(1301,at);const payload=await (await reply).json();
        assert.equal(payload.result_mode,"review");await settle(700);
        await snap("retain-"+name);
        return payload;
      };
      await calculate(1417,254,770,"support-panel");
      const [panel]=await save(1);
      assert.equal(panel.value,0);
      assert.deepEqual(panel.points,[[180,0,0],[180,0,0]]);
      assert.deepEqual(panel.support.relation.Panel.center,[200,100,0]);
      await calculate(1527,254,786,"support-panel-offset");
      const offsets=await save(3);
      assert.deepEqual(offsets.slice(1).map(r=>r.support.relation.Offset.section),["7/1","7/4"]);
      assert.deepEqual(await save(3),offsets);
      await calculate(1496,290,786,"support-span");
      await click(1300,(await controlsY())+36);await page.keyboard.type("7/6",{delay:90});await settle(500);
      await snap("retain-filtered");
      const records=await save(5);
      const spans=records.slice(3);
      assert.deepEqual(spans.map(r=>r.support.relation.Span.branch),["7/6","7/6"]);
      assert.deepEqual(spans.map(r=>r.method),["Review","Support"]);
      assert.deepEqual(spans.map(r=>r.value),[720,950]);
      await click(1300,(await controlsY())+36);
      await page.keyboard.press("Control+a");await page.keyboard.type("nonexistent",{delay:45});
      await settle(500);
      await click(1380,await controlsY());await settle(400);
      assert.deepEqual(await current(),records,"无匹配时不得保留其他组");
      await page.reload();await page.waitForFunction(()=>window.snap?.connected&&!window.snap.blocked,null,{timeout:30000});
      assert.deepEqual(await current(),records);
      console.log(backend,"retained plate, two pairs, two independent sides and reload");
      assert.deepEqual(errors,[]);
      return;
    }
    if(process.env.PLANT_SUPPORT_CHECK==="1"){
      await page.setViewportSize({width:1600,height:1380});
      await settle(800);
      await click(1040,90);
      await settle(500);
      await snap("guide-open");
      const primary=async()=>{
        const png=(await page.screenshot()).toString("base64");
        return page.evaluate(async data=>{
          const im=new Image();im.src="data:image/png;base64,"+data;await im.decode();
          const c=document.createElement("canvas");c.width=im.width;c.height=im.height;
          const ctx=c.getContext("2d");ctx.drawImage(im,0,0);
          const p=ctx.getImageData(0,0,c.width,c.height).data;
          const match=(x,y)=>{const k=(y*c.width+x)*4;return Math.abs(p[k]-76)+Math.abs(p[k+1]-115)+Math.abs(p[k+2]-146)<12};
          for(let y=420;y<c.height-35;y++)if(match(1274,y)&&match(1555,y)&&match(1274,y+18)&&match(1555,y+18))return y+14;
          return null;
        },png);
      };
      const operations=[
        ["s1",1306,254,"support-position",1520,402,"Support"],
        ["s2",1400,326,"support-position",1455,496,"Review"],
        ["panel",1417,254,"support-panel",1504,385,"Support"],
        ["offset",1527,254,"support-panel-offset",1364,473,"Support"],
        ["clamp",1339,290,"pcla-component",1330,374,"Review"],
        ["span",1496,290,"support-span",1462,376,"Support"]
      ];
      for(const [name,x,y,url,hx,hy,method] of operations){
        await click(x,y);await settle(200);
        await snap("guide-"+name+"-before");
        if (name === "s1") {
          await click(735,710);
        } else if (name === "clamp" || name==="span") {
          const y = await page.evaluate(async data=>{
            const im = new Image();im.src="data:image/png;base64,"+data;await im.decode();
            const c=document.createElement("canvas");c.width=im.width;c.height=im.height;
            const ctx=c.getContext("2d");ctx.drawImage(im,0,0);
            const data1=ctx.getImageData(1450,610,1,160).data;
            let count=0;
            for(let j=0;j<160;j++){
              let i=j*4;
              count=Math.abs(data1[i]-243)+Math.abs(data1[i+1]-245)+Math.abs(data1[i+2]-248)<12?count+1:0;
              if(count===16)return j+610;
            }
          },(await page.screenshot()).toString("base64"));
          assert.ok(y,"没有参考号输入框");
          await click(1320,y);await page.keyboard.type("7/2",{delay:110});await settle(350);await click(1550,y);
        }
        await settle(500);
        await snap("guide-"+name+"-input");
        const at=await primary();assert.ok(at,"找不到已启用的主按钮 "+name);
        const hit=page.waitForResponse(r=>new URL(r.url()).pathname.endsWith("/"+url),{timeout:8000});
        await click(1309,at);
        const res=await hit, values=await res.json();
        assert.equal(values.candidates.length,method==="Review"?1:0);
        const p=new URL(res.url()).searchParams;
        assert.equal(p.get("result_mode"),"review");
        assert.equal(p.get("refno").replace("_","/"),"7/2");
        if(name==="s1"||name==="s2")assert.equal(p.get("suppo_type"),name.toUpperCase());
        assert.ok(values.results.length+values.candidates.length);
        await settle(780);
        await snap("guide-"+name+"-result");
        await click(hx,hy);await settle(600);
        const active=await page.evaluate(async ({data,x,y})=>{
          const im=new Image();im.src="data:image/png;base64,"+data;await im.decode();
          const c=document.createElement("canvas");c.width=im.width;c.height=im.height;
          const ctx=c.getContext("2d");ctx.drawImage(im,0,0);
          const px=ctx.getImageData(x-37,y-10,74,20).data;
          let count=0;for(let i=0;i<px.length;i+=4)if(Math.abs(px[i]-225)+Math.abs(px[i+1]-235)+Math.abs(px[i+2]-243)<8)count++;
          return count;
        },{data:(await page.screenshot()).toString("base64"),x:hx,y:hy});
        assert.ok(active>200,"点击图中尺寸未选中 "+name+" "+active);
        await snap("guide-"+name+"-focus");

        if (name === "offset") {
          // From the active X dimension, pick Y in the viewport, then the Z row
          // in the dock. Use the unscaled DEMO viewport and the R45 palette.
          const sample = async (rect, color) => page.evaluate(async ({data, rect, color}) => {
            const img = new Image();
            img.src = "data:image/png;base64," + data;
            await img.decode();
            const c = document.createElement("canvas");
            c.width = img.width;
            c.height = img.height;
            const ctx = c.getContext("2d");
            ctx.drawImage(img, 0, 0);
            const pixels = ctx.getImageData(...rect).data;
            let count = 0;
            for (let i=0; i<pixels.length; i+=4) {
              if (Math.abs(pixels[i]-color[0])+Math.abs(pixels[i+1]-color[1])+Math.abs(pixels[i+2]-color[2])<10) count++;
            }
            return count;
          }, {data:(await page.screenshot()).toString("base64"), rect, color});
          const selection = [225,235,243];
          await click(862,789);
          await settle(550);
          await snap("guide-offset-reverse");
          assert.ok(await sample([1469,447,74,20],selection)>200, "视口标注未联动 ΔY");
          await click(1380,1292);
          await settle(550);
          await snap("guide-offset-row");
          assert.ok(await sample([1486,385,74,20],selection)>200, "结果行未联动 ΔZ");
        }

        console.log(backend,name,"computed",p.get("refno"),at,method);
        const expandX={s1:1390,s2:1416,panel:1415,offset:1460,clamp:1394,span:1467};
        await click(expandX[name],name==="s1"||name==="s2"?363:327);
        await settle(430);await snap("guide-"+name+"-large");
        const expanded=await page.evaluate(async data=>{
          const im=new Image();im.src="data:image/png;base64,"+data;await im.decode();
          const c=document.createElement("canvas");c.width=im.width;c.height=im.height;
          const ctx=c.getContext("2d");ctx.drawImage(im,0,0);
          const px=ctx.getImageData(365,465,810,455).data;
          let sum=0;
          for(let i=0;i<px.length;i+=4) if(px[i]===243&&px[i+1]===245&&px[i+2]===248)sum++;
          return sum;
        },(await page.screenshot()).toString("base64"));
        assert.ok(expanded>80000,"图解放大未生效 "+name+" "+expanded);
        await page.keyboard.press("Escape");await settle(500);
      }
      assert.deepEqual(errors,[]);
      return;
    }

    await click(148,99);
    await snap("tool");
    await click(575,493);
    await click(745,532);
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
    const left=()=>at(575,493), middle=()=>at(745,532);
    await click(215,98);await left();await verify("Elevation","Direct",0);
    await click(280,98);await left();await middle();await verify("Delta","Direct",0);
    await click(346,98);await click(966,305);await left();await middle();await at(603,455);await verify("Angle","Angle");
    await click(418,90);await at(573,521);await at(699,557);await verify("Shortest","Shortest",500);
    await click(476,90);await left();await middle();await verify("Surface","Mesh");
    await click(550,90);await left();await middle();await verify("Objects","Sample",140);
    await click(628,90);await left();await verify("PipeWall","Sample",140);
    await click(691,90);await left();await middle();await verify("Centers","Center",500);
    await click(755,90);
    await left();await middle();
    await page.keyboard.press("Enter");await settle(600);
    await snap("wall");
    await verify("Wall","Surface",140);
    const measurePair=async(name,y)=>{
      await left();await middle();await settle();
      await snap(name+"Entry");
      await click(893,y);await settle(600);await snap(name+"Calculation");
    };
    await click(841,90);await measurePair("row",589);
    await click(990,656);await verify("Rows","Gap",140);
    await click(905,90);await measurePair("pipe",596);
    await click(990,663);await verify("Pipes","Surface",140);
    await click(970,90);await left();await settle();await snap("structureEntry");
    await click(898,578);await settle(700);await snap("structureCalculation");
    await click(914,645);await settle(650);await snap("refined");
    await click(990,677);await verify("Structure","Surface",140);
    await page.keyboard.press("Escape");await settle();
    await snap("retained");
    await click(1118,92);await settle();await snap("history");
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
