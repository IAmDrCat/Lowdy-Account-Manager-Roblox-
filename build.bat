@echo off
setlocal
cd /d "%~dp0src-tauri"

where cargo >nul 2>nul
if errorlevel 1 (
  echo Rust is not installed. Get it from https://rustup.rs and run this again.
  pause
  exit /b 1
)

cargo tauri --version >nul 2>nul
if errorlevel 1 (
  echo Installing the Tauri CLI, one time only...
  cargo install tauri-cli --version "^2" --locked || goto :fail
)

if /I "%1"=="dev" (
  cargo tauri dev
  goto :eof
)

echo Building Lowdy (the first build takes a few minutes)...
cargo tauri build || goto :fail
echo.
echo Done! Installer:  src-tauri\target\release\bundle\nsis\
echo Portable exe:     src-tauri\target\release\rodeck.exe
start "" "%cd%\target\release\bundle\nsis"
pause
goto :eof

:fail
echo Build failed. Scroll up for the error.
pause
exit /b 1
