# RustMusic Windows 安装包打包脚本
# 用法：powershell -ExecutionPolicy Bypass -File scripts/bundle.ps1

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot

Write-Host "=== RustMusic 安装包打包 ===" -ForegroundColor Cyan
Set-Location $Root

# 打包前清理可能残留的进程（避免 exe 被占用导致 os error 5）
$proc = Get-Process -Name rustmusic -ErrorAction SilentlyContinue
if ($proc) {
    Write-Host "检测到残留进程，正在终止..." -ForegroundColor Yellow
    Stop-Process -Name rustmusic -Force
    Start-Sleep -Seconds 1
}

pnpm tauri build
if ($LASTEXITCODE -ne 0) { throw "tauri build 失败" }

Write-Host "=== 打包完成 ===" -ForegroundColor Cyan
$bundleDir = Join-Path $Root "src-tauri/target/release/bundle"
if (Test-Path $bundleDir) {
    Get-ChildItem -Path $bundleDir -Recurse -Include *.msi, *.exe | ForEach-Object {
        Write-Host ("  产物: " + $_.FullName) -ForegroundColor Green
    }
}
