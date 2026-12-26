@echo off
setlocal
cd /d "%~dp0CFP-native-src"
echo ============================================
echo CFP - Build repaired Windows x64 application
echo ============================================
where cargo >nul 2>nul
if errorlevel 1 (
  echo ERROR: Rust Cargo was not found.
  echo Install Rust from https://rustup.rs/ and reopen this window.
  pause
  exit /b 1
)

rem Load the Visual Studio x64 C++ environment so rc.exe and cvtres.exe are available.
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if exist "%VSWHERE%" (
  for /f "usebackq tokens=*" %%I in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSINSTALL=%%I"
)
if defined VSINSTALL if exist "%VSINSTALL%\VC\Auxiliary\Build\vcvars64.bat" (
  call "%VSINSTALL%\VC\Auxiliary\Build\vcvars64.bat" >nul
)

echo.
echo Building release executable...
cargo build --release --locked
if errorlevel 1 (
  echo.
  echo BUILD FAILED. The existing runtime executable was not changed.
  pause
  exit /b 1
)
if not exist "%~dp0CFP-runtime\CFP" mkdir "%~dp0CFP-runtime\CFP"
if exist "%~dp0CFP-runtime\CFP\CFP.exe" (
  if not exist "%~dp0CFP-runtime\CFP\CFP.exe.original.bak" (
    copy /y "%~dp0CFP-runtime\CFP\CFP.exe" "%~dp0CFP-runtime\CFP\CFP.exe.original.bak" >nul
  )
)
copy /y "target\release\cfp.exe" "%~dp0CFP-runtime\CFP\CFP.exe"
if errorlevel 1 (
  echo ERROR: Build succeeded but copying the executable failed.
  pause
  exit /b 1
)
echo.
echo SUCCESS. Repaired executable:
echo %~dp0CFP-runtime\CFP\CFP.exe
echo Original runtime assets have been preserved.
pause
