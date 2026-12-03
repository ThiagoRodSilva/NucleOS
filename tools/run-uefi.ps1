# Roda o kernel no QEMU com firmware UEFI (OVMF), bootando pelo volume FAT
# (tools/make-esp.ps1) como midia removivel. Caminho real de maquina UEFI:
# nenhum setor de boot eh executado, quem carrega eh o BOOTX64.EFI.
# Uso: powershell -File tools/run-uefi.ps1 [-Seconds N] [-Commands "tela,log"]

param(
    [int]$Seconds = 0,
    [string]$Commands = ""
)

$ErrorActionPreference = "Stop"
$root = "C:\Users\Thiago\OS"
$qemu = "C:\Program Files\qemu\qemu-system-x86_64.exe"

# 1. kernel -> imagem -> loader + volume FAT (mesmo pipeline do run.ps1)
New-Item -ItemType Directory -Force -Path "$root\build" | Out-Null
& nasm -f bin "$root\user\hello.asm" -o "$root\build\hello.bin"
if ($LASTEXITCODE -ne 0) { throw "nasm falhou" }
& tar --format ustar -cf "$root\build\initrd.tar" -C "$root\user\initrd" .
& powershell -NoProfile -ExecutionPolicy Bypass -File "$root\tools\build.ps1" -Initrd "$root\build\initrd.tar" | Out-Null
if ($LASTEXITCODE -ne 0) { throw "build da imagem falhou" }

# 2. copias do firmware OVMF: os .fd em C:\Program Files\qemu sao read-only
# para o usuario, e o -pflash precisa abrir para escrita
$code = "$root\build\edk2-x86_64-code.fd"
$vars = "$root\build\ovmf-vars.fd"
if (-not (Test-Path $code)) {
    Copy-Item "C:\Program Files\qemu\share\edk2-x86_64-code.fd" $code
}
Copy-Item "C:\Program Files\qemu\share\edk2-i386-vars.fd" $vars -Force
$ovmfLog = "$root\build\ovmf.log"

# 3. QEMU: firmware UEFI + o volume FAT como disco
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $qemu
$psi.Arguments = "-display none -serial stdio -m 512M -pflash `"$code`" -pflash `"$vars`" -drive format=raw,file=$root\build\esp.img,media=disk -debugcon file:$ovmfLog -global isa-debugcon.iobase=0x402"
$psi.RedirectStandardInput = $true
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.UseShellExecute = $false

$p = [System.Diagnostics.Process]::Start($psi)
$out = New-Object System.IO.MemoryStream
$task = $p.StandardOutput.BaseStream.CopyToAsync($out)

Start-Sleep -Seconds 8
foreach ($cmd in ($Commands.Split(",") | Where-Object { $_ -ne "" })) {
    $p.StandardInput.WriteLine($cmd)
    Start-Sleep -Seconds 1
}
if ($Seconds -gt 8) { Start-Sleep -Seconds ($Seconds - 8) }

try { if (-not $p.HasExited) { $p.Kill() } } catch {}
try { $task.Wait(2000) | Out-Null } catch {}
$serial = [System.Text.Encoding]::ASCII.GetString($out.ToArray())
# serial do kernel (o firmware UEFI nao escreve nela; o log dele fica em
# build/ovmf.log, pela porta de debug 0x402)
[System.IO.File]::WriteAllText("$root\build\serial-uefi.log", $serial)
$serial