/* tslint:disable */
/* eslint-disable */

export function preload_font(bytes: Uint8Array | number[]): void;

/**
 * Bevy 自动启动时，设备请求失败会在异步任务中 panic。这里捕获错误，交给网页入口降级。
 */
export function prepare_webgpu(): Promise<void>;

/**
 * 设备准备超时后，释放迟到的结果，不让它替换已启动的后端。
 */
export function release_webgpu(): void;

export function start(canvas: string, config_json: string): void;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly preload_font: (a: number, b: number) => void;
    readonly prepare_webgpu: () => any;
    readonly release_webgpu: () => void;
    readonly start: (a: number, b: number, c: number, d: number) => [number, number];
    readonly ring_core_0_17_14__bn_mul_mont: (a: number, b: number, c: number, d: number, e: number, f: number) => void;
    readonly main: (a: number, b: number) => number;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___js_sys_c9338bab5197fedb___Function_fn_wasm_bindgen_d8aeb934400013bc___JsValue_____wasm_bindgen_d8aeb934400013bc___sys__Undefined___js_sys_c9338bab5197fedb___Function_fn_wasm_bindgen_d8aeb934400013bc___JsValue_____wasm_bindgen_d8aeb934400013bc___sys__Undefined_______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___js_sys_c9338bab5197fedb___Function_fn_wasm_bindgen_d8aeb934400013bc___JsValue_____wasm_bindgen_d8aeb934400013bc___sys__Undefined___js_sys_c9338bab5197fedb___Function_fn_wasm_bindgen_d8aeb934400013bc___JsValue_____wasm_bindgen_d8aeb934400013bc___sys__Undefined_______true__9: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___wasm_bindgen_d8aeb934400013bc___JsValue__core_6c1206e26a8948b0___result__Result_____wasm_bindgen_d8aeb934400013bc___JsError___true_: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___wasm_bindgen_d8aeb934400013bc___JsValue__wasm_bindgen_d8aeb934400013bc___JsValue______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___wasm_bindgen_d8aeb934400013bc___sys__JsNullable_wgpu_8ab44f83fc4d5c09___backend__webgpu__webgpu_sys__gen_GpuError__GpuError___core_6c1206e26a8948b0___result__Result_____wasm_bindgen_d8aeb934400013bc___JsError___true_: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___wasm_bindgen_d8aeb934400013bc___sys__JsNullable_wgpu_8ab44f83fc4d5c09___backend__webgpu__webgpu_sys__gen_GpuError__GpuError___core_6c1206e26a8948b0___result__Result_____wasm_bindgen_d8aeb934400013bc___JsError___true__26: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___wasm_bindgen_d8aeb934400013bc___sys__JsNullable_wgpu_8ab44f83fc4d5c09___backend__webgpu__webgpu_sys__gen_GpuError__GpuError___core_6c1206e26a8948b0___result__Result_____wasm_bindgen_d8aeb934400013bc___JsError___true__27: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_InputEvent__InputEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_InputEvent__InputEvent______true__19: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__10: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__11: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__12: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__13: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__14: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__15: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__17: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__18: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__20: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__21: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__22: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__23: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__24: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke___web_sys_5cb2216ceb4ec98b___features__gen_TouchEvent__TouchEvent______true__25: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_d8aeb934400013bc___convert__closures_____invoke_______true_: (a: number, b: number) => void;
    readonly __wbindgen_malloc_command_export: (a: number, b: number) => number;
    readonly __wbindgen_realloc_command_export: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free_command_export: (a: number, b: number, c: number) => void;
    readonly __externref_table_alloc_command_export: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_exn_store_command_export: (a: number) => void;
    readonly __externref_drop_slice_command_export: (a: number, b: number) => void;
    readonly __wbindgen_destroy_closure_command_export: (a: number, b: number) => void;
    readonly __externref_table_dealloc_command_export: (a: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
