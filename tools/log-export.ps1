# Extrai o log persistido (src/log.rs) de uma imagem de disco para um arquivo
# de texto — para depurar no host, sem precisar bootar o kernel.
#
# Uso: powershell -NoProfile -ExecutionPolicy Bypass -File tools/log-export.ps1
#          [-Image build/os.img] [-Out build/log.txt]
#
# A regiao fica no LBA indicado por log_sector (campo do cabecalho da imagem,
# offset 24 do setor 1): 1 setor de cabecalho (magica KLOG + contadores) + 17
# setores com as 64 linhas cruas. Formato da linha, espelhando o kernel:
# tick u64 | len u16 | nivel u8 | texto[125].

param(
    [string]$Image = "C:\Users\Thiago\OS\build\os.img",
    [string]$Out = "C:\Users\Thiago\OS\build\log.txt"
)

$ErrorActionPreference = "Stop"
$LineCount = 64
$LINELEN = 136        # 8 + 2 + 1 + 125
$SECTORS = 18         # 1 cabecalho + 17 de dados
$WIDTH = 125

if (-not (Test-Path $Image)) { throw "imagem nao encontrada: $Image" }
$img = [System.IO.File]::ReadAllBytes($Image)
if ($img.Length -lt 512 + 28) { throw "imagem pequena demais para ter cabecalho: $Image" }

# cabecalho da imagem: setor 1 (offset 512) + campo log_sector (offset 24)
$logSector = [BitConverter]::ToUInt32($img, 512 + 24)
if ($logSector -eq 0) {
    Write-Host "imagem sem regiao de log (log_sector = 0): reconstrua com tools/build.ps1"
    exit 0
}

$off = $logSector * 512
if ($off + $SECTORS * 512 -gt $img.Length) {
    throw "regiao de log fora da imagem (LBA $logSector, imagem tem $($img.Length / 512) setores)"
}
$magic = [System.Text.Encoding]::ASCII.GetString($img, $off, 4)
if ($magic -ne "KLOG") {
    Write-Host "regiao de log vazia ou invalida (magica '$magic' no LBA $logSector)"
    exit 0
}

$total = [BitConverter]::ToUInt64($img, $off + 4)
$next = [BitConverter]::ToUInt32($img, $off + 12)
if ($next -ge $LineCount) { throw "cabecalho corrompido: next=$next" }

# mesma ordem do comando `log`: da linha mais NOVA para a mais antiga
$filled = [Math]::Min($total, $LineCount)
$outLines = New-Object System.Collections.Generic.List[string]
for ($k = 0; $k -lt $filled; $k++) {
    if ($total -lt $LineCount) {
        $idx = $filled - 1 - $k
    } else {
        $idx = ($next + $LineCount - 1 - $k) % $LineCount
    }
    $l = $off + 512 + $idx * $LINELEN
    $tick = [BitConverter]::ToUInt64($img, $l)
    $len = [BitConverter]::ToUInt16($img, $l + 8)
    $nivel = $img[$l + 10]
    $n = [Math]::Min($len, $WIDTH)
    $text = [System.Text.Encoding]::ASCII.GetString($img, $l + 11, $n)
    $marca = if ($nivel -eq 1) { 'E' } else { 'i' }
    $outLines.Add(("{0,10} {1} {2}" -f $tick, $marca, $text))
}

New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Out) | Out-Null
[System.IO.File]::WriteAllLines($Out, $outLines)
Write-Host "log: $filled linhas (total gravado: $total) do LBA $logSector -> $Out"