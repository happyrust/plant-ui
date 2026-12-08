/* tslint:disable */
/* eslint-disable */

export function start(canvas: string, config_json: string): void;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly start: (a: number, b: number, c: number, d: number) => [number, number];
    readonly main: (a: number, b: number) => number;
    readonly ring_core_0_17_14__bn_mul_mont: (a: number, b: number, c: number, d: number, e: number, f: number) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___js_sys_579dcb9eb81b96b8___Array__web_sys_bc84ad942dd2fab8___features__gen_ResizeObserver__ResizeObserver______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___js_sys_579dcb9eb81b96b8___Function_fn_wasm_bindgen_3c08fc969399f95c___JsValue_____wasm_bindgen_3c08fc969399f95c___sys__Undefined___js_sys_579dcb9eb81b96b8___Function_fn_wasm_bindgen_3c08fc969399f95c___JsValue_____wasm_bindgen_3c08fc969399f95c___sys__Undefined_______true_: (a: number, b: number, c: any, d: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue__core_79482a60015d25f0___result__Result_____wasm_bindgen_3c08fc969399f95c___JsError___true_: (a: number, b: number, c: any) => [number, number];
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue______true__10: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue______true__11: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue______true__13: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue______true__16: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue______true__17: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue______true__19: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue______true__1_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___wasm_bindgen_3c08fc969399f95c___JsValue______true__6: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___web_sys_bc84ad942dd2fab8___features__gen_CloseEvent__CloseEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___web_sys_bc84ad942dd2fab8___features__gen_InputEvent__InputEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___web_sys_bc84ad942dd2fab8___features__gen_InputEvent__InputEvent______true__12: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___web_sys_bc84ad942dd2fab8___features__gen_InputEvent__InputEvent______true__18: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___web_sys_bc84ad942dd2fab8___features__gen_InputEvent__InputEvent______true__9: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___web_sys_bc84ad942dd2fab8___features__gen_MessageEvent__MessageEvent______true_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke___web_sys_bc84ad942dd2fab8___features__gen_MessageEvent__MessageEvent______true__1_: (a: number, b: number, c: any) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke_______true_: (a: number, b: number) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke_______true__1_: (a: number, b: number) => void;
    readonly wasm_bindgen_3c08fc969399f95c___convert__closures_____invoke_______true__2_: (a: number, b: number) => void;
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
