$ErrorActionPreference = "Stop"

$clang = @(
  (Get-Command clang -ErrorAction SilentlyContinue).Source
  Get-PSDrive -PSProvider FileSystem | ForEach-Object {
    (Get-Item "$($_.Root)Program Files\LLVM\bin\clang.exe" -ErrorAction SilentlyContinue).FullName
    Get-Item "$($_.Root)Program Files\Microsoft Visual Studio\*\*\VC\Tools\Llvm\x64\bin\clang.exe" `
      -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FullName
  }
) | Where-Object { $_ -and ((& $_ --print-targets 2>$null) -match "wasm32") } | Select-Object -First 1
if (-not $clang) {
  $zig = @(
    (Get-Command zig -ErrorAction SilentlyContinue).Source
    Get-Item "$env:LOCALAPPDATA\Microsoft\WinGet\Packages\zig.zig_*\*\zig.exe" `
      -ErrorAction SilentlyContinue | Select-Object -ExpandProperty FullName
  ) | Where-Object { $_ } | Select-Object -First 1
  if (-not $zig) {
    throw "ring 的 wasm 构建需要带 wasm32 target 的 LLVM clang 或 Zig"
  }
  $env:PLANT_ZIG_EXE = $zig
  $env:CC_wasm32_unknown_unknown = Join-Path $PSScriptRoot "zig-cc.cmd"
  $env:AR_wasm32_unknown_unknown = Join-Path $PSScriptRoot "zig-ar.cmd"
  $env:CFLAGS_wasm32_unknown_unknown = "--target=wasm32-freestanding-none"
} else {
  $env:CC_wasm32_unknown_unknown = $clang
  $env:AR_wasm32_unknown_unknown = Join-Path (Split-Path $clang) "llvm-ar.exe"
}

# 两个构建共用此工作树的 target。下一次 build 会覆盖同名 wasm，须先逐个完成绑定。
$requiredBindgen = "0.2.130"
$buildTool = "forge"
if (-not (Get-Command forge -ErrorAction SilentlyContinue)) {
  # 托管的 Windows runner 用工作流提供的工具链，本机的 cargo 必须路由到 Forge。
  if ($env:GITHUB_ACTIONS -ne "true") {
    cargo --forge-version
    if ($LASTEXITCODE -ne 0) { throw "需要 Forge 或已经通过 Forge 路由的 cargo" }
  }
  $buildTool = "cargo"
}
if (-not (Get-Command wasm-bindgen -ErrorAction SilentlyContinue)) {
  & $buildTool install wasm-bindgen-cli --version $requiredBindgen --locked
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
if ((& wasm-bindgen --version) -ne "wasm-bindgen $requiredBindgen") {
  throw "wasm-bindgen 版本不匹配，期望 $requiredBindgen"
}
Get-Command node, brotli -ErrorAction Stop | Out-Null
$metadata = & $buildTool metadata --no-deps --format-version 1
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$targetDir = ($metadata | ConvertFrom-Json).target_directory
$wasm = Join-Path $targetDir "wasm32-unknown-unknown/wasm-release/rs-plant.wasm"
$staging = Join-Path $targetDir "wasm-bindgen"

foreach ($backend in "webgl2", "webgpu") {
  $name = if ($backend -eq "webgpu") { "rs-plant-webgpu" } else { "rs-plant" }
  & $buildTool build --locked -p rs-plant --bin rs-plant --target wasm32-unknown-unknown --profile wasm-release --no-default-features --features $backend
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  wasm-bindgen --target web --remove-name-section --remove-producers-section --out-dir (Join-Path $staging $backend) --out-name $name $wasm
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

node (Join-Path $PSScriptRoot "package-wasm.mjs") $staging
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
