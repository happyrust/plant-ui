import { test } from "node:test";
import assert from "node:assert/strict";
import { supportFixture } from "./measurement-fixture.mjs";

const params = {refno:"7/1", result_mode:"review", tolerance:"1"};
const read = (op, args={})=>supportFixture("/api/v1/spatial/"+op,new URLSearchParams({...params,...args}));
test("support fixture separates S1 and per-axis S2 evidence",()=>{
  const s1=read("support-position",{suppo_type:"S1"});
  assert.equal(s1.results[0].anchor_kind,"disc.center");
  assert.equal(s1.results[0].distances,null);
  const s2=read("support-position",{suppo_type:"S2",radius:"5000"});
  const d=s2.candidates[0].distances;
  assert.equal(d.x,null);
  assert.equal(d.y.confidence,"confirmed");
  assert.equal(d.z.confidence,"review");
  assert.ok(s2.partial);
});
test("support fixture has signed offsets and independent clamp and span evidence",()=>{
  assert.equal(read("support-panel").results[0].contact_distance_mm,0);
  const o=read("support-panel-offset").results[0];
  assert.deepEqual(o.vector,o.panel_center.map((v,i)=>v-o.anchor_point[i]));
  const f=read("pcla-component").candidates[0].fit;
  assert.ok(f.axial_overlap&&!f.diameter_match);
  const span=read("support-span").results[0];
  assert.notEqual(span.left.support_refno,span.right.support_refno);
  assert.equal(read("support-span",{result_mode:""}),undefined);
});
