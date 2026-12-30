// 回环测试的网格与服务应答，全部尺寸使用毫米。
export function cuboid(half) {
  const vertices = [],
    normals = [],
    indices = [];
  for (let axis = 0; axis < 3; axis++) {
    for (const sign of [-1, 1]) {
      const start = vertices.length / 3;
      for (const [x, y] of [
        [-1, -1],
        [1, -1],
        [1, 1],
        [-1, 1],
      ]) {
        const pos = [0, 0, 0],
          normal = [0, 0, 0];
        pos[axis] = sign * half;
        pos[(axis + 1) % 3] = sign * x * half;
        pos[(axis + 2) % 3] = y * half;
        normal[axis] = sign;
        vertices.push(...pos);
        normals.push(...normal);
      }
      indices.push(...[0, 1, 2, 0, 2, 3].map((i) => start + i));
    }
  }
  const root = 4 * (indices.length + vertices.length + normals.length);
  const bytes = Buffer.alloc(root + 60);
  let cursor = 0;
  for (const [values, offset, stride] of [
    [indices, 28, 1],
    [vertices, 36, 3],
    [normals, 44, 3],
    [[], 52, 1],
  ]) {
    bytes.writeInt32LE(cursor - root - offset, root + offset);
    bytes.writeUInt32LE(values.length / stride, root + offset + 4);
    for (const v of values) {
      if (stride === 1) bytes.writeUInt32LE(v, cursor);
      else bytes.writeFloatLE(v, cursor);
      cursor += 4;
    }
  }
  return bytes;
}

const ids = ["7/1", "7/2", "7/3"];
const locations = [[-500,0,0], [0,0,0], [500,0,0]];
const node = (refno, noun, name, owner, children_count) => ({
  refno, noun, name, owner, children_count, dbnum:7, order:1, op:1,
  mod_cnt:null, children_updated:null, status_code:null,
});
const root = node("7_10","SITE","/MEASURE-SCENE","7_0",3);
const items=locations.map((pos,i)=>({
  refno:ids[i].replace("/","_"),owner:"7_10",generic:"BRAN",old_refno:null,
  world_aabb:{mins:pos.map(x=>x-180),maxs:pos.map(x=>x+180)},
  world_trans:{translation:pos,rotation:[0,0,0,1],scale:[1,1,1]},
  insts:[{geo_hash:"part"+i,is_tubi:false,is_invalid_tubi:false}],
  has_neg:false,pts:null,date:null,
}));
const xyz=([x,y,z])=>({x,y,z});
const health={version:"test",build_id:"measure",project:"DEMO",namespace:"plant",mdb:"/ALL",
  started_at:"2026-12-22T00:00:00Z",status:"ok",data_face:"read-through",capabilities:{model_lines:false}};
export function fixture(path,params,body){
  const id=(params.get("refno")||body?.refno||"").replace("_","/");
  const idx=ids.indexOf(id);
  const source=params.get("source")||"direct";
  const a=params.get("source_refno"),b=params.get("target_refno");
  const p=locations[idx]||[0,0,0];
  switch(path){
    case "/api/v1/health":return health;
    case "/api/v1/tree/roots":return {source,nodes:params.get("nouns")==="GPWL"?[]:[root]};
    case "/api/v1/tree/ancestors":return {source,refnos:[id,"7_10"]};
    case "/api/v1/tree/children":return {source,nodes:id==="7/10"?ids.map((id,i)=>node(id.replace("/","_"),"BRAN","/B"+i,"7_10",0)):[]};
    case "/api/v1/dbnums":return {dbnums:[{dbnum:7,db_type:"DESI",file_name:"fixture",initialized:true,ref0s:[7],not_in_project:false}]};
    case "/api/v1/tasks":return {tasks:[],has_more:false};
    case "/api/v1/queue":return {paused:false,rows:[]};
    case "/api/v1/model/records":return {source:"model-database",dbnum:7,items,generation_root:body?.generation_root,total:3,next_cursor:null,truncated:false,complete:true};
    case "/api/v1/element/attributes":return {source:"e3d-io",complete:true,attributes:[]};
    case "/api/v1/element/ptset":return {source:"e3d-model",refno:id,noun:idx<0?"SITE":"BRAN",unit:"mm",
      world_transform:[1,0,0,0,0,1,0,0,0,0,1,0,...p,1],points:[{number:1,pt:[0,0,0],dir:[0,0,1]}]};
    case "/api/v1/spatial/centerline":return {refno:id,segment_count:1,
      segments:[{refno:"Head~Tail",order:0,noun:"TUBI",implicit:true,start:xyz([p[0],-500,0]),
        end:xyz([p[0],500,0]),length_mm:1000,outside_diameter_mm:360,diameter_evidence:{source:"catalogue"}}]};
    case "/api/v1/spatial/nearby/branches":return {total_count:2,has_more:false,results:ids.filter(x=>x!==id).map(refno=>({refno}))};
    case "/api/v1/spatial/surface-clearance":{
      const x=locations[ids.indexOf(a)]?.[0],y=locations[ids.indexOf(b)]?.[0];
      if(x==null||y==null||x===y)return;
      const d=Math.abs(x-y)-360;
      return {success:true,unit:"mm",method:"surface_to_surface",accuracy_class:"exact-surface",
        source:{refno:a},target:{refno:b},target_kind:params.get("target_kind"),result:{
          source_point:xyz([x+Math.sign(y-x)*180,0,0]),target_point:xyz([y-Math.sign(y-x)*180,0,0]),
          distance_mm:d,intersects:false,witness:"closest-points"}};
    }
    case "/api/v1/spatial/nearest-clearance": {
      const other=ids[ids.indexOf(a)===0?1:0];
      const x=locations[ids.indexOf(a)]?.[0],y=locations[ids.indexOf(other)]?.[0];
      if(x==null)return;
      return {success:true,unit:"mm",source:{refno:a},nearest_by_group:[{group:"wall",candidates:[{
        refno:other,noun:"WALL",distance_mm:Math.abs(x-y)-360,
        annotation:{start_point:xyz([x+Math.sign(y-x)*180,0,0]),end_point:xyz([y-Math.sign(y-x)*180,0,0])}
      }]}]};
    }
    case "/api/v1/spatial/rooms":return {rooms:[]};
  }
}

// Schematic test fixture in the local three-cube coordinate system. Never a
// substitute for installation or AMS data. Keep server-side confidence per axis.
export function supportFixture(path, params) {
  const ref = params.get("refno")?.replace("/", "_");
  if (params.get("result_mode") !== "review" || !ref) return;
  const confirmed = { confidence:"confirmed", reason_codes:[], basis:"mesh" };
  const pending = reason => ({confidence:"review", reason_codes:[reason],basis:"mesh"});
  const plate = {...confirmed,panel_refno:"7_2",section_refno:"7_1",name:"DEMO-PLATE",panel_center:[200,100,0],
    contact_distance_mm:0,intersects:true,contact_point:[180,0,0]};
  const s2 = params.get("suppo_type")==="S2";
  const data={unit:"mm",result_mode:"review",source_refno:ref,source:{noun:path.endsWith("pcla-component")?"PCLA":"STRU"},
    source_version:{dbnum:7,sesno:88,databases:[{dbnum:7,sesno:88,db_type:"DESI"}]},
    applied:{tolerance:Number(params.get("tolerance"))},partial:false,warnings:[],results:[],candidates:[]};
  switch(path.split("/").at(-1)) {
    case "support-position":
      data.applied=s2?{suppo_type:"S2",target_nouns:[],radius:Number(params.get("radius"))}:{suppo_type:"S1"};
      if (s2) {
        data.partial=true;
        data.candidates.push({...pending("geometry_incomplete"),anchor_kind:"box.start",anchor_refno:"7_1",
          anchor_point:[0,0,0],suppo_type:"S2",distances:{x:null,
            y:{...confirmed,noun:"WALL",refno:"7_2",hit_point:[0,300,0],direction:[0,1,0],distance_mm:300},
            z:{...pending("geometry_incomplete"),noun:"FLOOR",refno:"7_3",hit_point:[0,0,-250],direction:[0,0,-1],distance_mm:250}}});
      } else data.results.push({...confirmed,anchor_kind:"disc.center",anchor_refno:"7_1",anchor_point:[0,0,180],suppo_type:"S1",distances:null});
      break;
    case "support-panel": data.results.push(plate);break;
    case "support-panel-offset":data.results.push({...plate,anchor_point:[-200,180,-100],anchor_refno:"7_3",anchor_kind:"PNOD.NPOS",vector:[400,-80,100]});break;
    case "pcla-component":data.candidates.push({...pending("diameter_mismatch"),bran_refno:"7_2",segment_refno:"7_1~7_2",component_refno:"7_1",implicit:true,
      clamp_point:[0,0,0],axis_point:[0,0,0],distance_mm:0,fit:{diameter_match:false,axial_overlap:true,segment_start:[-300,0,0],segment_end:[300,0,0],opening_mm:93.57,outside_diameter_mm:89}});break;
    case "support-span":data.results.push({...confirmed,bran_refno:"7_1",support_point:[0,0,0],
      left:{...confirmed,support_refno:"7_2",point:[-500,0,0],distance_mm:500},right:{...confirmed,support_refno:"7_3",point:[500,0,0],distance_mm:500}});break;
    default:return;
  }
  return data;
}

// Controlled geometry for the measurement UI. No real project or writing endpoint.
export function engineeringFixture(path, params, data){
  switch(path){
    case "/api/v1/spatial/rooms/7_10/tree":
      return {spatial_state:"ready",total_tube_count:0,truncated_candidates:false,tubes_truncated:false,room_status:{unresolved:0,library_alignment_current:true},rooms:[{refno:"7_10",room_num:"R10",specs:[{unit_types:[{noun:"BRAN",units:[{refno:"7_1",noun:"BRAN"},{refno:"7_2",noun:"BRAN"}]}]}]}]};
    case "/api/v1/spatial/nearby/branches":
      return {coverage:"global-tree-bran-tube-index-and-current-projection",total_count:1,has_more:false,truncated_candidates:false,results:[{refno:params.get("refno")==="7/1"?"7_2":"7_1",noun:"BRAN"}]};
    case "/api/v1/spatial/surface-clearance":{
      const reply=fixture(path,params,data);
      return reply?{...reply,model:{source_sesno:7,target_sesno:7}}:undefined;
    }
    case "/api/v1/spatial/clearance-capabilities":
      return {version:2,coverage:"tree-tubes-projection",preview:true,rigid_path:true,translation_path:true,max_via:16,max_poses:128,max_exclusions:128};
    case "/api/v1/spatial/envelope-clearance":{
      const pose=data.poses[0], start=pose.center_mm;
      const gap=pose.shape==="cylinder"?25:40;
      return {unit:"mm",method:"mesh-poses",coverage:"tree-tubes-projection",complete:true,truncated:false,skipped:0,checked:1,reasons:[],tube_bounds:[],hits:[{
        refno:"7_3",noun:"COLUMN",pose:0,model_sesno:7,intersects:false,distance_mm:gap,source_point_mm:start,target_point_mm:[start[0]+gap,start[1],start[2]]
      }]};
    }
    case "/api/v1/spatial/nearby":return {spatial_state:"ready",coverage:"global-tree",total_count:1,truncated_candidates:false,has_more:false,results:[{refno:"7_3",aabb:{min:[100,-100,1500],max:[900,100,2600]}}]};
    case "/api/v1/spatial/clearance-preview":{
      const point={source:"7_1",target:"7_2",sessions:[7,7],intersects:false};
      const before={...point,distance_mm:140,remaining_mm:140,points_mm:[[-320,0,0],[-180,0,0]]};
      const after={...point,distance_mm:40,remaining_mm:40,points_mm:[[-220,0,0],[-180,0,0]]};
      return {trial:true,unit:"mm",delta_mm:[100,0,0],before,after,path:{method:"mesh-translation-bounds",waypoints_mm:[[0,0,0],[100,0,0]],status:"separated",length_mm:100,minimum:{...after,delta_mm:[100,0,0],segment:0,fraction:1,travel_mm:100},first_hit:null,samples:3,unresolved:0,budget_exhausted:false,tolerance_mm:0.1,lower_mm:39.9,first_possible_mm:null}};
    }
    case "/api/v1/rule-check/rule-pack":return {project:"DEMO",active:true,checksum:"fixture-v1",revision:42,overrides:{}};
    case "/api/v1/rule-check/rules":return [{id:"DEMO-10",title:"间隔示例",unit:"mm",threshold_mm:100,requirement:">= 100 mm"}];
    case "/api/v1/rule-check/readiness-audit":return {status:"passed",engine_readiness:{spatial:"passed"}};
    case "/api/v1/rule-check/quick-run":
      return {rule_pack_revision:42,rule_pack_checksum:"fixture-v1",readiness_status:"passed",warnings:[],summary:{rule_results:[{rule_id:"DEMO-10",engine:"spatial",verdict:"violated",truncated:false,violation_total:1,effective_requirement:">= 100 mm",coverage:{checked:1,applicable:1,pending:0,unchecked:0,reasons:{}}}],total_findings:1,pending_count:0,details_complete:true,geometry_coverage_version:1}};
    case "/api/v1/rule-check/runs":
      return {offset:0,total:1,items:[{project:"DEMO",mdb:"/ALL",namespace:"plant",run_id:"demo-1",status:"completed",rule_pack_revision:42,summary:{total_findings:1,pending_count:0,verdict:"violated",details_complete:true}}]};
    case "/api/v1/rule-check/runs/demo-1":return {project:"DEMO",mdb:"/ALL",namespace:"plant",run_id:"demo-1",status:"completed",rule_pack_revision:42,durable:true};
    case "/api/v1/rule-check/runs/demo-1/findings":return {offset:0,total:1,run_id:"demo-1",items:[{run_id:"demo-1",seq:1,kind:"violation",measured_mm:40,source_refno:"7_1",target_refno:"7_2",rule_id:"DEMO-10",severity:"warning",witness:{intersects:false,source_point:[-220,0,0],target_point:[-180,0,0]},effective_requirement:">= 100 mm"}]};
  }
}
