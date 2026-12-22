@echo off
setlocal
cd /d "%~dp0"
cargo test --release --locked || exit /b 1
cargo build --release --locked || exit /b 1
echo Built target\release\pocket-pc-remote.exe