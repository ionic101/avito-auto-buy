[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

# Configure toolchain environment
$env:PATH = 'C:\Users\ionic101\.cargo\bin;C:\Users\ionic101\AppData\Local\bin\NASM;C:\Program Files\LLVM\bin;C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin;' + $env:PATH
$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'

$rootDir = Split-Path -Parent $PSScriptRoot
Set-Location $rootDir

Write-Host "==> Cleaning stale release bundles..." -ForegroundColor Cyan
Remove-Item (Join-Path $rootDir "src-tauri\target\release\bundle") -Recurse -Force -ErrorAction SilentlyContinue

Write-Host "==> Starting Tauri v2 build..." -ForegroundColor Cyan
& npx tauri build
if ($LASTEXITCODE -ne 0) {
    Write-Error "Tauri build failed with exit code: $LASTEXITCODE"
    exit $LASTEXITCODE
}

$buildDir = Join-Path $rootDir "build"
$installersDir = Join-Path $buildDir "installers"
$fullDir = Join-Path $buildDir "full"

# Ensure output directories exist
New-Item -ItemType Directory -Force -Path $installersDir | Out-Null
New-Item -ItemType Directory -Force -Path $fullDir | Out-Null

# Clean previous build artifacts
Get-ChildItem -Path $installersDir -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
Get-ChildItem -Path $fullDir -File -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue

$releaseDir = Join-Path $rootDir "src-tauri\target\release"

# 1. Full standalone version
$exePath = Join-Path $releaseDir "AvitoAutoBuy.exe"
if (Test-Path $exePath) {
    Copy-Item $exePath -Destination $fullDir -Force
    Write-Host "[+] Full version copied: build/full/AvitoAutoBuy.exe" -ForegroundColor Green
} else {
    Write-Warning "AvitoAutoBuy.exe not found in $releaseDir"
}

# 2. Installers (MSI and NSIS setup)
$msiDir = Join-Path $releaseDir "bundle\msi"
$nsisDir = Join-Path $releaseDir "bundle\nsis"

if (Test-Path $msiDir) {
    Get-ChildItem -Path $msiDir -Filter "*.msi" -ErrorAction SilentlyContinue | ForEach-Object {
        Copy-Item $_.FullName -Destination $installersDir -Force
        Write-Host ("[+] Installer copied: build/installers/" + $_.Name) -ForegroundColor Green
    }
}

if (Test-Path $nsisDir) {
    Get-ChildItem -Path $nsisDir -Filter "*-setup.exe" -ErrorAction SilentlyContinue | ForEach-Object {
        Copy-Item $_.FullName -Destination $installersDir -Force
        Write-Host ("[+] Installer copied: build/installers/" + $_.Name) -ForegroundColor Green
    }
}

Write-Host "`nAll build artifacts successfully saved to ./build/:" -ForegroundColor Cyan
Get-ChildItem -Path $buildDir -Recurse -File | Select-Object Name, Length, LastWriteTime | Format-Table -AutoSize
