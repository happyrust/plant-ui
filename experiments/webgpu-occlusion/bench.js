import init, {launch} from './occ.js';

const params = new URLSearchParams(location.search);
const field = name => document.querySelector('[name="' + name + '"]');
const status = document.querySelector('#status'), details = document.querySelector('#details');
const scene = params.get('scene') || 'dense', mode = params.get('mode') || 'on';
const profile=params.get('profile')||'plain';
field('profile').value = profile;
if(!field('profile').value)throw Error('Unknown profile');
field('scene').value = scene;
field('mode').value = mode;
const number = (name, fallback, lo, hi) => {
    const n = Number(params.get(name) ?? fallback);
    if (!Number.isInteger(n) || n < lo || n > hi) throw Error('Invalid '+name);
    return n;
};
const warm = number('warm', 90, 20, 1200), count = number('count', 240, 30, 3600);
const side = scene === 'single' ? 1 : number('side', 8, 1, 20);
const layers = ['open', 'single'].includes(scene) ? 1 : number('layers', 12, 1, 32);
field('side').value = number('side',8,1,20);
field('layers').value = number('layers',12,1,32);
const token = params.get('report'), audit = params.get('audit') === '1';
const gpuTime = !audit && params.get('gpu') !== '0';
const result = {scene,mode,profile,side,layers,warm,count,audit,gpuTime,ua:navigator.userAgent,
                samples:[],gpuSamples:[],passes:{},pipelines:{},errors:[],captures:[]};
let frame=-1, done=false, device, lastTime, currentTexture, format;
const pending=[], warnings=[];
const post = data => token ? fetch('/result/'+token, {method:'POST',body:JSON.stringify(data)}) : Promise.resolve();
const progress = message => {status.textContent=message;void post({progress:message});};
const median = a => a.slice().sort((a,b)=>a-b)[Math.floor(a.length/2)];
function finish(error) {
    if (done) return;
    done=true;
    if(error) result.error=String(error);
    if(result.errors.length) result.error ||= result.errors[0];
    result.warnings=warnings;
    result.frames=frame;
    result.frameMs=median(result.samples);
    result.fps=1000*result.samples.length/result.samples.reduce((a,b)=>a+b,0);
    result.gpuMs=median(result.gpuSamples);
    status.textContent=result.error?'验证失败': ('平均 '+result.fps.toFixed(1)+' FPS · GPU '+(result.gpuMs?.toFixed(2)??'—')+' ms');
    const {samples,gpuSamples,captures,...summary}=result;
    details.textContent=JSON.stringify(summary,null,2);
    const metrics=document.querySelector('#metrics');
    const gpu = result.gpuMs?.toFixed(2)??'—';
    const p95 = result.samples.slice().sort((a,b)=>a-b)[Math.ceil(result.samples.length*0.95)-1];
    metrics.textContent=result.error || [
        '主场景 '+(result.objects??0).toLocaleString()+' 个实例',
        (result.triangles??0).toLocaleString()+' 个三角形',
        'GPU 中位 '+gpu+' ms',
        '帧间隔 P95 '+(p95?.toFixed(2)??'—')+' ms',
    ].join('　·　');
    void post(result);
}
const log = (...args) => args.map(x=>String(x)).join(' ').slice(0,2400);
const oldError=console.error, oldWarn=console.warn;
console.error=(...args)=>{oldError(...args);if(result.errors.length<6)result.errors.push(log(...args));};
console.warn=(...args)=>{oldWarn(...args);if(warnings.length<6)warnings.push(log(...args));};
window.addEventListener('error', e=>finish(e.error?.stack||e.message));
window.addEventListener('unhandledrejection', e=>finish(e.reason?.stack||e.reason));
window.benchDevice=(backend,culling,uniform,buffers,textures)=>{
    result.bevy={backend,culling,uniform,buffers,textures};
    progress('Bevy '+backend+' · GPU culling '+culling+' · uniform '+uniform);
};
window.benchScene=(objects,triangles)=>{result.objects=objects;result.triangles=triangles;};
function wrap(proto,key,fn) {
    const original=proto[key];
    proto[key]=function(...args){return fn.call(this,original.bind(this),...args);};
}
const inc=(obj,k)=>obj[k]=(obj[k]||0)+1;
const watched = new Set([0,Math.floor(count/4),Math.floor(count/2),Math.floor(count*3/4)]);
const inAudit = ()=>audit && frame>=warm && frame<warm+count && watched.has(frame-warm);
const measuring = ()=>frame>=warm && frame<warm+count;
const encoders=new WeakMap(),commands=new WeakMap(),passes=new WeakMap();
function traceCommands(){
    wrap(GPUDevice.prototype,'createBuffer',function(orig,d){
        if((d.usage & GPUBufferUsage.INDIRECT)!==0)d={...d,usage:d.usage|GPUBufferUsage.COPY_SRC};
        return orig(d);
    });
    wrap(GPUCanvasContext.prototype,'configure',function(orig,d){
        format=d.format;
        return orig({...d,usage:(d.usage??GPUTextureUsage.RENDER_ATTACHMENT)|GPUTextureUsage.COPY_SRC});
    });
    wrap(GPUCanvasContext.prototype,'getCurrentTexture',function(orig){
        return currentTexture=orig();
    });
    for(const method of ['beginComputePass','beginRenderPass']) {
        wrap(GPUCommandEncoder.prototype,method,function(orig,d){
            const pass=orig(d);
            if(inAudit()){
                const entry=encoders.get(this)??{draws:[],labels:[],dispatch:[],pipelines:[]};
                const label=d?.label||method;
                entry.labels.push(label);
                encoders.set(this,entry);
                passes.set(pass,{entry,label});
            }
            return pass;
        });
    }
    wrap(GPUCommandEncoder.prototype,'finish',function(orig,...args){
        const cb=orig(...args);
        if(encoders.has(this))commands.set(cb,encoders.get(this));
        return cb;
    });
    wrap(GPUComputePassEncoder.prototype,'setPipeline',function(orig,pipeline){
        const info=passes.get(this);
        if(info)info.current=pipeline.label||info.label;
        return orig(pipeline);
    });
    for(const method of ['dispatchWorkgroups','dispatchWorkgroupsIndirect']){
        wrap(GPUComputePassEncoder.prototype,method,function(orig,...args){
            const info=passes.get(this);
            if(info){
                info.entry.dispatch.push(info.label);
                info.entry.pipelines.push(info.current||info.label);
            }
            return orig(...args);
        });
    }
    wrap(GPURenderPassEncoder.prototype,'drawIndexedIndirect',function(orig,buffer,offset){
        const info=passes.get(this);
        if(info)info.entry.draws.push({buffer,offset,label:info.label});
        return orig(buffer,offset);
    });
}
function staging(size) {
    return device.createBuffer({size,usage:GPUBufferUsage.COPY_DST|GPUBufferUsage.MAP_READ});
}
function capture(submit,entries) {
    const phase=frame-warm, all=entries.flatMap(e=>e.draws).filter(d=>d.label==='main_opaque_pass_3d');
    for(const e of entries){
        for(const name of e.labels)inc(result.passes,name);
        for(const name of e.pipelines)inc(result.pipelines,name);
    }
    if (!all.length || !currentTexture || result.captures.some(c=>c.phase===phase))return;
    const byPass={};
    for(const d of all)inc(byPass,d.label);
    const rec={phase,byPass,instances:{},triangles:{}};
    result.captures.push(rec);
    const encoder=device.createCommandEncoder();
    const read=staging(all.length*20);
    all.forEach(({buffer,offset},i)=>encoder.copyBufferToBuffer(buffer,offset,read,i*20,20));
    const w=currentTexture.width,h=currentTexture.height;
    const bpr=Math.ceil(w*4/256)*256, pixels=staging(bpr*h);
    encoder.copyTextureToBuffer({texture:currentTexture},{buffer:pixels,bytesPerRow:bpr},[w,h]);
    submit([encoder.finish()]);
    pending.push((async()=>{
        await Promise.all([read.mapAsync(GPUMapMode.READ),pixels.mapAsync(GPUMapMode.READ)]);
        const data=new Uint32Array(read.getMappedRange());
        all.forEach(({label},i)=>{
            const n=data[i*5+1];
            rec.instances[label]=(rec.instances[label]||0)+n;
            rec.triangles[label]=(rec.triangles[label]||0)+n*data[i*5]/3;
        });
        const raw=new Uint8Array(pixels.getMappedRange()),canvas=document.createElement('canvas');
        canvas.width=w;canvas.height=h;
        const ctx=canvas.getContext('2d'),img=ctx.createImageData(w,h);
        for(let y=0;y<h;y++)img.data.set(raw.subarray(y*bpr,y*bpr+w*4),y*w*4);
        if(format.startsWith('bgra'))for(let i=0;i<img.data.length;i+=4){
            const v=img.data[i];img.data[i]=img.data[i+2];img.data[i+2]=v;
        }
        ctx.putImageData(img,0,0);
        rec.png=canvas.toDataURL().split(',')[1];
        read.unmap();pixels.unmap();read.destroy();pixels.destroy();
    })());
}
// Time submitted GPU work with two boundary passes in the same submission.
// No synchronous fence, texture readback or indirect-buffer copy during timings.
let query,resolve,begin,end;
function clockSetup(){
    query=device.createQuerySet({type:'timestamp',count:2});
    resolve=device.createBuffer({size:256,usage:GPUBufferUsage.QUERY_RESOLVE|GPUBufferUsage.COPY_SRC});
    const mark=i=>{
        const e=device.createCommandEncoder();
        e.beginComputePass({timestampWrites:{querySet:query,beginningOfPassWriteIndex:i}}).end();
        return e;
    };
    begin=()=>mark(0).finish();
    end=read=>{
        const e=mark(1);
        e.resolveQuerySet(query,0,2,resolve,0);
        e.copyBufferToBuffer(resolve,0,read,0,16);
        return e.finish();
    };
}
function install(){
    if(!navigator.gpu)throw Error('需要在本机 localhost 或 HTTPS 中使用硬件 WebGPU。');
    wrap(GPUAdapter.prototype,'requestDevice',async function(orig,d){
        const gpu=await orig(d);
        const a=this.info;
        result.adapter={vendor:a.vendor,architecture:a.architecture,description:a.description,
                        fallback:a.isFallbackAdapter,features:[...gpu.features]};
        device=gpu;
        device.addEventListener('uncapturederror',e=>{result.errors.push(e.error.message);finish(e.error.message);});
        device.lost.then(info=>finish('Device lost: '+info.message));
        if(gpuTime && gpu.features.has('timestamp-query'))clockSetup();
        return gpu;
    });
    if(audit)traceCommands();
    const submitCount={};
    wrap(GPUQueue.prototype,'submit',function(orig,buffers){
        if(done||!measuring())return orig(buffers);
        const list=Array.from(buffers);
        if(!list.length)return orig(list);
        const idx=frame-warm;
        inc(submitCount,idx);
        if(!query){
            orig(list);
            if(inAudit())capture(orig,list.map(x=>commands.get(x)).filter(Boolean));
            return;
        }
        const read=staging(16);
        orig([begin(),...list,end(read)]);
        pending.push(read.mapAsync(GPUMapMode.READ).then(()=>{
            const [a,b]=new BigUint64Array(read.getMappedRange());
            result.gpuSamples[idx]=(result.gpuSamples[idx]||0)+Number(b-a)/1e6;
            read.unmap();read.destroy();
        }));
    });
    window.benchFrame=(n,phase)=>{
        if(done)return;
        const now=performance.now();
        frame=n;
        if(n===warm-10)progress('即将采样 '+count+' 帧');
        if(n>warm&&n<=warm+count)result.samples.push(now-lastTime);
        lastTime=now;
        if(n===warm+count){
            result.submissions=Object.values(submitCount).reduce((a,x)=>a+x,0);
            result.size=[document.querySelector('canvas').width,document.querySelector('canvas').height];
            Promise.all(pending).then(()=>device.queue.onSubmittedWorkDone()).then(()=>{
                if(!result.bevy?.culling||result.bevy.backend!=='BrowserWebGpu'||result.adapter?.fallback!==false)
                    throw Error('Hardware WebGPU / Bevy culling check failed');
                if(audit) {
                    if(result.captures.length!==watched.size)throw Error('Missing audit captures');
                    for(const label of ['mesh preprocessing (early GPU occlusion culling)','mesh preprocessing (late GPU occlusion culling)']){
                        const seen=result.pipelines[label]||0;
                        if(mode==='on'?seen<watched.size:seen!==0)throw Error('Unexpected dispatch count for '+label);
                    }
                    if(mode==='on' && result.bevy.textures<12 && !result.pipelines.depth_2mips_fallback)throw Error('No Hi-Z fallback');
                    if((mode!=='off'||profile==='normal')!==Boolean(result.passes['early prepass']))throw Error('Depth prepass mismatch');
                }
                if(gpuTime&&(result.gpuSamples.length!==count||!Array.from(result.gpuSamples).every(v=>Number.isFinite(v)&&v>=0)||!result.gpuSamples.some(v=>v>0)))throw Error('Missing GPU timestamps');
                finish();
            }).catch(e=>finish(e.stack));
        }
    };
}
try {
    install();
    const [_,response]=await Promise.all([init(),fetch('./pipe.bin')]);
    if(!response.ok)throw Error('pipe.bin is missing');
    progress('模型已载入 · 预热 '+warm+' 帧');
    let panel = new Uint8Array();
    if(scene==='panel'){
        const response=await fetch('./panel.bin');
        if(!response.ok)throw Error('Missing panel.bin. Build with the gen-model room panel fixture.');
        panel=new Uint8Array(await response.arrayBuffer());
    }
    launch(new Uint8Array(await response.arrayBuffer()),panel,scene,mode,profile,layers,side,warm,count);
} catch(e) { if(!String(e).includes('Using exceptions for control flow'))finish(e.stack||e); }
