#Requires -Version 5.1
<#
.SYNOPSIS
vidscout 포터블 빌드, 외부 도구 번들링 및 검증 진입점.
스크립트 위치에서 저장소 루트를 계산하고 자식 프로세스에만 격리된 환경 변수를 적용한다.
#>
[CmdletBinding()]
param(
    [ValidateSet('build', 'test', 'verify', 'setup-tools')]
    [string]$Action = 'build',
    [string]$Case = 'all',
    [switch]$SkipTools
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# 스크립트 위치(.tools/build.ps1)에서 저장소 루트를 계산한다.
$ToolsDir = $PSScriptRoot
$RepoRoot = (Resolve-Path -LiteralPath (Join-Path $ToolsDir '..')).Path

# 포터블 외부 도구 및 모델 공식 배포 URL (고정 버전으로 재현성 확보)
$ToolManifest = [ordered]@{
    YtDlpVersion   = '2026.12.12'
    YtDlpUrl       = 'https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp.exe'
    FfmpegVersion  = '9.1'
    FfmpegUrl      = 'https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip'
    WhisperVersion = 'b5907'
    WhisperUrl     = 'https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip'
    ModelName      = 'ggml-base.bin'
    ModelUrl       = 'https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin'
}

# 경로가 저장소 루트 안에 있는지, 외부 링크(ReparsePoint)가 없는지 검증한다.
function Assert-SafeRepoPath {
    param([string]$Path, [string]$Label)
    $parent = Split-Path -Parent $Path
    if (Test-Path -LiteralPath $parent) {
        $resolvedParent = (Resolve-Path -LiteralPath $parent).Path
        if (-not $resolvedParent.StartsWith($RepoRoot, [StringComparison]::OrdinalIgnoreCase)) {
            throw "UNSAFE_PATH($Label): $resolvedParent is outside $RepoRoot"
        }
    }
    if (Test-Path -LiteralPath $Path) {
        $item = Get-Item -LiteralPath $Path -Force
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            throw "UNSAFE_REPARSE_POINT($Label): $Path"
        }
    }
}

$BuildKitRust = Join-Path $ToolsDir '.build\rust'
$CargoHome = Join-Path $BuildKitRust 'cargo'
$RustupHome = Join-Path $BuildKitRust 'rustup'
$TargetDir = Join-Path $ToolsDir 'target'
$TmpDir = Join-Path $ToolsDir 'tmp'
$CacheDir = Join-Path $ToolsDir 'cache'
$PortableDir = Join-Path $ToolsDir 'portable'
$PortableBin = Join-Path $PortableDir 'bin'
$PortableModels = Join-Path $PortableDir 'models'

foreach ($entry in @(
    @{ P = $CargoHome; L = 'CARGO_HOME' },
    @{ P = $RustupHome; L = 'RUSTUP_HOME' },
    @{ P = $TargetDir; L = 'CARGO_TARGET_DIR' },
    @{ P = $TmpDir; L = 'TEMP' },
    @{ P = $CacheDir; L = 'CACHE' },
    @{ P = $PortableBin; L = 'PORTABLE_BIN' },
    @{ P = $PortableModels; L = 'PORTABLE_MODELS' }
)) {
    Assert-SafeRepoPath -Path $entry.P -Label $entry.L
}

$CargoExe = Join-Path $CargoHome 'bin\cargo.exe'
if (-not (Test-Path -LiteralPath $CargoExe -PathType Leaf)) {
    throw "MISSING_CARGO: $CargoExe (먼저 .\.tools\.build\rust.ps1 -Action install -RustAbi gnu 실행 필요)"
}

foreach ($dir in @($TargetDir, $TmpDir, $CacheDir, $PortableBin, $PortableModels)) {
    if (-not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
    }
}

# 원격 파일을 캐시로 안전하게 내려받는다 (이미 있으면 재사용).
function Get-CachedDownload {
    param([string]$Url, [string]$CacheFile)
    if ((Test-Path -LiteralPath $CacheFile -PathType Leaf) -and ((Get-Item -LiteralPath $CacheFile).Length -gt 0)) {
        return $CacheFile
    }
    $part = "$CacheFile.part"
    if (Test-Path -LiteralPath $part) { Remove-Item -LiteralPath $part -Force }
    $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
    if (Test-Path -LiteralPath $curl -PathType Leaf) {
        & $curl -fsSL --retry 3 --retry-delay 2 -o $part $Url
        if ($LASTEXITCODE -ne 0) { throw "DOWNLOAD_FAILED($Url): curl exit=$LASTEXITCODE" }
    } else {
        $ProgressPreference = 'SilentlyContinue'
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -Uri $Url -OutFile $part -UseBasicParsing -MaximumRedirection 12
    }
    Move-Item -LiteralPath $part -Destination $CacheFile -Force
    try { Unblock-File -LiteralPath $CacheFile -ErrorAction SilentlyContinue } catch {}
    return $CacheFile
}

# 누락된 포터블 외부 도구(yt-dlp, ffmpeg, whisper-cli + DLL)와 Whisper 모델을 .tools/portable/에 배치한다.
function Install-PortableTools {
    $tar = Join-Path $env:SystemRoot 'System32\tar.exe'

    # 1. yt-dlp.exe
    $ytDest = Join-Path $PortableBin 'yt-dlp.exe'
    if (-not (Test-Path -LiteralPath $ytDest -PathType Leaf)) {
        Write-Host "[setup-tools] Downloading yt-dlp $($ToolManifest.YtDlpVersion)..."
        $cached = Get-CachedDownload -Url $ToolManifest.YtDlpUrl -CacheFile (Join-Path $CacheDir "yt-dlp-$($ToolManifest.YtDlpVersion).exe")
        Copy-Item -LiteralPath $cached -Destination $ytDest -Force
    }

    # 2. ffmpeg.exe
    $ffDest = Join-Path $PortableBin 'ffmpeg.exe'
    if (-not (Test-Path -LiteralPath $ffDest -PathType Leaf)) {
        Write-Host "[setup-tools] Downloading ffmpeg $($ToolManifest.FfmpegVersion)..."
        $zip = Get-CachedDownload -Url $ToolManifest.FfmpegUrl -CacheFile (Join-Path $CacheDir "ffmpeg-$($ToolManifest.FfmpegVersion)-essentials.zip")
        $staging = Join-Path $TmpDir ("extract-ffmpeg-" + [Guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $staging -Force | Out-Null
        try {
            & $tar -xf $zip -C $staging
            if ($LASTEXITCODE -ne 0) { throw "FFMPEG_EXTRACT_FAILED: exit=$LASTEXITCODE" }
            $ffFound = Get-ChildItem -LiteralPath $staging -Recurse -Filter 'ffmpeg.exe' | Select-Object -First 1
            if (-not $ffFound) { throw "FFMPEG_EXE_NOT_FOUND_IN_ARCHIVE" }
            Copy-Item -LiteralPath $ffFound.FullName -Destination $ffDest -Force
        } finally {
            if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue }
        }
    }

    # 3. whisper-cli.exe + 필요한 런타임 DLL
    $whDest = Join-Path $PortableBin 'whisper-cli.exe'
    if (-not (Test-Path -LiteralPath $whDest -PathType Leaf)) {
        Write-Host "[setup-tools] Downloading whisper.cpp $($ToolManifest.WhisperVersion)..."
        $zip = Get-CachedDownload -Url $ToolManifest.WhisperUrl -CacheFile (Join-Path $CacheDir "whisper-$($ToolManifest.WhisperVersion)-bin-x64.zip")
        $staging = Join-Path $TmpDir ("extract-whisper-" + [Guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $staging -Force | Out-Null
        try {
            & $tar -xf $zip -C $staging
            if ($LASTEXITCODE -ne 0) { throw "WHISPER_EXTRACT_FAILED: exit=$LASTEXITCODE" }
            $whFound = Get-ChildItem -LiteralPath $staging -Recurse -Filter 'whisper-cli.exe' | Select-Object -First 1
            if (-not $whFound) { throw "WHISPER_CLI_NOT_FOUND_IN_ARCHIVE" }
            Copy-Item -LiteralPath $whFound.FullName -Destination $whDest -Force
            # 같은 폴더의 모든 DLL을 함께 배치해 이동 시에도 누락이 없도록 한다.
            Get-ChildItem -LiteralPath $whFound.DirectoryName -Filter '*.dll' | ForEach-Object {
                Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $PortableBin $_.Name) -Force
            }
        } finally {
            if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction SilentlyContinue }
        }
    }

    # 4. ggml-base.bin 모델
    $modelDest = Join-Path $PortableModels $ToolManifest.ModelName
    if (-not (Test-Path -LiteralPath $modelDest -PathType Leaf)) {
        Write-Host "[setup-tools] Downloading $($ToolManifest.ModelName)..."
        $cached = Get-CachedDownload -Url $ToolManifest.ModelUrl -CacheFile (Join-Path $CacheDir $ToolManifest.ModelName)
        Copy-Item -LiteralPath $cached -Destination $modelDest -Force
    }
}

# 자식 프로세스 실행에만 격리 환경을 적용하고, 부모(현재) 셸 환경은 finally에서 복원한다.
function Invoke-IsolatedCommand {
    param(
        [string]$FilePath,
        [string[]]$Arguments = @(),
        [string]$WorkingDirectory = $RepoRoot
    )
    $keys = @('CARGO_HOME', 'RUSTUP_HOME', 'CARGO_TARGET_DIR', 'TEMP', 'TMP', 'TMPDIR', 'PATH')
    $saved = @{}
    foreach ($k in $keys) {
        $saved[$k] = [Environment]::GetEnvironmentVariable($k, 'Process')
    }
    try {
        [Environment]::SetEnvironmentVariable('CARGO_HOME', $CargoHome, 'Process')
        [Environment]::SetEnvironmentVariable('RUSTUP_HOME', $RustupHome, 'Process')
        [Environment]::SetEnvironmentVariable('CARGO_TARGET_DIR', $TargetDir, 'Process')
        [Environment]::SetEnvironmentVariable('TEMP', $TmpDir, 'Process')
        [Environment]::SetEnvironmentVariable('TMP', $TmpDir, 'Process')
        [Environment]::SetEnvironmentVariable('TMPDIR', $TmpDir, 'Process')
        $cargoBin = Join-Path $CargoHome 'bin'
        [Environment]::SetEnvironmentVariable('PATH', "$cargoBin;$PortableBin;$($saved['PATH'])", 'Process')

        Push-Location $WorkingDirectory
        try {
            & $FilePath @Arguments | Out-Host
            return $LASTEXITCODE
        } finally {
            Pop-Location
        }
    } finally {
        foreach ($k in $keys) {
            [Environment]::SetEnvironmentVariable($k, $saved[$k], 'Process')
        }
    }
}

# 지정한 케이스 스크립트(.tools/.test/test_<case>.ps1)를 실행한다.
function Invoke-TestCase {
    param([string]$Name)
    $ext = if ($Name -eq 'regression') { 'py' } else { 'ps1' }
    $script = Join-Path $ToolsDir ".test\test_$Name.$ext"
    if (-not (Test-Path -LiteralPath $script -PathType Leaf)) {
        throw "UNKNOWN_TEST_CASE: $Name ($script not found)"
    }
    $global:LASTEXITCODE = 0
    if ($Name -eq 'regression') {
        & python -I -X utf8 $script
    } else {
        & $script
    }
    if ($LASTEXITCODE -ne 0) {
        throw "TEST_CASE_FAILED: $Name (exit=$LASTEXITCODE)"
    }
}

switch ($Action) {
    'setup-tools' {
        Install-PortableTools
        Write-Output "TOOLS_OK: $PortableDir"
    }
    'build' {
        if (-not $SkipTools) {
            Install-PortableTools
        }
        $exit = Invoke-IsolatedCommand -FilePath $CargoExe -Arguments @('build', '--release', '--manifest-path', (Join-Path $RepoRoot 'Cargo.toml'))
        if ($exit -ne 0) { throw "CARGO_BUILD_FAILED: exit=$exit" }
        $built = Join-Path $TargetDir 'release\vidscout.exe'
        if (-not (Test-Path -LiteralPath $built -PathType Leaf)) {
            throw "MISSING_BUILT_EXE: $built"
        }
        $dest = Join-Path $PortableBin 'vidscout.exe'
        Copy-Item -LiteralPath $built -Destination $dest -Force
        Write-Output "BUILD_OK: $dest"
    }
    'verify' {
        $exe = Join-Path $PortableBin 'vidscout.exe'
        $yt = Join-Path $PortableBin 'yt-dlp.exe'
        $ff = Join-Path $PortableBin 'ffmpeg.exe'
        $wh = Join-Path $PortableBin 'whisper-cli.exe'
        $model = Join-Path $PortableModels $ToolManifest.ModelName

        foreach ($req in @($exe, $yt, $ff, $wh, $model)) {
            if (-not (Test-Path -LiteralPath $req -PathType Leaf)) {
                throw "MISSING_PORTABLE_ARTIFACT: $req"
            }
        }

        $ver = & $exe --version
        if ($LASTEXITCODE -ne 0) { throw "VERIFY_VIDSCOUT_FAILED: exit=$LASTEXITCODE" }
        $ytVer = & $yt --version
        if ($LASTEXITCODE -ne 0) { throw "VERIFY_YTDLP_FAILED: exit=$LASTEXITCODE" }
        $ffAll = @(& $ff -version)
        if ($LASTEXITCODE -ne 0) { throw "VERIFY_FFMPEG_FAILED: exit=$LASTEXITCODE" }
        $ffVer = $ffAll[0]
        $filters = (@(& $ff -hide_banner -filters 2>$null)) -join "`n"
        foreach ($flt in @('drawtext', 'tile', 'scale', 'pad')) {
            if ($filters -notmatch "\b$flt\b") { throw "FFMPEG_MISSING_FILTER: $flt" }
        }
        $oldEap = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $null = & $wh --help 2>&1
        $whExit = $LASTEXITCODE
        $ErrorActionPreference = $oldEap
        if ($whExit -ne 0) { throw "VERIFY_WHISPER_FAILED: exit=$whExit" }
        $modelMb = [math]::Round((Get-Item -LiteralPath $model).Length / 1MB, 1)

        Write-Output "VERIFY_OK: $ver | yt-dlp $ytVer | $ffVer | whisper-cli ok | model ${modelMb}MB"
    }
    'test' {
        if ($Case -in @('unit', 'all', 'capture')) {
            $exit = Invoke-IsolatedCommand -FilePath $CargoExe -Arguments @('test', '--manifest-path', (Join-Path $RepoRoot 'Cargo.toml'))
            if ($exit -ne 0) { throw "CARGO_TEST_FAILED: exit=$exit" }
            Write-Output "UNIT_TEST_OK"
        }
        if ($Case -eq 'all') {
            # 필수 검사 파일이 빠졌다면 성공 건수에 포함하거나 조용히 건너뛰지 않는다.
            $cases = @('portable', 'cli', 'search', 'captions', 'stt', 'storyboard', 'capture', 'prep', 'regression', 'real')
            foreach ($c in $cases) {
                Invoke-TestCase -Name $c
            }
            Write-Output "INTEGRATION_TEST_OK: $($cases.Count)"
        } elseif ($Case -ne 'unit') {
            Invoke-TestCase -Name $Case
        }
    }
}
