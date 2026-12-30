// Run with node scripts/web-scene-check.mjs --engineering. Use a fresh PLANT_COLOUR_OUTPUT.
// PLANT_COLOUR_BASELINE=1 only captures the old palette; it never certifies the new one.
// Shared geometry is intentional. Selecting one clamp must not recolour its twin.
import assert from "node:assert/strict";
import { existsSync, lstatSync, mkdirSync, writeFileSync, realpathSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { execFileSync } from "node:child_process";

const roles = ["PCLA", "SCTN", "PCLA", "TUBI", "ELBO", "FLAN", "CTSTRA", "INST"];
export function engineeringRows(sample) {
  return roles.map((generic, i) => {
    const x = (i % 4 - 1.5) * 360;
    const z = i < 4 ? 450 : 100;
    return {
      ...sample, refno: "7_" + (900 + i), owner: "7_70", generic, tube: null,
      world_aabb: { mins: [x - 95, -95, z - 95], maxs: [x + 95, 95, z + 95] },
      world_trans: { translation: [x, 0, z], scale: [1, 1, 1], rotation: [0, 0, 0, 1] },
      insts: [{ geo_hash: "geoShared", is_tubi: false, is_invalid_tubi: false }],
    };
  });
}

// Sample actual composited screenshots, not a copy of the Rust palette.
async function analyse(page, bytes) {
  return page.evaluate(async (base64) => {
    const bin = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
    const image = await createImageBitmap(new Blob([bin], { type: "image/png" }));
    const { width, height } = image;
    const ctx = new OffscreenCanvas(width, height).getContext("2d");
    ctx.drawImage(image, 0, 0);
    image.close();
    const rgba = ctx.getImageData(0, 0, width, height).data;
    const totals = { purple: 0, tan: 0, yellow: 0, green: 0, neutral: 0, orange: 0 };
    const points = [];
    const limit = Math.floor(width * 0.79);
    for (let y = 150; y < height - 70; y++) {
      let start = -1;
      for (let x = Math.floor(width * 0.23); x < limit; x++) {
        const offset = (y * width + x) * 4;
        const r = rgba[offset], g = rgba[offset + 1], b = rgba[offset + 2];
        if (r > 130 && r - g > 64 && b - g > 64 && Math.abs(b - r) < 20) totals.purple++;
        if (g - r > 60 && g - b > 60) totals.green++;
        if (r - b > 62 && g - b > 34 && r - g < 60) totals.yellow++;
        if (r - g > 65 && g - b > 35) totals.orange++;
        if (Math.max(r,g,b) - Math.min(r,g,b) <= 4 && r > 112 && r < 240) totals.neutral++;
        const tan = r - g > 20 && r - g < 40 && g - b > 5 && g - b < 18;
        if (tan) {
          totals.tan++;
          if (start === -1) start = x;
        } else if (start !== -1) {
          if (x - start > 18) points.push({ x: (x + start) >> 1, y, length: x - start });
          start = -1;
        }
      }
    }
    // Choose a safe interior point on the leftmost tan component.
    const left = points.length ? Math.min(...points.map(p => p.x)) : 0;
    const group = points.filter(p => p.x < left + 30);
    const point = group[Math.floor(group.length / 2)];
    // The fixture fixes the exact viewport at 1300 × 810, with no overlay at these sample points.
    if (width !== 1300 || height !== 810) throw Error("Unexpected screenshot dimensions");
    function sample(x, y, radius = 3) {
      const channels = [[], [], []];
      for (let yy = y - radius; yy <= y + radius; yy++)
        for (let xx = x - 3; xx <= x + 3; xx++)
          channels.forEach((arr, c) => arr.push(rgba[(yy * width + xx) * 4 + c]));
      return channels.map(arr => arr.sort((a,b) => a-b)[arr.length >> 1]);
    }
    const background = [128, 291, 455, 618, 781].map(y => sample(402, y, 0));
    const samples = [[458,385], [536,410], [622,434], [713,464],
      [478,476], [554,504], [635,535], [724,579]].map(([x,y]) => sample(x,y));
    return { totals, point, background, samples };
  }, bytes.toString("base64"));
}

function outputFolder() {
  assert.ok(process.env.PLANT_COLOUR_OUTPUT, "Set PLANT_COLOUR_OUTPUT");
  const out = resolve(process.env.PLANT_COLOUR_OUTPUT);
  if (process.platform === "win32") {
    assert.match(out, /^[A-BD-Z]:\\/i);
    const subst = execFileSync("subst.exe", { encoding: "utf8", windowsHide: true });
    assert.ok(!subst.toUpperCase().split(/\r?\n/).some(line => line.startsWith(out.slice(0, 2).toUpperCase())));
  }
  for (let dir = out; ; dir = dirname(dir)) {
    if (existsSync(dir)) {
      assert.ok(!lstatSync(dir).isSymbolicLink(), "Output contains a link");
      assert.equal(realpathSync.native(dir).toLowerCase(), dir.toLowerCase());
    }
    if (dir === dirname(dir)) break;
  }
  mkdirSync(out, { recursive: true });
  return out;
}

export async function verifyEngineering(page, backend, failures, reports) {
  const out = outputFolder();
  const result = { backend, baseline: process.env.PLANT_COLOUR_BASELINE === "1", frames: {} };
  // The egui canvas reads button edges and the current pointer on animation
  // frames. Hold each position over two frames (including release) instead of
  // sending move/down/up/leave together between adjacent draws.
  const settlePointer = () => page.evaluate(() => new Promise(resolve =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  const click = async (x,y) => {
    await page.mouse.move(x,y);
    await settlePointer();
    await page.mouse.down();
    await settlePointer();
    await page.mouse.up();
    await settlePointer();
  };
  async function capture(name) {
    await page.waitForTimeout(550);
    const bytes = await page.screenshot();
    writeFileSync(join(out, backend + "-" + name + ".png"), bytes, { flag: "wx" });
    const sample = await analyse(page, bytes);
    result.frames[name] = sample;
    console.log(backend, name, JSON.stringify(sample));
    return sample;
  }
  await page.mouse.move(12, 12);
  await page.waitForTimeout(1200);
  await click(798, 281);
  await page.mouse.move(12, 12);
  const first = await capture("base");
  result.records = reports.at(-1)?.records;
  if (!result.baseline) {
    assert.equal(reports.at(-1)?.records, roles.length);
    for (const [i, value] of [60, 102, 145, 187, 229].entries()) {
      assert.ok(first.background[i].every(x => Math.abs(x - value) <= 2),
        "Bad background stop " + i + ": " + first.background[i]);
    }
    const checkRoles = sample => {
      for (const [i, [r,g,b]] of sample.samples.entries()) {
        const role = roles[i];
        if (i <= 2) assert.ok(r-g > 18 && g-b > 4 && g-b < 18, role + " should be tan");
        else if (i <= 5) assert.ok(Math.max(r,g,b) - Math.min(r,g,b) <= 6, role + " should be silver");
        else if (i === 6) assert.ok(g-r > 60 && g-b > 60, "Tray must stay green");
        else assert.ok(r-b > 62 && g-b > 34, "Expected warm yellow INST");
      }
    };
    checkRoles(first);
    assert.ok(first.totals.tan > 300 && first.totals.green > 150 && first.totals.yellow > 150);
    assert.ok(first.totals.purple < 30 && first.point);
    const {x, y} = first.point;
    await page.mouse.move(x, y);
    const hover = await capture("hover");
    assert.ok(hover.totals.orange > first.totals.orange + 100, "No orange preselection");
    assert.ok(hover.totals.purple < 30, "Hover must not select");
    await click(x, y);
    await page.mouse.move(12, 12);
    const picked = await capture("picked");
    assert.ok(picked.totals.purple > 150 && picked.totals.tan > 150, "Selection leaked to shared instances");
    assert.ok(picked.totals.tan < first.totals.tan - 100);
    const [pr, pg, pb] = picked.samples[0];
    assert.ok(pr - pg > 64 && pb - pg > 64);
    const unchanged = (actual, expected) => actual.every((rgb, i) =>
      rgb.every((x, j) => Math.abs(x - expected[i][j]) <= 2));
    assert.ok(unchanged(picked.samples.slice(1), first.samples.slice(1)), "Non-target part changed");
    // Replace the single selection with the other clamp, not another click on the same geometry.
    await click(622, 434);
    await page.mouse.move(12, 12);
    const replaced = await capture("replaced");
    assert.ok(unchanged(replaced.samples.slice(0, 2), first.samples.slice(0, 2)));
    const [r2, g2, b2] = replaced.samples[2];
    assert.ok(r2 - g2 > 64 && b2 - g2 > 64, "Selection did not switch to the second clamp");
    // A blank viewport click replaces the selection. Escape cancels tools, not a selection.
    await click(798, 281);
    await page.mouse.move(12, 12);
    const restored = await capture("restored");
    assert.ok(restored.totals.purple < 30, "Selection still visible");
    checkRoles(restored);
    assert.ok(unchanged(restored.samples, first.samples), "Restored roles differ from baseline");
    assert.equal(restored.background.length, 5);
    assert.ok(unchanged(restored.background, first.background), "Background changed after picking");
    assert.ok(Math.abs(restored.totals.tan - first.totals.tan) <= first.totals.tan * 0.05);
  }
  assert.deepEqual(failures, []);
  writeFileSync(join(out, backend + "-check.json"), JSON.stringify(result, null, 2), { flag: "wx" });
}

// Exercise the real egui controls and the composited model, without poking Rust state.
export async function verifyPaletteEditor(page, backend, failures, recoveryAction) {
  const out = outputFolder();
  const save = async (tag) => {
    await page.waitForTimeout(650);
    const png = await page.screenshot();
    writeFileSync(join(out,backend+"-"+tag+".png"),png,{flag:"wx"});
    return analyse(page,png);
  };
  const click = async (x,y) => {
    await page.mouse.move(x,y);
    await page.waitForTimeout(85);
    await page.mouse.click(x,y,{delay:90});
    await page.waitForTimeout(450);
  };
  const preferences = () => page.evaluate(()=>JSON.parse(localStorage.getItem("plant-ui.appearance.v1")));
  const open = async () => {await click(1087,51);await click(270,321);};
  await page.waitForTimeout(1100);
  await click(798,281);await page.mouse.move(12,12);
  if (recoveryAction) {
    const reloadModel = async () => {
      await page.reload();
      await page.waitForFunction(() => window.snap?.connected && !window.snap.blocked &&
        window.snap.rows?.some(row => row.name.includes("TEST-SCENE")), null, {timeout:45000});
      await recoveryAction("toggle");
      await recoveryAction("show");
      await page.waitForFunction(() => window.snap.rows.some(row => row.state === "已显示"), null, {timeout:40000});
      await click(798,281);
      await page.mouse.move(12,12);
      assert.equal(await page.evaluate(() => window.backend), backend);
    };
    const typed = await save("by-type");
    for (const [i, [r,g,b]] of typed.samples.entries()) {
      if (i <= 2) assert.ok(r-g > 18 && g-b > 4 && g-b < 18, roles[i] + " should be tan");
      else if (i <= 4) assert.ok(g > r+60 && g > b+60, roles[i] + " should be green by type");
      else assert.ok(r-g > 7 && r-g < 25 && g-b > 7 && g-b < 25, roles[i] + " should be beige");
    }
    await open();
    await save("by-type-settings");
    await click(653,226); // 采用工程银灰
    assert.equal((await preferences())?.look?.colour_scheme ?? null, null, "Preview was saved");
    await click(945,681);
    assert.equal((await preferences()).look.colour_scheme, "engineering");
    await click(1001,681);
    await page.mouse.move(12,12);
    const silver = await save("silver");
    for (const [r,g,b] of silver.samples.slice(3,6)) {
      assert.ok(Math.max(r,g,b)-Math.min(r,g,b) <= 6 && r > 110 && r < 240, "Expected silver pipe fittings");
    }
    const [r,g,b] = silver.samples[6];
    assert.ok(g > r+60 && g > b+60, "Expected green engineering tray");
    assert.deepEqual(silver.samples.slice(0,3), typed.samples.slice(0,3), "Support colour changed");
    await reloadModel();
    assert.deepEqual((await save("silver-reload")).samples, silver.samples, "Personal choice was lost");
    await open();
    await click(275,680); // 恢复本页默认值
    await click(1059,679);
    assert.equal((await preferences()).look.colour_scheme, "by_type");
    await page.mouse.move(12,12);
    assert.deepEqual((await save("reset")).samples, typed.samples, "Reset did not restore type colours");
    await reloadModel();
    assert.deepEqual((await save("reload")).samples, typed.samples, "Type colours did not survive reload");
    await open();
    await click(653,226);
    await click(945,681);
    await click(871,226); // 跟随站点
    await click(1059,679);
    assert.equal((await preferences()).look?.colour_scheme ?? null, null, "Site choice was pinned");
    await page.mouse.move(12,12);
    assert.deepEqual((await save("follow")).samples, typed.samples, "Wrong site default");
    assert.deepEqual(failures, []);
    const record = {backend, byType:typed.samples, silver:silver.samples, reset:true, reload:true, follow:true};
    writeFileSync(join(out,backend+"-recovery.json"), JSON.stringify(record,null,2), {flag:"wx"});
    console.log("by-type recovery ok", JSON.stringify(record));
    return;
  }
  const base=await save("silver");
  await open();
  await save("settings");
  await click(830,482);await page.keyboard.press("Control+a");
  await page.keyboard.type("#0077FF",{delay:75});
  await save("preview");
  assert.equal((await preferences())?.profiles?.active ?? null,null,"draft leaked to storage");
  await click(945,681);
  const applied=(await preferences()).profiles;
  assert.ok(applied.active,"missing personal palette");
  assert.equal(applied.items[0].changes[0].id,"eng.pipe");
  assert.equal(applied.items[0].changes[0].colour,"#0077FF");
  await click(760,226);await save("design");
  await click(1001,681);await page.mouse.move(12,12);
  const restored=await save("cancel");
  assert.deepEqual((await preferences()).profiles,applied);
  for(const i of [3,4,5]) {
    const [r,g,b]=restored.samples[i];assert.ok(b-r>75&&b-g>35,"pipe not repainted after cancel");
  }
  for(const i of [0,1,2,6,7])assert.deepEqual(restored.samples[i],base.samples[i],"unrelated part changed");
  await page.reload();
  await page.waitForFunction(()=>window.snap?.connected&&!window.snap?.blocked,null,{timeout:45000});
  await page.waitForTimeout(900);await open();await save("reload");
  assert.deepEqual((await preferences()).profiles,applied);
  await click(760,226);await click(1059,679);
  assert.equal((await preferences()).look.colour_scheme,"e3d_design");
  await open();await click(653,226);await click(1059,679);
  const final=await preferences();
  assert.equal(final.look.colour_scheme,"engineering");
  assert.equal(final.profiles.active,null);
  assert.equal(final.profiles.items.length,1);
  assert.deepEqual(failures,[]);
  // Inject a real setItem failure, then retry the same applied draft without
  // another edit. A different tab changing storage must block the next save.
  await page.evaluate(() => {
    const nativeSet = Storage.prototype.setItem;
    window.restoreSet = () => { Storage.prototype.setItem = nativeSet; };
    Storage.prototype.setItem = function(key, value) {
      if (key === "plant-ui.appearance.v1") throw new DOMException("quota","QuotaExceededError");
      return nativeSet.call(this,key,value);
    };
  });
  await open(); await click(760,226); await click(945,681);
  assert.deepEqual(await preferences(),final,"quota failure overwrote stored profile");
  await page.evaluate(() => window.restoreSet());
  await click(945,681);
  assert.equal((await preferences()).look.colour_scheme,"e3d_design","retry did not persist the draft");
  await click(1001,681);
  const other = await page.evaluate(() => {
    const key = "plant-ui.appearance.v1";
    const original = JSON.parse(localStorage.getItem(key));
    original.profiles.items[0].name = "另一个窗口的方案";
    localStorage.setItem(key,JSON.stringify(original));
    return original;
  });
  await open(); await click(653,226); await click(945,681);
  assert.deepEqual(await preferences(),other,"a stale window overwrote preferences");
  await click(1001,681);
  assert.deepEqual(failures,[]);
  const record={backend,applied:applied.items[0].changes[0].colour,base:base.samples,restored:restored.samples,design:true,reset:true,reload:true,quotaRetry:true,conflict:true};
  writeFileSync(join(out,backend+"-editor.json"),JSON.stringify(record,null,2),{flag:"wx"});
  console.log("palette editor ok",JSON.stringify(record));
}

// This fixture differs from the engineering regression: one PIPE and four conditional
// objects use the same mesh. Only the latter four should trigger the facts route.
const designCases = {
  "7/904": ["GENSEC", { stru_purp: "CPUS" }],
  "7/905": ["CWBRAN", { iclass: "POWER" }],
  "7/906": ["BRAN", { zone_purp: "CABL" }],
  "7/907": ["PANE", { owner_type: "FRMW" }],
};

export function designRows(sample) {
  return engineeringRows(sample).map((row, index) => ({
    ...row,
    generic: index === 3 ? "PIPE" : designCases[row.refno.replace("_", "/")]?.[0] ?? row.generic,
  }));
}

export function designFacts(body) {
  assert.deepEqual([...body.refnos].sort(), Object.keys(designCases));
  return {
    source: "e3d-io", sessions: {7: 40},
    items: body.refnos.map(refno => {
      const [noun, attributes] = designCases[refno];
      return {refno, dbnum: 7, noun, facts: {attributes, room_shell: false}};
    }),
  };
}

export async function verifyDesign(page, backend, failures, seen) {
  const out = outputFolder();
  const capture = async tag => {
    await page.waitForTimeout(800);
    const png = await page.screenshot();
    writeFileSync(join(out, backend + "-" + tag + ".png"), png, {flag:"wx"});
    return (await analyse(page,png)).samples;
  };
  const click = async (x,y) => {
    await page.mouse.move(x,y);
    await page.waitForTimeout(95);
    await page.mouse.click(x,y,{delay:90});
    await page.waitForTimeout(460);
  };
  await page.waitForTimeout(1100);
  await click(798,281); await page.mouse.move(12,12);
  const before = await capture("engineering");
  const geometry = () => seen.filter(p => p==="/api/v1/model/records" || p==="/api/v1/meshes/batch" || p.endsWith(".mesh"));
  const originalRequests = geometry();
  const facts = () => seen.filter(p => p==="/api/v1/model/colour-facts").length;
  assert.equal(facts(),0,"engineering should not fetch conditional attributes");
  await click(1087,51);
  await click(270,321);
  await click(760,226);
  await click(1059,679);
  await page.mouse.move(12,12);
  await page.waitForTimeout(1000);
  const after = await capture("design");
  console.log("Design switch",JSON.stringify({backend,before,after,requests:facts(),geometry:geometry()}));
  assert.equal(facts(),1,"expected one deduplicated attribute batch");
  assert.deepEqual(geometry(),originalRequests,"palette change fetched geometry");
  assert.deepEqual(after.slice(0,3),before.slice(0,3));
  const [[pr,pg,pb],[sr,sg,sb],[ar,ag,ab],[yr,yg,yb],[wr,wg,wb]]=after.slice(3);
  assert.ok(pg>pr+60 && pg>pb+60,"PIPE should be green");
  assert.ok(sb>sr+40 && sb>sg && sg>sr,"CPUS should be lightblue");
  assert.ok(ar>ag+40 && ag>ab+40,"POWER should be orangered");
  assert.ok(Math.abs(yr-yg)<10 && Math.min(yr,yg)>yb+90,"CABL should be yellow");
  assert.ok(wr>wg && wg>wb && wr>wb+30,"structural panel should be wheat");
  assert.deepEqual(failures,[]);
  writeFileSync(join(out,backend+"-design.json"),JSON.stringify({backend,before,after,requests:facts(),geometry:geometry(),failures},null,2),{flag:"wx"});
}


// Keep the audit's geometry and sample centres. Only the evidence changes.
export function parityRows(sample) {
  const types = ["TUBI", "TUBI", "TUBI", "PIPE", "BOX", "BOX", "EQUI", "GENSEC"];
  const facts = [null, { inherited_type: "PIPE" }, { explicit_rgb: [255, 0, 0] },
    null, null, { inherited_type: "EQUI" }, null, null];
  return engineeringRows(sample).map((row, i) => ({
    ...row, generic: types[i], colour_facts: facts[i],
  }));
}

export function parityFacts(body, scenario, batch) {
  const session = scenario === "mixed" ? 39 + batch : 40;
  const items = body.refnos.map(refno => {
    const noun = { "7/900": "BRAN", "7/904": "BOX", "7/907": "GENSEC" }[refno];
    const attributes = noun === "GENSEC" ? {stru_purp:"CPUS"} : {zone_purp:"PROC"};
    const inheritance = noun === "GENSEC" ? {status:"none"} : {
      status:"confirmed", refno: noun === "BRAN" ? "7/31" : "7/41",
      noun: noun === "BRAN" ? "PIPE" : "EQUI", attributes:{zone_purp:"PROC"},
    };
    return {refno, noun, dbnum:7, facts:{attributes, inheritance}};
  });
  return {source:"e3d-io", sessions:{7:session}, items};
}

export async function verifyParity(page, backend, failures, seen, batches, scenario) {
  const out = outputFolder();
  await page.waitForTimeout(1100);
  await page.mouse.move(798,281);
  await page.waitForTimeout(140);
  await page.mouse.click(798,281,{delay:165});
  await page.mouse.move(12,12);
  const count = scenario === "mixed" ? 3 : scenario === "unknown" ? 0 : 1;
  for(let i=0;i<60 && batches.length<count;++i) await page.waitForTimeout(150);
  await page.waitForTimeout(1000);
  const png = await page.screenshot();
  const {samples,background} = await analyse(page,png);
  const name = backend+"-parity-"+scenario;
  writeFileSync(join(out,name+".png"),png,{flag:"wx"});
  writeFileSync(join(out,name+".json"),JSON.stringify({backend,scenario,samples,background,batches,failures,seen},null,2),{flag:"wx"});
  assert.deepEqual(failures,[]);
  assert.equal(batches.length,count);
  const keys=batches.flatMap(b=>b.refnos);
  assert.deepEqual([...keys].sort(),count ? ["7/900","7/904","7/907"] : []);
  for(const b of batches) assert.deepEqual(b.expected_sessions,{"7":40});
  const [t,peer,red,pipe,box,other,equi,sec]=samples;
  const grey=([r,g,b])=>Math.max(r,g,b)-Math.min(r,g,b)<4;
  const green=([r,g,b])=>g>r+60 && g>b+60;
  const gold=([r,g,b])=>r>g+25 && g>b+65;
  const blue=([r,g,b])=>b>r+40 && b>g && g>r;
  const accept=id=>scenario==="matched" || (scenario==="mixed" && id===keys[0]);
  assert.ok(green(peer) && green(pipe) && gold(other) && gold(equi) && red[0]>red[1]+90);
  for(const [id,rgb,colour] of [["7/900",t,green],["7/904",box,gold],["7/907",sec,blue]]){
    assert.ok((accept(id)?colour:grey)(rgb),[backend,scenario,id,rgb].join(" "));
  }
  assert.equal(seen.filter(x=>x==="/api/v1/model/records").length,1);
  assert.equal(seen.filter(x=>x.endsWith(".mesh") || x.endsWith("/meshes/batch")).length,1);
  assert.ok(background.every((c,i)=>c.every(v=>Math.abs(v-[159,180,201,222,242][i])<=1)));
  console.log("parity",name,JSON.stringify({samples,keys}));
}


export async function verifyDesignReference(page, backend, failures) {
  const out = outputFolder();
  const click = async (x, y) => {
    await page.mouse.move(x, y);
    await page.waitForTimeout(120);
    await page.mouse.click(x, y, {delay:130});
    await page.waitForTimeout(510);
  };
  const snapshot = async tag => {
    await page.waitForTimeout(420);
    await page.screenshot({path:join(out, backend + "-" + tag + ".png")});
  };
  const prefs = () => page.evaluate(() => JSON.parse(localStorage.getItem("plant-ui.appearance.v1")));
  await page.waitForTimeout(1250);
  await click(798,281);
  await page.mouse.move(12,12);
  await click(1087,51);
  await click(270,276);
  await page.mouse.move(740,492);
  await page.mouse.wheel(0,680);
  await page.waitForTimeout(920);
  await snapshot("graphics");
  await click(491,595);
  await snapshot("reference-preview");
  await click(1058,679);
  await page.mouse.move(12,12);
  await snapshot("applied");
  const saved = await prefs();
  assert.equal(saved.look.colour_scheme, "e3d_design");
  assert.equal(saved.look.background, "e3d_grey");
  assert.equal(saved.look.preset, "e3d31_factory");
  assert.equal(saved.look.gradient, true);
  assert.equal(saved.look.hlr, true);
  assert.equal(saved.look.ao, true);
  assert.equal(saved.look.aa, "ssaa2x2");
  await page.reload();
  await page.waitForFunction(() => window.snap?.connected && !window.snap?.blocked,null,{timeout:45000});
  await page.waitForTimeout(1200);
  assert.deepEqual(await prefs(),saved);
  await click(1087,51);
  await click(270,276);
  await snapshot("reloaded");
  assert.deepEqual(failures, []);
  writeFileSync(join(out,backend+"-reference.json"),JSON.stringify(saved.look,null,2),{flag:"wx"});
  console.log("reference OK",backend);
}
