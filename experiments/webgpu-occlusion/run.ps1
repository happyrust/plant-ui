# Run from Windows PowerShell or pwsh. Keep source staging outside the parent Cargo workspace.
[CmdletBinding()]
param(
    [ValidateSet('Build','Test','Serve','Check','All')][string]$Action = 'All',
    [string]$Root,
    [string]$Archive,
    [string]$Meshes,
    [string]$Browser,
    [ValidateRange(0,30)][int]$Rounds = 6,
    [ValidateRange(20,1200)][int]$Warm = 90,
    [ValidateRange(30,3600)][int]$Count = 240,
    [int]$Port = 8765,
    [ValidateSet('plain','normal','msaa')][string]$Profile = 'plain',
    [ValidateRange(1,20)][int]$Side = 8,
    [ValidateRange(1,32)][int]$Layers = 12,
    [ValidateSet('single','open','dense','wall','panel')][string[]]$Scenes = @('single','open','dense','wall'),
    [switch]$NoTimestamps,
    [switch]$NoAudit
)
$ErrorActionPreference = 'Stop'
function Resolve-BenchPath([string]$Path) {
    if (!$Path) { throw 'Expected an absolute path on D: or E:' }
    $full = [IO.Path]::GetFullPath($Path)
    if ($full -notmatch '^[DE]:\\') { throw "Use D: or E: for test files. Got $full" }
    $drive = $full.Substring(0, 1)
    if ((Get-PSDrive -Name $drive).DisplayRoot -or (subst.exe | Where-Object { $_ -like "$drive*:*" })) {
        throw "Mapped drive $drive"
    }
    $parent = $full
    while ($parent) {
        if (Test-Path -LiteralPath $parent) {
            $item = Get-Item -LiteralPath $parent -Force
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw "Check the junction and pass its physical path directly. $parent"
            }
        }
        $parent = [IO.Path]::GetDirectoryName($parent)
    }
    return $full
}
function Invoke-BenchPython {
    & python.exe -B @args
    if ($LASTEXITCODE -ne 0) { throw "Python exited with $LASTEXITCODE" }
}
if (!$Root) {
    if ($Action -notin 'Build','All','Check') { throw 'Supply -Root from an earlier build' }
    $Root = "D:\CodexTests\plant-ui\webgpu-occlusion-$([guid]::NewGuid().ToString('N'))"
}
$Root = Resolve-BenchPath $Root
$here = Resolve-BenchPath $PSScriptRoot
$build = $Action -in 'Build','All'
if ($build -and (Test-Path -LiteralPath $Root)) { throw "Build needs a new directory. $Root" }
$minimum = if ($build) { 6GB } else { 1GB }
if ((Get-PSDrive -Name $Root.Substring(0,1)).Free -lt $minimum) { throw "Insufficient space for $Root" }
if ($build) {
    $null = Resolve-BenchPath $env:RUSTUP_HOME
    $null = Resolve-BenchPath $env:CARGO_HOME
    if ($Meshes) { $Meshes = Resolve-BenchPath $Meshes }
    else { $Meshes = Resolve-BenchPath "$here\..\..\..\gen-model\assets\meshes" }
    if ($Archive) { $Archive = (Get-Item -LiteralPath $Archive).FullName }
}
$session = Join-Path $Root ("session-" + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($session)
$env:TEMP = $env:TMP = $env:TMPDIR = $session
if ([IO.Path]::GetTempPath().TrimEnd('\') -ne $session) { throw 'Unexpected effective TEMP' }
[IO.File]::WriteAllText("$session\path-check.txt",$session)
if ([IO.File]::ReadAllText("$session\path-check.txt") -ne $session) { throw 'Session folder not writable' }
$env:HOME = $env:USERPROFILE = $session
$env:HOMEDRIVE = $session.Substring(0,2)
$env:HOMEPATH = $session.Substring(2)
$env:APPDATA = "$session\roaming"
$env:LOCALAPPDATA = "$session\local"
$env:XDG_CACHE_HOME = "$session\cache"
$env:PYTHONDONTWRITEBYTECODE = '1'
$env:PYTHONNOUSERSITE = '1'
$env:PYTHONUTF8 = '1'
$env:PYTHONPYCACHEPREFIX = "$session\pycache"
$env:PSModuleAnalysisCachePath = "$session\pscache"
$env:FORGE_HOME = "$Root\forge"
$env:FORGE_STORE = "$Root\forge-store"
$env:FORGE_NO_UPDATE_CHECK = '1'
$env:RUSTUP_TOOLCHAIN = 'nightly-2026-11-13'
$env:RUSTUP_NO_UPDATE_CHECK = '1'
$env:RUSTC_WRAPPER = ''
$env:RUSTC_WORKSPACE_WRAPPER = ''
$env:NO_PROXY = '127.0.0.1,localhost'
if ($Browser) { $env:OCC_BROWSER = $Browser }
Write-Output "Root $Root"
Push-Location -LiteralPath $session
try {
    if ($build) {
        $opts = @("$here\build.py",$Root,'--meshes',$Meshes)
        if ($Archive) { $opts += @('--archive',$Archive) }
        Invoke-BenchPython @opts
    }
    $site = Resolve-BenchPath "$Root\site"
    if ($Action -in 'Test','All') {
        $opts = @("$here\suite.py",$site,"$session\results",'--rounds',$Rounds,'--count',$Count,'--warm',$Warm,'--side',$Side,'--layers',$Layers,'--profile',$Profile,'--scenes') + $Scenes
        if ($NoTimestamps) { $opts += '--no-timestamps' }
        if ($NoAudit) { $opts += '--no-audit' }
        Invoke-BenchPython @opts
        if ($Rounds -gt 0) { Invoke-BenchPython "$here\report.py" "$session\results" }
        Write-Output "Results $session\results"
    }
    if ($Action -eq 'Serve') {
        Write-Output "http://127.0.0.1:$Port/"
        Invoke-BenchPython -m http.server $Port --directory $site --bind 127.0.0.1
    }
    if ($Action -eq 'Check') { Invoke-BenchPython "$here\test_bench.py" }
} finally {
    Pop-Location
}
