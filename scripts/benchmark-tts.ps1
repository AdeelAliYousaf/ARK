$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $messages = & cargo test -p ark --lib --locked --no-run --message-format=json
    if ($LASTEXITCODE -ne 0) { throw 'Could not compile the ARK speech benchmark.' }
    $benchmark = $messages | ForEach-Object { $_ | ConvertFrom-Json } |
        Where-Object { $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'ark_lib' -and $_.profile.test -and $_.executable } |
        Select-Object -Last 1 -ExpandProperty executable
    if (-not $benchmark) { throw 'Could not locate the speech test executable.' }
    $directory = New-Item -ItemType Directory -Path 'target/tts-benchmark' -Force
    $stdout = Join-Path $directory.FullName 'stdout.txt'
    $stderr = Join-Path $directory.FullName 'stderr.txt'
    $elapsed = [System.Diagnostics.Stopwatch]::StartNew()
    $process = Start-Process -FilePath $benchmark -ArgumentList @('live_kokoro', '--ignored', '--nocapture') -WindowStyle Hidden -PassThru -RedirectStandardOutput $stdout -RedirectStandardError $stderr
    $null = $process.Handle
    $peakWorkingSet = 0
    $peakPrivate = 0
    $cpuSeconds = 0
    while (-not $process.HasExited) {
        $process.Refresh()
        if (-not $process.HasExited) {
            $peakWorkingSet = [Math]::Max($process.PeakWorkingSet64, $peakWorkingSet)
            $peakPrivate = [Math]::Max($process.PrivateMemorySize64, $peakPrivate)
            $cpuSeconds = $process.TotalProcessorTime.TotalSeconds
        }
        Start-Sleep -Milliseconds 25
    }
    $process.WaitForExit()
    $elapsed.Stop()
    $output = Get-Content -LiteralPath $stdout -Raw
    Write-Output $output
    if (($null -ne $process.ExitCode -and $process.ExitCode -ne 0) -or $output -notmatch 'test result: ok. 1 passed') {
        Get-Content -LiteralPath $stderr
        throw "Speech benchmark failed ($($process.ExitCode))."
    }
    [pscustomobject]@{
        PeakWorkingSetMiB = [Math]::Round($peakWorkingSet / 1MB, 1)
        PeakSampledPrivateMiB = [Math]::Round($peakPrivate / 1MB, 1)
        SampledProcessCpuSeconds = [Math]::Round($cpuSeconds, 3)
        ProcessElapsedSeconds = [Math]::Round($elapsed.Elapsed.TotalSeconds, 3)
    }
} finally {
    Pop-Location
}
