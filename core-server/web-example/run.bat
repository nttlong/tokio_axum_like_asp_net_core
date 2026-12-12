@echo off
cd /d "%~dp0"
cargo run --manifest-path "%~dp0..\Cargo.toml" -p web-example %*
pause
