// Optional WebGPU telemetry. Only the queue submission containing the main 3D pass
// is timed. Readback never fences the UI thread and the number in flight is bounded.
export function installPlantGpuProbe(timing) {
  const g = globalThis;
  if (g.__plantGpuProbe) {
    g.__plantGpuProbe.timing = timing;
    return;
  }
  if (!timing || !g.GPUCommandEncoder || !g.GPUDevice) return;
  const owners = new WeakMap(), passes = new WeakMap(), buffers = new WeakMap();
  const state = g.__plantGpuProbe = {timing, samples: [], epoch: 0, sequence: 0, pending: 0, available: false};
  function hook(proto, key, invoke) {
    const original = proto[key];
    proto[key] = function(...args) { return invoke.call(this, original.bind(this), ...args); };
  }
  hook(GPUDevice.prototype, 'createCommandEncoder', function(orig, ...args) {
    const enc = orig(...args);
    owners.set(enc, {device:this, epoch:state.epoch, count:0, main:false});
    return enc;
  });
  hook(GPUCommandEncoder.prototype, 'beginRenderPass', function(orig, desc) {
    const p=orig(desc), info=owners.get(this);
    if (info && desc.label === 'main_opaque_pass_3d') {info.main=true; passes.set(p,info);}
    return p;
  });
  for (const method of ['draw','drawIndexed','drawIndirect','drawIndexedIndirect']) {
    hook(GPURenderPassEncoder.prototype, method, function(orig,...args) {
      const info=passes.get(this);
      if(info) info.count++;
      return orig(...args);
    });
  }
  hook(GPUCommandEncoder.prototype, 'finish', function(orig,...args) {
    const cb=orig(...args),info=owners.get(this);
    if(info?.main)buffers.set(cb,info);
    return cb;
  });
  const pools=new WeakMap();
  function take(d) {
    let pool=pools.get(d);
    if(!pool){ pool=[]; pools.set(d,pool); }
    return pool.pop() || {
      q:d.createQuerySet({type:'timestamp',count:2}),
      b:d.createBuffer({size:256,usage:GPUBufferUsage.QUERY_RESOLVE|GPUBufferUsage.COPY_SRC}),
      r:d.createBuffer({size:16,usage:GPUBufferUsage.MAP_READ|GPUBufferUsage.COPY_DST})
    };
  }
  function mark(d,t,i){
    const e=d.createCommandEncoder();
    e.beginComputePass({timestampWrites:{querySet:t.q,beginningOfPassWriteIndex:i}}).end();
    if(i){e.resolveQuerySet(t.q,0,2,t.b,0);e.copyBufferToBuffer(t.b,0,t.r,0,16)}
    return e.finish();
  }
  hook(GPUQueue.prototype, 'submit', function(orig,commands) {
    const list=Array.from(commands);
    const infos=list.map(c=>buffers.get(c)).filter(Boolean);
    if(!infos.length)return orig(list);
    const n=infos.reduce((a,b)=>a+b.count,0);
    const {device:d}=infos[0];
    const epoch=infos[0].epoch;
    g.__plantMainDraws=n;
    if(this !== d.queue || !state.timing || !d.features.has('timestamp-query') || state.pending>=8 || state.failed || !n)return orig(list);
    let t,first,last;
    try { t=take(d); first=mark(d,t,0); last=mark(d,t,1); }
    catch(e){state.failed=true;return orig(list)}
    state.pending++;
    orig([first,...list,last]);
    t.r.mapAsync(GPUMapMode.READ).then(()=>{
      const words=new BigUint64Array(t.r.getMappedRange());
      const ms=Number(words[1]-words[0])/1e6;
      t.r.unmap();
      pools.get(d).push(t);
      if(epoch===state.epoch&&ms>0&&ms<1000&&Number.isFinite(ms)){
        state.available=true;state.sequence++;
        g.__plantGpuMs=ms;
        state.samples.push(ms);
        if(state.samples.length>128)state.samples.shift();
      }
    }).catch(()=>{state.failed=true;state.samples=[]}).finally(()=>state.pending--);
  });
}
export function pollPlantGpuProbe(reset) {
 const s=globalThis.__plantGpuProbe;
 if(!s||s.failed)return -1;
 if(reset){s.epoch++;s.samples=[];return 0}
 return s.samples.shift()??0;
}
export function plantAutoStatus(value) {globalThis.__plantAuto=value;}
