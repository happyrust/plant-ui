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

# wasm 固定用 cargo（配合上面选出的 LLVM clang / Zig），不走 forge
cargo build -p rs-plant --bin rs-plant --target wasm32-unknown-unknown --profile wasm-release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$targetDir = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
$wasm = Join-Path $targetDir "wasm32-unknown-unknown/wasm-release/rs-plant.wasm"

$requiredBindgen = "0.2.130"
$bindgenCmd = Get-Command wasm-bindgen -ErrorAction SilentlyContinue
if (-not $bindgenCmd) {
  cargo install wasm-bindgen-cli --version $requiredBindgen --locked
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} else {
  $bindgenVer = (& wasm-bindgen --version 2>&1) -join " "
  if ($bindgenVer -notmatch [regex]::Escape($requiredBindgen)) {
    throw "wasm-bindgen 版本不匹配：期望 $requiredBindgen，实际为 $bindgenVer"
  }
}
wasm-bindgen `
  --target web `
  --remove-name-section `
  --remove-producers-section `
  --out-dir web/public/pkg `
  --out-name rs-plant `
  $wasm
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$pkgDir = Join-Path $PSScriptRoot "..\web\public\pkg"

# `#[wasm_bindgen(inline_js = ...)]` is emitted as a separate ES module under
# `pkg/snippets`. Keep the published package self-contained by moving those
# snippets into the generated entry module, then remove their staging folder.
$entryPath = Join-Path $pkgDir "rs-plant.js"
$snippetDir = Join-Path $pkgDir "snippets"
$entry = Get-Content -LiteralPath $entryPath -Raw
$snippetImportPattern = "(?m)^import \{ (?<exports>[^}]+) \} from '\./snippets/(?<path>[^']+)';\r?\n"
$imports = [regex]::Matches($entry, $snippetImportPattern)

if ($imports.Count -gt 0) {
  $inlinedSnippets = foreach ($import in $imports) {
    $snippetPath = Join-Path $snippetDir $import.Groups['path'].Value
    if (-not (Test-Path -LiteralPath $snippetPath -PathType Leaf)) {
      throw "wasm-bindgen snippet missing: $snippetPath"
    }
    (Get-Content -LiteralPath $snippetPath -Raw) -replace '(?m)^export\s+', ''
  }

  $entry = [regex]::Replace($entry, $snippetImportPattern, '')
  $firstNewline = $entry.IndexOf("`n")
  $entry = $entry.Insert($firstNewline + 1, "`n$($inlinedSnippets -join "`n")`n")
  Set-Content -LiteralPath $entryPath -Value $entry -NoNewline
}

if (Test-Path -LiteralPath $snippetDir) {
  Remove-Item -LiteralPath $snippetDir -Recurse -Force
}

$brotli = Get-Command brotli -ErrorAction SilentlyContinue
if (-not $brotli) {
  throw "预压缩 wasm 需要 brotli，PATH 中未找到 brotli"
}
$wasmOut = Join-Path $pkgDir "rs-plant_bg.wasm"
& $brotli.Source -q 11 -w 24 -f -o "$wasmOut.br" $wasmOut
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
