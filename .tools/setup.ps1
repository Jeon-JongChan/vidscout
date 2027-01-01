#Requires -Version 5.1
<#
.SYNOPSIS
vidscout 포터블 개발·실행 환경 원클릭 부트스트랩 스크립트.
클론 직후 깨끗한 저장소에서 Rust 도구체인(x86_64-pc-windows-gnu), 외부 도구(yt-dlp, ffmpeg, whisper-cli + DLL),
Whisper 모델(ggml-base.bin)을 모두 .tools/ 안에 격리 설치하고 빌드·검증까지 수행한다.
전역 PATH나 레지스트리를 수정하지 않는다.
#>
[CmdletBinding()]
param(
    [ValidateSet('gnu', 'msvc')]
    [string]$RustAbi = 'gnu',
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if (-not [Environment]::Is64BitOperatingSystem -or $env:OS -ne 'Windows_NT') {
    throw '64-bit Windows 환경에서만 지원합니다.'
}

$ToolsDir = $PSScriptRoot
$RepoRoot = (Resolve-Path -LiteralPath (Join-Path $ToolsDir '..')).Path
$BuildScript = Join-Path $ToolsDir 'build.ps1'
if (-not (Test-Path -LiteralPath $BuildScript -PathType Leaf)) {
    throw "MISSING_BUILD_SCRIPT: $BuildScript"
}

$RustRoot = Join-Path $ToolsDir '.build\rust'
$CargoHome = Join-Path $RustRoot 'cargo'
$RustupHome = Join-Path $RustRoot 'rustup'
$CargoExe = Join-Path $CargoHome 'bin\cargo.exe'
$CacheDir = Join-Path $ToolsDir 'cache'
$TmpDir = Join-Path $ToolsDir 'tmp'

# Rust 부트스트랩은 build.ps1보다 먼저 경로를 쓰므로 여기서도 외부/디렉터리 링크를 거절한다.
$RepoPrefix = [IO.Path]::GetFullPath($RepoRoot).TrimEnd([char[]]@([IO.Path]::DirectorySeparatorChar, [IO.Path]::AltDirectorySeparatorChar)) + [IO.Path]::DirectorySeparatorChar
foreach ($candidate in @($ToolsDir, $RustRoot, $CargoHome, $RustupHome, $CargoExe, $CacheDir, $TmpDir)) {
    $forPath = $candidate
    while ($forPath -and -not $forPath.Equals($RepoRoot, [StringComparison]::OrdinalIgnoreCase)) {
        $item = Get-Item -LiteralPath $forPath -Force -ErrorAction SilentlyContinue
        if ($item -and ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            $allowedInternalFileLink = $false
            if (-not $item.PSIsContainer -and $item.Target) {
                $rawTarget = @($item.Target)[0]
                if ($rawTarget) {
                    $resolvedTarget = if ([IO.Path]::IsPathRooted($rawTarget)) {
                        [IO.Path]::GetFullPath($rawTarget)
                    } else {
                        [IO.Path]::GetFullPath((Join-Path ([IO.Path]::GetDirectoryName($forPath)) $rawTarget))
                    }
                    if ($resolvedTarget.StartsWith($RepoPrefix, [StringComparison]::OrdinalIgnoreCase)) {
                        $allowedInternalFileLink = $true
                    }
                }
            }
            if (-not $allowedInternalFileLink) {
                throw "UNSAFE_REPARSE_POINT: $forPath"
            }
        }
        $forPath = [IO.Path]::GetDirectoryName($forPath)
    }
}

foreach ($d in @($CacheDir, $TmpDir)) {
    if (-not (Test-Path -LiteralPath $d)) {
        New-Item -ItemType Directory -Path $d -Force | Out-Null
    }
}

# 원격 파일을 안전하게 다운로드한다.
function Download-File {
    param([string]$Url, [string]$Destination)
    $parent = Split-Path -Parent $Destination
    if (-not (Test-Path -LiteralPath $parent)) {
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }
    $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
    if (Test-Path -LiteralPath $curl -PathType Leaf) {
        $prevEap = $ErrorActionPreference
        try {
            $ErrorActionPreference = 'Continue'
            & $curl -q -fsSL --proto '=https' --proto-redir '=https' --retry 3 --retry-delay 2 --max-time 900 -o $Destination $Url
            $rc = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevEap
        }
        if ($rc -ne 0) { throw "DOWNLOAD_FAILED($Url): curl exit=$rc" }
    } else {
        $ProgressPreference = 'SilentlyContinue'
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -Uri $Url -OutFile $Destination -UseBasicParsing -MaximumRedirection 12
    }
}

# 1. 격리된 포터블 Rust 도구체인 설치 (이미 있으면 재사용)
if (-not (Test-Path -LiteralPath $CargoExe -PathType Leaf)) {
    Write-Host "[setup] Installing portable Rust (x86_64-pc-windows-$RustAbi) into .tools/.build/rust ..."
    $baseUrl = 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe'
    $installer = Join-Path $TmpDir ("rustup-init-" + [Guid]::NewGuid().ToString('N') + '.exe')
    $shaFile = "$installer.sha256"

    Download-File -Url "$baseUrl.sha256" -Destination $shaFile
    $expectedSha = ([regex]::Match((Get-Content -Raw -LiteralPath $shaFile), '[0-9a-fA-F]{64}')).Value
    if (-not $expectedSha) { throw 'INVALID_RUSTUP_SHA256' }

    Download-File -Url $baseUrl -Destination $installer
    $actualSha = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash
    if ($actualSha -ine $expectedSha) { throw "SHA256_MISMATCH: expected=$expectedSha actual=$actualSha" }
    try { Unblock-File -LiteralPath $installer -ErrorAction SilentlyContinue } catch {}

    # 현재 셸 환경을 오염시키지 않도록 설치 동안만 임시 적용 후 복원한다.
    $keys = @('RUSTUP_HOME', 'CARGO_HOME', 'RUSTUP_INIT_SKIP_PATH_CHECK', 'TEMP', 'TMP', 'TMPDIR')
    $saved = @{}
    foreach ($k in $keys) { $saved[$k] = [Environment]::GetEnvironmentVariable($k, 'Process') }
    try {
        [Environment]::SetEnvironmentVariable('RUSTUP_HOME', $RustupHome, 'Process')
        [Environment]::SetEnvironmentVariable('CARGO_HOME', $CargoHome, 'Process')
        [Environment]::SetEnvironmentVariable('RUSTUP_INIT_SKIP_PATH_CHECK', 'yes', 'Process')
        [Environment]::SetEnvironmentVariable('TEMP', $TmpDir, 'Process')
        [Environment]::SetEnvironmentVariable('TMP', $TmpDir, 'Process')
        [Environment]::SetEnvironmentVariable('TMPDIR', $TmpDir, 'Process')

        $prevEap = $ErrorActionPreference
        try {
            # rustup-init.exe는 정상 진행 로그를 stderr로 출력하므로 NativeCommandError 중단을 방지한다.
            $ErrorActionPreference = 'Continue'
            & $installer -y --no-modify-path --profile minimal --default-toolchain stable --default-host "x86_64-pc-windows-$RustAbi"
            $rc = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevEap
        }
        if ($rc -ne 0) { throw "RUSTUP_INSTALL_FAILED: exit=$rc" }
    } finally {
        foreach ($k in $keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k], 'Process') }
        Remove-Item -LiteralPath $installer, $shaFile -Force -ErrorAction SilentlyContinue
    }
} else {
    Write-Host "[setup] Portable Rust already present: $CargoExe"
}

# 2. 외부 도구(yt-dlp, ffmpeg, whisper-cli + DLL) 및 Whisper 모델 포터블 배치
& $BuildScript -Action setup-tools
if ($LASTEXITCODE -ne 0) { throw "SETUP_TOOLS_FAILED: exit=$LASTEXITCODE" }

# 3. 릴리스 빌드 및 전체 번들 검증
if (-not $SkipBuild) {
    & $BuildScript -Action build -SkipTools
    if ($LASTEXITCODE -ne 0) { throw "BUILD_FAILED: exit=$LASTEXITCODE" }
    & $BuildScript -Action verify
    if ($LASTEXITCODE -ne 0) { throw "VERIFY_FAILED: exit=$LASTEXITCODE" }
}

$PortableExe = Join-Path $ToolsDir 'portable\bin\vidscout.exe'
Write-Output "SETUP_OK: $RepoRoot"
Write-Output "TIP: To use vidscout from other workspaces, set `$env:VIDSCOUT_EXE = '$PortableExe'"

$global:LASTEXITCODE = 0
