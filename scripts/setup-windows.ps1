$ErrorActionPreference = 'Stop'
foreach ($command in @('rustc', 'cargo', 'node', 'npm.cmd', 'ollama')) {
    if (-not (Get-Command $command -ErrorAction SilentlyContinue)) {
        throw "Install $command using the Windows prerequisites in README.md."
    }
}
if ((& rustc -vV | Select-String '^host: .*windows-msvc$').Count -eq 0) {
    throw 'Use the Rust MSVC toolchain for this Windows build.'
}
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere) -or -not (& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)) {
    throw 'Install Visual Studio Build Tools with Desktop development with C++.'
}
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/Lib'
if (-not (Test-Path -LiteralPath $kits)) {
    throw 'Install a Windows SDK from the Visual Studio Installer.'
}
Push-Location (Join-Path $PSScriptRoot '..')
try {
    & npm.cmd ci
    if ($LASTEXITCODE -ne 0) { throw "npm ci failed ($LASTEXITCODE)." }
} finally {
    Pop-Location
}
