$ErrorActionPreference = "Stop"

$ProjectDir = Split-Path -Parent $PSScriptRoot
$DistDir = Join-Path $ProjectDir "dist"
$ExePath = Join-Path $ProjectDir "target\release\clipmind.exe"
$ZipPath = Join-Path $DistDir "ClipMind-1.0.0-windows-x64.zip"

Set-Location $ProjectDir

Write-Host "==> Running unit tests..." -ForegroundColor Cyan
cargo test
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> Building optimized release binary (clipmind.exe)..." -ForegroundColor Cyan
cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> Packaging ClipMind-1.0.0-windows-x64.zip..." -ForegroundColor Cyan
if (Test-Path $DistDir) { Remove-Item -Recurse -Force $DistDir }
New-Item -ItemType Directory -Path $DistDir | Out-Null

$StageDir = Join-Path $DistDir "ClipMind"
New-Item -ItemType Directory -Path $StageDir | Out-Null

Copy-Item $ExePath (Join-Path $StageDir "ClipMind.exe")
Copy-Item (Join-Path $ProjectDir "README.md") (Join-Path $StageDir "README.md")

Compress-Archive -Path $StageDir -DestinationPath $ZipPath -Force
Remove-Item -Recurse -Force $StageDir

Write-Host "==> Done! Shareable package created at:" -ForegroundColor Green
Write-Host "    $ZipPath" -ForegroundColor Green
