// All times share the browser's monotonic clock. A span includes other systems
// scheduled between its two markers. It is not an exclusive function timer.
export function installCpuProbe(target, warm, count) {
    if (!Number.isInteger(warm) || !Number.isInteger(count) || warm < 1 || count < 2) {
        throw new Error("Invalid CPU profiling window");
    }
    const now = () => performance.now();
    const frames = [];
    const loads = [];
    let current, pending;
    const start = now();
    const end = warm + count;
    const old = GPUQueue.prototype.submit;
    const buckets = { first: 0, opaque: 0 };
    const events = [];
    let observer;
    if (globalThis.PerformanceObserver?.supportedEntryTypes.includes("longtask")) {
        observer = new PerformanceObserver(list => {
            for (const e of list.getEntries()) events.push([e.startTime, e.duration]);
        });
        observer.observe({ type: "longtask" });
    }

    globalThis.__plantCpuMark = name => {
        const at = now();
        if (name === "first") {
            if (current) {
                current.next = at;
                current.tick = globalThis.__plantTick;
                if (current.tick >= warm && current.tick < end) frames.push(current);
            }
            current = { first: at, submitMs: 0, submits: 0 };
            buckets.first++;
        } else if (name === "assetStart") {
            pending = { start: at };
        } else if (name === "assetRead" || name === "assetPrepared" || name === "assetDone") {
            if (pending) {
                pending[name] = at;
                if (name === "assetDone") {
                    loads.push(pending);
                    pending = undefined;
                }
            }
        } else if (current) {
            if (name === "opaque") buckets.opaque++;
            current[name] ??= at;
        }
    };
    GPUQueue.prototype.submit = function (...args) {
        const begin = now();
        const value = old.apply(this, args);
        const at = now();
        if (current) {
            current.submitMs += at - begin;
            current.submits++;
            current.lastSubmit = at;
        }
        return value;
    };
    return () => {
        GPUQueue.prototype.submit = old;
        delete globalThis.__plantCpuMark;
        if (observer) {
            for (const e of observer.takeRecords()) events.push([e.startTime, e.duration]);
            observer.disconnect();
        }
        target.cpu = { frames, loads, events, buckets, start, finish: now() };
    };
}
