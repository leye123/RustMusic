# RustMusic Windows 构建脚本
# 用法：powershell -ExecutionPolicy Bypass -File scripts/build.ps1
# 可选参数：-Release (默认) / -CheckOnly

param(
    [switch]$CheckOnly,
    [switch]$SkipFrontend
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot

Write-Host "=== RustMusic 构建 ===" -ForegroundColor Cyan

if (-not $SkipFrontend) {
    Write-Host "[1/4] 安装前端依赖..." -ForegroundColor Yellow
    Set-Location $Root
    pnpm install --frozen-lockfile
    if ($LASTEXITCODE -ne 0) { throw "pnpm install 失败" }

    Write-Host "[2/4] 前端类型检查..." -ForegroundColor Yellow
    pnpm check
    if ($LASTEXITCODE -ne 0) { throw "前端类型检查失败" }

    Write-Host "[3/4] 前端构建..." -ForegroundColor Yellow
    pnpm build
    if ($LASTEXITCODE -ne 0) { throw "前端构建失败" }
}

Set-Location (Join-Path $Root "src-tauri")

if ($CheckOnly) {
    Write-Host "[4/4] Rust 编译检查与测试..." -ForegroundColor Yellow
    cargo check
    if ($LASTEXITCODE -ne 0) { throw "cargo check 失败" }
    cargo test
    if ($LASTEXITCODE -ne 0) { throw "cargo test 失败" }
} else {
    Write-Host "[4/4] Rust Release 构建..." -ForegroundColor Yellow
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release 失败" }
    Write-Host "Release 可执行文件: src-tauri/target/release/rustmusic.exe" -ForegroundColor Green
}

Write-Host "=== 构建完成 ===" -ForegroundColor Cyan
