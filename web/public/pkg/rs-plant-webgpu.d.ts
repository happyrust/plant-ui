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
    readonly ring_core_0_17_14__bn_mul_mont: (a: number, b: number, c: number, d: number, e: number, f: number) => void;
    readonly preload_font: (a: number, b: number) => void;
    readonly prepare_webgpu: () => any;
    readonly release_webgpu: () => void;
    readonly start: (a: number, b: number, c: number, d: number) => [number, number];
    readonly main: (a: number, b: number) => number;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___js_sys_fcd658cce92a57cb___Array__web_sys_d303ffe44305fcc7___features__gen_ResizeObserver__ResizeObserver______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___js_sys_fcd658cce92a57cb___Function_fn_wasm_bindgen_f05df1f1c69aea77___JsValue_____wasm_bindgen_f05df1f1c69aea77___sys__Undefined___js_sys_fcd658cce92a57cb___Function_fn_wasm_bindgen_f05df1f1c69aea77___JsValue_____wasm_bindgen_f05df1f1c69aea77___sys__Undefined_______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___wasm_bindgen_f05df1f1c69aea77___JsValue__core_1ef4aa4fd9f9d782___result__Result_____wasm_bindgen_f05df1f1c69aea77___JsError___true_: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___wasm_bindgen_f05df1f1c69aea77___sys__JsNullable_wgpu_45fe5a3d72224c90___backend__webgpu__webgpu_sys__gen_GpuError__GpuError___core_1ef4aa4fd9f9d782___result__Result_____wasm_bindgen_f05df1f1c69aea77___JsError___true_: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___wasm_bindgen_f05df1f1c69aea77___sys__JsNullable_wgpu_45fe5a3d72224c90___backend__webgpu__webgpu_sys__gen_GpuError__GpuError___core_1ef4aa4fd9f9d782___result__Result_____wasm_bindgen_f05df1f1c69aea77___JsError___true__26: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___wasm_bindgen_f05df1f1c69aea77___sys__JsNullable_wgpu_45fe5a3d72224c90___backend__webgpu__webgpu_sys__gen_GpuError__GpuError___core_1ef4aa4fd9f9d782___result__Result_____wasm_bindgen_f05df1f1c69aea77___JsError___true__27: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___js_sys_fcd658cce92a57cb___Array______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___wasm_bindgen_f05df1f1c69aea77___JsValue______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___wasm_bindgen_f05df1f1c69aea77___JsValue______true__1_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_CloseEvent__CloseEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_FocusEvent__FocusEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_FocusEvent__FocusEvent______true__14: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_FocusEvent__FocusEvent______true__19: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_FocusEvent__FocusEvent______true__22: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_FocusEvent__FocusEvent______true__23: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_FocusEvent__FocusEvent______true__25: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_InputEvent__InputEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_InputEvent__InputEvent______true__12: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_InputEvent__InputEvent______true__18: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_InputEvent__InputEvent______true__24: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_MessageEvent__MessageEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___web_sys_d303ffe44305fcc7___features__gen_MessageEvent__MessageEvent______true__1_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___wgpu_45fe5a3d72224c90___backend__webgpu__webgpu_sys__gen_GpuDeviceLostInfo__GpuDeviceLostInfo______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke___wgpu_45fe5a3d72224c90___backend__webgpu__webgpu_sys__gen_GpuDeviceLostInfo__GpuDeviceLostInfo______true__17: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke_______true_: (a: number, b: number) => void;
    readonly wasm_bindgen_f05df1f1c69aea77___convert__closures_____invoke_______true__1_: (a: number, b: number) => void;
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
