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
    [switch]$SkipTools,
    [switch]$Offline
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# 스크립트 위치(.tools/build.ps1)에서 저장소 루트를 계산한다.
$ToolsDir = $PSScriptRoot
$RepoRoot = (Resolve-Path -LiteralPath (Join-Path $ToolsDir '..')).Path

# 공식 GitHub release asset API(각 고정 tag) 및 Hugging Face LFS tree에서 확인한
# 크기/SHA-256이다. 다운로드와 재사용 캐시를 같은 신뢰 기준으로 검증한다.
# 모델은 mutable main 대신 검증한 commit/파일을 그대로 지정한다.
$ToolManifest = [ordered]@{
    YtDlpVersion   = '2026.12.12'
    YtDlpUrl       = 'https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/yt-dlp.exe'
    YtDlpSize      = 23676803L
    YtDlpSha256    = '4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6'
    FfmpegVersion  = '9.1'
    FfmpegUrl      = 'https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip'
    FfmpegSize     = 119467219L
    FfmpegSha256   = 'b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd'
    WhisperVersion = 'b5907'
    WhisperUrl     = 'https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip'
    WhisperSize    = 9168428L
    WhisperSha256  = 'ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b'
    ModelName      = 'ggml-base.bin'
    ModelUrl       = 'https://huggingface.co/ggerganov/whisper.cpp/resolve/80da2d8bfee42b0e836fc3a9890373e5defc00a6/ggml-base.bin'
    ModelSize      = 147951465L
    ModelSha256    = '60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe'
}

# 저장소 경계를 디렉터리 단위로 확인하고 모든 하위 경로 구성 요소의 링크를 거절한다.
function Assert-SafeRepoPath {
    param([string]$Path, [string]$Label)
    $root = [IO.Path]::GetFullPath($RepoRoot).TrimEnd([char[]]@([IO.Path]::DirectorySeparatorChar, [IO.Path]::AltDirectorySeparatorChar))
    $full = [IO.Path]::GetFullPath($Path)
    $comparison = if ($env:OS -eq 'Windows_NT') { [StringComparison]::OrdinalIgnoreCase } else { [StringComparison]::Ordinal }
    $prefix = $root + [IO.Path]::DirectorySeparatorChar
    if (-not $full.StartsWith($prefix, $comparison)) {
        throw "UNSAFE_PATH(${Label}): $full is outside $root"
    }
    for ($itemPath = $full; -not $itemPath.Equals($root, $comparison); $itemPath = [IO.Path]::GetDirectoryName($itemPath)) {
        $item = Get-Item -LiteralPath $itemPath -Force -ErrorAction SilentlyContinue
        if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            # 최신 rustup은 Developer Mode Windows에서 cargo.exe를 같은 디렉터리의 rustup.exe로 심볼릭 링크한다.
            # 파일 심볼릭 링크의 대상이 저장소 내부일 때만 허용하고, 디렉터리 링크나 외부 링크는 거절한다.
            $allowedInternalFileLink = $false
            if (-not $item.PSIsContainer -and $item.Target) {
                $rawTarget = @($item.Target)[0]
                if ($rawTarget) {
                    $resolvedTarget = if ([IO.Path]::IsPathRooted($rawTarget)) {
                        [IO.Path]::GetFullPath($rawTarget)
                    } else {
                        [IO.Path]::GetFullPath((Join-Path ([IO.Path]::GetDirectoryName($itemPath)) $rawTarget))
                    }
                    if ($resolvedTarget.StartsWith($prefix, $comparison)) {
                        $allowedInternalFileLink = $true
                    }
                }
            }
            if (-not $allowedInternalFileLink) {
                throw "UNSAFE_REPARSE_POINT(${Label}): $itemPath"
            }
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
if ($Action -in @('build', 'test') -and -not (Test-Path -LiteralPath $CargoExe -PathType Leaf)) {
    throw "MISSING_CARGO: $CargoExe (run .\.tools\setup.ps1 first)"
}
if ($Action -in @('build', 'test')) {
    Assert-SafeRepoPath -Path $CargoExe -Label 'CARGO_EXE'
}

foreach ($dir in @($TargetDir, $TmpDir, $CacheDir, $PortableBin, $PortableModels)) {
    if (-not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Path $dir -Force | Out-Null
    }
}

function Assert-AssetFile {
    param([string]$Path, [long]$Size, [string]$Sha256, [string]$Label)
    Assert-SafeRepoPath -Path $Path -Label $Label
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "ASSET_MISSING(${Label}): $Path (run .\.tools\setup.ps1)"
    }
    $actualSize = (Get-Item -LiteralPath $Path -Force).Length
    if ($actualSize -ne $Size) {
        throw "ASSET_SIZE_MISMATCH(${Label}): expected=$Size actual=$actualSize path=$Path"
    }
    $actualSha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if ($actualSha256 -ine $Sha256) {
        throw "ASSET_SHA256_MISMATCH(${Label}): expected=$Sha256 actual=$actualSha256 path=$Path"
    }
}

# 손상된 캐시는 조용히 재사용하지 않는다. 오류의 정확한 로컬 경로를 확인한 뒤 재취득할 수 있다.
function Get-CachedDownload {
    param([string]$Url, [string]$CacheFile, [long]$Size, [string]$Sha256, [string]$Label)
    Assert-SafeRepoPath -Path $CacheFile -Label $Label
    if (Test-Path -LiteralPath $CacheFile) {
        try {
            Assert-AssetFile -Path $CacheFile -Size $Size -Sha256 $Sha256 -Label $Label
        } catch {
            throw "$($_.Exception.Message) (remove only the reported cache file and rerun setup)"
        }
        return $CacheFile
    }
    $part = "$CacheFile.$([Guid]::NewGuid().ToString('N')).part"
    Assert-SafeRepoPath -Path $part -Label $Label
    try {
        $curl = if ($env:SystemRoot) { Join-Path $env:SystemRoot 'System32\curl.exe' } else { $null }
        if ($curl -and (Test-Path -LiteralPath $curl -PathType Leaf)) {
            $prevEap = $ErrorActionPreference
            try {
                $ErrorActionPreference = 'Continue'
                & $curl -q -fsSL --proto '=https' --proto-redir '=https' --retry 3 --retry-delay 2 --max-time 900 -o $part $Url
                $rc = $LASTEXITCODE
            } finally {
                $ErrorActionPreference = $prevEap
            }
            if ($rc -ne 0) { throw "DOWNLOAD_FAILED(${Label}): curl exit=$rc" }
        } else {
            $oldProgress = $ProgressPreference
            $oldTls = [Net.ServicePointManager]::SecurityProtocol
            try {
                $ProgressPreference = 'SilentlyContinue'
                [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
                Invoke-WebRequest -Uri $Url -OutFile $part -UseBasicParsing -MaximumRedirection 12 -TimeoutSec 900
            } finally {
                $ProgressPreference = $oldProgress
                [Net.ServicePointManager]::SecurityProtocol = $oldTls
            }
        }
        Assert-AssetFile -Path $part -Size $Size -Sha256 $Sha256 -Label $Label
        Move-Item -LiteralPath $part -Destination $CacheFile
        try { Unblock-File -LiteralPath $CacheFile -ErrorAction SilentlyContinue } catch {}
        return $CacheFile
    } finally {
        if (Test-Path -LiteralPath $part -PathType Leaf) { Remove-Item -LiteralPath $part -Force }
    }
}

# 검증한 캐시/압축 파일의 실제 바이트를 설치하거나 비교한다.
function Sync-VerifiedFile {
    param([string]$Source, [string]$Destination, [string]$Label, [switch]$VerifyOnly)
    Assert-SafeRepoPath -Path $Source -Label $Label
    Assert-SafeRepoPath -Path $Destination -Label $Label
    $size = (Get-Item -LiteralPath $Source -Force).Length
    if ($size -le 0) { throw "ASSET_EMPTY(${Label}): $Source" }
    $sha256 = (Get-FileHash -LiteralPath $Source -Algorithm SHA256).Hash
    if ($VerifyOnly) {
        Assert-AssetFile -Path $Destination -Size $size -Sha256 $sha256 -Label $Label
    } else {
        # 기존 패키지를 무조건 신뢰하지 않으며 동일 바이트면 복사를 생략한다.
        $matches = $false
        if (Test-Path -LiteralPath $Destination -PathType Leaf) {
            $matches = (Get-Item -LiteralPath $Destination -Force).Length -eq $size -and
                (Get-FileHash -LiteralPath $Destination -Algorithm SHA256).Hash -ieq $sha256
        }
        if (-not $matches) {
            Copy-Item -LiteralPath $Source -Destination $Destination -Force
        }
        Assert-AssetFile -Path $Destination -Size $size -Sha256 $sha256 -Label $Label
        try { Unblock-File -LiteralPath $Destination -ErrorAction SilentlyContinue } catch {}
    }
}

function Sync-VerifiedArchive {
    param([string]$Archive, [long]$Size, [string]$Sha256, [string]$ExeName, [string]$Label,
          [switch]$IncludeDlls, [switch]$VerifyOnly)
    Assert-AssetFile -Path $Archive -Size $Size -Sha256 $Sha256 -Label $Label
    $staging = Join-Path $TmpDir ("extract-" + [Guid]::NewGuid().ToString('N'))
    Assert-SafeRepoPath -Path $staging -Label $Label
    New-Item -ItemType Directory -Path $staging | Out-Null
    try {
        Expand-Archive -LiteralPath $Archive -DestinationPath $staging
        $found = @(Get-ChildItem -LiteralPath $staging -Recurse -File -Filter $ExeName)
        if ($found.Count -ne 1) { throw "ARCHIVE_EXE_COUNT(${Label}): $($found.Count)" }
        $exe = $found[0]
        Sync-VerifiedFile -Source $exe.FullName -Destination (Join-Path $PortableBin $ExeName) -Label $Label -VerifyOnly:$VerifyOnly
        if ($IncludeDlls) {
            $dlls = @(Get-ChildItem -LiteralPath $exe.DirectoryName -File -Filter '*.dll')
            foreach ($dll in $dlls) {
                Sync-VerifiedFile -Source $dll.FullName -Destination (Join-Path $PortableBin $dll.Name) -Label ($Label + '/' + $dll.Name) -VerifyOnly:$VerifyOnly
            }
        }
    } finally {
        if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
    }
}

$YtCache = Join-Path $CacheDir "yt-dlp-$($ToolManifest.YtDlpVersion).exe"
$FfCache = Join-Path $CacheDir "ffmpeg-$($ToolManifest.FfmpegVersion)-essentials.zip"
$WhCache = Join-Path $CacheDir "whisper-$($ToolManifest.WhisperVersion)-bin-x64.zip"
$ModelCache = Join-Path $CacheDir $ToolManifest.ModelName

# 압축 파일을 해시 검증 없이 풀거나 기존 설치 파일을 검증 없이 재사용하지 않는다.
function Install-PortableTools {
    $yt = Get-CachedDownload -Url $ToolManifest.YtDlpUrl -CacheFile $YtCache -Size $ToolManifest.YtDlpSize -Sha256 $ToolManifest.YtDlpSha256 -Label 'yt-dlp'
    Sync-VerifiedFile -Source $yt -Destination (Join-Path $PortableBin 'yt-dlp.exe') -Label 'yt-dlp'
    $ff = Get-CachedDownload -Url $ToolManifest.FfmpegUrl -CacheFile $FfCache -Size $ToolManifest.FfmpegSize -Sha256 $ToolManifest.FfmpegSha256 -Label 'ffmpeg archive'
    Sync-VerifiedArchive -Archive $ff -Size $ToolManifest.FfmpegSize -Sha256 $ToolManifest.FfmpegSha256 -ExeName 'ffmpeg.exe' -Label 'ffmpeg'
    $wh = Get-CachedDownload -Url $ToolManifest.WhisperUrl -CacheFile $WhCache -Size $ToolManifest.WhisperSize -Sha256 $ToolManifest.WhisperSha256 -Label 'whisper archive'
    Sync-VerifiedArchive -Archive $wh -Size $ToolManifest.WhisperSize -Sha256 $ToolManifest.WhisperSha256 -ExeName 'whisper-cli.exe' -Label 'whisper' -IncludeDlls
    $model = Get-CachedDownload -Url $ToolManifest.ModelUrl -CacheFile $ModelCache -Size $ToolManifest.ModelSize -Sha256 $ToolManifest.ModelSha256 -Label 'model'
    Sync-VerifiedFile -Source $model -Destination (Join-Path $PortableModels $ToolManifest.ModelName) -Label 'model'
}

# 검증은 설치물과 고정 원본을 비교한 뒤 CLI의 실제 오프라인 진단을 실행한다.
# 오버라이드된 사용자 환경이 아닌 이 번들 자체를 진단하고 원래 환경을 복원한다.
function Invoke-PortableDoctor {
    param([string]$Exe, [string]$Yt, [string]$Ff, [string]$Wh, [string]$Model)
    $overrides = @{
        VIDSCOUT_YTDLP = $Yt; VIDSCOUT_FFMPEG = $Ff;
        VIDSCOUT_WHISPER = $Wh; VIDSCOUT_WHISPER_MODEL = $Model;
        VIDSCOUT_TIMEOUT_MS = '60000'; VIDSCOUT_STT_TIMEOUT_MS = '300000'
        # Bundle diagnostics use the Rust configuration default, never the caller's analysis cap.
        # Clearing the override avoids duplicating the default and finally restores the caller's value.
        VIDSCOUT_MAX_TRANSFER_BYTES = $null
    }
    $saved = @{}
    foreach ($key in $overrides.Keys) { $saved[$key] = [Environment]::GetEnvironmentVariable($key, 'Process') }
    try {
        foreach ($key in $overrides.Keys) {
            if ($null -eq $overrides[$key]) {
                Remove-Item -LiteralPath "Env:$key" -ErrorAction SilentlyContinue
            } else {
                [Environment]::SetEnvironmentVariable($key, $overrides[$key], 'Process')
            }
        }
        $raw = & $Exe doctor --load-model
        $rc = $LASTEXITCODE
        if ($rc -ne 0) { throw "VERIFY_DOCTOR_FAILED: exit=$rc $($raw -join ' ')" }
        $doctor = ($raw -join "`n") | ConvertFrom-Json
        if ($doctor.schema_version -ne 1 -or $doctor.command -ne 'doctor' -or $doctor.status -ne 'ok' -or
            @($doctor.checks).Count -eq 0 -or @($doctor.errors).Count -ne 0) {
            throw "VERIFY_DOCTOR_CONTRACT_FAILED: $($raw -join ' ')"
        }
        # A generic success result is not enough: the offline runtime checks, including actual
        # model loading, must each occur and succeed in the same doctor response.
        foreach ($required in @('yt-dlp', 'whisper-cli', 'ffmpeg', 'ffmpeg-http-range', 'ffmpeg-visual-filters', 'curl.exe', 'whisper-model', 'whisper-model-load')) {
            $passed = @($doctor.checks | Where-Object { $_.name -eq $required -and $_.status -eq 'ok' })
            if ($passed.Count -ne 1) { throw "VERIFY_DOCTOR_CHECK_MISSING_OR_FAILED: $required" }
        }
        Write-Host "DOCTOR_OK: $(@($doctor.checks).Count) offline checks (including model load)"
    } finally {
        foreach ($key in $overrides.Keys) {
            if ($null -eq $saved[$key]) {
                Remove-Item -LiteralPath "Env:$key" -ErrorAction SilentlyContinue
            } else {
                [Environment]::SetEnvironmentVariable($key, $saved[$key], 'Process')
            }
        }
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
        [Environment]::SetEnvironmentVariable('PATH', (@($cargoBin, $PortableBin, $saved['PATH']) -join [IO.Path]::PathSeparator), 'Process')

        Push-Location $WorkingDirectory
        $prevEap = $ErrorActionPreference
        try {
            # cargo.exe는 Compiling 등 정상 진행 로그를 stderr로 출력하므로 NativeCommandError 중단을 방지한다.
            $ErrorActionPreference = 'Continue'
            & $FilePath @Arguments | Out-Host
            return $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevEap
            Pop-Location
        }
    } finally {
        foreach ($k in $keys) {
            [Environment]::SetEnvironmentVariable($k, $saved[$k], 'Process')
        }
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
        $exit = Invoke-IsolatedCommand -FilePath $CargoExe -Arguments @('build', '--locked', '--release', '--manifest-path', (Join-Path $RepoRoot 'Cargo.toml'))
        if ($exit -ne 0) { throw "CARGO_BUILD_FAILED: exit=$exit" }
        $built = Join-Path $TargetDir 'release\vidscout.exe'
        if (-not (Test-Path -LiteralPath $built -PathType Leaf)) {
            throw "MISSING_BUILT_EXE: $built"
        }
        $dest = Join-Path $PortableBin 'vidscout.exe'
        Assert-SafeRepoPath -Path $built -Label 'BUILT_EXE'
        Assert-SafeRepoPath -Path $dest -Label 'VIDSCOUT_EXE'
        Copy-Item -LiteralPath $built -Destination $dest -Force
        Write-Output "BUILD_OK: $dest"
    }
    'verify' {
        $exe = Join-Path $PortableBin 'vidscout.exe'
        $yt = Join-Path $PortableBin 'yt-dlp.exe'
        $ff = Join-Path $PortableBin 'ffmpeg.exe'
        $wh = Join-Path $PortableBin 'whisper-cli.exe'
        $model = Join-Path $PortableModels $ToolManifest.ModelName
        Assert-SafeRepoPath -Path $exe -Label 'vidscout'
        if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "MISSING_PORTABLE_ARTIFACT: $exe" }
        # 빈/손상 모델의 영상 도구 호출 이전 거부.
        Assert-AssetFile -Path $model -Size $ToolManifest.ModelSize -Sha256 $ToolManifest.ModelSha256 -Label 'model'
        Assert-AssetFile -Path $yt -Size $ToolManifest.YtDlpSize -Sha256 $ToolManifest.YtDlpSha256 -Label 'yt-dlp'
        Sync-VerifiedArchive -Archive $FfCache -Size $ToolManifest.FfmpegSize -Sha256 $ToolManifest.FfmpegSha256 -ExeName 'ffmpeg.exe' -Label 'ffmpeg' -VerifyOnly
        Sync-VerifiedArchive -Archive $WhCache -Size $ToolManifest.WhisperSize -Sha256 $ToolManifest.WhisperSha256 -ExeName 'whisper-cli.exe' -Label 'whisper' -IncludeDlls -VerifyOnly
        Invoke-PortableDoctor -Exe $exe -Yt $yt -Ff $ff -Wh $wh -Model $model
        $ver = & $exe --version
        if ($LASTEXITCODE -ne 0) { throw "VERIFY_VIDSCOUT_FAILED: exit=$LASTEXITCODE" }
        Write-Output "VERIFY_OK: $ver | pinned portable assets | offline doctor --load-model"
    }
    'test' {
        $exit = Invoke-IsolatedCommand -FilePath $CargoExe -Arguments @('test', '--locked', '--all-targets', '--manifest-path', (Join-Path $RepoRoot 'Cargo.toml'))
        if ($exit -ne 0) { throw "CARGO_TEST_FAILED: exit=$exit" }
        Write-Output "UNIT_TEST_OK"
    }
}

# 성공한 스크립트 호출이 이전 네이티브 프로세스 종료 코드를 남기지 않도록 한다.
$global:LASTEXITCODE = 0
