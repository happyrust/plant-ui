// 在本机 Chromium 与合成模型上检查两个渲染后端。无外部服务或账号依赖。
import { chromium } from "playwright-core";
import { createServer } from "node:http";
import { createReadStream, readFileSync, writeFileSync, statSync, mkdirSync } from "node:fs";
import { extname, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { strict as assert } from "node:assert";
import { engineeringFixture, cuboid, fixture, supportFixture } from "./measurement-fixture.mjs";
const root=fileURLToPath(new URL("../web/public/",import.meta.url));
const pkg=resolve(process.env.PLANT_UI_PKG||root+"pkg");
const dest=process.env.PLANT_MEASURE_SHOTS;
if(dest)mkdirSync(dest,{recursive:true});
let operand;
const server=createServer(async(req,res)=>{
  const origin="http://127.0.0.1:"+server.address().port;
  const {pathname:path,searchParams}=new URL(req.url,origin);
  const json=data=>res.writeHead(200,{"Content-Type":"application/json"}).end(JSON.stringify(data));
  const body=[];for await(const chunk of req)body.push(chunk);
  let data;try{data=JSON.parse(Buffer.concat(body))}catch{}
  if(path==="/config.json"){
    const config=JSON.parse(readFileSync(root+"config.example.json"));
    return json({...config,...((process.env.PLANT_DRAWING_CHECK==="1"||process.env.PLANT_ALL_DIMS==="1"||process.env.PLANT_REDESIGN_CHECK==="1")?{auth_user:{user_name:"DEMO",chinese_name:"测量测试",user_major:"",b_designer:true}}:{}),db:{...config.db,username:"",password:"",database:"DEMO",mdb:"/ALL",namespace:"plant"},
      model_api_url:origin,data_api_url:origin,asset_root:"assets",read_face:"service"});
  }
  if(process.env.PLANT_MEASURE_DEBUG && path.startsWith("/api/"))console.log(req.method,req.url);
  if(path.endsWith(".mesh"))return res.writeHead(200,{"Content-Type":"application/octet-stream"}).end(cuboid(180));

  if(process.env.PLANT_SLEEVE_CHECK==="1"){
    if(path==="/api/v1/element/ptset"){
      const id=data.refno,fit=id==="8/3",dbnum=fit?8:7,sesno=fit?722:74;
      return json({source:"e3d-model",refno:id,noun:fit?"FITT":"BRAN",unit:"mm",dbnum,
        source_version:{dbnum,sesno,databases:[{dbnum,sesno,db_type:"DESI"}]}});
    }
    if(path==="/api/v1/spatial/surface-clearance"){
      const a=searchParams.get("source_refno"),b=searchParams.get("target_refno");
      const z=a==="7/1"?78:-78,fit=b==="8/3";
      return json({success:true,unit:"mm",method:"surface_to_surface",accuracy_class:"exact-surface",target_kind:"any",
        error_bound_mm:0.05,warnings:[],source:{refno:a},target:{refno:b},model:{source_sesno:74,target_sesno:fit?722:74},
        result:{source_leaf_refno:a==="7/1"?"7/10":"7/20",target_leaf_refno:fit?"8/3":"7/20",
          source_point:[0,0,z],target_point:[0,30,z],distance_mm:30,intersects:false,witness:"closest-points"}});
    }
  }
  const result=supportFixture(path,searchParams);
  const value=(process.env.PLANT_ENGINEERING_CHECK==="1"||process.env.PLANT_SCAN_CHECK==="1"?engineeringFixture(path,searchParams,data):undefined) ?? (process.env.PLANT_SUPPORT_CHECK==="retain"?retentionFixture(path,result):result) ?? fixture(path,searchParams,data);
  if(path==="/api/v1/element/ptset" && value && operand){
    value.points=[];
    if(value.refno==="7/2"){
      if(operand.startsWith("elbo")){
        value.noun="ELBO";
        value.points=[{number:1,pt:[-80,60,0]},{number:2,pt:[0,0,100]}];
      }else value.points=[{number:1,pt:[0,0,0],dir:[0.6,0.8,0]}];
    }
  }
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

async function test(browser,backend,format){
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
    await page.waitForTimeout(500);
    await act("show");
    await page.waitForFunction(()=>window.snap?.rows?.some(r=>r.state==="已显示"),null,{timeout:40000});
    await act("toggle");
    await page.waitForFunction(()=>window.snap?.rows?.every(r=>!r.selected)&&!document.getElementById("wb-access").dataset.intent);
    const settle=async (ms=320)=>page.waitForTimeout(ms);
    const frames = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true)))));
    const click=async(x,y)=>{await page.mouse.move(x,y);await frames();await page.mouse.click(x,y,{delay:75});await settle();await frames()};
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
    if(process.env.PLANT_REDESIGN_CHECK==="1"){
      const rows=()=>page.evaluate(()=>window.readMeasures());
      const theme=()=>page.evaluate(()=>JSON.parse(localStorage.getItem("plant-ui.appearance.v1")||"{}").theme);
      const colorAt=async (x,y)=>{
        const bytes=await page.screenshot({clip:{x,y,width:1,height:1}});
        return await page.evaluate(async encoded=>{
          const bitmap=await createImageBitmap(await (await fetch("data:image/png;base64,"+encoded)).blob());
          const ctx=document.createElement("canvas").getContext("2d");
          ctx.drawImage(bitmap,0,0);
          return [...ctx.getImageData(0,0,1,1).data].slice(0,3);
        },bytes.toString("base64"));
      };
      await click(135,90);await click(575,493);await settle(560);await snap("first-point");
      assert.equal((await rows()).length,0);
      await click(1155,191);await settle(620);await snap("minimized");
      await click(841,924);await settle(620);await snap("restored");
      await click(745,532);await settle(700);
      const saved=await rows();
      assert.equal(saved.length,1);assert.equal(saved[0].value,500);
      assert.deepEqual(saved[0].points,[[-500,0,0],[0,0,0]]);
      await page.mouse.move(670,730);await settle(620);await snap("light");
      assert.deepEqual(await colorAt(1049,187),[241,245,250],"light workbench title");
      await click(1370,17);await settle(1050);await snap("dark");
      assert.equal(await theme(),"Dark");
      assert.deepEqual(await colorAt(1049,187),[37,50,66],"dark workbench title");
      assert.deepEqual(await rows(),saved,"switching theme changed a reading");
      await click(1370,17);await settle(900);assert.equal(await theme(),"Light");
      await click(1154,498);await settle(520);await snap("more");await page.keyboard.press("Escape");await settle(620);
      await click(135,90);
      for(const [name,x] of [["snap",973],["aids",1026],["tools",875]]){
        await click(x,226);await settle(580);await snap(name);
      }
      await click(1118,90);await settle(530);await snap("history");
      await click(941,300);await page.keyboard.insertText("NO-SUCH-RESULT");await settle(650);await snap("no-results");
      assert.deepEqual(await rows(),saved,"filtering must not delete a reading");
      await page.keyboard.press("Control+a");await page.keyboard.press("Backspace");await settle(750);await snap("found");
      await click(135,90);await click(575,493);await click(745,532);await settle(650);
      await page.setViewportSize({width:1024,height:690});await settle(960);await snap("narrow");
      await page.setViewportSize({width:536,height:328});await settle(1100);await snap("small-top");
      await page.mouse.move(365,184);await page.mouse.wheel(0,1600);await settle(1100);await snap("small-bottom");
      await page.setViewportSize({width:1600,height:990});await settle(1220);await snap("wide");
      assert.deepEqual((await rows()).map(r=>r.value),[500,500],"resizing changed a measurement");
      assert.deepEqual(errors,[]);
      console.log(backend,"theme light/dark, minimize/resume, filter and resize: 2 x 500 mm");
      return;
    }
    if(process.env.PLANT_V7_CHECK==="1"){
      await click(135,90);await click(575,493);await click(745,532);
      await page.waitForFunction(()=>window.readMeasures().some(r=>r.tool==="Distance"&&r.value===500));
      await page.keyboard.press("Escape");await settle();await click(1118,92);await settle(500);await click(1160,226);await settle(540);await snap("review");
      const downloading=page.waitForEvent("download",{timeout:10000});
      await click(904,293);
      const file=await downloading;
      const raw=readFileSync(await file.path(),"utf8");
      const v=JSON.parse(raw);assert.equal(v.version,7);
      assert.equal(v.measurements.length,1);assert.equal(v.measurements[0].kind,"distance");
      assert.equal(v.measurements[0].plantUI.value,500);
      assert.deepEqual(v.measurements[0].origin.worldPos,[-0.5,0,0]);
      assert.deepEqual(v.measurements[0].target.worldPos,[0,0,0]);
      assert.deepEqual(v.plantScope,["DEMO","/ALL","plant"]);
      if(dest)writeFileSync(resolve(dest,backend+"-v7.json"),raw);
      await settle(650);await click(914,329);await settle(840);await snap("import");
      const plain={version:7,measurements:[{id:'demo-legacy',kind:'distance',origin:{worldPos:[0,0,0],entityId:"7_2"},target:{worldPos:[0.25,0,0],entityId:"7_3"}}]};
      await click(919,411);await page.keyboard.insertText(JSON.stringify(plain));await settle(730);await snap("paste");
      await click(909,519);await settle(740);await snap("blocked");
      const read=()=>page.evaluate(()=>window.readMeasures().map(r=>[r.value,r.status,r.hidden]));
      const original=await read();
      assert.equal(original.length,1);
      assert.equal(await page.evaluate(()=>Object.keys(localStorage).some(k=>k.endsWith("-measure-web"))),false);
      await click(879,494);await settle(560);await click(909,519);await settle(920);await snap("accepted");
      assert.deepEqual(await read(),[...original,[250,"History",true]]);
      await click(926,416);await page.keyboard.press("Control+a");await page.keyboard.insertText(JSON.stringify({...plain,project:"NO"}));await settle(750);await snap("other");
      await click(879,494);await settle(520);await click(909,519);await settle(880);await snap("refuse");
      assert.deepEqual(await read(),[...original,[250,"History",true]]);
      assert.deepEqual(await page.evaluate(()=>JSON.parse(Object.entries(localStorage).find(([k])=>k.endsWith("-measure-web"))[1])),plain);
      await page.reload();await page.waitForFunction(()=>window.snap?.connected&&!window.snap.blocked,null,{timeout:30000});
      assert.deepEqual((await read()).map(r=>r[0]),[500,250]);
      await settle(1600);await click(264,57);await click(1118,92);await settle(700);await snap("restart");
      await click(1160,226);await settle(540);
      const again=page.waitForEvent("download",{timeout:10000});
      await click(904,293);
      const history=JSON.parse(readFileSync(await (await again).path(),"utf8"));
      assert.ok(!("plantScope" in history),"未声明范围的文件不能因为重新导出变成已验证工程");
      assert.deepEqual(history.measurements.map(m=>m.id),["demo-legacy"],"重启后不把上次当前读数当作本次有效读数重新加入导出");
      console.log(backend,"unscoped blocked, confirmed 250 mm history hidden, wrong project refused, restart and unscoped re-export OK");
      assert.deepEqual(errors,[]);
      console.log(backend,"UI V7 500 mm",v.measurements[0].provenance.method);
      return;
    }
    if(process.env.PLANT_SCAN_CHECK==="1"){
      await page.setViewportSize({width:1600,height:1480});
      await settle(970);await click(564,51);await settle(650);
      await click(533,89);await settle(530);
      {
        const mode=format;
        const [x,ref]=mode==="rooms"?[1028,"7/10"]:[955,"7/1,7/2"];
        await click(x,326);await settle(550);
        await click(938,388);await page.keyboard.press("Control+a");
        await page.keyboard.type(ref,{delay:80});await settle(650);
        const count=()=>calls.filter(v=>v.endsWith("/surface-clearance")).length;
        const n=count();
        const pending=page.waitForResponse(r=>new URL(r.url()).pathname.endsWith("/surface-clearance"),{timeout:9500});
        await click(901,524);
        const res=await pending;assert.equal(res.status(),200);
        await settle(950);await snap("scan-"+mode);
        assert.equal(count()-n,1,"symmetric pairs must run only once");
        if(mode==="rooms")assert.ok(calls.some(v=>v.endsWith("/rooms/7_10/tree")));
        const downloading=page.waitForEvent("download",{timeout:9500});
        await click(1080,636);
        const file=await downloading;
        assert.ok(file.suggestedFilename().endsWith(".csv"));
        const report=readFileSync(await file.path(),"utf8");
        assert.ok(report.includes("7/1 ↔ 7/2")&&report.includes(",140,")&&report.includes("去重 1 对"),report);
        if(mode==="rooms")assert.ok(report.includes("来源房间 R10"),report);
        console.log(backend,mode,"source 7/1 + 7/2 unique pair 1 distance 140");
      }
      assert.deepEqual(errors,[]);
      return;
    }
    if(process.env.PLANT_ENGINEERING_CHECK==="1"){
      await page.setViewportSize({width:1600,height:1480});await settle(1000);await click(564,51);await settle(750);
      const input=async(x,y,val)=>{await click(x,y);await page.keyboard.press("Control+a");await page.keyboard.type(val,{delay:95});await settle(550)};
      for(const [i,y,cx,cy,route,expected] of [
        [0,571,996,635,"surface-clearance",["140","整件最近点"]],
        [2,700,996,762,"envelope-clearance",["25","COLUMN"]],
        [3,828,996,891,"envelope-clearance",["40","COLUMN"]],
        [4,757,996,883,"nearby",["350","1500","最窄净宽","中心线净高"]],
        [5,781,996,890,"clearance-preview",["140","40","39.90","已采最小"]],
        [6,435,1080,558,"findings",["DEMO-10","40","违规"]],
        [7,526,1080,610,"quick-run",["DEMO-10","检出问题","问题 1"]]
      ]){
        await click(136+66*i,89);await settle(580);
        if(i===0){await input(955,355,"7/1");await input(947,445,"7/2");}
        if(i===4)await input(930,480,"0,0,0;1000,0,0");
        if(i===5){await input(956,354,"7/1");await input(940,418,"7/2");}
        if(i===6)await input(945,374,"demo-1");
        if(i===7){await input(943,377,"7/10");await input(944,430,"DEMO-10");}
        const wait=page.waitForResponse(r=>new URL(r.url()).pathname.endsWith("/"+route),{timeout:12000});
        await click(902,y);const response=await wait;assert.equal(response.status(),200);
        if(i===7){const req=response.request().postDataJSON();assert.deepEqual(req.scope,["7/10"]);assert.deepEqual(req.rules,["DEMO-10"]);}
        await settle(950);await snap("engineering-"+i);
        const download=page.waitForEvent("download",{timeout:4100}).catch(()=>null);
        await click(cx,cy);const file=await download;
        assert.ok(file,backend+" no CSV for "+route);
        const raw=readFileSync(await file.path(),"utf8");
        assert.ok(file.suggestedFilename().endsWith(".csv"));
        for(const v of expected)assert.ok(raw.includes(v),i+" missing "+v+" "+raw.slice(0,330));
        const values=raw.split(/\r?\n/).slice(1).filter(Boolean).map(line=>line.match(/^"[^"]*",([^,]*),/)?.[1]).filter(Boolean).map(Number);
        assert.deepEqual(values,({0:[140],2:[25],3:[40],4:[40,350,1500],5:[140,40,40],6:[40],7:[]})[i]);
        console.log(backend,"engineering",i,route,expected.join("|"));
      }
      assert.deepEqual(errors,[]);
      return;
    }
    if(process.env.PLANT_SLEEVE_CHECK==="1"){
      await page.setViewportSize({width:1600,height:1580});await settle(950);
      await click(563,48);await click(204,89);await settle(600);
      const change=async(x,y,value,number=false)=>{
        if(number){await page.mouse.move(x,y);await frames();await page.mouse.dblclick(x,y,{delay:54});await settle(420)}
        else await click(x,y);
        await page.keyboard.press("Control+a");await page.keyboard.insertText(value);
        if(number)await page.keyboard.press("Enter");await settle(550);
      };
      await click(955,350);
      await change(935,410,"0,0,-500;0,0,500");await snap("cylinder");
      await change(1030,599,"200",true);
      await change(916,663,"40",true);
      await change(930,695,"10",true);await snap("sleeve");
      await click(872,791);await settle(710);await snap("peer");
      await change(940,854,"80,0,-500;80,0,500");
      await change(956,893,"30",true);
      await change(956,927,"10",true);
      await click(865,956);await settle(610);await snap("mesh-form");
      await change(950,1015,"7/1,7/2");await change(950,1076,"8/3");await snap("mesh-input");
      await click(900,1151);await settle(1330);await snap("mesh-result");
      assert.equal(calls.filter(c=>c.endsWith("/surface-clearance")).length,3);
      const downloading=page.waitForEvent("download",{timeout:11000});
      await click(1058,1284);
      const file=await downloading;
      assert.ok(file.suggestedFilename().endsWith(".json"));
      const raw=readFileSync(await file.path(),"utf8");
      const doc=JSON.parse(raw);
      assert.equal(doc.trial,true);
      assert.deepEqual(doc.sessions,{"7/1":74,"7/2":74,"8/3":722});
      assert.deepEqual(doc.mesh.map(m=>[m.source,m.target,m.gap_mm]),[["7/1","8/3",20],["7/2","8/3",20],["7/1","7/2",10]]);
      for(const [i,label] of ["正向外伸段","负向外伸段","共孔之外"].entries()){
        const line=doc.mesh[i];
        assert.ok(line.note.includes(label));
        assert.equal(line.response.result.distance_mm,30);
        assert.equal(line.points_mm[1][1]-line.points_mm[0][1],line.gap_mm);
      }
      if(dest)writeFileSync(resolve(dest,backend+"-sleeve.json"),raw);
      await page.mouse.move(1140,1160);await page.mouse.wheel(0,3200);await settle(1050);await snap("mesh-rows");
      assert.deepEqual(errors,[]);
      console.log(backend,"sleeve mesh 3 pairs, +78 / -78 mm, 20 / 20 / 10 mm");
      return;
    }
    if(process.env.PLANT_OPENING_CHECK==="1"){
      await click(563,48);
      await click(204,89);
      await click(966,415);
      await page.keyboard.type("0,0,-500;0,0,500",{delay:80});
      await settle(500);
      const bottom=async()=>{
        await page.mouse.move(1140,750);
        await page.mouse.wheel(0,2800);
        await settle(1050);
      };
      await bottom();
      await click(895,825);
      await settle(680);
      await bottom();
      await snap("opening-"+format);
      const x={html:910,csv:995,json:1057}[format];
      const downloading=page.waitForEvent("download",{timeout:11000});
      await click(x,484);
      const file=await downloading;
      assert.ok(file.suggestedFilename().endsWith("."+format));
      const raw=readFileSync(await file.path(),"utf8");
      if(format==="json"){
        const doc=JSON.parse(raw);
        assert.equal(doc.trial,true);
        assert.deepEqual(doc.entry_mm,[0,0,-50]);
        assert.deepEqual(doc.exit_mm,[0,0,50]);
        assert.deepEqual(doc.gaps_mm,[-50,-50,-190,-190]);
      }else{
        assert.match(raw,/穿越长度/);
        assert.match(raw,/-190/);
        assert.match(raw,/孔壁名义余量/);
      }
      assert.deepEqual(errors,[]);
      console.log(backend,file.suggestedFilename(),"validated");
      return;
    }
    if(process.env.PLANT_CLEAR_CHECK==="1"){
    await click(135,90);await click(575,493);await click(745,532);
    await page.waitForFunction(()=>window.readMeasures().length===1);
    await click(550,90);await click(575,493);await click(745,532);
    await page.waitForFunction(()=>window.readMeasures().length===2);
    await click(1119,87);await settle(490);await snap("two");
    await click(1021,265);await settle(430);await snap("ask");
    assert.equal(await page.evaluate(()=>window.readMeasures().length),2);

    await click(1073,298);await settle(450);await snap("cancel");
    assert.equal(await page.evaluate(()=>window.readMeasures().length),2,"cancel must keep both");
    await click(1021,265);await settle(370);await click(1011,297);await settle(480);await snap("clear-one");
    assert.deepEqual(await page.evaluate(()=>window.readMeasures().map(r=>r.tool)),["Objects"]);
    await click(1106,265);await settle(440);await click(1011,297);await settle(800);await snap("clear-two");
    assert.equal(await page.evaluate(()=>window.readMeasures().length),0);assert.deepEqual(errors,[]);
    console.log(backend,"mixed 2, cancelled 2, cleared measurements 1, cleared clearances 0");
    return;
}
    if(process.env.PLANT_ALL_DIMS==="1"){
        await click(135,90);await click(1129,227);await snap("tab");
        const results=async()=>page.evaluate(()=>JSON.parse(Object.entries(localStorage).find(([k])=>k.endsWith("-measure-dimensions"))?.[1]||'{"document":{"records":[]}}').document.records);
        const left=()=>click(575,493),right=()=>click(745,532);
        for(const [name,x] of [["linear",875],["projected",925],["angular",973],["radial",1029],["chain",1089]]){
            await click(x,294);await left();await right();
            if(name==="angular"||name==="chain"){await click(962,290);await click(603,455);}
            await snap(name+"-picks");
            if(name==="projected")await click(867,385);
            if(name==="radial")await click(922,385);
            if(name==="chain")await click(895,385);
            await settle(500);await snap(name+"-pre");
            await click(645,415);await settle(900);await snap(name+"-done");
            const list=await results();
            console.log(backend,name,list.map(v=>v.kind).join(','),list.at(-1)?.labelPinned);
            assert.equal(list.at(-1)?.kind,name);
            assert.equal(list.at(-1)?.labelPinned,true);
            if(name==="projected")assert.equal(list.at(-1).axis.axis,"x");
            if(name==="radial")assert.equal(list.at(-1).referencedRadiusM,0.5);
            if(name==="chain")assert.equal(list.at(-1).anchors.length,3);
if(name==="linear"){
    await page.mouse.move(644,414);await page.mouse.down();await page.mouse.move(688,466,{steps:19});await page.mouse.up();await settle(920);await snap("drag");
    assert.notDeepEqual(list[0].placement,(await results())[0]?.placement,"dragged label must move");
}
        }
        await click(936,452);await settle(780);
        assert.equal((await results()).at(-1).showOverall,false);
        await click(875,327);await settle(700);
        assert.equal((await results()).at(-1).showOverall,true);
        assert.equal(await page.evaluate(()=>window.readMeasures().length),0,"drawing must not add measurements");
        const doc=await page.evaluate(()=>JSON.parse(Object.entries(localStorage).find(([k])=>k.endsWith("-measure-dimensions"))[1]).document);
        if(dest)writeFileSync(resolve(dest,backend+"-dimensions.json"),JSON.stringify(doc));
        assert.equal(doc.records.length,5);
        assert.deepEqual(errors,[]);
        await page.reload();await page.waitForFunction(()=>window.snap?.connected&&!window.snap.blocked);
        await settle(1150);
        assert.deepEqual(await results(),doc.records);
        return;
    }
    if(process.env.PLANT_DRAWING_CHECK==="1"){
      await click(135,90);
      await click(575,493);await click(745,532);await settle(500);
      await page.waitForFunction(()=>window.readMeasures().some(row=>row.tool==="Distance"&&row.value===500));
      await snap("source");
      await click(1036,498);await settle(480);await snap("convert-preview");
      await click(600,470);await settle(850);await snap("placed");
      const records=()=>page.evaluate(()=>JSON.parse(Object.entries(localStorage).find(([k])=>k.endsWith("-measure-dimensions"))?.[1]||'{"document":{"records":[]}}').document.records);
      const rows=await records();
      assert.equal(rows.length,1);
      assert.equal(rows[0].kind,"linear");
      assert.deepEqual(rows[0].a.snapshot,[-0.5,0,0]);
      assert.deepEqual(rows[0].b.snapshot,[0,0,0]);
      await click(875,327);await settle(650);
      assert.equal((await records()).length,0,"undo should remove the newly created dimension");
      await click(925,327);await settle(650);
      assert.deepEqual((await records()).map(r=>r.id),[rows[0].id]);
      const downloaded=page.waitForEvent("download",{timeout:10000});
      await click(977,365);
      const svg=await downloaded;
      const data=readFileSync(await svg.path(),"utf8");
      assert.match(data,/<svg /);
      assert.match(data,/500\.00 mm/);
      assert.match(data,/<line /);
      await snap("redo");
      await page.reload();
      await page.waitForFunction(()=>window.snap?.connected&&!window.snap.blocked);
      await settle(1000);
      assert.equal((await records()).length,1);
      assert.equal(await page.evaluate(()=>window.readMeasures().length),1);
      assert.deepEqual(errors,[]);
      console.log(backend,"converted / undo / redo / svg / reload",rows[0].kind,rows.length,data.length);
      return;
    }
    if(operand){
      const shortest=operand.endsWith("short");
      await click(shortest?412:135,90);
      if(!shortest)await click(865,320);
      await click(575,493);
      await click(745,532);
      await page.waitForFunction(()=>window.readMeasures().length===1,null,{timeout:15000});
      const row=await page.evaluate(()=>window.readMeasures()[0]);
      const line=operand==="pp-perp";
      const foot=line?[-180,-240,0]:[0,0,0];
      assert.equal(row.method,shortest?"Shortest":"Perpendicular");
      assert.deepEqual(row.inputs.map(a=>a.source),["Origin",operand.startsWith("elbo")?"Origin":"Connection"]);
      assert.ok(Math.abs(row.value-(line?400:500))<0.01);
      assert.ok(row.points[shortest?1:0].every((v,i)=>Math.abs(v-foot[i])<0.01));
      assert.deepEqual(row.points[shortest?0:1],[-500,0,0]);
      await snap(operand);assert.deepEqual(errors,[]);
      console.log(backend,operand,row.value,JSON.stringify(row.points));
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
    await click(346,98);await click(966,290);await left();await middle();await at(603,455);await verify("Angle","Angle");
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
    await click(841,90);await measurePair("row",607);
    await click(975,695);await verify("Rows","Gap",140);
    await click(905,90);await measurePair("pipe",616);
    await click(975,702);await verify("Pipes","Surface",140);
    await click(970,90);await left();await settle();await snap("structureEntry");
    await click(890,597);await settle(700);await snap("structureCalculation");
    await click(906,685);await settle(650);await snap("refined");
    await click(959,714);await verify("Structure","Surface",140);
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
try{
  await new Promise(resolve=>server.listen(0,"127.0.0.1",resolve));
  for(const backend of process.argv.length>2?process.argv.slice(2):["webgl2","webgpu"]){
    const browser=await chromium.launch({executablePath:process.env.PLANT_UI_CHROME,headless:true});
    try{
      for(operand of process.env.PLANT_OPERAND_CHECK==="1"?["pp-perp","pp-short","elbo-perp","elbo-short"]:[undefined]){
        // A download status changes the panel height. Start each export from the same scene.
        for(const format of process.env.PLANT_SCAN_CHECK==="1"?["branches","rooms"]:process.env.PLANT_OPENING_CHECK==="1"?["json","csv","html"]:[undefined]){
          await test(browser,backend,format);
        }
      }
    }finally{await browser.close()}
  }
}finally{server.close();server.closeAllConnections()}
