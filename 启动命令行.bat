@echo off
chcp 65001 >nul
cd /d "%~dp0"
if not exist "wudi.exe" (
    echo 未找到 wudi.exe，请先运行 build.bat 构建。
    pause
    exit /b 1
)
"%~dp0wudi.exe" --help
echo.
cmd /k
