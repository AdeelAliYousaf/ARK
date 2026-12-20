$ErrorActionPreference = 'Stop'
Get-Command ollama -ErrorAction Stop | Out-Null
$installed = Invoke-RestMethod 'http://127.0.0.1:11434/api/tags' -TimeoutSec 5
if ($installed.models.name -contains 'qwen3.5:4b') {
    Write-Output 'qwen3.5:4b is already installed.'
} else {
    & ollama pull qwen3.5:4b
    if ($LASTEXITCODE -ne 0) { throw "Ollama model installation failed ($LASTEXITCODE)." }
}
