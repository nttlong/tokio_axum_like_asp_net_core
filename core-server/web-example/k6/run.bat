@echo off
cd /d "%~dp0"
set "K6=k6"
where k6 >nul 2>nul
if errorlevel 1 set "K6=C:\Program Files\k6\k6.exe"
if not exist "%K6%" if not "%K6%"=="k6" (
    echo k6 is not installed. Install it with: winget install k6 --source winget
    pause
    exit /b 1
)
"%K6%" run %* login_hello.js
pause
