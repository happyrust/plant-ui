import type { InitInput, InitOutput as WebGlOutput } from "./rs-plant-webgl2.js";
import type { InitOutput as WebGpuOutput } from "./rs-plant-webgpu.js";

export { start, preload_font, initSync } from "./rs-plant-webgl2.js";
export type { InitInput, SyncInitInput } from "./rs-plant-webgl2.js";
export type InitOutput = WebGlOutput | WebGpuOutput;
declare function init(input?: undefined): Promise<InitOutput>;
declare function init(input: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<WebGlOutput>;
export default init;
export function initRenderer(options?: {
    loadWasm?: (url: URL) => Promise<Response>;
    forceWebGl2?: boolean;
    signal?: AbortSignal;
}): Promise<"webgl2" | "webgpu">;
