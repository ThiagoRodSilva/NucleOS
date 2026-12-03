# Runner do cargo (ver .cargo/config.toml).
#
#   cargo test  -> recebe o binario compilado com --cfg test (a suite, que
#                  contem o marcador "T0 runner"): monta a imagem com o
#                  payload de usuario + initrd, roda o QEMU com o
#                  isa-debug-exit e traduz o codigo (33 = passou, 35 = falhou)
#   cargo run   -> binario de producao (sem marcador): boota direto na imagem
#                  raw, como o antigo "qemu-system-x86_64 -hda <bin>"

param(
    [Parameter(Mandatory = $true, Position = 0)]
    [string]$Binary
)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
if (-not (Test-Path $Binary)) {
    $Binary = Join-Path (Get-Location) $Binary
    if (-not (Test-Path $Binary)) { throw "binario nao encontrado: $Binary" }
}
$qemu = "C:\Program Files\qemu\qemu-system-x86_64.exe"

# marcador da suite (src/tests.rs) dentro do binario plano
$text = [System.Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($Binary))
$isSuite = $text.Contains("T0 runner: ")

# ---- cargo run: boot interativo do kernel de producao ----
if (-not $isSuite) {
    & $qemu -hda $Binary
    exit $LASTEXITCODE
}

# ---- cargo test: suite dentro do QEMU ----
# payloads: usuario (nasm) + initrd (tar) — iguais aos do boot normal
& "$root\tools\make-image.ps1" -Artifact $Binary -Out "$root\build\test.img"
if ($LASTEXITCODE -ne 0) { throw "build da imagem falhou" }

$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $qemu
$psi.Arguments = "-display none -serial stdio -m 512M -drive format=raw,file=$root\build\test.img -device isa-debug-exit,iobase=0xf4,iosize=0x04"
$psi.RedirectStandardOutput = $true
$psi.UseShellExecute = $false

$p = [System.Diagnostics.Process]::Start($psi)
# leitura assincrona: ReadToEnd sincrono travaria o runner para sempre se o
# kernel deadlockasse antes de sair pelo isa-debug-exit
$task = $p.StandardOutput.ReadToEndAsync()

function Save-Logs {
    # serial cru: o arquivo para depurar no host
    $task.Wait(5000) | Out-Null
    $serial = $task.Result
    [System.IO.File]::WriteAllText("$root\build\serial-test.log", $serial)
    [Console]::Out.Write($serial)
}

if (-not $p.WaitForExit(120000)) {
    $p.Kill()
    Save-Logs
    Write-Host "`nTESTES: TRAVOU (QEMU nao saiu em 120 s)"
    exit 1
}
Save-Logs

if ($p.ExitCode -eq 33) {
    Write-Host "`nTESTES: PASS (33)"
    exit 0
}
Write-Host "`nTESTES: FALHARAM (codigo $($p.ExitCode))"
exit 1