# Build an isolated BLA release candidate without replacing the current EXE.
param([string]$HomeScene)
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
$originalWebRoot = $env:SKY_EDITOR_WEB_ROOT
$originalRuntimeZip = $env:SKY_EDITOR_IMPORT_RUNTIME_ZIP
$stage = $null
try {
    $snapshot = $null
    $exeName = 'SkyEditor.exe'
    $runtimeZip = $null
    if ($HomeScene) {
        $snapshot = Get-Item -LiteralPath $HomeScene
        if ($snapshot.PSIsContainer -or $snapshot.Length -gt 2MB) { throw 'Invalid Home scene snapshot' }
        $scene = Get-Content -LiteralPath $snapshot.FullName -Encoding UTF8 -Raw | ConvertFrom-Json
        if ($scene.level -cne 'initial/data/levels/candlespace' -or $scene.library -cnotmatch '^[0-9a-f]{16}$') {
            throw 'Expected a Steam CandleSpace scene export'
        }
        $exeName = 'SkyHome-Offline.exe'
    } else {
        $runtimeZip = & (Join-Path $PSScriptRoot 'stage_import_runtimes.ps1')
    }

    cargo build --locked --release -p sky-editor --target wasm32-unknown-unknown
    if ($LASTEXITCODE) { throw 'WASM build failed' }

    $stage = (New-Item -ItemType Directory (Join-Path 'target' ('bla-stage-' + [guid]::NewGuid()))).FullName
    $stagedWeb = Join-Path $stage 'web'
    $bindgen = (New-Item -ItemType Directory (Join-Path $stage 'bindgen')).FullName
    Copy-Item web $stagedWeb -Recurse
    if ($snapshot) { Copy-Item -LiteralPath $snapshot.FullName (Join-Path $stagedWeb 'player-scene.json') }
    Get-ChildItem $stagedWeb -Recurse -File -Filter '*.map' | Remove-Item
    $pkg = Join-Path $stagedWeb 'pkg'
    New-Item -ItemType Directory -Force $pkg | Out-Null
    wasm-bindgen --target web --no-typescript --out-dir $bindgen target/wasm32-unknown-unknown/release/sky_editor.wasm
    if ($LASTEXITCODE) { throw 'wasm-bindgen failed' }
    Copy-Item (Join-Path $bindgen 'sky_editor.js') $pkg

    $original = Join-Path $bindgen 'sky_editor_bg.wasm'
    $protected = Join-Path $pkg 'sky_editor_bg.wasm'
    $exports = 'const fs = require("node:fs"); const w = new WebAssembly.Module(fs.readFileSync(process.argv[2])); console.log(WebAssembly.Module.exports(w).map(x => x.name).join(","));' | node - $original
    if ($LASTEXITCODE -or !$exports) { throw 'Cannot read original WASM exports' }

    $bla = @('--yes', '--ignore-scripts', '--package=bla-agents@3.5.1', '--', 'bla')
    npx.cmd @bla protect $original -o $protected --intensity maximum --wasm-preserve-exports $exports --json > (Join-Path $stage 'wasm-report.json')
    if ($LASTEXITCODE) { throw 'BLA WASM protection failed' }
    'const fs = require("node:fs"), W = WebAssembly.Module;
        const [before, after] = process.argv.slice(2).map(path => new W(fs.readFileSync(path)));
        const keys = items => items.map(item => JSON.stringify(item)).sort();
        const importsEqual = JSON.stringify(keys(W.imports(before))) === JSON.stringify(keys(W.imports(after)));
        const exportsAfter = new Set(keys(W.exports(after)));
        if (!importsEqual || keys(W.exports(before)).some(name => !exportsAfter.has(name)))
            throw new Error("BLA changed the required WASM interface");' | node - $original $protected
    if ($LASTEXITCODE) { throw 'Protected WASM interface check failed' }

    $env:SKY_EDITOR_WEB_ROOT = $stagedWeb
    $env:SKY_EDITOR_IMPORT_RUNTIME_ZIP = $runtimeZip
    cargo build --locked --release -p sky-desktop
    if ($LASTEXITCODE) { throw 'Desktop build failed' }
    $candidate = Join-Path $stage $exeName
    npx.cmd @bla protect target/release/sky-desktop.exe -o $candidate --intensity maximum --json > (Join-Path $stage 'exe-report.json')
    if ($LASTEXITCODE -or !(Test-Path $candidate -PathType Leaf)) { throw 'BLA PE protection failed' }

    New-Item -ItemType Directory -Force 'target/release-hardened' | Out-Null
    $output = Join-Path 'target/release-hardened' $exeName
    Move-Item -Force $candidate $output
    Get-FileHash $output -Algorithm SHA256
} finally {
    $env:SKY_EDITOR_WEB_ROOT = $originalWebRoot
    $env:SKY_EDITOR_IMPORT_RUNTIME_ZIP = $originalRuntimeZip
    if ($stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    Pop-Location
}
