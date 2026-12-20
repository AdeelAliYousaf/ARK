$ErrorActionPreference = 'Stop'

$nvidia = @()
if (Get-Command nvidia-smi -ErrorAction SilentlyContinue) {
    $nvidia = @(& nvidia-smi --query-gpu=name,memory.total,memory.used,driver_version --format=csv |
        ConvertFrom-Csv)
    if ($LASTEXITCODE -ne 0) { Write-Warning "NVIDIA diagnostics failed ($LASTEXITCODE)." }
}
$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/Lib'
$sdks = if (Test-Path -LiteralPath $kits) {
    @(Get-ChildItem -LiteralPath $kits -Directory | Select-Object -ExpandProperty Name)
}
$ollama = try {
    @{
        version = (Invoke-RestMethod 'http://127.0.0.1:11434/api/version' -TimeoutSec 5).version
        models = @((Invoke-RestMethod 'http://127.0.0.1:11434/api/tags' -TimeoutSec 5).models |
            Select-Object name, size)
        loaded = @((Invoke-RestMethod 'http://127.0.0.1:11434/api/ps' -TimeoutSec 5).models |
            Select-Object name, size_vram, context_length, runner)
    }
} catch {
    @{ error = $_.Exception.Message }
}
[ordered]@{
    system = Get-CimInstance Win32_ComputerSystem | Select-Object Manufacturer, Model, TotalPhysicalMemory
    windows = Get-CimInstance Win32_OperatingSystem | Select-Object Caption, Version, FreePhysicalMemory
    processor = @(Get-CimInstance Win32_Processor | Select-Object Name, NumberOfLogicalProcessors)
    graphics = @(Get-CimInstance Win32_VideoController | Select-Object Name, DriverVersion)
    nvidia = $nvidia
    volumes = @(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3' | Select-Object DeviceID, Size, FreeSpace)
    storage = @(Get-PhysicalDisk | Select-Object MediaType, Size)
    tools = @(Get-Command rustc, cargo, node, npm, git, ollama, wsl, tailscale -ErrorAction SilentlyContinue |
        Select-Object Name, Version)
    windows_sdks = @($sdks)
    ollama = $ollama
} | ConvertTo-Json -Depth 6
if ($ollama.ContainsKey('error')) { exit 1 }

