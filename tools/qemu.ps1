# Testa o kernel no QEMU com console serial interativa (entrada pela UART).
# Uso:  powershell -File tools\qemu.ps1 [-Img <path>] [-Seconds 8] [-Commands @('ps','fault')]

param(
    [string]$Img = "C:\Users\Thiago\OS\build\os.img",
    [int]$Seconds = 8,
    [string]$Commands = "",
    [switch]$NoRebuild
)

if (-not $NoRebuild) {
    $root = "C:\Users\Thiago\OS"
    & nasm -f bin "$root\user\hello.asm" -o "$root\build\hello.bin"
    if ($LASTEXITCODE -ne 0) { throw "nasm falhou" }
    & powershell -NoProfile -ExecutionPolicy Bypass -File "$root\tools\build.ps1" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "build da imagem falhou" }
}

[array]$CmdList = @()
if ($Commands) { $CmdList = $Commands.Split(",") | Where-Object { $_ -ne "" } }

$qemu = "C:\Program Files\qemu\qemu-system-x86_64.exe"
if (-not (Test-Path $Img)) { throw "imagem nao encontrada: $Img" }

$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $qemu
$psi.Arguments = "-display none -serial stdio -m 512M -drive format=raw,file=$Img -no-reboot"
$psi.RedirectStandardInput = $true
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.UseShellExecute = $false

$proc = [System.Diagnostics.Process]::Start($psi)
$out = New-Object System.IO.MemoryStream

# le a saida em background enquanto o kernel roda
$reader = $proc.StandardOutput
$readTask = $reader.BaseStream.CopyToAsync($out)

$boot = 3
if ($boot -gt $Seconds) { $boot = $Seconds }
Start-Sleep -Seconds $boot

foreach ($cmd in $CmdList) {
    $proc.StandardInput.WriteLine($cmd)
    Start-Sleep -Milliseconds 700
}
$left = $Seconds - $boot - ($CmdList.Count * 0.7)
if ($left -gt 0) { Start-Sleep -Seconds $left }

try { if (-not $proc.HasExited) { $proc.Kill() } } catch {}
try { $readTask.Wait(3000) | Out-Null } catch {}

$text = [System.Text.Encoding]::ASCII.GetString($out.ToArray())
Write-Output $text