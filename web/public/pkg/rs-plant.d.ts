/* tslint:disable */
/* eslint-disable */

export function preload_font(bytes: Uint8Array | number[]): void;

export function start(canvas: string, config_json: string): void;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly preload_font: (a: number, b: number) => void;
    readonly start: (a: number, b: number, c: number, d: number) => [number, number];
    readonly main: (a: number, b: number) => number;
    readonly ring_core_0_17_14__bn_mul_mont: (a: number, b: number, c: number, d: number, e: number, f: number) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___js_sys_e8079c621d0886ad___Array__web_sys_8debc8a910f8ecda___features__gen_ResizeObserver__ResizeObserver______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___js_sys_e8079c621d0886ad___Function_fn_wasm_bindgen_f0d53086f261df39___JsValue_____wasm_bindgen_f0d53086f261df39___sys__Undefined___js_sys_e8079c621d0886ad___Function_fn_wasm_bindgen_f0d53086f261df39___JsValue_____wasm_bindgen_f0d53086f261df39___sys__Undefined_______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue__core_6c1206e26a8948b0___result__Result_____wasm_bindgen_f0d53086f261df39___JsError___true_: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue______true__11: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue______true__12: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue______true__14: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue______true__17: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue______true__18: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue______true__1_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue______true__20: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___wasm_bindgen_f0d53086f261df39___JsValue______true__7: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___web_sys_8debc8a910f8ecda___features__gen_CloseEvent__CloseEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___web_sys_8debc8a910f8ecda___features__gen_InputEvent__InputEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___web_sys_8debc8a910f8ecda___features__gen_InputEvent__InputEvent______true__10: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___web_sys_8debc8a910f8ecda___features__gen_InputEvent__InputEvent______true__13: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___web_sys_8debc8a910f8ecda___features__gen_InputEvent__InputEvent______true__19: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___web_sys_8debc8a910f8ecda___features__gen_MessageEvent__MessageEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke___web_sys_8debc8a910f8ecda___features__gen_MessageEvent__MessageEvent______true__1_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke_______true_: (a: number, b: number) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke_______true__1_: (a: number, b: number) => void;
    readonly wasm_bindgen_f0d53086f261df39___convert__closures_____invoke_______true__2_: (a: number, b: number) => void;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_drop_slice: (a: number, b: number) => void;
    readonly __wbindgen_destroy_closure: (a: number, b: number) => void;
    readonly __externref_table_dealloc: (a: number) => void;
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
