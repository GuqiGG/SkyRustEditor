# Stage official Windows x64 runtimes under target/ and print the absolute ZIP path.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.IO.Compression.FileSystem

$pythonVersion = '3.14.10'
$pythonName = "python-$pythonVersion-embed-amd64.zip"
# https://www.python.org/downloads/release/python-31410/
$pythonSha256 = '90905e64a840557d8c1bc4f5b74db3d7ee85e3ffb217611cac1c7813acea4159'
$nodeVersion = 'v26.13.1'
$nodeRoot = "node-$nodeVersion-win-x64"
# https://nodejs.org/dist/v26.13.1/SHASUMS256.txt
$nodeSha256 = 'e2edda75bfb089654705cf65a13b58933bfd5f57148e8ebda916f58a2474f1f7'

$cache = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../target/import-runtimes'))
$work = [IO.Directory]::CreateDirectory((Join-Path $cache ([guid]::NewGuid().ToString()))).FullName
$archive = Join-Path $cache 'import-runtimes.zip'

function Get-VerifiedZip($url, $name, $sha256) {
    $path = Join-Path $cache $name
    $download = !(Test-Path -LiteralPath $path -PathType Leaf)
    if ($download) {
        $path = Join-Path $work $name
        Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $path -TimeoutSec 180
    }
    $actual = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
    if ($actual -ne $sha256) {
        throw "SHA256 mismatch for '$path': expected $sha256, got $actual. If this is a cached download, remove it and retry."
    }
    if ($download) {
        Copy-Item -LiteralPath $path -Destination $cache
    }
    [IO.Compression.ZipFile]::OpenRead($path)
}

function Copy-ZipEntry($entry, $destination, $name) {
    $newEntry = $destination.CreateEntry($name, [IO.Compression.CompressionLevel]::Optimal)
    $newEntry.LastWriteTime = $entry.LastWriteTime
    $sourceStream = $entry.Open()
    try {
        $destinationStream = $newEntry.Open()
        try { $sourceStream.CopyTo($destinationStream) }
        finally { $destinationStream.Dispose() }
    } finally { $sourceStream.Dispose() }
}

try {
    $pythonZip = $nodeZip = $combined = $null
    $output = Join-Path $work 'import-runtimes.zip'
    try {
        $pythonZip = Get-VerifiedZip "https://www.python.org/ftp/python/$pythonVersion/$pythonName" $pythonName $pythonSha256
        $nodeZip = Get-VerifiedZip "https://nodejs.org/dist/$nodeVersion/$nodeRoot.zip" "$nodeRoot.zip" $nodeSha256
        $combined = [IO.Compression.ZipFile]::Open($output, [IO.Compression.ZipArchiveMode]::Create)
        foreach ($name in 'python.exe', 'LICENSE.txt') {
            $entry = $pythonZip.GetEntry($name)
            if (!$entry -or !$entry.Length) { throw "Missing or empty $name in $pythonName" }
        }
        foreach ($entry in $pythonZip.Entries) {
            Copy-ZipEntry $entry $combined ('python/' + $entry.FullName.Replace('\', '/'))
        }
        foreach ($name in 'node.exe', 'LICENSE') {
            $entry = $nodeZip.GetEntry("$nodeRoot/$name")
            if (!$entry -or !$entry.Length) { throw "Missing or empty $name in $nodeRoot.zip" }
            Copy-ZipEntry $entry $combined "node/$name"
        }
    } finally {
        if ($combined) { $combined.Dispose() }
        if ($nodeZip) { $nodeZip.Dispose() }
        if ($pythonZip) { $pythonZip.Dispose() }
    }
    Move-Item -LiteralPath $output -Destination $archive -Force
    $archive
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force
}
