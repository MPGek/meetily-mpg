# Packs the release build into a portable zip (only what meetily.exe loads at runtime).
# Usage: powershell -File scripts/package-portable.ps1 [-NoCuda] [-Out meetily-portable.zip]
param(
    [switch]$NoCuda,   # skip ~520 MB of CUDA DLLs (target PC without NVIDIA GPU)
    [string]$Out
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$rel  = Join-Path $root 'target\release'
$src  = Join-Path $root 'frontend\src-tauri'
$ver  = (Get-Content (Join-Path $src 'tauri.conf.json') -Raw | ConvertFrom-Json).version
if (-not $Out) { $Out = Join-Path $root "meetily-$ver-portable.zip" }

$files = @(
    'meetily.exe', 'llama-helper.exe', 'ffmpeg.exe',
    'onnxruntime.dll', 'onnxruntime_providers_shared.dll', 'DirectML.dll',
    'sherpa-onnx-c-api.dll', 'sherpa-onnx-cxx-api.dll'
)
if (-not $NoCuda) { $files += 'cudart64_13.dll', 'cublas64_13.dll', 'cublasLt64_13.dll' }

$stage = Join-Path ([IO.Path]::GetTempPath()) "meetily-portable-$([guid]::NewGuid().ToString('N'))"
$dir = Join-Path $stage "meetily-$ver"
New-Item -ItemType Directory -Path $dir | Out-Null
try {
    foreach ($f in $files) { Copy-Item (Join-Path $rel $f) $dir }   # throws if a file is missing
    Copy-Item (Join-Path $rel 'models')    $dir -Recurse
    Copy-Item (Join-Path $rel 'templates') $dir -Recurse
    if (Test-Path $Out) { Remove-Item $Out }
    Compress-Archive -Path $dir -DestinationPath $Out
    "{0}  ({1:N0} MB)" -f $Out, ((Get-Item $Out).Length / 1MB)
} finally {
    Remove-Item $stage -Recurse -Force
}
