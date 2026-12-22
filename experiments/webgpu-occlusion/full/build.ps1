[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Root,
    [ValidateSet('webgpu','webgl2')][string]$Backend='webgpu',
    [string]$Label='build',
    [switch]$Backport,
    [switch]$NoBench
)
$ErrorActionPreference='Stop'
if($Label -notmatch '^[A-Za-z0-9_-]+$'){throw 'Invalid output label'}
function Resolve-PlantBuildPath([string]$path){
    $full=[IO.Path]::GetFullPath($path)
    if($full -notmatch '^[DE]:\\'){throw "Use a physical D: or E: path. $full"}
    $drive=$full.Substring(0,1)
    if((Get-PSDrive -Name $drive).DisplayRoot -or (subst.exe|Where-Object {$_ -like "$drive*:*"})){throw "Mapped $drive"}
    $p=$full
    while($p){
        if((Test-Path -LiteralPath $p) -and ((Get-Item -Force -LiteralPath $p).Attributes -band [IO.FileAttributes]::ReparsePoint)){throw "Reparse point $p"}
        $p=[IO.Path]::GetDirectoryName($p)
    }
    return $full
}
$Root=Resolve-PlantBuildPath $Root
$repo=Resolve-PlantBuildPath "$PSScriptRoot\..\..\.."
$null=Resolve-PlantBuildPath $env:CARGO_HOME
$null=Resolve-PlantBuildPath $env:RUSTUP_HOME
$null=Resolve-PlantBuildPath "$Root\$Label\pkg"
if((Get-PSDrive -Name $Root.Substring(0,1)).Free -lt 3GB){throw 'Low disk space'}
$session=Join-Path $Root ([guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($session)
$env:TEMP=$env:TMP=$env:TMPDIR=$session
if([IO.Path]::GetTempPath().TrimEnd('\') -ne $session){throw 'Unexpected temporary directory'}
[IO.File]::WriteAllText("$session\ok",$session)
$env:HOME=$env:USERPROFILE=$session
$env:LOCALAPPDATA="$session\local"
$env:APPDATA="$session\appdata"
$env:HOMEDRIVE=$Root.Substring(0,2)
$env:HOMEPATH=$session.Substring(2)
$env:XDG_CACHE_HOME="$session\cache"
$env:FORGE_HOME="$Root\forge"
$env:FORGE_STORE="$Root\forge-store"
$env:FORGE_NO_UPDATE_CHECK='1'
$env:CARGO_BUILD_BUILD_DIR="$Root\build"
$env:CARGO_TARGET_DIR="$Root\target"
$env:CARGO_INCREMENTAL='0'
$env:CARGO_PROFILE_RELEASE_DEBUG='0'
$env:CARGO_PROFILE_RELEASE_OPT_LEVEL='2'
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS='16'
$env:CARGO_PROFILE_RELEASE_LTO='false'
$env:CARGO_PROFILE_RELEASE_PANIC='abort'
$env:CARGO_PROFILE_RELEASE_STRIP='none'
$env:RUSTUP_TOOLCHAIN='nightly-2026-11-13'
$env:RUSTUP_NO_UPDATE_CHECK='1'
$env:RUSTFLAGS='--cfg getrandom_backend="wasm_js"'
$env:PYTHONDONTWRITEBYTECODE='1'
$features=$Backend
if(!$NoBench){$features+=',viewport-bench'}
# Work outside the application directory to use pinned cached sources even without vendor/registry.
Push-Location -LiteralPath $session
try {
    if((wasm-bindgen --version) -ne 'wasm-bindgen 0.2.130'){throw 'Bindgen version mismatch'}
    if ($Backport) {
        if($Backend -ne 'webgpu'){throw 'Backport is only for WebGPU'}
        $overlay=Join-Path $session 'patched'
        python.exe -B "$PSScriptRoot\backport.py" $overlay
        if($LASTEXITCODE -ne 0){throw 'Prepare Bevy backport failed'}
        $repo=Join-Path $overlay 'plant-ui'
    }
    forge build --offline --locked --manifest-path "$repo\Cargo.toml" --target wasm32-unknown-unknown --release --no-default-features --features $features -p rs-plant --bin rs-plant --target-dir "$Root\target" -j 6
    if($LASTEXITCODE -ne 0){throw 'Forge build failed'}
    wasm-bindgen --target web --remove-name-section --remove-producers-section --out-dir "$Root\$Label\pkg" --out-name "rs-plant-$Backend" "$Root\target\wasm32-unknown-unknown\release\rs-plant.wasm"
    if($LASTEXITCODE -ne 0){throw 'Binding failed'}
    Get-FileHash -LiteralPath "$Root\$Label\pkg\rs-plant-$Backend$('_bg.wasm')"
} finally {Pop-Location}
