@echo off
title Awitize
rem Double-click launcher: runs the pure-Rust desktop app. The window starts
rem the music-api sidecar itself if nothing answers on port 8765.
cd /d "%~dp0"
set "EXE=apps\desktop-rust\target\release\awitize.exe"
if exist "%EXE%" (
  start "" "%EXE%"
  exit /b
)
echo Awitize is not built yet — building the Rust release binaries...
cargo build --release --manifest-path apps\desktop-rust\Cargo.toml || goto :fail
cargo build --release --manifest-path services\music-api\Cargo.toml || goto :fail
start "" "%EXE%"
exit /b
:fail
echo.
echo Build failed. Install a Rust toolchain from https://rustup.rs and try again.
pause
