param([switch]$VerifyOnly)
$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "..")).Path
$manifestPath = Join-Path $repoRoot "assets\mcdk\bundled.json"
$manifest = Get-Content -Encoding UTF8 -Raw -LiteralPath $manifestPath | ConvertFrom-Json
$destination = Join-Path $repoRoot "src-tauri\release-resources\mcdk"
$binary = Join-Path $destination "mcdk.exe"

function Read-Sha256([string]$Path) {
    $stream = [IO.File]::OpenRead($Path)
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace("-", "").ToLowerInvariant() }
    finally { $sha.Dispose(); $stream.Dispose() }
}

function Assert-McdkBinary([string]$Path) {
    foreach ($member in $manifest.members.PSObject.Properties) {
        $file = Get-Item -LiteralPath (Join-Path (Split-Path -Parent $Path) $member.Name)
        if ($file.Length -ne $member.Value.size -or (Read-Sha256 $file.FullName) -ne $member.Value.sha256) {
            throw "Bundled MCDK member mismatch: $($member.Name)"
        }
    }
    $bytes = [IO.File]::ReadAllBytes($Path)
    $offset = [BitConverter]::ToInt32($bytes, 0x3c)
    if ($bytes[0] -ne 0x4d -or $bytes[1] -ne 0x5a -or $offset -lt 0 -or $offset + 26 -gt $bytes.Length) {
        throw "Bundled MCDK is not a PE executable."
    }
    if ([BitConverter]::ToUInt32($bytes, $offset) -ne 0x4550 -or
        [BitConverter]::ToUInt16($bytes, $offset + 4) -ne 0x8664 -or
        [BitConverter]::ToUInt16($bytes, $offset + 24) -ne 0x20b) {
        throw "Bundled MCDK is not a Windows x64 executable."
    }
}

if (-not $VerifyOnly) {
    New-Item -ItemType Directory -Force -Path $destination | Out-Null
    $valid = $false
    if (Test-Path -LiteralPath $binary) {
        try { Assert-McdkBinary $binary; $valid = $true } catch { Write-Output "Refreshing invalid MCDK cache." }
    }
    if (-not $valid) {
        $temporary = Join-Path $destination ("download-" + [Guid]::NewGuid().ToString("N") + ".tmp")
        try {
            $url = "https://github.com/GitHub-Zero123/MCDevTool/releases/download/$($manifest.tag)/$($manifest.asset_name)"
            Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $temporary -TimeoutSec 120
            if ((Get-Item -LiteralPath $temporary).Length -ne $manifest.size -or (Read-Sha256 $temporary) -ne $manifest.sha256) {
                throw "Bundled MCDK archive mismatch."
            }
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            $zip = [IO.Compression.ZipFile]::OpenRead($temporary)
            try {
                foreach ($member in $manifest.members.PSObject.Properties) {
                    $entry = $zip.GetEntry($member.Name)
                    if (!$entry -or $entry.Length -ne $member.Value.size) { throw "Missing or invalid $($member.Name)" }
                    [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $destination $member.Name), $true)
                }
            } finally { $zip.Dispose() }
        } finally {
            if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary }
        }
    }
    Copy-Item -LiteralPath $manifestPath -Destination (Join-Path $destination "bundled.json") -Force
    $licenses = Join-Path $destination "licenses"
    New-Item -ItemType Directory -Force -Path $licenses | Out-Null
    Get-ChildItem -LiteralPath (Join-Path $repoRoot "assets\mcdk\licenses") -File | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination $licenses -Force
    }
}
Assert-McdkBinary $binary
foreach ($notice in Get-ChildItem -LiteralPath (Join-Path $repoRoot "assets\mcdk\licenses") -File) {
    $copy = Join-Path $destination ("licenses\" + $notice.Name)
    if ((Read-Sha256 $copy) -ne (Read-Sha256 $notice.FullName)) {
        throw "MCDK license notice missing or modified: $($notice.Name)"
    }
}
Write-Output "Verified bundled MCDK $($manifest.version) and license notices."
