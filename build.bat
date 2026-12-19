@echo off
rem Builds CFP.exe right next to the folders (UI, Bots, Icons, ...).
rem Needs Rust 1.80+ : https://rustup.rs
cd /d "%~dp0"
cargo build --release
if errorlevel 1 (
  echo.
  echo Build failed.
  pause
  exit /b 1
)
copy /y target\release\cfp.exe CFP.exe >nul
echo.
echo Done: CFP.exe  ^(keep it next to the UI, Bots, Icons, Pieces, Sounds, Data and engines folders^)
pause
