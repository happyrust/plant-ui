#!/usr/bin/env node
/**
 * 网页版请求层的本机验证（GitHub #25）：在浏览器里看请求能不能正常往返，服务不回话时是不是到点就结束、
 * 并且这条请求真的被中止了。发请求的那一层（`crates/plant-ui-app/src/http.rs`）网页版那一半没有单测跑得到，
 * 改了它就用这个脚本验。
 *
 * 做两件事：
 *   1. 起两个只听回环地址的端口。一个发页面：`web/public` 的 index.html 与字体，加上 `--pkg` 给的包；
 *      一个装模型服务：队列轮询要的几条给最小的合法回包（或 `--scene` 指定的那一套），别的路由一律 404。
 *   2. 用调试协议开一个单独的浏览器实例（单独的资料目录），打开页面，照计划切假服务的状态，把假服务这头
 *      看到的请求、浏览器那头的网络事件、截图都记进输出目录。
 *
 * 不连任何真服务：页面的 config.json 由这里生成，模型服务与数据服务都指到假接口端口；旧版项目配置
 * （`assets/config/e3d.project.ron`）故意回 404，页面不会去用它里面的地址。包目录由参数给，不动 `web/public/pkg`。
 *
 * 计划（`--plan=`，缺省 look）：
 *   look      打开页面看一眼，不判对错
 *   baseline  正常往返 → 全部不回话 40 秒 → 恢复
 *   starve    只有队列那一条不回话、其余正常 130 秒：挂着的请求会不会越积越多，页面别的请求还发不发得出去
 *   drip      队列那一条应答头先回、响应体停在半截
 *   post      带包体的请求：点「暂停队列」，对面不回话时它是不是也到点中止；点开「模型更新」，正常往返时
 *             到假服务的方法、头、包体对不对。中间还有一步只记不判：连预检都不回时，主请求到点中止了，
 *             预检那条连接浏览器并不取消（Chrome 156 实测），要等对面回应或断开
 *   soak      全部不回话 10 分钟：挂着的请求数
 *   serve     只起假服务的接口端口，不发页面、不开浏览器：给桌面版连（见用法）。按 Ctrl+C 或到 `--serve-seconds` 停
 * 除 look、serve 外，跑完按计划判一次：不回话的请求有没有被中止、挂着的请求有没有累积、页面另发的查询回没回来。
 * 判不过退出码是 1。
 *
 * 假服务回哪一套（`--scene=`，缺省 empty）：
 *   empty     空队列、没有登记的库、一棵空树。请求层的几个计划量的是往返与中止，用它
 *   rows      队列里有行：一行在跑、两行在排，一轮房间重算收完还欠着面板与构件，另有阻断、够不着、排除的库各一个
 *             （进「本期不执行」）。看任务队列面板在队列有行时的排版用（GitHub #30），配 look 或 serve
 *
 * 用法（PowerShell / bash 同）：
 *   node scripts/web-http-check.mjs --pkg=<wasm-bindgen 出的包目录> --chrome=<浏览器可执行文件> --plan=starve \
 *        [--out=<输出目录>] [--page-port=5810] [--api-port=5811] [--cdp-port=9347] [--load-timeout=300]
 *   浏览器路径也可用环境变量 PLANT_UI_CHROME 给；参数优先。包照 `scripts/build-wasm.ps1` 的步骤出，
 *   `--out-dir` 换成一个临时目录。
 *
 *   桌面版连假服务：`node scripts/web-http-check.mjs --plan=serve --scene=rows`（不用给包与浏览器），另起桌面版，
 *   环境变量 `PLANT_MODEL_API_URL` 与 `PLANT_DATA_API_URL` 指到接口端口（缺省 http://127.0.0.1:5811）、
 *   `PLANT_READ_FACE=service`，`PLANT_UI_SETTINGS_FILE` 与 `PLANT_ASSET_ROOT` 指到临时目录，不读真的设置与项目配置。
 *   接口端口也接桌面版的队列进度通道（`/api/v1/ws`）：握手照回，之后不发消息。
 *
 * 输出目录里：`server.jsonl`（假服务看到的每个请求：到了、回完了、没回完就被对面断开了）、`browser.jsonl`
 * （浏览器的网络事件与控制台）、`timeline.jsonl`（每一步，同时打在标准输出）、截图（整窗一张，底部面板特写一张）。
 * 读法：`dropped` = 没回完就被浏览器断开，也就是到点中止了；`held` = 此刻假服务手里挂着没回的请求数。
 *
 * 界面是画在画布上的，脚本只能按位置点。三处位置（「任务队列」页签、「暂停队列」按钮、「模型更新」按钮）是在
 * 1500×950 的窗口里量的视口比例；界面布局变了要重新量——跑一次 look，对着截图改 `QUEUE_TAB` / `PAUSE_QUEUE` /
 * `MODEL_UPDATE`。
 */
import { spawn } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const PLANS = ['look', 'baseline', 'starve', 'drip', 'post', 'soak', 'serve', 'workbench'];
import { interactionReply } from './workbench-fixtures.mjs';
const SCENES = ['empty', 'rows', 'workbench'];
const USAGE = `用法：node scripts/web-http-check.mjs --pkg=<包目录> --chrome=<浏览器> [--plan=${PLANS.join('|')}] [--scene=${SCENES.join('|')}] [--out=<目录>]`;

const args = Object.fromEntries(
  process.argv.slice(2).map((arg) => {
    const m = /^--([^=]+)(?:=(.*))?$/.exec(arg);
    return m ? [m[1], m[2] ?? 'true'] : [arg, 'true'];
  }),
);

function bail(message) {
  console.error(message);
  console.error(USAGE);
  process.exit(2);
}

function need(name, envName) {
  const value = args[name] ?? (envName ? process.env[envName] : undefined);
  if (!value || value === 'true') {
    bail(`缺少 --${name}${envName ? `（或环境变量 ${envName}）` : ''}`);
  }
  return value;
}

const plan = args.plan ?? 'look';
if (!PLANS.includes(plan)) bail(`没有这个计划：${plan}`);
const scene = args.scene ?? (plan === 'workbench' ? 'workbench' : 'empty');
if (plan === 'workbench' && scene !== 'workbench') bail('交互验收仅使用本机工作台样本');
if (!SCENES.includes(scene)) bail(`假服务没有这一套回包：${scene}`);
// serve 只起接口端口：不发页面、不开浏览器，包与浏览器都不用给。
const serveOnly = plan === 'serve';
const pkgDir = serveOnly ? null : path.resolve(need('pkg'));
if (pkgDir && !fs.existsSync(path.join(pkgDir, 'rs-plant.js'))) bail(`包目录里没有 rs-plant.js：${pkgDir}`);
const chrome = serveOnly ? null : need('chrome', 'PLANT_UI_CHROME');
const publicDir = path.resolve(args.public ?? path.join(import.meta.dirname, '..', 'web', 'public'));
const scratch = path.join(os.tmpdir(), 'plant-ui-web-http-check');
const outDir = path.resolve(args.out ?? path.join(scratch, plan));
const profileDir = path.resolve(args.profile ?? path.join(scratch, 'chrome-profile'));
const pagePort = Number(args['page-port'] ?? 5810);
const apiPort = Number(args['api-port'] ?? 5811);
const cdpPort = Number(args['cdp-port'] ?? 9347);
const loadTimeout = Number(args['load-timeout'] ?? 300) * 1000;
const apiBase = `http://127.0.0.1:${apiPort}`;
const pageUrl = `http://127.0.0.1:${pagePort}/`;

// 要点的几处位置，视口宽高的比例（见文件头）。
const QUEUE_TAB = [0.5127, 0.7254];
// 这个窗口里顶栏挤不下，「暂停队列」只剩图标、贴着右端；老一点的包里它是带文字的宽按钮，这个位置也在它里面。
const PAUSE_QUEUE = [0.7803, 0.764];
const MODEL_UPDATE = [0.962, 0.0695];

fs.mkdirSync(outDir, { recursive: true });
const serverLog = path.join(outDir, 'server.jsonl');
const browserLog = path.join(outDir, 'browser.jsonl');
const timeline = path.join(outDir, 'timeline.jsonl');
for (const file of [serverLog, browserLog, timeline]) fs.writeFileSync(file, '');

const t0 = Date.now();
function note(file, entry) {
  const line = { t: Date.now(), s: Number(((Date.now() - t0) / 1000).toFixed(1)), ...entry };
  fs.appendFileSync(file, JSON.stringify(line) + '\n');
  if (file === timeline) console.log(JSON.stringify(line));
}
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// 跑完判对错要用的几个数。
const seen = { maxHeld: 0, dropped: [], withBody: [], probes: [] };

// ================================================================ 假服务：页面端口

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.wasm': 'application/wasm',
  '.json': 'application/json; charset=utf-8',
  '.ttf': 'font/ttf',
  '.otf': 'font/otf',
  '.png': 'image/png',
};

// 页面拿到的配置：模型服务与数据服务都指到假接口端口；库那一段只为过校验，端口没人听。
const pageConfig = {
  db: {
    host: '127.0.0.1',
    port: 5899,
    secure: false,
    namespace: 'fake',
    database: 'FAKE',
    mdb: '/ALL',
    username: 'root',
    password: 'root',
  },
  model_api_url: apiBase,
  data_api_url: apiBase,
};

// 只认根目录底下的文件，不让路径翻出去。
function within(root, rel) {
  const full = path.resolve(root, '.' + rel);
  return full === root || full.startsWith(root + path.sep) ? full : null;
}

function sendFile(res, file) {
  fs.stat(file, (err, st) => {
    if (err || !st.isFile()) {
      res.writeHead(404);
      res.end();
      return;
    }
    res.writeHead(200, {
      'Content-Type': MIME[path.extname(file).toLowerCase()] ?? 'application/octet-stream',
      'Content-Length': st.size,
      'Cache-Control': 'no-store',
    });
    fs.createReadStream(file).pipe(res);
  });
}

const page = http.createServer((req, res) => {
  let pathname;
  try {
    pathname = decodeURIComponent(new URL(req.url, 'http://x').pathname);
  } catch {
    res.writeHead(400);
    res.end();
    return;
  }
  res.on('close', () => {
    note(serverLog, { ev: 'page', path: pathname, status: res.statusCode, done: res.writableEnded });
  });
  if (req.method !== 'GET' && req.method !== 'HEAD') {
    res.writeHead(405);
    res.end();
    return;
  }
  if (pathname === '/' || pathname === '/index.html') {
    return sendFile(res, path.join(publicDir, 'index.html'));
  }
  if (pathname === '/config.json') {
    res.writeHead(200, { 'Content-Type': MIME['.json'], 'Cache-Control': 'no-store' });
    res.end(JSON.stringify(pageConfig));
    return;
  }
  // 旧版项目配置故意不给：给了页面就会用它的 api_host，那可能是一台真服务。
  if (pathname === '/assets/config/e3d.project.ron') {
    res.writeHead(404);
    res.end();
    return;
  }
  if (pathname.startsWith('/pkg/')) {
    const file = within(pkgDir, pathname.slice('/pkg'.length));
    if (file) return sendFile(res, file);
  }
  if (pathname.startsWith('/assets/')) {
    const file = within(publicDir, pathname);
    if (file) return sendFile(res, file);
  }
  res.writeHead(404);
  res.end();
});

// ================================================================ 假服务：接口端口

const startedAt = new Date().toISOString();
let mode = 'ok'; // ok | hang | hang-queue | hang-body | drip-queue
let seq = 0;
const held = new Map(); // 收下了、还没回完的请求
const sockets = new Set();

const CORS = {
  'Access-Control-Allow-Origin': '*',
  'Access-Control-Allow-Headers': '*',
  'Access-Control-Allow-Methods': 'GET, POST, PUT, DELETE, OPTIONS',
};

function json(res, status, value) {
  res.writeHead(status, { ...CORS, 'Content-Type': MIME['.json'], 'Cache-Control': 'no-store' });
  res.end(JSON.stringify(value));
}

function hold(id, res, pathname) {
  held.set(id, { res, path: pathname, released: false });
  seen.maxHeld = Math.max(seen.maxHeld, held.size);
}

// 身份与 `/health` 回的那一份一致：任务表里项目对不上的行，界面不显示。
const PROJECT = 'HEALTHPRJ';
const born = Date.now();
// 起假服务那一刻往回数这么多秒的时刻。任务的时刻带毫秒；库文件里保存的时刻精确到秒。
const ago = (seconds) => new Date(born - seconds * 1000).toISOString();
const savedAt = (seconds) => ago(seconds).replace(/\.\d+Z$/, '+00:00');

// rows：队列里有行时任务队列面板长什么样（GitHub #30）。字段照 gen-model 的回包写（样例在
// docs/evidence/assets/2026-11-04-cross-r3-*.json），时刻从起假服务那一刻往回推，界面上的计时是活的。
function rowsScene() {
  // [库号, 窗口两端的会话号, 状态, 入队多少秒了, 开跑多少秒了]
  const batches = [
    [7001, 120, 123, 'running', 360, 125],
    [7002, 40, 41, 'queued', 90, null],
    [8000, 1108, 1109, 'queued', 40, null],
  ];
  const id = (dbnum) => `db-fake-${dbnum}`;
  const queue = {
    paused: false,
    rows: batches.map(([dbnum, start, end, state]) => ({
      task_id: id(dbnum),
      dbnum,
      db_type: 'DESI',
      state,
      start_sesno: start,
      end_sesno: end,
    })),
  };
  const tasks = batches.map(([dbnum, start, end, state, queued, started]) => ({
    task_id: id(dbnum),
    kind: 'data_batch',
    state,
    project: PROJECT,
    created_at: ago(queued),
    started_at: started === null ? null : ago(started),
    finished_at: null,
    dbnum,
    db_type: 'DESI',
    start_sesno: start,
    end_sesno: end,
    start_sesno_time: savedAt(queued + 1500),
    end_sesno_time: savedAt(queued + 20),
    // 在跑的那一行已经交给单元循环：分母有了，界面说「生成中 · 3 / 12 个单元」。
    ...(state === 'running' ? { units_done: 3, total_units: 12 } : {}),
    events_seen: 0,
  }));
  // 一轮收完的房间重算，还欠着 2 块面板、31 个构件：贴底的「房间归属重算」那一格有数可摆。
  tasks.push({
    task_id: 'room-fake-1',
    kind: 'room_recalc',
    state: 'succeeded',
    project: PROJECT,
    created_at: ago(960),
    started_at: ago(930),
    finished_at: ago(840),
    units_done: 128,
    total_units: 128,
    events_seen: 0,
    detail: { panels: 2, elements: 31, dead_letters: 0 },
  });
  // 服务端按创建时刻倒序给。
  tasks.sort((a, b) => (a.created_at < b.created_at ? 1 : -1));
  const lib = (dbnum, extra) => ({
    dbnum,
    db_type: 'DESI',
    file_name: `fake${dbnum}_0001`,
    file_latest_sesno: 0,
    applied_sesno: 0,
    initialized: false,
    not_in_project: false,
    ...extra,
  });
  const dbnums = [
    // 队列里那三个库：登记表有行，队列行才有操作列。
    ...batches.map(([dbnum, start, end]) =>
      lib(dbnum, {
        file_latest_sesno: end,
        applied_sesno: start - 1,
        initialized: true,
        model_sesno: start - 1,
        model_verdict: 'in_sync',
        model_source: 'database',
      }),
    ),
    // 进「本期不执行」的三个库：阻断（文件回退）、够不着（MDB 声明了、项目目录里没有）、排除（不在 MDB 的名单里）。
    lib(6003, {
      file_latest_sesno: 4,
      applied_sesno: 9,
      initialized: true,
      blocked: true,
      anomaly: { kind: 'rollback', file_latest_sesno: 4, applied_sesno: 9 },
    }),
    lib(7009, { not_in_project: true }),
    lib(7011, { excluded: true }),
  ];
  return { queue, tasks: { tasks, has_more: false }, dbnums: { dbnums } };
}

const replies =
  scene === 'rows'
    ? rowsScene()
    : { queue: { paused: false, rows: [] }, tasks: { tasks: [], has_more: false }, dbnums: { dbnums: [] } };

// 队列轮询用到的几条与模型树的根，给最小的合法回包（队列、任务表、登记表这三条按 `--scene`）；别的路由一律 404（带错误包封）。
function respond(req, url, res, body) {
  if (scene === 'workbench') {
    const reply = interactionReply(req, url, body);
    if (reply !== undefined) return json(res, 200, reply);
  }
  if (req.method === 'OPTIONS') {
    res.writeHead(204, CORS);
    res.end();
    return;
  }
  switch (`${req.method} ${url.pathname}`) {
    case 'GET /api/v1/queue':
      return json(res, 200, replies.queue);
    case 'GET /api/v1/tasks':
      return json(res, 200, replies.tasks);
    case 'GET /api/v1/health':
      return json(res, 200, {
        version: 'fake-0.0.1',
        build_id: 'fake',
        // 故意与页面配置里的库名不同：界面上要是出现这两个值，就是从这份回包里读到的。
        project: 'HEALTHPRJ',
        mdb: '/ALL',
        namespace: 'healthns',
        started_at: startedAt,
      });
    case 'GET /api/v1/dbnums':
      return json(res, 200, replies.dbnums);
    // 一棵空树。给了它，界面才算连上数据源。
    case 'GET /api/v1/tree/roots':
      return json(res, 200, { source: 'direct', nodes: [] });
    default:
      return json(res, 404, { code: 'not_found', message: 'fake: no such route' });
  }
}

const api = http.createServer((req, res) => {
  const id = ++seq;
  const arrived = Date.now();
  const url = new URL(req.url, `http://${req.headers.host}`);
  const chunks = [];
  req.on('data', (chunk) => chunks.push(chunk));
  req.on('end', () => {
    const body = Buffer.concat(chunks).toString('utf8');
    const ct = req.headers['content-type'];
    note(serverLog, {
      ev: 'req',
      id,
      method: req.method,
      path: url.pathname + url.search,
      origin: req.headers.origin,
      ct,
      accept: req.headers.accept,
      bodyLen: body.length,
      body: body.slice(0, 400),
      mode,
      open: sockets.size,
    });
    if (req.method !== 'GET' && req.method !== 'OPTIONS') {
      seen.withBody.push({ method: req.method, path: url.pathname, ct, body });
    }
    const queue = url.pathname === '/api/v1/queue';
    // hang-body：只有带包体的那一类不回话，查询与预检照常。
    const withBody = req.method !== 'GET' && req.method !== 'OPTIONS';
    if (mode === 'hang' || (mode === 'hang-queue' && queue) || (mode === 'hang-body' && withBody)) {
      hold(id, res, url.pathname);
      return;
    }
    // 应答头先回、响应体只回开头一点就停住：时限得把收响应体那一段也算进去。
    if (mode === 'drip-queue' && queue) {
      hold(id, res, url.pathname);
      res.writeHead(200, { ...CORS, 'Content-Type': MIME['.json'], 'Cache-Control': 'no-store' });
      res.write('{"paused":');
      return;
    }
    respond(req, url, res, body);
  });
  res.on('close', () => {
    const entry = held.get(id);
    held.delete(id);
    // 没回完就关了：要么是对面断的（dropped），要么是这边按 release 断的（released）。
    const ev = res.writableEnded ? 'done' : entry?.released ? 'released' : 'dropped';
    const ms = Date.now() - arrived;
    if (ev === 'dropped') seen.dropped.push({ method: req.method, path: url.pathname, ms });
    note(serverLog, {
      ev,
      id,
      method: req.method,
      path: url.pathname,
      ms,
      status: res.writableEnded ? res.statusCode : undefined,
      held: held.size,
    });
  });
});
api.on('connection', (socket) => {
  sockets.add(socket);
  socket.on('close', () => sockets.delete(socket));
});
// 桌面版的队列进度通道（`/api/v1/ws`）：握手照回，之后一条消息都不发，对面发来的订阅与心跳收下不理。
// 不接的话桌面版一直说「实时通道断开」，顶栏下面多出一条，看到的就不是平常的排版。网页版不建这条连接。
api.on('upgrade', (req, socket) => {
  const key = req.headers['sec-websocket-key'];
  const pathname = new URL(req.url, 'http://x').pathname;
  if (!key || pathname !== '/api/v1/ws') {
    socket.destroy();
    return;
  }
  const accept = crypto
    .createHash('sha1')
    .update(key + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11')
    .digest('base64');
  socket.write(
    'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n' +
      `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
  );
  note(serverLog, { ev: 'ws', path: pathname });
  socket.on('data', () => {});
  socket.on('error', () => {});
});

function setMode(next) {
  mode = next;
  note(serverLog, { ev: 'mode', mode });
  note(timeline, { ev: 'mode', mode });
}

function state(label) {
  note(timeline, {
    ev: 'state',
    label,
    mode,
    held: held.size,
    heldPaths: [...held.values()].map((entry) => entry.path),
    open: sockets.size,
    seq,
  });
}

// 把挂着的连接全断掉，相当于服务重启。
function release() {
  const n = held.size;
  for (const entry of held.values()) {
    entry.released = true;
    entry.res.socket?.destroy();
  }
  note(serverLog, { ev: 'release', n });
  note(timeline, { ev: 'release', released: n });
}

function listen(server, port) {
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(port, '127.0.0.1', resolve);
  });
}

try {
  if (!serveOnly) await listen(page, pagePort);
  await listen(api, apiPort);
} catch (error) {
  console.error(`假服务的端口起不来：${error.message}`);
  process.exit(2);
}

// serve：到此为止，接口端口留着给桌面版连。
if (serveOnly) {
  note(timeline, { ev: 'serve', api: apiBase, scene });
  const seconds = Number(args['serve-seconds'] ?? 0);
  if (seconds > 0) {
    await sleep(seconds * 1000);
    process.exit(0);
  }
  await new Promise(() => {});
}

// ================================================================ 浏览器

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.id = 0;
    this.waiting = new Map();
    this.handlers = [];
    ws.addEventListener('message', (message) => this.onMessage(message));
  }
  static async connect(url) {
    const ws = new WebSocket(url);
    await new Promise((resolve, reject) => {
      ws.addEventListener('open', resolve, { once: true });
      ws.addEventListener('error', () => reject(new Error('调试口连不上：' + url)), { once: true });
    });
    return new Cdp(ws);
  }
  onMessage(message) {
    const msg = JSON.parse(message.data);
    if (msg.id) {
      const waiter = this.waiting.get(msg.id);
      if (!waiter) return;
      this.waiting.delete(msg.id);
      if (msg.error) waiter.reject(new Error(msg.error.message));
      else waiter.resolve(msg.result);
    } else {
      for (const handler of this.handlers) handler(msg.method, msg.params);
    }
  }
  send(method, params = {}) {
    const id = ++this.id;
    return new Promise((resolve, reject) => {
      this.waiting.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  on(handler) {
    this.handlers.push(handler);
  }
}

async function debugTarget() {
  for (let i = 0; i < 150; i++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${cdpPort}/json/list`)).json();
      const target = list.find((entry) => entry.type === 'page');
      if (target) return target.webSocketDebuggerUrl;
    } catch {
      // 调试口还没起来，再等等
    }
    await sleep(200);
  }
  throw new Error('浏览器的调试口没起来');
}

const errorLog = fs.openSync(path.join(outDir, 'chrome-stderr.log'), 'w');
const child = spawn(
  chrome,
  [
    `--remote-debugging-port=${cdpPort}`,
    ...(plan === 'workbench' ? [] : ['--remote-allow-origins=*']),
    ...(plan === 'workbench' ? [
      '--headless=new', '--enable-unsafe-swiftshader', '--use-angle=swiftshader',
      '--remote-debugging-address=127.0.0.1', '--no-proxy-server', '--no-first-run',
      '--disable-extensions', '--disable-sync', '--disable-features=msEdgeFirstRunExperience',
      '--disable-background-networking', '--disable-component-update', '--disable-crash-reporter',
      '--disable-gpu-shader-disk-cache', '--disk-cache-dir=' + path.join(profileDir, 'disk-cache'),
    ] : []),
    `--user-data-dir=${profileDir}`,
    '--no-first-run',
    '--no-default-browser-check',
    // 窗口被挡住或不在前台时，不让浏览器因此停掉画面、放慢定时器：没人盯着的桌面上测量要稳。
    '--disable-background-timer-throttling',
    '--disable-backgrounding-occluded-windows',
    '--disable-renderer-backgrounding',
    '--window-size=1500,950',
    '--window-position=40,40',
    'about:blank',
  ],
  { detached: true, stdio: ['ignore', 'ignore', errorLog], windowsHide: true },
);
fs.closeSync(errorLog);
child.on('error', err => note(timeline, { ev: 'browser-error', error: err.message }));
child.on('exit', code => note(timeline, { ev: 'browser-exit', code }));
child.unref();
note(timeline, { ev: 'chrome', pid: child.pid, plan, scene, pkg: pkgDir });

let cdp;
const requests = new Map();
let firstQueue;
const queueSeen = new Promise((resolve) => (firstQueue = resolve));

function record(method, p) {
  switch (method) {
    case 'Network.requestWillBeSent':
      requests.set(p.requestId, { url: p.request.url, method: p.request.method });
      note(browserLog, { ev: 'send', id: p.requestId, method: p.request.method, url: p.request.url });
      break;
    case 'Network.responseReceived': {
      const request = requests.get(p.requestId);
      if (!request) break;
      note(browserLog, { ev: 'resp', id: p.requestId, status: p.response.status, url: request.url });
      if (request.url.includes('/api/v1/queue') && p.response.status === 200) firstQueue();
      break;
    }
    case 'Network.loadingFinished':
      note(browserLog, { ev: 'finish', id: p.requestId, url: requests.get(p.requestId)?.url });
      break;
    case 'Network.loadingFailed':
      note(browserLog, {
        ev: 'fail',
        id: p.requestId,
        url: requests.get(p.requestId)?.url,
        errorText: p.errorText,
        canceled: p.canceled,
      });
      break;
    case 'Runtime.consoleAPICalled':
      note(browserLog, {
        ev: 'console',
        type: p.type,
        text: p.args
          .map((arg) => arg.value ?? arg.description ?? '')
          .join(' ')
          .slice(0, 800),
      });
      break;
    case 'Runtime.exceptionThrown':
      note(browserLog, {
        ev: 'exception',
        text: (p.exceptionDetails?.exception?.description ?? p.exceptionDetails?.text ?? '').slice(0, 800),
      });
      break;
    case 'Log.entryAdded':
      note(browserLog, { ev: 'log', level: p.entry.level, text: p.entry.text.slice(0, 800), url: p.entry.url });
      break;
  }
}

async function evaluate(expression) {
  const reply = await cdp.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (reply.exceptionDetails) return { error: reply.exceptionDetails.text };
  return reply.result?.value;
}

// 整窗一张；底部右侧那块面板（日志 / 任务队列）另截一张放大两倍的特写，小字才看得清。
async function shot(name) {
  const whole = await cdp.send('Page.captureScreenshot', { format: 'png' });
  fs.writeFileSync(path.join(outDir, name + '.png'), Buffer.from(whole.data, 'base64'));
  const view = await evaluate('({ w: innerWidth, h: innerHeight })');
  const clip = {
    x: Math.round(view.w * 0.43),
    y: Math.round(view.h * 0.7),
    width: Math.round(view.w * 0.38),
    height: Math.round(view.h * 0.275),
    scale: 2,
  };
  const close = await cdp.send('Page.captureScreenshot', { format: 'png', clip });
  fs.writeFileSync(path.join(outDir, name + '-queue.png'), Buffer.from(close.data, 'base64'));
  note(timeline, { ev: 'shot', name });
}

// 在页面里对同一台假服务另发一条查询：等 5 秒没回就自己掐掉，不留挂着的连接。
// 这条要是发不出去，说明页面对这台服务的连接已经被挂着的请求占满了。
async function probe(label) {
  const value = await evaluate(`(async () => {
    const t = performance.now();
    const c = new AbortController();
    const timer = setTimeout(() => c.abort(), 5000);
    try {
      const r = await fetch(${JSON.stringify(apiBase + '/api/v1/health')}, { signal: c.signal, cache: 'no-store' });
      await r.arrayBuffer();
      return { status: r.status, ms: Math.round(performance.now() - t) };
    } catch (e) {
      return { error: String(e), ms: Math.round(performance.now() - t) };
    } finally {
      clearTimeout(timer);
    }
  })()`);
  seen.probes.push({ label, ...value });
  note(timeline, { ev: 'probe', label, ...value });
}

// 主线程卡不卡：数两秒里画了几帧、最长的一次帧间隔是多少。
async function frames(label, ms = 2000) {
  const value = await evaluate(`new Promise((resolve) => {
    let n = 0, worst = 0, last = performance.now();
    const start = last;
    function tick(now) {
      n++;
      worst = Math.max(worst, now - last);
      last = now;
      if (now - start < ${ms}) requestAnimationFrame(tick);
      else resolve({ frames: n, worstGapMs: Math.round(worst) });
    }
    requestAnimationFrame(tick);
  })`);
  note(timeline, { ev: 'frames', label, ...value });
}

// 在页面上点一下。位置是视口宽高的比例。
async function click([fx, fy], label) {
  const view = await evaluate('({ w: innerWidth, h: innerHeight })');
  const x = Math.round(view.w * fx);
  const y = Math.round(view.h * fy);
  await cdp.send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
  await sleep(150);
  await cdp.send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 });
  await sleep(60);
  await cdp.send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 });
  note(timeline, { ev: 'click', label, x, y, view });
}

// 打开页面，等到队列那一条查询第一次正常回来（包加载完、界面起来、请求已经在往返），再点开「任务队列」页签
// ——轮询成不成，界面上是在那一页说的。
async function loaded() {
  await cdp.send('Page.navigate', { url: pageUrl });
  note(timeline, { ev: 'navigate', url: pageUrl });
  const timedOut = Symbol('timeout');
  const winner = await Promise.race([queueSeen, sleep(loadTimeout).then(() => timedOut)]);
  if (winner === timedOut) {
    await shot('00-not-loaded');
    throw new Error(`等了 ${loadTimeout / 1000} 秒，队列那一条查询没有正常回来过`);
  }
  note(timeline, { ev: 'loaded' });
  await sleep(1500);
  await click(QUEUE_TAB, '任务队列页签');
  await sleep(600);
}

const plans = {
  async workbench() {
    // Capture only what this isolated test page asks to write, leaving the OS clipboard untouched.
    await cdp.send('Page.addScriptToEvaluateOnNewDocument', {
      source: `window.__fixtureCopies = [];
        if (navigator.clipboard) {
          Object.defineProperty(navigator.clipboard, 'writeText', {
            value: async text => { window.__fixtureCopies.push(text); }
          });
        }`,
    });
    await cdp.send('Emulation.setDeviceMetricsOverride', {
      width: 1366, height: 768, deviceScaleFactor: 1, mobile: false,
    });
    await cdp.send('Page.navigate', { url: pageUrl });
    async function expectRequest(suffix) {
      const deadline = Date.now() + loadTimeout;
      do {
        const hit = fs.readFileSync(serverLog, 'utf8').trim().split('\n')
          .filter(Boolean).map(line => JSON.parse(line))
          .some(e => e.ev === 'req' && e.path?.startsWith(suffix));
        if (hit) return;
        await sleep(300);
      } while (Date.now() < deadline);
      await shot('workbench-timeout');
      throw new Error('未收到预期请求 ' + suffix);
    }
    const shortcut = async (letter, modifiers = 0) => {
      const key = letter.length === 1 ? letter.toLowerCase() : letter;
      const code = letter.length === 1 ? 'Key' + letter : letter;
      const windowsVirtualKeyCode = letter === 'Escape' ? 27 : letter.charCodeAt(0);
      for (const type of ['rawKeyDown', 'keyUp']) {
        await cdp.send('Input.dispatchKeyEvent', { type, key, code, modifiers, windowsVirtualKeyCode });
        await sleep(90);
      }
    };
    await expectRequest('/api/v1/tree/roots');
    await sleep(1800);
    await shot('workbench-start');
    await shortcut('F', 2);
    await cdp.send('Input.insertText', { text: 'A15' });
    await sleep(700);
    await shot('workbench-filter');
    await shortcut('K', 2);
    await expectRequest('/api/v1/search?');
    await sleep(800);
    await shot('workbench-search');
    await shortcut('Escape');
    await sleep(400);
    await shot('workbench-filter-return');
    await shortcut('Escape');
    await sleep(400);
    await shot('workbench-restored');

    const point = async (x, y, name) => {
      await click([x / 1366, y / 768], name);
      await sleep(600);
    };
    await shortcut('F', 2);
    await cdp.send('Input.insertText', { text: 'PUMP' });
    await sleep(400);
    await shortcut('K', 2);
    await shortcut('A', 2);
    await cdp.send('Input.insertText', { text: 'A15' });
    await sleep(900);
    await shot('workbench-target');
    await point(815, 56, '定位 A15');
    await expectRequest('/api/v1/tree/ancestors');
    await expectRequest('/api/v1/tree/children');
    await sleep(1000);
    await shot('workbench-located');
    await point(59, 242, '恢复筛选');
    await shot('workbench-original-filter');
    await shortcut('Escape');
    await point(141, 172, '空间查询');
    await shot('workbench-spatial');
    await cdp.send('Page.navigate', {
      url: pageUrl + '?spatial_refno=24381_145018&spatial_radius=1&spatial_radius_unit=m&spatial_autorun=1',
    });
    await expectRequest('/api/v1/spatial/nearby/tree');
    await expectRequest('/api/v1/spatial/nearby/refnos');
    await sleep(1400);
    await shot('workbench-rooms');
    await point(55, 242, '收起查询条件');
    await shot('workbench-compact');
    await point(73, 459, '查找房间');
    await cdp.send('Input.insertText', { text: 'A101' });
    await sleep(700);
    await shot('workbench-room-filter');
    await point(72, 606, '复制匹配房间的构件编号');
    await shot('workbench-room-copy');
    await point(72, 459, '改查找条件');
    await shortcut('A', 2);
    await cdp.send('Input.insertText', { text: 'ZZZ' });
    await sleep(700);
    await shot('workbench-room-empty');
    await point(108, 578, '尝试空范围操作');
    await point(72, 606, '尝试复制空范围');
    await shot('workbench-room-empty-after');
    const filtered = await evaluate('window.__fixtureCopies.slice()');
    await point(137, 520, '选择全部结果');
    await shot('workbench-room-all');
    await point(72, 606, '显式复制全部结果');
    const copies = await evaluate('window.__fixtureCopies.slice()');
    note(timeline, { ev: 'clipboard', filtered, copies });
    if (filtered?.length !== 1 || filtered[0] !== '24381/145019' ||
        copies?.length !== 2 || copies[1].replaceAll('\r', '') !== '24381/145019\n24381/145020') {
      throw new Error('房间筛选、零匹配或全量复制结果与固定样本不一致');
    }
    const calls = fs.readFileSync(serverLog, 'utf8').trim().split('\n')
      .filter(Boolean).map(line => JSON.parse(line)).filter(e => e.ev === 'req');
    if (calls.some(e => e.method === 'DELETE' || e.path.startsWith('/api/v1/model/generate')
        || e.path.startsWith('/api/v1/model/records'))) {
      throw new Error('范围检查期间不应修改模型或发起加载');
    }
  },
  async look() {
    await loaded();
    await sleep(10000);
    state('ok');
    await shot('00-look');
  },
  async baseline() {
    await loaded();
    await sleep(12000);
    state('ok');
    await frames('ok');
    await shot('01-ok');
    setMode('hang');
    for (let i = 1; i <= 8; i++) {
      await sleep(3000);
      await frames(`hang+${i * 5}s`);
      state(`hang+${i * 5}s`);
      if (i === 4) await shot('02-hang-20s');
    }
    await shot('03-hang-40s');
    setMode('ok');
    for (let i = 1; i <= 5; i++) {
      await sleep(5000);
      state(`back-ok+${i * 5}s`);
    }
    await shot('04-back-ok-25s');
    release();
    await sleep(12000);
    state('after-release');
    await shot('05-after-release');
  },
  async starve() {
    await loaded();
    await sleep(8000);
    state('ok');
    await probe('ok');
    setMode('hang-queue');
    for (let i = 1; i <= 13; i++) {
      await sleep(10000);
      state(`hang-queue+${i * 10}s`);
      await probe(`hang-queue+${i * 10}s`);
    }
    await shot('11-hang-queue-130s');
    setMode('ok');
    for (let i = 1; i <= 3; i++) {
      await sleep(10000);
      state(`back-ok+${i * 10}s`);
      await probe(`back-ok+${i * 10}s`);
    }
    await shot('12-back-ok-30s');
    release();
    await sleep(15000);
    state('after-release');
    await probe('after-release');
    await shot('13-after-release');
  },
  async drip() {
    await loaded();
    await sleep(6000);
    setMode('drip-queue');
    for (let i = 1; i <= 5; i++) {
      await sleep(10000);
      state(`drip-queue+${i * 10}s`);
      await probe(`drip-queue+${i * 10}s`);
    }
    await shot('31-drip-50s');
    setMode('ok');
    release();
    await sleep(8000);
    state('after-release');
    await shot('32-after-release');
  },
  async post() {
    await loaded();
    await sleep(3000);
    // 只有带包体的请求不回话：到点被中止的该是「暂停队列」那条请求本身。
    setMode('hang-body');
    await click(PAUSE_QUEUE, '暂停队列按钮');
    await sleep(20000);
    state('hang-body+20s');
    await shot('21-pause-body-hang');
    // 全部不回话：这回连预检都不回。主请求照样到点中止，可预检那条连接浏览器不取消，这一步只记下来、不判。
    // 按钮要赶在轮询失败的横幅出来之前点，不然位置会往下挪。
    setMode('hang');
    await click(PAUSE_QUEUE, '暂停队列按钮');
    await sleep(20000);
    state('hang+20s');
    await shot('22-pause-all-hang');
    setMode('ok');
    await sleep(3000);
    await click(MODEL_UPDATE, '模型更新按钮');
    await sleep(5000);
    state('after-click');
    await shot('23-model-update');
  },
  async soak() {
    await loaded();
    await sleep(8000);
    state('ok');
    setMode('hang');
    for (let i = 1; i <= 20; i++) {
      await sleep(28000);
      await frames(`hang+${i * 30}s`);
      state(`hang+${i * 30}s`);
    }
    await shot('41-hang-10min');
    setMode('ok');
    await sleep(20000);
    state('back-ok+20s');
    await probe('back-ok+20s');
    await shot('42-back-ok-20s');
  },
};

// 跑完判一次。每一条说的是一件该成立的事，不成立就把原因列出来。
function verdict() {
  const problems = [];
  const aborted = () => {
    if (seen.dropped.length === 0) problems.push('假服务不回话时，没有一条请求被浏览器中止');
  };
  // 「暂停队列」标的是 15 秒：那条带包体的请求该在 15 秒前后被中止。
  const bodyAborted = () => {
    const cut = seen.dropped.find((r) => r.method === 'POST' && r.path === '/api/v1/queue/pause');
    if (!cut) problems.push('暂停队列那条带包体的请求没有被中止（按钮没点中？）');
    else if (cut.ms < 14000 || cut.ms > 17000) problems.push(`暂停队列那条请求是 ${cut.ms} 毫秒时断的`);
  };
  // 该是一条在途；中止与下一条到达之间可能重叠一瞬间，所以放到 2。真要是在累积，十几秒多一条，很快就过 2。
  const notPiledUp = () => {
    if (seen.maxHeld > 2) problems.push(`挂着没回的请求最多到过 ${seen.maxHeld} 条`);
  };
  const probesAnswered = () => {
    const lost = seen.probes.filter((entry) => entry.status !== 200);
    if (lost.length) problems.push(`页面另发的 ${seen.probes.length} 条查询里有 ${lost.length} 条没回来`);
  };
  const bodyArrived = () => {
    const sent = seen.withBody.find((r) => r.method === 'POST' && r.path === '/api/v1/update/preview');
    if (!sent) {
      problems.push('假服务没收到预览那条带包体的请求（按钮没点中？）');
      return;
    }
    if (!String(sent.ct).startsWith('application/json')) problems.push(`预览请求的 Content-Type 是 ${sent.ct}`);
    try {
      if (!('project' in JSON.parse(sent.body))) problems.push('预览请求的包体里没有 project');
    } catch {
      problems.push(`预览请求的包体不是 JSON：${sent.body}`);
    }
  };
  const checks = {
    look: [],
    workbench: [],
    baseline: [aborted, notPiledUp],
    starve: [aborted, notPiledUp, probesAnswered],
    drip: [aborted, notPiledUp, probesAnswered],
    post: [bodyAborted, bodyArrived],
    soak: [aborted, notPiledUp, probesAnswered],
  };
  for (const check of checks[plan]) check();
  return problems;
}

let failed = false;
try {
  cdp = await Cdp.connect(await debugTarget());
  cdp.on(record);
  await cdp.send('Page.enable');
  await cdp.send('Runtime.enable');
  await cdp.send('Log.enable');
  await cdp.send('Network.enable');
  await cdp.send('Network.setCacheDisabled', { cacheDisabled: true });
  await plans[plan]();
  const problems = verdict();
  failed = problems.length > 0;
  note(timeline, {
    ev: 'summary',
    maxHeld: seen.maxHeld,
    dropped: seen.dropped.length,
    probes: seen.probes.length,
    probesLost: seen.probes.filter((entry) => entry.status !== 200).length,
    withBody: seen.withBody.length,
    problems,
  });
} catch (error) {
  failed = true;
  note(timeline, { ev: 'error', text: String(error?.stack ?? error) });
} finally {
  // 收场：让这个单独的浏览器实例自己退出；退不掉再按进程号结束它（只结束这里起的这一个）。
  try {
    const version = await (await fetch(`http://127.0.0.1:${cdpPort}/json/version`)).json();
    const browser = await Cdp.connect(version.webSocketDebuggerUrl);
    browser.send('Browser.close').catch(() => {});
    await sleep(3000);
  } catch {
    try {
      process.kill(child.pid);
    } catch {
      // 已经退了
    }
  }
}
console.log(failed ? '结论：不通过' : plan === 'look' ? '结论：只看不判' : '结论：通过');
process.exit(failed ? 1 : 0);
