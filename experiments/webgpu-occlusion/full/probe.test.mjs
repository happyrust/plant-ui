import {test} from 'node:test';
import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import vm from 'node:vm';

const source = await readFile(new URL('../../../crates/plant-ui-view3d/src/gpu_probe.js',import.meta.url),'utf8');

function deviceFixture() {
  const reads=[], submits=[];
  class GPURenderPassEncoder { draw(){} drawIndirect(){} drawIndexed(){} drawIndexedIndirect(){} }
  class GPUCommandEncoder {
    beginRenderPass(){ return new GPURenderPassEncoder(); }
    beginComputePass(){ return {end(){}}; }
    resolveQuerySet(){} copyBufferToBuffer(){}
    finish(){return {};}
  }
  class GPUQueue { submit(list) {submits.push(list);} }
  class GPUDevice {
    queue=new GPUQueue();
    features=new Set(['timestamp-query']);
    createCommandEncoder(){return new GPUCommandEncoder();}
    createQuerySet(){return {};}
    createBuffer(){
      return {mapAsync(){return new Promise((resolve,reject)=>reads.push({resolve,reject}));},
        getMappedRange(){return new BigUint64Array([100n,2500100n]).buffer;},unmap(){}};
    }
  }
  const sandbox={GPUCommandEncoder,GPURenderPassEncoder,GPUDevice,GPUQueue,
    GPUBufferUsage:{QUERY_RESOLVE:1,COPY_SRC:2,MAP_READ:4,COPY_DST:8},GPUMapMode:{READ:1}};
  vm.runInNewContext(source.replaceAll('export function ','function '),sandbox);
  const device=new GPUDevice();
  function render(label='main_opaque_pass_3d') {
    const encoder=device.createCommandEncoder();
    const pass=encoder.beginRenderPass({label});
    pass.drawIndexedIndirect();
    device.queue.submit([encoder.finish()]);
  }
  return {sandbox, device, render, reads, submits};
}

const tick=()=>new Promise(resolve=>setImmediate(resolve));
test('non-model submissions, disabled sampling and unsupported devices have no readbacks',()=>{
  const {sandbox:s,render,device,reads,submits}=deviceFixture();
  s.installPlantGpuProbe(false);
  assert.equal(s.__plantGpuProbe,undefined);
  s.installPlantGpuProbe(true);
  render('egui_pass');
  s.installPlantGpuProbe(false);
  render();
  s.installPlantGpuProbe(true);
  device.features.clear();
  render();
  assert.equal(reads.length,0);
  assert.deepEqual(submits.map(a=>a.length),[1,1,1]);
});
test('a late sample from the previous trial cannot affect a new reference',async()=>{
  const {sandbox:s,render,reads}=deviceFixture();
  s.installPlantGpuProbe(true);
  render();
  s.pollPlantGpuProbe(true);
  reads[0].resolve();
  await tick();
  assert.equal(s.pollPlantGpuProbe(false),0);
  render();
  reads[1].resolve();
  await tick();
  assert.equal(s.pollPlantGpuProbe(false),2.5);
  assert.equal(s.pollPlantGpuProbe(false),0);
});
test('saturated and failed GPU readbacks still submit each frame once',async()=>{
  const {sandbox:s,render,reads,submits}=deviceFixture();
  s.installPlantGpuProbe(true);
  for(let i=0;i<9;i++)render();
  assert.equal(reads.length,8);
  assert.deepEqual(submits.map(a=>a.length),[3,3,3,3,3,3,3,3,1]);
  reads[0].reject(Error('device lost'));
  await tick();
  assert.equal(s.pollPlantGpuProbe(false),-1);
  render();
  assert.equal(submits.at(-1).length,1);
  assert.equal(submits.length,10);
});