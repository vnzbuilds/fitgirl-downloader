@echo off
title Build FitGirl Downloader
cd /d "%~dp0"

echo ===================================================
echo     FitGirl Downloader - app and installer builder
echo ===================================================
echo.

echo [1/3] Ensuring dependencies are installed...
python -m pip install -q -r requirements.txt pyinstaller
if errorlevel 1 goto :fail

echo.
echo [2/3] Building the app folder (onedir, no UPX: fewer antivirus false positives)...
python -m PyInstaller --noconfirm --clean FitGirlDownloader.spec
if errorlevel 1 goto :fail

echo.
echo [3/3] Building the installer with Inno Setup...
set "ISCC="
for %%P in ("%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" "%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe" "%ProgramFiles%\Inno Setup 6\ISCC.exe") do (
    if exist %%P set "ISCC=%%~P"
)
if not defined ISCC (
    echo Inno Setup 6 not found. Install it with:  winget install JRSoftware.InnoSetup
    echo The app folder is still usable at dist\FitGirlDownloader\FitGirlDownloader.exe
    goto :end
)
"%ISCC%" installer.iss
if errorlevel 1 goto :fail

echo.
echo ===================================================
echo   Installer: installer\FitGirlDownloader-Setup-3.0.0.exe
echo ===================================================
goto :end

:fail
echo.
echo Build failed. See the messages above.
:end
echo.
if not defined NOPAUSE pause
