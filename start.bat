@echo off
REM ===========================================================================
REM  TorDownloader PRO (version Rust) - arranque desde el codigo fuente
REM
REM    start.bat              compila (debug) y abre la app
REM    start.bat release      compila optimizado y abre la app
REM    start.bat test         ejecuta tests + lints y termina
REM    start.bat help         esta ayuda
REM
REM  No requiere Node ni Python para ejecutar la app. El proxy IPv4 que se
REM  inicia abajo solo hace falta para COMPILAR en esta maquina (crates.io no
REM  resuelve por IPv6 aqui); la app en si no usa ese proxy.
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
echo   TorDownloader PRO  ^(Rust^)  -  perfil: %PROFILE_DIR%
echo ==========================================================
echo.

REM ---------------------------------------------------------------------------
REM 1/4  Requisitos: cargo en PATH (con reserva a la ruta de rustup) y el
REM      manifiesto del proyecto presente.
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
    echo         o agrega %%USERPROFILE%%\.cargo\bin al PATH y vuelve a intentarlo.
    goto :fail
)
if not exist "Cargo.toml" (
    echo [ERROR] No se encontro Cargo.toml en "%~dp0".
    echo         Ejecuta start.bat desde la carpeta del proyecto.
    goto :fail
)
echo [1/4] Requisitos OK.

REM ---------------------------------------------------------------------------
REM 2/4  Proxy IPv4 para crates.io (solo compilacion; se omite si ya esta
REM      configurado HTTPS_PROXY o si no hay Node disponible).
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
REM 3/4  Compilar. Se intenta primero en modo offline (las dependencias ya
REM      estan descargadas) y, si el lockfile cambio, se reintenta con red.
REM ---------------------------------------------------------------------------
if /i "%MODE%"=="test" goto :run_tests

echo [3/4] Compilando (%PROFILE_DIR%)...
if /i "%PROFILE_DIR%"=="release" (
    call cargo build --release --offline
) else (
    call cargo build --offline
)
if errorlevel 1 (
    echo       Dependencias no disponibles en cache; compilando con red...
    if /i "%PROFILE_DIR%"=="release" (
        call cargo build --release
    ) else (
        call cargo build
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
set "EXE=target\%PROFILE_DIR%\tordownloader-pro.exe"
if not exist "%EXE%" (
    echo [ERROR] No se genero "%EXE%".
    goto :fail
)
echo [4/4] Abriendo %EXE%
echo.
REM `start "" exe` no es fiable cuando el .bat se lanza sin consola interactiva
REM (stdio redirigido): el proceso puede no crearse. Start-Process sí funciona y
REM ademas devuelve error si el binario no se puede ejecutar.
powershell -NoProfile -ExecutionPolicy Bypass -Command "Start-Process -FilePath '%EXE%'" 
if errorlevel 1 (
    echo [ERROR] No se pudo iniciar la aplicacion: %EXE%
    goto :fail
)
echo La aplicacion se esta abriendo en su propia ventana.
echo Datos de usuario: %%APPDATA%%\tordownloader-pro-rust
echo.
goto :done

REM ---------------------------------------------------------------------------
REM Modo test: bateria completa + lints.
REM ---------------------------------------------------------------------------
:run_tests
echo [3/4] Ejecutando tests...
call cargo test --offline
if errorlevel 1 (
    call cargo test
    if errorlevel 1 (
        echo [ERROR] Hay tests en rojo.
        goto :fail
    )
)
echo.
echo [4/4] Ejecutando lints (clippy)...
call cargo clippy --all-targets --offline -- -D warnings
if errorlevel 1 (
    call cargo clippy --all-targets -- -D warnings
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
echo   Uso: start.bat [release ^| test ^| help]
echo.
echo     (sin argumentos)  compila en modo debug y abre la app
echo     release           compila optimizado y abre la app
echo     test              ejecuta cargo test + clippy y termina
echo     help              muestra esta ayuda
echo.
echo   La app se ejecuta directamente desde target\debug (o \release).
echo   No requiere Node, Python ni SQLite instalados.
echo.
exit /b 0

:fail
echo.
pause
exit /b 1

:done
ENDLOCAL
exit /b 0
