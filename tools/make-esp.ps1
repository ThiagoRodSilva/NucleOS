# Monta uma imagem de disco com GPT + uma particao ESP contendo
# \EFI\BOOT\BOOTX64.EFI — o padrao que a UEFI procura em midia removivel.
#
# Serve para os dois lados: escrever num pendrive com Rufus no modo DD e
# testar no QEMU com o firmware OVMF (ver tools/run-uefi.ps1).
#
# O loader eh compilado no alvo x86_64-unknown-uefi com o kernel (build/os.img)
# embutido por include_bytes! — por isso este script roda DEPOIS do kernel.

param(
    [string]$Efi = "$PSScriptRoot\..\target\x86_64-unknown-uefi\release\boot-efi.efi",
    [string]$Out = "$PSScriptRoot\..\build\esp.img"
)

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent

# 1) build do loader. SEMPRE: o kernel (build/os.img) entra embutido via
#    include_bytes!, entao um os.img novo exige .efi novo — o cargo detecta a
#    mudanca do arquivo e so recompila quando precisa.
Write-Host "make-esp: compilando o loader UEFI..."
# $ErrorActionPreference esta "Stop" no script: um warning do cargo escrito no
# stderr viraria erro e mataria o script aqui — alivia so nesta chamada
$prevPref = $ErrorActionPreference
$ErrorActionPreference = "Continue"
$build = & cargo build -p boot-efi --release --target x86_64-unknown-uefi 2>&1
$ErrorActionPreference = $prevPref
if ($LASTEXITCODE -ne 0) {
    $build | Select-String -Pattern "^error" | ForEach-Object { $_.Line }
    throw "cargo build -p boot-efi falhou"
}
if (-not (Test-Path $Efi)) { throw "loader UEFI nao foi gerado (cargo build -p boot-efi)" }
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Out) | Out-Null

function PutU16([byte[]]$b, $off, $val) { [BitConverter]::GetBytes([uint16]$val).CopyTo($b, $off) }
function PutU32([byte[]]$b, $off, $val) { [BitConverter]::GetBytes([uint32]$val).CopyTo($b, $off) }
function PutU64([byte[]]$b, $off, $val) { [BitConverter]::GetBytes([uint64]$val).CopyTo($b, $off) }

# CRC32 (zlib) — o cabecalho GPT e a tabela de entradas sao verificados.
# Tudo em uint32: em Int32 o >> do .NET propaga sinal e o CRC sai errado.
function Crc32([byte[]]$data) {
    $crc = [uint32]::MaxValue
    foreach ($byte in $data) {
        $crc = $crc -bxor [uint32]$byte
        for ($i = 0; $i -lt 8; $i++) {
            if ($crc -band 1) { $crc = ($crc -shr 1) -bxor 0xEDB88320 } else { $crc = $crc -shr 1 }
        }
    }
    return ($crc -bxor [uint32]::MaxValue)
}

# ---- entradas de diretorio: 32 bytes, alinhadas a 11 caracteres ----
function PutDirent([byte[]]$b, $off, [string]$name11, [byte]$attr, [uint16]$cluster, [long]$size) {
    $n11 = [System.Text.Encoding]::ASCII.GetBytes(($name11.PadRight(11, ' ')).Substring(0, 11))
    [Array]::Copy($n11, 0, $b, $off, 11)
    $b[$off + 11] = $attr              # atributos (0x10 = diretorio)
    $b[$off + 12] = 0                  # NT reserved
    PutU16 $b ($off + 14) 0            # criacao: hora
    PutU16 $b ($off + 16) 0x5A21       # criacao: data (2025-01-01)
    PutU16 $b ($off + 18) 0x5A21       # ultimo acesso
    PutU16 $b ($off + 20) (($cluster -shr 16) -band 0xFFFF)  # cluster alto
    PutU16 $b ($off + 22) 0            # modificacao: hora
    PutU16 $b ($off + 24) 0x5A21       # modificacao: data
    PutU16 $b ($off + 26) ($cluster -band 0xFFFF)           # cluster baixo
    PutU32 $b ($off + 28) ([uint32]$size)                   # tamanho (arquivo)
}

$efiBytes = [System.IO.File]::ReadAllBytes($Efi)
# startup.nsh: o shell interno da UEFI roda este arquivo na raiz de cada
# filesystem mapeado, sem depender da ordem de boot do firmware. Com ele o
# teste no QEMU (e o pendrive) sobem o loader sem digitar nada no shell.
$nshBytes = [System.Text.Encoding]::ASCII.GetBytes("FS0:\EFI\BOOT\BOOTX64.EFI`n")

# ---- arvore: \EFI\BOOT\BOOTX64.EFI + startup.nsh na raiz ----
# cluster 2 = dir EFI, cluster 3 = dir BOOT, dados do .efi a partir do 4,
# dados do .nsh depois dos do .efi
$fileClusters = [int][Math]::Ceiling($efiBytes.Length / 512.0)
if ($fileClusters -eq 0) { $fileClusters = 1 }
if ($fileClusters -gt 65522) { throw "BOOTX64.EFI grande demais para uma FAT16" }
$nshCluster  = 4 + $fileClusters          # primeiro cluster apos o .efi

$BYTES_PER_SECTOR = 512
$ROOT_ENTRIES     = 512
$rootSectors      = [int](32 * $ROOT_ENTRIES / 512)        # 32
$PART_START_LBA  = 34                                       # entradas GPT em LBA 2..33

# A contagem de clusters decide o tipo da FAT: < 4085 = FAT12, < 65525 = FAT16.
# O firmware testa pelo numero de clusters — a area de dados tem que ser grande
# o bastante para o volume SER FAT16 de verdade (so com o arquivo daria ~197
# clusters, que o driver leria como FAT12 com entradas de 2 bytes).
# 3 setores de folga: os 2 clusters de diretorio + o cluster do startup.nsh
$dataSectors   = [Math]::Max($fileClusters + 3, 4200)      # folga acima do limite
$clusters      = $dataSectors                              # 1 setor por cluster
$sectorsPerFat = [int][Math]::Ceiling(($clusters + 2) * 2 / 512.0)

$firstDataSector = 1 + 2 * $sectorsPerFat + $rootSectors
$volSectors      = $firstDataSector + $dataSectors         # setores DENTRO da particao
$lastPartLba     = $PART_START_LBA + $volSectors - 1        # ultimo LBA da ESP
# 33 setores no fim para o GPT de backup (32 entradas + cabecalho): sem eles
# firmware mais rígido rejeita o disco inteiro por GPT incompleto
$totalSectors    = $lastPartLba + 1 + 33
if ($totalSectors -gt 65535 * 512) { throw "imagem acima de 32 MiB: use FAT32" }

$img = New-Object byte[] ($totalSectors * $BYTES_PER_SECTOR)

# ================= GPT =================
$diskGuid = [System.Guid]::NewGuid().ToByteArray()

# entradas de particao (LBA 2..33): tipo ESP + nome + LBAs
$entries = New-Object byte[] (128 * 128)
$e = 0
# GUID do tipo "EFI System Partition" (C12A7328-F81F-11D2-BA4B-00A0C93EC93B) em
# mixed-endian: os tres primeiros campos little-endian
$esp = [byte[]](0x28,0x73,0x2A,0xC1, 0x1F,0xF8, 0xD2,0x11, 0xBA,0x4B,0x00,0xA0,0xC9,0x3E,0xC9,0x3B)
[Array]::Copy($esp, 0, $entries, $e, 16)
[Array]::Copy($diskGuid, 0, $entries, $e + 16, 16)
PutU64 $entries ($e + 32) $PART_START_LBA
PutU64 $entries ($e + 40) $lastPartLba
PutU64 $entries ($e + 48) 0
$name = [System.Text.Encoding]::Unicode.GetBytes("EFI System Partition")
[Array]::Copy($name, 0, $entries, $e + 56, $name.Length)
[Array]::Copy($entries, 0, $img, 2 * 512, $entries.Length)

# cabecalho GPT (LBA 1)
$gpt = New-Object byte[] 512
$sig = [System.Text.Encoding]::ASCII.GetBytes("EFI PART")
[Array]::Copy($sig, 0, $gpt, 0, 8)
PutU32 $gpt 8  0x00010000        # revisao
PutU32 $gpt 12 92                # tamanho do cabecalho
PutU32 $gpt 16 0                 # CRC (preenchido depois)
PutU64 $gpt 24 1                 # LBA atual (este cabecalho)
PutU64 $gpt 32 ($totalSectors - 1)   # LBA do backup
PutU64 $gpt 40 $PART_START_LBA   # primeiro LBA utilizavel
PutU64 $gpt 48 $lastPartLba      # ultimo LBA utilizavel
[Array]::Copy($diskGuid, 0, $gpt, 56, 16)
PutU64 $gpt 72 2                 # inicio das entradas
PutU32 $gpt 80 128               # numero de entradas
PutU32 $gpt 84 128               # tamanho da entrada
PutU32 $gpt 88 (Crc32 $entries)  # CRC das entradas de particao
PutU32 $gpt 16 (Crc32 $gpt[0..91])  # CRC do cabecalho (campo 16 ainda zerado)

# ================= backup do GPT (nos ultimos 33 setores) =================
# cabecalho espelhado, com myLBA/alternateLBA trocados; entradas identicas
$backupEntriesLba = $lastPartLba + 1
[Array]::Copy($entries, 0, $img, $backupEntriesLba * 512, $entries.Length)

$backup = $gpt.Clone()
PutU64 $backup 24 ($totalSectors - 1)      # myLBA: este cabecalho esta no fim
PutU64 $backup 32 1                        # alternateLBA: o primario
PutU64 $backup 72 $backupEntriesLba        # onde estao as entradas do backup
PutU32 $backup 16 0
PutU32 $backup 16 (Crc32 $backup[0..91])
[Array]::Copy($backup, 0, $img, ($totalSectors - 1) * 512, 512)

# MBR protetivo (LBA 0): uma particao do tipo 0xEE cobrindo o disco
$mbr = New-Object byte[] 512
$p = 446
$mbr[$p + 0] = 0x00
$mbr[$p + 4] = 0xEE
PutU32 $mbr ($p + 8)  1                    # primeiro LBA
PutU32 $mbr ($p + 12) ($totalSectors - 1)  # numero de setores
$mbr[510] = 0x55; $mbr[511] = 0xAA
[Array]::Copy($mbr, 0, $img, 0, 512)
[Array]::Copy($gpt, 0, $img, 512, 512)

# ================= volume FAT16 dentro da particao =================
$vol = $PART_START_LBA * $BYTES_PER_SECTOR   # offset dos setores do volume

# ---- BPB (setor 0 do volume) ----
$b0 = $img; $o = $vol
$b0[$o + 0] = 0xEB; $b0[$o + 1] = 0x3C; $b0[$o + 2] = 0x90          # jmp curto
$oem = [System.Text.Encoding]::ASCII.GetBytes("MSWIN4.1")
[Array]::Copy($oem, 0, $b0, $o + 3, 8)
PutU16 $b0 ($o + 11) $BYTES_PER_SECTOR
$b0[$o + 13] = 1                                                    # setores por cluster
PutU16 $b0 ($o + 14) 1                                              # setores reservados
$b0[$o + 16] = 2                                                    # FATs
PutU16 $b0 ($o + 17) $ROOT_ENTRIES
PutU16 $b0 ($o + 19) $volSectors
$b0[$o + 21] = 0xF8                                                 # midia fixa
PutU16 $b0 ($o + 22) $sectorsPerFat
PutU16 $b0 ($o + 24) 32                                             # setores por trilha
PutU16 $b0 ($o + 26) 64                                             # cabecas
PutU32 $b0 ($o + 28) $PART_START_LBA                                # setores ocultos
PutU32 $b0 ($o + 32) 0                                              # total32 (nao usado)
$b0[$o + 36] = 0x80                                                 # drive
$b0[$o + 37] = 0
$b0[$o + 38] = 0x29                                                 # assinatura estendida
PutU32 $b0 ($o + 39) 0x12345678                                     # serial do volume
$label = [System.Text.Encoding]::ASCII.GetBytes("OS UEFI     ")
[Array]::Copy($label, 0, $b0, $o + 43, 11)
$fstype = [System.Text.Encoding]::ASCII.GetBytes("FAT16   ")
[Array]::Copy($fstype, 0, $b0, $o + 54, 8)
$b0[$o + 510] = 0x55; $b0[$o + 511] = 0xAA                            # assinatura de boot

# ---- FATs (identicas): cadeia dos $fileClusters clusters do arquivo ----
for ($i = 0; $i -lt 2; $i++) {
    $base = $vol + (1 + $i * $sectorsPerFat) * $BYTES_PER_SECTOR
    PutU16 $img ($base + 0) 0xFFF8      # entrada 0: midia + marcador
    PutU16 $img ($base + 2) 0xFFFF      # entrada 1: fim de cadeia
    PutU16 $img ($base + 2 * 2) 0xFFFF  # cluster 2: diretorio \EFI (fim de cadeia)
    PutU16 $img ($base + 3 * 2) 0xFFFF  # cluster 3: diretorio \EFI\BOOT
    for ($c = 0; $c -lt $fileClusters; $c++) {
        # cluster 4+c: aponta para o proximo, ou EOC no ultimo
        $v = if ($c -eq $fileClusters - 1) { 0xFFFF } else { 4 + $c + 1 }
        PutU16 $img ($base + (4 + $c) * 2) $v
    }
    # o .nsh ocupa um unico cluster depois do .efi
    PutU16 $img ($base + $nshCluster * 2) 0xFFFF
}

# ---- diretorio raiz: \EFI e o startup.nsh ----
$rootOff = $vol + (1 + 2 * $sectorsPerFat) * $BYTES_PER_SECTOR
PutDirent $img $rootOff "EFI         " 0x10 2 0
PutDirent $img ($rootOff + 32) "STARTUP NSH" 0x20 $nshCluster $nshBytes.Length

# ---- \EFI (cluster 2) ----
$efiOff = $vol + ($firstDataSector + 0) * $BYTES_PER_SECTOR
PutDirent $img $efiOff ".          " 0x10 2 0
PutDirent $img ($efiOff + 32) "..         " 0x10 0 0              # pai = raiz
PutDirent $img ($efiOff + 64) "BOOT        " 0x10 3 0

# ---- \EFI\BOOT (cluster 3) ----
$bootOff = $vol + ($firstDataSector + 1) * $BYTES_PER_SECTOR
PutDirent $img $bootOff ".          " 0x10 3 0
PutDirent $img ($bootOff + 32) "..         " 0x10 2 0
PutDirent $img ($bootOff + 64) "BOOTX64 EFI" 0x20 4 $efiBytes.Length

# ---- dados do BOOTX64.EFI (cluster 4 em diante) ----
$dataOff = $vol + ($firstDataSector + 2) * $BYTES_PER_SECTOR
[Array]::Copy($efiBytes, 0, $img, $dataOff, $efiBytes.Length)

# ---- dados do startup.nsh (cluster logo depois do .efi) ----
$nshOff = $vol + ($firstDataSector + ($nshCluster - 2)) * $BYTES_PER_SECTOR
[Array]::Copy($nshBytes, 0, $img, $nshOff, $nshBytes.Length)

[System.IO.File]::WriteAllBytes($Out, $img)
"esp: $Out ($($img.Length) bytes, $totalSectors setores) GPT + ESP com \EFI\BOOT\BOOTX64.EFI ($($efiBytes.Length) bytes)"
