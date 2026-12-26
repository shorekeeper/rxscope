#Requires -Version 7.0
# Writes the checksums of the installer in dist/ as Markdown for a release description.
# Reads dist/, writes dist/release-hashes.md. -Clip also puts the text on the clipboard.
# File choice: the newest file matching -Filter; -All takes every matching file, newest first.
param(
    [string] $Filter = '*.exe',
    [switch] $All,
    [switch] $Clip
)
$ErrorActionPreference = 'Stop'

$dist = Join-Path $PSScriptRoot 'dist'
$outName = 'release-hashes.md'

$files = @()
if (Test-Path -LiteralPath $dist -PathType Container) {
    # The output file itself is not a release file.
    $files = @(Get-ChildItem -LiteralPath $dist -File -Filter $Filter |
        Where-Object { $_.Name -ne $outName } |
        Sort-Object LastWriteTime -Descending)
}
if ($files.Count -eq 0) {
    Write-Host "no file matching '$Filter' in dist/" -ForegroundColor Red
    exit 1
}
if (-not $All) { $files = @($files[0]) }

$lines = [System.Collections.Generic.List[string]]::new()
$lines.Add('### Checksums')

foreach ($file in $files) {
    Write-Host ("{0}  built {1:yyyy-MM-dd HH:mm:ss}" -f $file.Name, $file.LastWriteTime) -ForegroundColor Green

    $size = $file.Length.ToString('N0', [System.Globalization.CultureInfo]::InvariantCulture)
    $lines.Add('')
    $lines.Add("**$($file.Name)** ($size bytes)")
    $lines.Add('')
    $lines.Add('| Algorithm | Hash |')
    $lines.Add('|---|---|')
    foreach ($algorithm in 'SHA256', 'SHA512', 'MD5') {
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm $algorithm).Hash.ToLowerInvariant()
        $lines.Add("| $($algorithm -replace '^SHA', 'SHA-') | ``$hash`` |")
    }
}

$text = ($lines -join "`n") + "`n"
$out = Join-Path $dist $outName
[System.IO.File]::WriteAllText($out, $text, [System.Text.UTF8Encoding]::new($false))
if ($Clip) { Set-Clipboard -Value $text }

Write-Host ''
Write-Host "written to dist/$outName$($Clip ? ', copied to the clipboard' : '')"