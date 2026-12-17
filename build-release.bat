@echo off
setlocal
cd /d "%~dp0src-tauri"
cargo build --locked --release
if errorlevel 1 exit /b 1
echo Built target\release\meowverter.exe
