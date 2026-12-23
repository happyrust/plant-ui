import { createRequire } from "node:module";
import { mkdtempSync, realpathSync, lstatSync, readdirSync, rmSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, sep, resolve, join, isAbsolute } from "node:path";
import { tmpdir } from "node:os";
import assert from "node:assert/strict";

const { chromium } = createRequire(import.meta.url)("playwright-core");

function directory(path) {
  assert(path && isAbsolute(path));
  if (process.platform === "win32") {
    assert(/^[DE]:\\/i.test(resolve(path)) && /^[DE]:\\/i.test(realpathSync.native(path)));
    for (let p = resolve(path); dirname(p) !== p; p = dirname(p)) {
      assert(!lstatSync(p).isSymbolicLink(), "No links in test output paths");
    }
  }
  return resolve(path);
}

function cleanup(root) {
  assert.equal(dirname(directory(root)), resolve(tmpdir()));
  const prefix = realpathSync.native(root) + sep;
  function verify(dir) {
    for (const entry of readdirSync(dir)) {
      const file = join(dir, entry);
      const stat = lstatSync(file);
      assert(!stat.isSymbolicLink() && realpathSync.native(file).startsWith(prefix));
      if (stat.isDirectory()) verify(file);
    }
  }
  verify(root);
  rmSync(root, { recursive: true, maxRetries: 5, retryDelay: 250 });
}

export async function openHistoryBrowser({ url, chrome, out, args, renderer }) {
  assert(["127.0.0.1", "localhost"].includes(new URL(url).hostname));
  assert(["webgpu", "webgl2"].includes(renderer));
  assert(isAbsolute(chrome) && isAbsolute(out));
  if (process.platform === "win32") {
    for (const dir of [process.env.TEMP, process.env.TMP, process.env.TMPDIR, tmpdir(),
      process.env.USERPROFILE, process.env.APPDATA, process.env.LOCALAPPDATA, dirname(out)]) directory(dir);
  }
  mkdirSync(out, { recursive: true });
  directory(out);
  assert.equal(readdirSync(out).length, 0, "Require a fresh evidence folder");
  const root = mkdtempSync(join(directory(tmpdir()), "history-browser-"));
  let context;
  async function close() {
    try { await context?.close(); } finally { cleanup(root); }
  }
  try {
    context = await chromium.launchPersistentContext(join(root, "profile"), {
      executablePath: chrome, headless: true, viewport: { width: 1440, height: 900 },
      downloadsPath: join(root, "downloads"),
      args: ["--disable-background-networking", "--no-first-run", "--disable-breakpad",
        "--disable-crash-reporter", "--disk-cache-dir=" + join(root, "cache"),
        "--crash-dumps-dir=" + join(root, "crashes"), ...(args || [])],
    });
    const page = context.pages()[0] ?? await context.newPage();
    await page.addInitScript(() => {
      const install = () => {
        const canvas = document.getElementById("rs-plant");
        if (canvas) {
          canvas.setAttribute("data-history-probe", "1");
          observer.disconnect();
        }
      };
      const observer = new MutationObserver(install);
      observer.observe(document, {childList:true, subtree:true});
      install();
    });
    const errors = [];
    let gpu = false;
    page.on("pageerror", e => errors.push(String(e)));
    page.on("console", message => {
      const body = message.text();
      if (body.includes("BrowserWebGpu")) gpu = true;
      if (/panicked at|validation error|quitting the application|caught rendering error/i.test(body))
        errors.push(body.slice(0, 260));
    });
    const state = () => page.evaluate(() => JSON.parse(document.querySelector("canvas")?.dataset.history || "null"));
    async function wait(predicate, timeout = 105000, allowError = false) {
      const end = Date.now() + timeout;
      let last;
      while (Date.now() < end) {
        last = await state();
        if (errors.length || (!allowError && last?.error)) break;
        if (last && predicate(last)) return last;
        await page.waitForTimeout(65);
      }
      await page.screenshot({path: join(out, "timeout.png")}).catch(() => {});
      writeFileSync(join(out, "timeout.json"), JSON.stringify({ last, errors }));
      throw Error("History check failed " + JSON.stringify({at:last?.displayed, target:last?.target, errors}));
    }
    async function control(name, x = .5, y = .5) {
      const s = await wait(v => v.inline?.bounds?.[name], 30000, ["retry", "first", "close"].includes(name));
      const [left, top, w, h] = s.inline.bounds[name];
      return [left + w*x, top + h*y];
    }
    async function painted() {
      // A requestAnimationFrame can precede the egui draw on WebGL2.
      await page.evaluate(() => new Promise(resolve => {
        let frames = 0;
        function frame() {
          if (++frames >= 2) resolve();
          else requestAnimationFrame(frame);
        }
        requestAnimationFrame(frame);
      }));
    }
    async function liveControl(name, timeout = 30000) {
      const pending = await page.waitForFunction(key => {
        const raw = document.querySelector("canvas")?.dataset.historyTargets;
        if (!raw) return;
        const targets = JSON.parse(raw);
        const rect = key === "other-site" ?
          Object.entries(targets).find(([name,rect])=>name.startsWith("row-") && name!=="row-9304_2" && rect[3]>18)?.[1] :
          key === "selected-other" ? Object.entries(targets).find(([name])=>name.startsWith("selected-") && name!=="selected-9304_2")?.[1] : targets[key];
        if (rect && rect[2] > 0 && rect[3] > 0) return [rect[0]+rect[2]/2, rect[1]+rect[3]/2];
      }, name, {timeout});
      try { return await pending.jsonValue(); } finally { await pending.dispose(); }
    }
    const exitHistory = () => page.waitForFunction(() => !document.querySelector("canvas")?.dataset.history, null, {timeout:30000});
    async function liveClick(name, button = "left") {
      const [x,y] = await liveControl(name);
      await page.mouse.move(x,y);
      await painted();
      await page.mouse.click(x,y,{button});
      await painted();
    }
    async function click(x, y, delay = 0) {
      await page.mouse.move(x, y);
      await painted();
      await page.mouse.down();
      await painted();
      await page.mouse.up();
      await painted();
      if (delay) await page.waitForTimeout(delay);
    }
    async function hit(name, x, y) {
      const tab = name === "savesTab" ? true : name === "changesTab" ? false : undefined;
      if (tab !== undefined) {
        for (let attempt = 0; attempt < 3; attempt++) {
          if ((await state())?.records === tab) return;
          await click(...await control(name, x, y));
          const acknowledged = await page.waitForFunction(value => {
            const data = JSON.parse(document.querySelector("canvas")?.dataset.history || "null");
            return data?.records === value;
          }, tab, {timeout: 2600}).catch(e => {
            if (e.name !== "TimeoutError") throw e;
          });
          if (acknowledged) { await acknowledged.dispose(); return; }
        }
        throw Error("Tab did not change: " + name);
      }
      await click(...await control(name, x, y));
    }
    async function key(name, delay = 0) {
      await page.keyboard.press(name);
      await painted();
      if (delay) await page.waitForTimeout(delay);
    }
    async function shot(name) {
      return page.screenshot({path:join(out,name+".png"),timeout:60000});
    }
    return { context, page, state, wait, hit, control, click, key, shot, errors, close, painted, liveClick, liveControl, exitHistory, get gpu(){return gpu;} };
  } catch (error) {
    await close();
    throw error;
  }
}
export async function recordHistory(page) {
  await page.addInitScript(() => {
    window.records = [];
    let last;
    new MutationObserver(() => {
      const s = JSON.parse(document.querySelector("canvas")?.dataset.history || "null");
      if (!s) return;
      const key = [s.displayed, s.phase, s.frames, s.playing, s.confirm, s.rangePicker, s.target, s.loop].join("/");
      if (last !== key) {
        window.records.push(s);
        last = key;
      }
    }).observe(document, { attributes: true, attributeFilter: ["data-history"], subtree: true });
  });
}
