// Measures full application frames. Correctness captures run separately from timings.
const q=new URLSearchParams(location.search),token=q.get('report'),api=q.get('backend')||'webgpu';
const warm=window.__plantWarm=Number(q.get('warm')||90),count=window.__plantCount=Number(q.get('count')||240),still=window.__plantStill=40;
const audit=q.get('audit')==='1',clock=!audit&&q.get('gpu')!=='0',end=warm+count;
const result={ua:navigator.userAgent,frames:[],gpu:[],draws:[],passes:{},pipelines:{},errors:[],warnings:[],captures:[],meshRequests:0};
const frame=()=>window.__plantTick??-1,seen=new Set(),shots=new Set(),pending=[];
const watch=new Set([0,1,2,3].map(i=>Math.floor(i*count/4)));
const observe=()=>audit&&watch.has(frame()-warm),inc=(o,k)=>o[k]=(o[k]??0)+1;
let device,texture,format,wasm,prior,prev=-1,loadStart=0,done=false,closing=false;
const native=window.fetch.bind(window);
const stubs={'/api/v1/health':{version:'test',build_id:'frozen',project:'AvevaMarineSample',namespace:'1516',mdb:'/ALL',started_at:'2026-12-20T00:00:00Z'},'/api/v1/tree/roots':{source:'direct',nodes:[]},'/api/v1/dbnums':{dbnums:[]},'/api/v1/tasks':{tasks:[],has_more:false},'/api/v1/queue':{paused:false,rows:[]},'/api/v1/spatial/rooms':{status:'disabled',rooms:[]},'/api/metadata/meta':{},'/get_user':{}};
window.fetch=(a,b)=>{
 const url=new URL(typeof a==='string'?a:a.url??String(a),location.href);
 if(url.origin!==location.origin)throw Error('nonlocal request');
 if(stubs[url.pathname])return Promise.resolve(Response.json(stubs[url.pathname]));
 if(url.pathname.endsWith('.mesh'))result.meshRequests++;
 return native(a,b)
};
function finish(error){
 if(done)return;done=true;
 stopCpu?.();
 if(error)result.error=String(error).slice(0,1200);
 Object.assign(result,{last:frame(),expected:window.__plantExpected,merged:window.__plantMerged,culled:window.__plantCulled,slices:window.__plantSlices,summary:window.__plantStats,lod:window.__plantLod,auto:window.__plantAuto});
 if(window.__plantVisible)result.visible=Array.from(window.__plantVisible);
 result.active=[...seen].filter(n=>n>=warm&&n<end).length;
 result.idle=[...seen].filter(n=>n>=end+20&&n<end+still).length;
 result.resumed=[...seen].some(n=>n>=end+still);
 result.size=[document.querySelector('canvas').width,document.querySelector('canvas').height];
 if(result.frames.length)result.fps=1000*result.frames.length/result.frames.reduce((a,b)=>a+b,0);
 if(token)void native('/result/'+token,{method:'POST',body:JSON.stringify(result)});
}
const fail=e=>{if(!String(e).includes('Using exceptions for control flow'))finish(e?.stack||String(e))};
for(const m of ['error','warn','info']){
 const f=console[m];console[m]=(...args)=>{const t=args.map(x=>String(x)).join(' ').slice(0,620);
 if(m==='error'&&result.errors.length<5)result.errors.push(t);
 if((m==='warn'||/preprocessing/i.test(t))&&result.warnings.length<10)result.warnings.push(t);
 if(/panicked at|Validation Error|wgpu error|shader compilation error/i.test(t))fail(t);f(...args)}
}
addEventListener('error',e=>fail(e.error||e.message));addEventListener('unhandledrejection',e=>fail(e.reason));
setTimeout(()=>finish('timeout'),Math.max(150,Number(q.get('timeout')||150))*1000);
function status(){
 if(window.__plantError)fail(window.__plantError);
 const n=frame();if(done||n===prev||n<0)return;
 const now=performance.now();
 if(window.__plantGpuProbe){
   const s=window.__plantGpuProbe;
   result.probe={seq:s.sequence,frames:s.samples.length,epoch:s.epoch,pending:s.pending,failed:s.failed,draws:window.__plantMainDraws,ms:window.__plantGpuMs};
 }
 const state=window.__plantAuto;
 if(state && (n===warm || n===end || result.history?.at(-1)?.[1]!==state)) (result.history??=[]).push([n,state]);
 if(n>=warm && n<end && state){
   const stage=state.split(' ',1)[0];
   inc(result.stateFrames??={},stage);
   if(state.includes('enabled=true')) result.enabledFrames=(result.enabledFrames||0)+1;
 }
 if(startup && result.loadingMs==null){
    startup.ready=now;
    startup.resources=performance.getEntriesByType('resource')
      .filter(r=>/\.(mesh|wasm)$/.test(new URL(r.name).pathname))
      .map(r=>({path:new URL(r.name).pathname,start:r.startTime,request:r.requestStart,
        headers:r.responseStart,end:r.responseEnd,bytes:r.decodedBodySize}));
 }
 result.loadingMs??=now-loadStart;
 if(n>warm&&n<=end)result.frames.push(now-prior);
 prior=now;prev=n;
 if(wasm?.memory)result.wasmPeakBytes=Math.max(result.wasmPeakBytes||0,wasm.memory.buffer.byteLength);
 if(n>=end+still+6&&!closing){closing=true;Promise.all(pending).then(async()=>{if(device)await device.queue.onSubmittedWorkDone();finish()}).catch(fail)}
}
function wrap(o,k,f){const fn=o[k];o[k]=function(...a){return f.call(this,fn.bind(this),...a)}}
function pixels(raw,w,h,stride,bgra,flip=false){
 const c=document.createElement('canvas');c.width=w;c.height=h;
 const ctx=c.getContext('2d'),img=ctx.createImageData(w,h);
 for(let y=0;y<h;y++)img.data.set(raw.subarray(y*stride,y*stride+w*4),(flip?h-y-1:y)*w*4);
 for(let i=0;i<img.data.length;i+=4){if(bgra){const v=img.data[i];img.data[i]=img.data[i+2];img.data[i+2]=v;}img.data[i+3]=255}
 ctx.putImageData(img,0,0);return c.toDataURL().split(',')[1]
}
function stage(size){return device.createBuffer({size,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ})}
function webgpu(){
 const enc=new WeakMap(),cmd=new WeakMap(),passes=new WeakMap();
 let query,resolve;
 wrap(GPUAdapter.prototype,'requestDevice',async function(orig,d){
    device=await orig(d);const a=this.info;
    result.adapter={vendor:a.vendor,arch:a.architecture,fallback:a.isFallbackAdapter,features:[...device.features].sort(),storage:device.limits.maxStorageTexturesPerShaderStage};
    device.addEventListener('uncapturederror',e=>fail(e.error.message));device.lost.then(e=>fail('device lost '+e.message));
    if(clock&&device.features.has('timestamp-query')){
        query=device.createQuerySet({type:'timestamp',count:2});
        resolve=device.createBuffer({size:256,usage:GPUBufferUsage.QUERY_RESOLVE|GPUBufferUsage.COPY_SRC});
    }return device
 });
 if(audit){
  wrap(GPUCanvasContext.prototype,'configure',function(orig,d){format=d.format;return orig({...d,usage:(d.usage??GPUTextureUsage.RENDER_ATTACHMENT)|GPUTextureUsage.COPY_SRC})});
  wrap(GPUCanvasContext.prototype,'getCurrentTexture',function(orig){return texture=orig()});
  wrap(GPUDevice.prototype,'createBuffer',function(orig,d){if(d.usage&GPUBufferUsage.INDIRECT)d={...d,usage:d.usage|GPUBufferUsage.COPY_SRC};return orig(d)});
 }
 for(const k of ['beginRenderPass','beginComputePass'])wrap(GPUCommandEncoder.prototype,k,function(orig,d){
    const pass=orig(d),name=d?.label||k;
    if(name==='main_opaque_pass_3d'){seen.add(frame());globalThis.__plantCpuMark?.("opaque");status()}
    if(observe()){
        const e=enc.get(this)??{passes:[],pipelines:[],draws:[]};enc.set(this,e);e.passes.push(name);
        passes.set(pass,{e,name});if(name==='main_opaque_pass_3d')e.main=true;
    }return pass
 });
 if(audit){
  wrap(GPUComputePassEncoder.prototype,'setPipeline',function(orig,p){const a=passes.get(this);if(a)a.p=p.label;return orig(p)});
  for(const k of ['dispatchWorkgroups','dispatchWorkgroupsIndirect'])wrap(GPUComputePassEncoder.prototype,k,function(orig,...args){const a=passes.get(this);if(a)a.e.pipelines.push(a.p||a.name);return orig(...args)});
  for(const k of ['drawIndexed','draw','drawIndexedIndirect','drawIndirect'])wrap(GPURenderPassEncoder.prototype,k,function(orig,...args){
    const a=passes.get(this);if(a&&/main_opaque_pass_3d|main_transparent_pass_3d|early prepass|late prepass/.test(a.name))a.e.draws.push({method:k,label:a.name,args});return orig(...args)
  });
  wrap(GPUCommandEncoder.prototype,'finish',function(orig,...a){const cb=orig(...a);if(enc.has(this))cmd.set(cb,enc.get(this));return cb});
 }
 function mark(index,buf){
   const e=device.createCommandEncoder();e.beginComputePass({timestampWrites:{querySet:query,beginningOfPassWriteIndex:index}}).end();
   if(buf){e.resolveQuerySet(query,0,2,resolve,0);e.copyBufferToBuffer(resolve,0,buf,0,16)}return e.finish()
 }
 wrap(GPUQueue.prototype,'submit',function(orig,items){
    status();const list=Array.from(items),idx=frame()-warm;
    if(!list.length||done||idx<0||idx>=count)return orig(list);
    if(query){
      const r=stage(16);orig([mark(0),...list,mark(1,r)]);
      pending.push(r.mapAsync(GPUMapMode.READ).then(()=>{
        const [a,b]=new BigUint64Array(r.getMappedRange());
        result.gpu[idx]=(result.gpu[idx]||0)+Number(b-a)/1e6;
        r.unmap();r.destroy()
      }));return;
    }
    orig(list);if(!observe())return;
    const events=list.map(x=>cmd.get(x)).filter(Boolean);
    const phases=result.phasePipelines??={};
    const submitted=phases[idx]??={};
    for(const e of events){
      for(const k of e.passes)inc(result.passes,k);
      for(const k of e.pipelines){inc(result.pipelines,k);inc(submitted,k)}
    }
    if(!events.some(e=>e.main)||shots.has(idx))return;
    const all=events.flatMap(e=>e.draws),byPass={},hist={},calls={};
    shots.add(idx);
    const draws=all.filter(d=>d.label==='main_opaque_pass_3d');
    for(const d of all)inc(byPass,d.label);
    const rec={phase:idx,byPass,hist,calls,instances:0,triangles:0};
    (result.lodSnapshots??=[]).push({phase:idx,levels:globalThis.__plantLod,status:globalThis.__plantAuto});
    result.draws.push(rec);
    const indirect=draws.filter(d=>d.method==='drawIndexedIndirect');
    const encoder=device.createCommandEncoder();
    const read=indirect.length?stage(20*indirect.length):null;
    indirect.forEach(({args},i)=>encoder.copyBufferToBuffer(args[0],args[1],read,i*20,20));
    function record(k,num,inst){inc(calls,k);inc(hist,inst);rec.instances+=inst;rec.triangles+=num*inst/3;}
    for(const d of draws)if(d.method==='draw'||d.method==='drawIndexed')record(d.method,d.args[0],d.args[1]??1);
    const w=texture?.width||0,h=texture?.height||0;
    const bpr=Math.ceil(w*4/256)*256,screen=w?stage(bpr*h):null;
    if(w)encoder.copyTextureToBuffer({texture},{buffer:screen,bytesPerRow:bpr},[w,h]);
    orig([encoder.finish()]);
    if(read)pending.push(read.mapAsync(GPUMapMode.READ).then(()=>{
        const a=new Uint32Array(read.getMappedRange());
        rec.invalidIndexedDraws=0;
        for(let i=0;i<a.length;i+=5) {
            if(a[i+1] > 0 && a[i] === 0) rec.invalidIndexedDraws++;
        }
        for(let i=0;i<a.length;i+=5)record('drawIndexedIndirect',a[i],a[i+1]);read.unmap();read.destroy()
    }));
    if(screen)pending.push(screen.mapAsync(GPUMapMode.READ).then(()=>{
        result.captures.push({phase:idx,png:pixels(new Uint8Array(screen.getMappedRange()),w,h,bpr,format.startsWith('bgra'))});screen.unmap();screen.destroy()
    }));
 });
}
function webgl(){
 const proto=WebGL2RenderingContext.prototype;
 // Match the Bevy mesh program, not egui or the full-screen post-processing passes.
 // A missing binding is insufficient evidence. Never guess from draw size.
 const programs=new WeakMap();
 function modelPass(gl){
    const program=gl.getParameter(gl.CURRENT_PROGRAM);
    if(!program)return null;
    if(programs.has(program))return programs.get(program);
    const count=gl.getProgramParameter(program,gl.ACTIVE_UNIFORM_BLOCKS);
    const mesh=Array.from({length:count},(_,i)=>gl.getActiveUniformBlockName(program,i))
      .some(name=>name?.includes('MeshMetadata'));
    const attrs=gl.getProgramParameter(program,gl.ACTIVE_ATTRIBUTES);
    const normal=mesh&&Array.from({length:attrs},(_,i)=>gl.getActiveAttrib(program,i))
      .some(a=>a.type===gl.FLOAT_VEC3&&gl.getAttribLocation(program,a.name)===1);
    const pass=mesh?(normal?'main':'prepass'):null;
    programs.set(program,pass);
    return pass;
 }
 for(const k of ['drawElementsInstanced','drawArraysInstanced','drawElements','drawArrays'])wrap(proto,k,function(orig,...a){
    if(!result.adapter){
      const ext=this.getExtension('WEBGL_debug_renderer_info');
      const renderer=this.getParameter(ext?.UNMASKED_RENDERER_WEBGL??this.RENDERER);
      const vendor=this.getParameter(ext?.UNMASKED_VENDOR_WEBGL??this.VENDOR);
      result.adapter={vendor,arch:renderer,fallback:/SwiftShader|llvmpipe|software rasterizer|WARP/i.test(renderer),unmasked:!!ext};
    }
    status();const ret=orig(...a),idx=frame()-warm;
    if(observe()){
      inc(result.passes,k);
      if(a[0]===this.TRIANGLES){
        const offscreen=this.getParameter(this.DRAW_FRAMEBUFFER_BINDING)!==null;
        const pass=offscreen&&k.includes('Elements')&&this.isEnabled(this.DEPTH_TEST)
          ?modelPass(this):null;
        result.draws.push({phase:idx,mode:k,instances:k.endsWith('Instanced')?a.at(-1):1,
          vertices:k.includes('Elements')?a[1]:a[2],offscreen,pass,model:pass==='main'});
      }
    }
    if(this.getParameter(this.DRAW_FRAMEBUFFER_BINDING)!==null)seen.add(frame());
    else if(observe()&&!shots.has(idx)){
        shots.add(idx);
        (result.lodSnapshots??=[]).push({phase:idx,levels:globalThis.__plantLod,status:globalThis.__plantAuto});
        const gl=this;queueMicrotask(()=>{
        const w=gl.drawingBufferWidth,h=gl.drawingBufferHeight,raw=new Uint8Array(w*h*4),prev=gl.getParameter(gl.READ_FRAMEBUFFER_BINDING);
        gl.bindFramebuffer(gl.READ_FRAMEBUFFER,null);gl.readPixels(0,0,w,h,gl.RGBA,gl.UNSIGNED_BYTE,raw);gl.bindFramebuffer(gl.READ_FRAMEBUFFER,prev);
        result.captures.push({phase:idx,png:pixels(raw,w,h,w*4,false,true)})})
    }return ret;
 });
}
let stopCpu, startup;
async function start(){
 if(q.get("cpu_profile")==="1"){
    if(api!=="webgpu"||audit||clock)throw Error("CPU profiling requires WebGPU with audit=0 and gpu=0");
    const {installCpuProbe}=await import("./cpu_probe.js");
    stopCpu=installCpuProbe(result,warm,count);
    startup=result.startup={begin:performance.now()};
 }
 if(api==='webgpu')webgpu();else webgl();
 const scene=q.get('scene');if(!/^[a-z0-9_-]+$/.test(scene))throw Error('bad snapshot name');
 const [mod,records]=await Promise.all([import('./pkg/rs-plant-'+api+'.js'),native('./'+scene+'.json').then(r=>r.text())]);
 if(startup)startup.inputs=performance.now();
 window.__plantInteract=q.get('interact')==='1';
 window.__plantRecords=records;wasm=await mod.default();
 if(startup)startup.wasm=performance.now();
 if(api==='webgpu')await mod.prepare_webgpu();
 loadStart=performance.now();
 if(startup)startup.start=loadStart;
 mod.start('#rs-plant',JSON.stringify({db:{host:'127.0.0.1',port:8000,secure:false,namespace:'1516',database:'project',mdb:'/ALL',username:'',password:''},model_api_url:location.origin,data_api_url:location.origin,assets_url:location.origin+'/assets'}))
}
start().catch(fail)
