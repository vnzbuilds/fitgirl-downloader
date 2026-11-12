@echo off
title Build FitGirl Downloader
cd /d "%~dp0"

echo ===================================================
echo     FitGirl Downloader - app and installer builder
echo ===================================================
echo.
where cargo >nul 2>nul || (echo Rust is not installed. Get it from https://rustup.rs & goto :fail)

echo [1/3] Building the app (release)...
cargo build --release -p fitgirl-downloader
if errorlevel 1 goto :fail

echo.
echo [2/3] Staging files (7-Zip is bundled so extraction works on any PC)...
rmdir /s /q dist 2>nul
mkdir dist\FitGirlDownloader\7zip
copy /y target\release\fitgirl-downloader.exe dist\FitGirlDownloader\FitGirlDownloader.exe >nul
set "SEVENZ="
for %%P in ("%ProgramFiles%\7-Zip" "%ProgramW6432%\7-Zip" "%ProgramFiles(x86)%\7-Zip") do if exist "%%~P\7z.exe" set "SEVENZ=%%~P"
if defined SEVENZ (
    copy /y "%SEVENZ%\7z.exe" dist\FitGirlDownloader\7zip\ >nul
    copy /y "%SEVENZ%\7z.dll" dist\FitGirlDownloader\7zip\ >nul
    if exist "%SEVENZ%\License.txt" copy /y "%SEVENZ%\License.txt" dist\FitGirlDownloader\7zip\ >nul
) else (
    echo WARNING: 7-Zip not found here, the build will rely on 7-Zip being installed at runtime.
)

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
echo   Installer: installer\FitGirlDownloader-Setup-3.1.0.exe
echo ===================================================
goto :end

:fail
echo.
echo Build failed. See the messages above.
:end
echo.
if not defined NOPAUSE pause
