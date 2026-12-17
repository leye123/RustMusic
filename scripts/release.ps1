<#
.SYNOPSIS
  RustMusic 本地签名打包 + 生成 latest.json + 可选通过 gh 发布到 GitHub Releases。
.EXAMPLE
  # 仅本地签名构建并生成 latest.json
  .\scripts\release.ps1
  # 本地构建并通过 gh 上传到 GitHub Releases
  .\scripts\release.ps1 -Publish -NotesFile .\release-notes.md
#>
param(
  [string]$KeyPath = "$env:USERPROFILE\.tauri\rustmusic.key",
  [string]$Repo = "leye123/RustMusic",
  [string]$Notes = "",
  [string]$NotesFile = "",
  [string]$CargoMirror = "sparse+https://rsproxy.cn/index/",
  [switch]$Offline,
  [switch]$SkipChecks,
  [switch]$Publish
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

$Conf = Get-Content (Join-Path $Root "src-tauri\tauri.conf.json") -Raw -Encoding UTF8 | ConvertFrom-Json
$Version = $Conf.version
$Tag = "v$Version"
Write-Host "==> 目标版本: $Tag" -ForegroundColor Cyan

if (-not $env:TAURI_SIGNING_PRIVATE_KEY) {
  if (-not (Test-Path $KeyPath)) {
    throw "未找到 Minisign 私钥文件：$KeyPath。请先执行 pnpm tauri signer generate 或设置 TAURI_SIGNING_PRIVATE_KEY。"
  }
  $env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content $KeyPath -Raw -Encoding UTF8).Trim()
}
if ($null -eq $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
  $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ""
}

$TmpDir = Join-Path $Root "src-tauri\target\tmp"
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null
$TargetDir = Join-Path $Root "src-tauri\target-bundle"
$env:CARGO_TARGET_DIR = $TargetDir

$CargoExtraArgs = @()
if ($Offline) {
  $CargoExtraArgs += "--offline"
}
if ($CargoMirror -and $CargoMirror.Trim().Length -gt 0) {
  $MirrorConfigPath = Join-Path $TmpDir "cargo-mirror.toml"
  $MirrorToml = @(
    "[source.crates-io]"
    'replace-with = "rsproxy-sparse"'
    "[source.rsproxy-sparse]"
    ('registry = "{0}"' -f $CargoMirror.Trim())
  ) -join "`r`n"
  $Utf8NoBomCfg = New-Object System.Text.UTF8Encoding($false)
  [System.IO.File]::WriteAllText($MirrorConfigPath, $MirrorToml, $Utf8NoBomCfg)
  $CargoExtraArgs += @("--config", $MirrorConfigPath)
}

if (-not $SkipChecks) {
  Write-Host "==> 运行前端 svelte-check / tsc..." -ForegroundColor Cyan
  pnpm run check
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

  Write-Host "==> 运行 Rust 单元测试..." -ForegroundColor Cyan
  Push-Location (Join-Path $Root "src-tauri")
  try {
    cargo test --lib @CargoExtraArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  } finally {
    Pop-Location
  }
}

Write-Host "==> 签名打包 Windows NSIS 安装程序..." -ForegroundColor Cyan
$TauriBin = Join-Path $Root "node_modules\.bin\tauri.cmd"
if (Test-Path $TauriBin) {
  if ($CargoExtraArgs.Count -gt 0) {
    & $TauriBin build --bundles nsis -- @CargoExtraArgs
  } else {
    & $TauriBin build --bundles nsis
  }
} else {
  if ($CargoExtraArgs.Count -gt 0) {
    pnpm exec tauri build --bundles nsis -- @CargoExtraArgs
  } else {
    pnpm tauri build --bundles nsis
  }
}
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$NsisDir = Join-Path $TargetDir "release\bundle\nsis"
$ExeName = "RustMusic_${Version}_x64-setup.exe"
$ExePath = Join-Path $NsisDir $ExeName
$SigPath = "${ExePath}.sig"
$ManifestPath = Join-Path $NsisDir "latest.json"

if (-not (Test-Path $ExePath)) { throw "未找到安装包：$ExePath" }
if (-not (Test-Path $SigPath)) { throw "未找到签名文件：$SigPath（请确认 tauri.conf.json 开启了 createUpdaterArtifacts 且已设置私钥）" }

$Signature = (Get-Content $SigPath -Raw -Encoding UTF8).Trim()
$ReleaseNotes = "RustMusic $Tag"
if ($NotesFile -and (Test-Path $NotesFile)) {
  $ReleaseNotes = (Get-Content $NotesFile -Raw -Encoding UTF8).Trim()
} elseif ($Notes) {
  $ReleaseNotes = $Notes.Trim()
}

$DownloadUrl = "https://github.com/$Repo/releases/download/$Tag/$ExeName"
$PubDate = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")

$ManifestObj = [ordered]@{
  version   = $Version
  notes     = $ReleaseNotes
  pub_date  = $PubDate
  platforms = [ordered]@{
    "windows-x86_64" = [ordered]@{
      signature = $Signature
      url       = $DownloadUrl
    }
    "windows-x86_64-nsis" = [ordered]@{
      signature = $Signature
      url       = $DownloadUrl
    }
  }
}

$JsonText = $ManifestObj | ConvertTo-Json -Depth 5
# 使用无 BOM UTF-8 落盘，兼容所有严格 JSON 解析器
$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($ManifestPath, $JsonText, $Utf8NoBom)

Write-Host "==> 构建产物已就绪：" -ForegroundColor Green
Write-Host "    安装包: $ExePath"
Write-Host "    签名档: $SigPath"
Write-Host "    更新单: $ManifestPath"

if ($Publish) {
  Write-Host "==> 校验 gh 登录状态并上传至 GitHub Releases ($Repo / $Tag)..." -ForegroundColor Cyan
  gh auth status
  if ($LASTEXITCODE -ne 0) { throw "gh 未登录，请先执行 gh auth login" }

  $exists = $false
  try {
    gh release view $Tag --repo $Repo *> $null
    if ($LASTEXITCODE -eq 0) { $exists = $true }
  } catch {
    $exists = $false
  }

  if ($exists) {
    gh release upload $Tag $ExePath $SigPath $ManifestPath --repo $Repo --clobber
  } else {
    $TmpNotes = Join-Path $TmpDir "release-notes-$Tag.md"
    [System.IO.File]::WriteAllText($TmpNotes, $ReleaseNotes, $Utf8NoBom)
    gh release create $Tag $ExePath $SigPath $ManifestPath --repo $Repo --title "RustMusic $Tag" --notes-file $TmpNotes
  }
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  Write-Host "==> 已成功发布至 https://github.com/$Repo/releases/tag/$Tag" -ForegroundColor Green
}
