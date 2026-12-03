# Flash Size: one-click build of FlashSize.exe and the setup .exe.
# Installs anything missing (Visual Studio C++ Build Tools, Rust) the first time.

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

function Refresh-Path {
    $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
                [Environment]::GetEnvironmentVariable('Path', 'User') + ';' +
                "$env:USERPROFILE\.cargo\bin"
}
function Have($cmd) { [bool](Get-Command $cmd -ErrorAction SilentlyContinue) }
function Step($text) { Write-Host "`n== $text" -ForegroundColor Cyan }

$wingetArgs = @('-e', '--accept-source-agreements', '--accept-package-agreements')
Refresh-Path

# 1. Visual Studio C++ build tools (Rust uses Microsoft's linker)
Step 'Checking C++ build tools'
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$hasVC = $false
if (Test-Path $vswhere) {
    $hasVC = [bool](& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
}
if (-not $hasVC) {
    Write-Host 'Installing Visual Studio C++ Build Tools (one-off, can take 10+ minutes)...'
    winget install --id Microsoft.VisualStudio.2022.BuildTools @wingetArgs --override '--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended'
}

# 2. Rust
Step 'Checking Rust'
if (-not (Have cargo)) {
    winget install --id Rustlang.Rustup @wingetArgs
    Refresh-Path
    rustup default stable-msvc
}
rustup target add x86_64-pc-windows-msvc | Out-Null

$target = 'x86_64-pc-windows-msvc'
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.+)"' |
            Select-Object -First 1).Matches[0].Groups[1].Value

# 3. The app (optimised release build)
Step "Building FlashSize.exe $version"
cargo build --release --target $target -p flash-size
if ($LASTEXITCODE -ne 0) { throw 'Building FlashSize.exe failed - see the errors above' }
$exe = Join-Path $PSScriptRoot "target\$target\release\FlashSize.exe"

# 4. The installer, with FlashSize.exe built into it
Step 'Building the setup program'
$env:FLASHSIZE_EXE = $exe
cargo build --release --target $target -p flash-size-setup
if ($LASTEXITCODE -ne 0) { throw 'Building the setup program failed - see the errors above' }
Remove-Item Env:\FLASHSIZE_EXE

New-Item -ItemType Directory -Force dist | Out-Null
$setup = "dist\FlashSize-Setup-$version.exe"
Copy-Item "target\$target\release\FlashSizeSetup.exe" $setup -Force
Copy-Item $exe dist\FlashSize.exe -Force

Write-Host "`nDone!" -ForegroundColor Green
Write-Host "  Installer:  $PSScriptRoot\$setup"
Write-Host "  Portable:   $PSScriptRoot\dist\FlashSize.exe"
