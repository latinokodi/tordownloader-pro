# Archivo de arranque de TorDownloader PRO (versión Rust).
#
#   .\start.ps1              # compila si hace falta y abre la app
#   .\start.ps1 -Release     # fuerza compilación optimizada
#   .\start.ps1 -Test        # ejecuta la batería de tests y termina
#   .\start.ps1 -Proxy       # exporta el proxy IPv4 para crates.io (esta máquina)
#
# Reglas (docs/standards/delivery-ui.md): sin rutas personales, error handling
# explícito, códigos de salida, y `$ErrorActionPreference = 'Stop'`.

[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$Test,
    [switch]$Proxy
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# UTF-8 para la consola (títulos en español).
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }

$root = $PSScriptRoot
if (-not $root) { $root = (Get-Location).Path }
Push-Location $root
try {
    if (-not (Test-Path (Join-Path $root 'Cargo.toml'))) {
        Write-Error "No se encontró Cargo.toml en $root"
        exit 2
    }

    if ($Proxy -or -not $env:HTTPS_PROXY) {
        # El script vive en el repo; si no, se usa la copia temporal.
        $proxyScript = Join-Path $root 'tools\cargo-ipv4-proxy.js'
        if (-not (Test-Path $proxyScript)) {
            $proxyScript = Join-Path $env:TEMP 'cargo-ipv4-proxy.js'
        }
        if (Test-Path $proxyScript) {
            $already = Get-NetTCPConnection -LocalPort 8877 -State Listen -ErrorAction SilentlyContinue
            if (-not $already) {
                Write-Host 'Iniciando proxy IPv4 para crates.io (127.0.0.1:8877)...' -ForegroundColor DarkGray
                Start-Process -FilePath 'node' -ArgumentList $proxyScript -WindowStyle Hidden `
                    -RedirectStandardOutput (Join-Path $env:TEMP 'cargo-proxy-out.log') `
                    -RedirectStandardError (Join-Path $env:TEMP 'cargo-proxy-err.log') | Out-Null
                Start-Sleep -Seconds 1
            }
            $env:HTTPS_PROXY = 'http://127.0.0.1:8877'
            $env:HTTP_PROXY = 'http://127.0.0.1:8877'
        }
    }

    $profile = if ($Release) { 'release' } else { 'debug' }

    if ($Test) {
        Write-Host 'Ejecutando tests...' -ForegroundColor Cyan
        & cargo test
        if ($LASTEXITCODE -ne 0) { Write-Error "cargo test falló ($LASTEXITCODE)"; exit $LASTEXITCODE }
        & cargo clippy --all-targets -- -D warnings
        if ($LASTEXITCODE -ne 0) { Write-Error "cargo clippy falló ($LASTEXITCODE)"; exit $LASTEXITCODE }
        Write-Host 'Tests y lints OK.' -ForegroundColor Green
        exit 0
    }

    Write-Host "Compilando ($profile)..." -ForegroundColor Cyan
    if ($Release) {
        & cargo build --release
    } else {
        & cargo build
    }
    if ($LASTEXITCODE -ne 0) { Write-Error "cargo build falló ($LASTEXITCODE)"; exit $LASTEXITCODE }

    $exe = Join-Path $root "target\$profile\tordownloader-pro.exe"
    if (-not (Test-Path $exe)) { Write-Error "No se generó $exe"; exit 3 }

    Write-Host "Abriendo $exe" -ForegroundColor Green
    & $exe
    exit $LASTEXITCODE
}
finally {
    Pop-Location
}
