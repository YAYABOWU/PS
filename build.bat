@echo off
chcp 65001 >nul
cd /d "%~dp0"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
echo 正在构建 无敌 v3.0 (Rust release)...
cargo build --release
if errorlevel 1 (
    echo 构建失败，请确认已安装 Rust 工具链（cargo）。
    pause
    exit /b 1
)
copy /y "target\release\wudi.exe" ".\wudi.exe" >nul
if errorlevel 1 (
    echo 复制 wudi.exe 失败
    pause
    exit /b 1
)
echo 构建完成: wudi.exe
pause
