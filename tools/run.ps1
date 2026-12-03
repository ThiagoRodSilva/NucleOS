# Monta o executavel de usuario e a imagem completa, e roda o kernel no QEMU.
# Uso: powershell -File tools/run.ps1 [-Seconds N] [-Commands "ps,run"]

param(
    [int]$Seconds = 0,
    [string]$Commands = ""
)

$ErrorActionPreference = "Stop"
$root = "C:\Users\Thiago\OS"

# 1. usuario (imagem plana) + initrd (tar) + 2. imagem completa
New-Item -ItemType Directory -Force -Path "$root\build" | Out-Null
& nasm -f bin "$root\user\hello.asm" -o "$root\build\hello.bin"
if ($LASTEXITCODE -ne 0) { throw "nasm falhou" }
& tar --format ustar -cf "$root\build\initrd.tar" -C "$root\user\initrd" .
& powershell -NoProfile -ExecutionPolicy Bypass -File "$root\tools\build.ps1" -Initrd "$root\build\initrd.tar" | Out-Null
if ($LASTEXITCODE -ne 0) { throw "build da imagem falhou" }

# 3. QEMU com a serial no stdin/stdout
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = "C:\Program Files\qemu\qemu-system-x86_64.exe"
$psi.Arguments = "-display none -serial stdio -m 512M -drive format=raw,file=$root\build\os.img"
$psi.RedirectStandardInput = $true
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.UseShellExecute = $false

$p = [System.Diagnostics.Process]::Start($psi)
$out = New-Object System.IO.MemoryStream
$task = $p.StandardOutput.BaseStream.CopyToAsync($out)

Start-Sleep -Seconds 3
foreach ($cmd in ($Commands.Split(",") | Where-Object { $_ -ne "" })) {
    $p.StandardInput.WriteLine($cmd)
    Start-Sleep -Seconds 1
}
if ($Seconds -gt 3) { Start-Sleep -Seconds ($Seconds - 3) }

# persiste o log da sessao antes de encerrar (maquina travada: melhor esforco)
try { $p.StandardInput.WriteLine("log flush"); $p.StandardInput.Flush(); Start-Sleep -Seconds 2 } catch {}

try { if (-not $p.HasExited) { $p.Kill() } } catch {}
try { $task.Wait(2000) | Out-Null } catch {}
$serial = [System.Text.Encoding]::ASCII.GetString($out.ToArray())
# serial cru + log persistido: os dois arquivos para depurar no host
[System.IO.File]::WriteAllText("$root\build\serial-run.log", $serial)
& powershell -NoProfile -ExecutionPolicy Bypass -File "$root\tools\log-export.ps1" `
    -Image "$root\build\os.img" -Out "$root\build\run.log"
$serial
