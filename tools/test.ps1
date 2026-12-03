# Suite de testes do kernel (unidade + integracao), rodando dentro do QEMU.
# Uso: powershell -NoProfile -ExecutionPolicy Bypass -File tools/test.ps1
#
# `cargo test` aqui NAO usa o harness do Rust: ele nao existe para alvo
# bare-metal (no_std). O runner do cargo (tools/qemu-test.ps1, ver
# .cargo/config.toml) compila com --cfg test, monta a imagem com o payload de
# usuario + initrd e roda o kernel no QEMU; a suite (src/tests.rs) sai pelo
# device isa-debug-exit com 0x10 (todas passaram) ou 0x11 (falhou), que o
# runner traduz para o codigo de saida do cargo test.

$ErrorActionPreference = "Continue"
& cargo test
exit $LASTEXITCODE