// 与 mesh_lod_decode.rs 的归档布局保持一致。返回的视图共用输入缓冲区，不额外复制顶点。
// 只接受规范的连续三角网格。带扩展的归档交回 Rust 按段检查。
export function plantWorkerMain(scope) {
  function unpack(buffer) {
    if (!(buffer instanceof ArrayBuffer) || buffer.byteLength < 60 || buffer.byteLength % 4) return null;
    const root = buffer.byteLength - 60;
    const view = new DataView(buffer);
    if (view.getUint8(root) > 1 || new Uint8Array(new Uint32Array([1]).buffer)[0] !== 1) return null;
    const section = (at, stride, start) => {
      const pos = root + at;
      const offset = pos + view.getInt32(pos, true);
      const length = view.getUint32(pos + 4, true);
      if (offset !== start || !length || length > (root - offset) / stride) return null;
      return { offset, length, end: offset + length * stride };
    };
    const faces = section(28, 4, 0);
    if (!faces || faces.length % 3) return null;
    const vertices = section(36, 12, faces.end);
    if (!vertices) return null;
    const normals = section(44, 12, vertices.end);
    if (!normals || normals.length !== vertices.length || normals.end !== root) return null;
    // 空线框向量没有元素，不解引用。不同写入器会指向数据首址或归档根。
    // 只校验偏移在已分配且对齐的区域内；非空线框继续使用 Rust 按段读取。
    const wireStart = root + 52 + view.getInt32(root + 52, true);
    if (view.getUint32(root + 56, true) !== 0 || wireStart < 0 || wireStart > root || wireStart % 4)
      return null;
    const indices = new Uint32Array(buffer, faces.offset, faces.length);
    const positions = new Float32Array(buffer, vertices.offset, vertices.length * 3);
    const normal = new Float32Array(buffer, normals.offset, normals.length * 3);
    for (let i = 0; i < indices.length; ++i) if (indices[i] >= vertices.length) return null;
    for (let i = 0; i < positions.length; ++i) {
      if (!Number.isFinite(positions[i]) || !Number.isFinite(normal[i])) return null;
    }
    return [indices, positions, normal];
  }
  scope.onmessage = (event) => {
    const { id, buffer, items } = event.data;
    const reply = ({ id, buffer }) => {
      let data = null;
      try {
        data = unpack(buffer);
      } catch {
        /* 该文件保留原字节供 Rust 复核。 */
      }
      return { id, data };
    };
    if (Array.isArray(items)) {
      const result = items.map(reply);
      scope.postMessage(
        { items: result },
        result.filter((row) => row.data).map((row) => row.data[0].buffer),
      );
    } else {
      const result = reply({ id, buffer });
      scope.postMessage(result, result.data ? [buffer] : []);
    }
  };
}

// 中等网格的分配按连续 16 次请求调整。积累少量相邻文件一起发，减少消息往返。
export function plantMeshPolicy() {
  let pressure = 0,
    slow = 0,
    smooth = 0,
    cursor = 0;
  return {
    get level() {
      return pressure;
    },
    frame(ms) {
      if (!Number.isFinite(ms) || ms <= 0) return;
      if (ms > 25) {
        smooth = 0;
        if (++slow >= 2 || ms >= 50) {
          pressure = Math.min(2, pressure + 1);
          slow = 0;
        }
      } else {
        slow = 0;
        if (ms <= 19) {
          if (++smooth >= 6) {
            pressure = Math.max(0, pressure - 1);
            smooth = 0;
          }
        } else smooth = 0;
      }
    },
    route(size) {
      if (size < 65536 || size > 4194304) return false;
      if (size >= 524288) return true;
      const position = cursor;
      cursor = (cursor + 1) % 16;
      return position < 4 * (pressure + 1);
    },
    reset() {
      pressure = slow = smooth = cursor = 0;
    },
  };
}

export function plantCreateMeshWorker(host, adaptive = false) {
  const pending = new Map();
  const policy = plantMeshPolicy();
  const stats = {
    sent: 0,
    decoded: 0,
    fallback: 0,
    errors: 0,
    peak: 0,
    bytes: 0,
    messages: 0,
    batches: 0,
    maxBatch: 0,
    maxBatchBytes: 0,
    medium: 0,
    large: 0,
    direct: 0,
    frames: 0,
    pressurePeak: 0,
    pressureChanges: 0,
  };
  if (new URLSearchParams(host.location?.search).get("load_timing") === "1")
    host.__plantMeshStats = stats;
  let worker = null,
    url = null,
    next = 0,
    disabled = false;
  let queue = [],
    queuedBytes = 0,
    flushTimer = null,
    frameTimer = null,
    lastFrame = null,
    lastJob = 0;
  const now = () => host.performance?.now?.() ?? Date.now();
  function sample(time) {
    frameTimer = null;
    if (disabled) return;
    // 闲置或切到后台后停止采样，下一次读取从低负载开始。
    if (host.document?.hidden || (!pending.size && now() - lastJob > 180)) {
      lastFrame = null;
      policy.reset();
      return;
    }
    if (lastFrame != null) {
      const previous = policy.level;
      policy.frame(time - lastFrame);
      if (previous !== policy.level) stats.pressureChanges++;
      stats.frames++;
      stats.pressurePeak = Math.max(stats.pressurePeak, policy.level);
    }
    lastFrame = time;
    frameTimer = host.requestAnimationFrame(sample);
  }
  function accepts(size) {
    if (disabled) return false;
    if (!adaptive) return true;
    if (size < 65536 || size > 4194304) return false;
    lastJob = now();
    if (frameTimer == null && host.requestAnimationFrame && !host.document?.hidden)
      frameTimer = host.requestAnimationFrame(sample);
    if (size >= 524288) stats.large++;
    else stats.medium++;
    const result = policy.route(size);
    if (!result) stats.direct++;
    return result;
  }
  function releaseUrl() {
    if (url) host.URL.revokeObjectURL(url);
    url = null;
  }
  function settle(id, value) {
    const task = pending.get(id);
    if (!task) return;
    pending.delete(id);
    if (task.timer != null) host.clearTimeout(task.timer);
    if (value) stats.decoded++;
    else stats.fallback++;
    task.resolve(value);
  }
  function stop() {
    disabled = true;
    if (frameTimer != null) host.cancelAnimationFrame?.(frameTimer);
    if (flushTimer != null) host.clearTimeout(flushTimer);
    frameTimer = flushTimer = null;
    queue = [];
    queuedBytes = 0;
    worker?.terminate();
    worker = null;
    releaseUrl();
    for (const id of pending.keys()) settle(id, null);
  }
  function fail() {
    if (!disabled) stats.errors++;
    stop();
  }
  function validate(row) {
    const task = pending.get(row?.id);
    if (!task || !task.dispatched) return false;
    if (row.data === null) return true;
    if (!Array.isArray(row.data) || row.data.length !== 3) return false;
    const [i, p, n] = row.data;
    return (
      i instanceof Uint32Array &&
      p instanceof Float32Array &&
      n instanceof Float32Array &&
      i.buffer === p.buffer &&
      i.buffer === n.buffer &&
      i.buffer.byteLength === task.bytes &&
      i.length > 0 &&
      i.length % 3 === 0 &&
      p.length > 0 &&
      p.length % 3 === 0 &&
      p.length === n.length &&
      i.byteOffset === 0 &&
      p.byteOffset === i.byteLength &&
      n.byteOffset === p.byteOffset + p.byteLength &&
      n.byteOffset + n.byteLength === task.bytes - 60
    );
  }
  function start() {
    url = host.URL.createObjectURL(
      new host.Blob(["(" + plantWorkerMain.toString() + ")(self);"], { type: "text/javascript" }),
    );
    worker = new host.Worker(url, { name: "plant-mesh-decoder" });
    worker.onmessage = (event) => {
      releaseUrl();
      const group = event.data?.items;
      const rows = Array.isArray(group) ? group : [event.data];
      if (!rows.length || rows.length > 4) {
        fail();
        return;
      }
      const task = pending.get(rows[0]?.id);
      if (!task) return;
      // 整个包先核对身份和长度，再逐一交付。可选副本失败只影响其自身。
      if (
        !task.dispatched ||
        task.dispatched.length !== rows.length ||
        rows.some((row, i) => task.dispatched[i] !== row?.id || !validate(row))
      ) {
        fail();
        return;
      }
      for (const { id, data } of rows) settle(id, data);
    };
    worker.onerror = (event) => {
      event.preventDefault?.();
      fail();
    };
    worker.onmessageerror = fail;
    host.addEventListener("pagehide", stop, { once: true });
  }
  function send(items, batched) {
    if (disabled || items.length === 0) return;
    const ids = items.map((item) => item.id);
    for (const id of ids) pending.get(id).dispatched = ids;
    const buffers = items.map((item) => item.buffer);
    stats.messages++;
    if (batched && items.length > 1) {
      stats.batches++;
      stats.maxBatch = Math.max(stats.maxBatch, items.length);
      stats.maxBatchBytes = Math.max(
        stats.maxBatchBytes,
        buffers.reduce((sum, b) => sum + b.byteLength, 0),
      );
    }
    try {
      worker.postMessage(batched ? { items } : items[0], buffers);
    } catch {
      fail();
    }
  }
  function flush() {
    if (flushTimer != null) host.clearTimeout(flushTimer);
    flushTimer = null;
    const batch = queue;
    queue = [];
    queuedBytes = 0;
    send(batch, true);
  }
  function submit(bytes) {
    if (disabled) return Promise.resolve(null);
    if (
      pending.size >= 8 ||
      bytes.byteLength > 4194304 ||
      bytes.byteOffset !== 0 ||
      bytes.byteLength !== bytes.buffer.byteLength
    ) {
      stats.fallback++;
      return Promise.resolve(null);
    }
    try {
      if (!worker) start();
    } catch {
      fail();
      return Promise.resolve(null);
    }
    const size = bytes.byteLength;
    const batch = adaptive && size >= 65536 && size < 524288;
    if (batch && queuedBytes + size > 1048576) flush();
    if (disabled) return Promise.resolve(null);
    return new Promise((resolve) => {
      const id = ++next;
      const timer = host.setTimeout(fail, 3000);
      pending.set(id, { resolve, timer, bytes: size, dispatched: null });
      stats.peak = Math.max(stats.peak, pending.size);
      stats.sent++;
      stats.bytes += size;
      const item = { id, buffer: bytes.buffer };
      if (!batch) {
        send([item], false);
        return;
      }
      queue.push(item);
      queuedBytes += size;
      if (queue.length >= 4 || queuedBytes >= 1048576 || pending.size >= 8) flush();
      else if (flushTimer == null) flushTimer = host.setTimeout(flush, 1);
    });
  }
  return {
    stats,
    stop,
    accepts,
    submit,
    get available() {
      return !disabled;
    },
  };
}

let plantMeshDecoder;
export function plantMeshAvailable(size, adaptive) {
  if (typeof Worker === "undefined" || typeof Blob === "undefined") return false;
  plantMeshDecoder ??= plantCreateMeshWorker(globalThis, adaptive);
  return plantMeshDecoder.accepts(size);
}
export function plantDecodeMesh(bytes) {
  return plantMeshDecoder.submit(bytes);
}
