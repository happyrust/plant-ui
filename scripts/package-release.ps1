$ErrorActionPreference = "Stop"

$version = "0.1.14"
$uiRoot = Split-Path $PSScriptRoot -Parent
$backendRoot = Join-Path (Split-Path $uiRoot -Parent) "gen-model"
$releaseRoot = Join-Path $uiRoot "release\plant-suite-$version"
$backendRelease = Join-Path $releaseRoot "backend"
$pcRelease = Join-Path $releaseRoot "pc"
$backendBuildTarget = Join-Path $uiRoot "target"
$env:CARGO_BUILD_JOBS = "1"

if (-not (Test-Path $backendRoot)) { throw "未找到后端工程: $backendRoot" }

Push-Location $uiRoot
try {
  cargo --config 'build.jobs=1' --config 'profile.release.opt-level=0' build -p rs-plant --release
  if ($LASTEXITCODE) { exit $LASTEXITCODE }
  & (Join-Path $PSScriptRoot "build-wasm.ps1")
  if ($LASTEXITCODE) { exit $LASTEXITCODE }
} finally { Pop-Location }

Push-Location $backendRoot
try {
  cargo --config 'build.jobs=1' --config 'profile.release.opt-level=0' build --target-dir $backendBuildTarget --release --features http_api --bin aios-database
  if ($LASTEXITCODE) { exit $LASTEXITCODE }
} finally { Pop-Location }

$uiTarget = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
$backendTarget = $backendBuildTarget

if (Test-Path $releaseRoot) { Remove-Item -Recurse -Force $releaseRoot }
New-Item -ItemType Directory -Force $backendRelease, $pcRelease | Out-Null
New-Item -ItemType Directory -Force (Join-Path $backendRelease "assets") | Out-Null

Copy-Item (Join-Path $backendTarget "release\aios-database.exe") $backendRelease
Copy-Item (Join-Path $backendRoot "DbOption.toml") $backendRelease
Copy-Item (Join-Path $backendRoot "bin") $backendRelease -Recurse
Copy-Item (Join-Path $backendRoot "resource") $backendRelease -Recurse
Copy-Item (Join-Path $backendRoot "rs_surreal") $backendRelease -Recurse
# Web 字体已嵌入 WASM，三份完整普惠体只复制到桌面端。
Copy-Item (Join-Path $uiRoot "web\public") (Join-Path $backendRelease "web") -Recurse -Exclude 'AlibabaPuHuiTi-2-*.ttf'
Copy-Item (Join-Path $uiTarget "release\rs-plant.exe") $pcRelease
Copy-Item (Join-Path $uiRoot "DbOption.toml") $pcRelease
Copy-Item (Join-Path $uiRoot "resource") $pcRelease -Recurse
Copy-Item (Join-Path $uiRoot "web\public\assets") $pcRelease -Recurse

@'
param(
  [string]$AssetRoot = $env:PLANT_ASSET_ROOT
)

$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$backend = Join-Path $root "backend"
$pc = Join-Path $root "pc"

$usingLegacyAssets = -not [string]::IsNullOrWhiteSpace($AssetRoot)
if ($usingLegacyAssets) {
  if (-not (Test-Path -LiteralPath $AssetRoot -PathType Container)) {
    throw "资产根目录不存在: $AssetRoot"
  }
  $legacyConfig = Join-Path $AssetRoot "config\e3d.project.ron"
  $legacyMeshes = Join-Path $AssetRoot "meshes"
  if (-not (Test-Path -LiteralPath $legacyConfig -PathType Leaf)) {
    throw "旧版项目配置不存在: $legacyConfig"
  }
  if (-not (Test-Path -LiteralPath $legacyMeshes -PathType Container)) {
    throw "旧版 mesh 目录不存在: $legacyMeshes"
  }
  $AssetRoot = (Resolve-Path -LiteralPath $AssetRoot).Path
  $env:PLANT_ASSET_ROOT = $AssetRoot
} else {
  Remove-Item Env:PLANT_ASSET_ROOT -ErrorAction SilentlyContinue
}

if ([string]::IsNullOrWhiteSpace($env:SURREAL_ROCKSDB_BLOCK_CACHE_SIZE)) {
  $env:SURREAL_ROCKSDB_BLOCK_CACHE_SIZE = "536870912"
}
Start-Process -FilePath (Join-Path $backend "bin\surreal.exe") -WorkingDirectory $backend -ArgumentList @("start", "--bind", "127.0.0.1:8009", "--user", "root", "--pass", "root", "rocksdb:./data/surreal")
for ($i = 0; $i -lt 30; $i++) {
  if (Test-NetConnection 127.0.0.1 -Port 8009 -InformationLevel Quiet) { break }
  Start-Sleep -Seconds 1
}
if (-not (Test-NetConnection 127.0.0.1 -Port 8009 -InformationLevel Quiet)) { throw "SurrealDB 未在 8009 启动" }

$env:PLANT_UI_WEB_ROOT = (Join-Path $backend "web")
Start-Process -FilePath (Join-Path $backend "aios-database.exe") -WorkingDirectory $backend
for ($i = 0; $i -lt 30; $i++) {
  try { if ((Invoke-WebRequest http://127.0.0.1:8022/api/v1/health -UseBasicParsing).StatusCode -eq 200) { break } } catch {}
  Start-Sleep -Seconds 1
}
if (-not (Test-NetConnection 127.0.0.1 -Port 8022 -InformationLevel Quiet)) { throw "模型服务未在 8022 启动" }

$env:PLANT_MODEL_API_URL = "http://127.0.0.1:8022"
Start-Process -FilePath (Join-Path $pc "rs-plant.exe") -WorkingDirectory $pc
Write-Host "已启动：Web http://127.0.0.1:8022，PC 客户端与本地数据库。"
'@ | Set-Content -Encoding utf8 (Join-Path $releaseRoot "Start-Plant.ps1")

@'
# Plant Suite

运行 `powershell -ExecutionPolicy Bypass -File .\Start-Plant.ps1`。
Web 端在 `http://127.0.0.1:8022`，PC 客户端会同时启动。
不传 `-AssetRoot` 时继续使用 `DbOption.toml` 与 Web `config.json`。

复用旧版 `rs-plant3-d` 数据时，不复制 mesh，直接挂载旧 `assets` 目录：

```powershell
powershell -ExecutionPolicy Bypass -File .\Start-Plant.ps1 -AssetRoot 'D:\path\to\rs-plant3-d\assets'
```

该目录会由 Web 服务公开到 `/assets`；其中必须包含
`config\e3d.project.ron` 与 `meshes\`。

首次启动会在 `backend\data\surreal` 创建本地数据库。部署既有数据时，将该目录替换为对应数据目录，并按需修改 `backend\DbOption.toml` 与 `backend\web\config.json`。
'@ | Set-Content -Encoding utf8 (Join-Path $releaseRoot "README.md")

Write-Host "发布包已生成: $releaseRoot"
