// 此入口只用于普通网页和内嵌网页。rs-server 的一次性授权入口不会自动刷新。
const retryKey = "rsPlantRetryWebGl2";

export function consumeRetry() {
  if (!history.state?.[retryKey]) return false;
  const state = { ...history.state };
  delete state[retryKey];
  history.replaceState(state, "");
  return true;
}

export function startAndWaitForFrame(start, config, backend) {
  return new Promise((resolve, reject) => {
    let timer;
    let visibleSince;
    let remaining = 30000;

    function finish() {
      stop();
      resolve();
    }

    function stop() {
      clearTimeout(timer);
      window.removeEventListener("rs-plant-first-frame", finish);
      document.removeEventListener("visibilitychange", trackVisibility);
    }

    function expired() {
      stop();
      if (backend === "webgpu" && !config.auth_token && location.pathname !== "/forward") {
        try {
          history.replaceState({ ...history.state, [retryKey]: true }, "");
          console.warn("[渲染] WebGPU 首帧超时，本次重载改用 WebGL 2.0");
          location.reload();
          return;
        } catch (error) {
          console.warn("[渲染] 无法自动重载", error);
        }
      }
      reject(new Error("渲染器未能显示首帧，请检查浏览器的硬件加速设置后重试。"));
    }

    function trackVisibility() {
      clearTimeout(timer);
      const now = performance.now();
      if (visibleSince !== undefined) remaining -= now - visibleSince;
      visibleSince = document.hidden ? undefined : now;
      if (!document.hidden) timer = setTimeout(expired, remaining);
    }

    window.addEventListener("rs-plant-first-frame", finish);
    document.addEventListener("visibilitychange", trackVisibility);
    trackVisibility();
    try {
      start("#rs-plant", JSON.stringify(config));
    } catch (error) {
      stop();
      reject(error);
    }
  });
}
