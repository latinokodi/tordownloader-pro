@echo off
REM ===========================================================================
REM  TorDownloader PRO (Tauri 2) - arranque desde el codigo fuente
REM
REM    start-tauri.bat            compila (debug) y abre la app
REM    start-tauri.bat release    compila optimizado y abre la app
REM    start-tauri.bat test       ejecuta la bateria de tests del core
REM    start-tauri.bat help       esta ayuda
REM
REM  Requiere WebView2 Runtime (incluido en Windows 10/11 actualizado).
REM  El frontend (ui/) es estatico: no hace falta npm ni Node para compilar.
REM ===========================================================================
setlocal EnableExtensions
cd /d "%~dp0"

set "PROFILE_DIR=debug"
set "MODE=run"

:parse_args
if "%~1"=="" goto :args_done
if /i "%~1"=="release" set "PROFILE_DIR=release"
if /i "%~1"=="test"    set "MODE=test"
if /i "%~1"=="help"    goto :usage
if /i "%~1"=="--help"  goto :usage
if /i "%~1"=="-h"      goto :usage
if /i "%~1"=="/?"      goto :usage
shift
goto :parse_args

:args_done
echo.
echo ==========================================================
echo   TorDownloader PRO (Tauri 2)  -  perfil: %PROFILE_DIR%
echo ==========================================================
echo.

REM ---------------------------------------------------------------------------
REM 1/4  Requisitos: cargo (con reserva a la ruta de rustup) y manifiesto.
REM ---------------------------------------------------------------------------
where cargo >nul 2>&1
if errorlevel 1 (
    if exist "%USERPROFILE%\.cargo\bin\cargo.exe" (
        set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
    ) else if exist "%CARGO_HOME%\bin\cargo.exe" (
        set "PATH=%CARGO_HOME%\bin;%PATH%"
    )
)
where cargo >nul 2>&1
if errorlevel 1 (
    echo [ERROR] No se encontro "cargo" en el PATH ni en %%USERPROFILE%%\.cargo\bin.
    echo         Instala Rust: https://rustup.rs  ^(toolchain MSVC x86_64^)
    goto :fail
)
if not exist "src-tauri\tauri.conf.json" (
    echo [ERROR] No se encontro src-tauri\tauri.conf.json en "%~dp0".
    echo         Ejecuta start-tauri.bat desde la carpeta del proyecto.
    goto :fail
)
if not exist "ui\index.html" (
    echo [ERROR] Falta el frontend: ui\index.html
    goto :fail
)
echo [1/4] Requisitos OK.

REM ---------------------------------------------------------------------------
REM 2/4  Proxy IPv4 para crates.io (solo compilacion).
REM ---------------------------------------------------------------------------
if defined HTTPS_PROXY goto :proxy_ready
if not exist "tools\cargo-ipv4-proxy.js" goto :proxy_ready
where node >nul 2>&1
if errorlevel 1 goto :proxy_ready

echo [2/4] Iniciando proxy IPv4 para crates.io (127.0.0.1:8877)...
powershell -NoProfile -ExecutionPolicy Bypass -Command "$script = Join-Path (Get-Location) 'tools\cargo-ipv4-proxy.js'; $listening = Get-NetTCPConnection -LocalPort 8877 -State Listen -ErrorAction SilentlyContinue; if (-not $listening) { Start-Process -FilePath 'node' -ArgumentList $script -WindowStyle Hidden; Start-Sleep -Milliseconds 900 }; exit 0" >nul 2>&1
set "HTTPS_PROXY=http://127.0.0.1:8877"
set "HTTP_PROXY=http://127.0.0.1:8877"
goto :proxy_done

:proxy_ready
echo [2/4] Proxy de compilacion: no hace falta.

:proxy_done

REM ---------------------------------------------------------------------------
REM 3/4  Compilar (offline primero: las dependencias ya estan descargadas).
REM ---------------------------------------------------------------------------
if /i "%MODE%"=="test" goto :run_tests

echo [3/4] Compilando la app Tauri (%PROFILE_DIR%)...
if /i "%PROFILE_DIR%"=="release" (
    call cargo build -p tordownloader-desktop --release --offline
) else (
    call cargo build -p tordownloader-desktop --offline
)
if errorlevel 1 (
    echo       Dependencias no disponibles en cache; compilando con red...
    if /i "%PROFILE_DIR%"=="release" (
        call cargo build -p tordownloader-desktop --release
    ) else (
        call cargo build -p tordownloader-desktop
    )
    if errorlevel 1 (
        echo [ERROR] La compilacion fallo. Revisa el mensaje de cargo de arriba.
        goto :fail
    )
)
echo       Compilacion completada.

REM ---------------------------------------------------------------------------
REM 4/4  Abrir la aplicacion.
REM ---------------------------------------------------------------------------
set "EXE=target\%PROFILE_DIR%\tordownloader-desktop.exe"
if not exist "%EXE%" (
    echo [ERROR] No se genero "%EXE%".
    goto :fail
)
echo [4/4] Abriendo %EXE%
echo.
powershell -NoProfile -ExecutionPolicy Bypass -Command "Start-Process -FilePath '%EXE%'"
if errorlevel 1 (
    echo [ERROR] No se pudo iniciar la aplicacion: %EXE%
    goto :fail
)
echo La aplicacion se esta abriendo en su propia ventana (WebView2).
echo Datos de usuario: %%APPDATA%%\tordownloader-pro-rust
echo.
goto :done

REM ---------------------------------------------------------------------------
REM Modo test: bateria del core (no necesita WebView).
REM ---------------------------------------------------------------------------
:run_tests
echo [3/4] Ejecutando tests del core...
call cargo test -p tordownloader-pro --offline
if errorlevel 1 (
    call cargo test -p tordownloader-pro
    if errorlevel 1 (
        echo [ERROR] Hay tests en rojo.
        goto :fail
    )
)
echo.
echo [4/4] Lints...
call cargo clippy -p tordownloader-pro -p tordownloader-desktop --offline -- -D warnings
if errorlevel 1 (
    call cargo clippy -p tordownloader-pro -p tordownloader-desktop -- -D warnings
    if errorlevel 1 (
        echo [ERROR] Clippy encontro problemas.
        goto :fail
    )
)
echo.
echo Tests y lints OK.
goto :done

:usage
echo.
echo   Uso: start-tauri.bat [release ^| test ^| help]
echo.
echo     ^(sin argumentos^)  compila en debug y abre la app Tauri
echo     release           compila optimizado y abre la app
echo     test              ejecuta tests + clippy del core y termina
echo     help              muestra esta ayuda
echo.
echo   El frontend (ui/) es HTML/CSS/JS estatico: no requiere npm.
echo   Requiere el runtime WebView2 (viene con Windows 10/11 actualizado).
echo.
exit /b 0

:fail
echo.
pause
exit /b 1

:done
ENDLOCAL
exit /b 0
