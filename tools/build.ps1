# Monta a imagem de disco completa: kernel + cabecalho no setor 1 + payloads.
# O setor de boot le so o kernel; o resto (usuario, initrd) eh lido por ATA
# usando os setores escritos no cabecalho.
#
# Como o MinGW nao tem linker ELF, o executavel de usuario eh montado aqui:
# um ELF64 ET_EXEC com um unico PT_LOAD sobre a imagem plana do nasm.

param(
    [string]$Artifact = "C:\Users\Thiago\OS\target\x86_64-unknown-none\release\os",
    [string]$Out = "C:\Users\Thiago\OS\build\os.img",
    [string]$UserBin = "C:\Users\Thiago\OS\build\hello.bin",
    [string]$Initrd = "",
    [switch]$NoUser
)

$ErrorActionPreference = "Stop"
$root = "C:\Users\Thiago\OS"
$LOAD_ADDR = 0x0000100000000000

function Pad512([byte[]]$b) {
    $rest = $b.Length % 512
    if ($rest -eq 0) { return $b }
    $pad = New-Object byte[] ($b.Length + 512 - $rest)
    [Array]::Copy($b, $pad, $b.Length)
    return $pad
}

function PutU16([byte[]]$buf, $off, $val) {
    [BitConverter]::GetBytes([uint16]$val).CopyTo($buf, $off)
}
function PutU32([byte[]]$buf, $off, $val) {
    [BitConverter]::GetBytes([uint32]$val).CopyTo($buf, $off)
}
function PutU64([byte[]]$buf, $off, $val) {
    [BitConverter]::GetBytes([uint64]$val).CopyTo($buf, $off)
}

# ---- ELF64: cabecalho + 1 program header + codigo em 0x1000 ----
function New-Elf64([byte[]]$code) {
    $fileOffset = 0x1000
    $elf = $null
    if ($code.Length -gt 0) {
        $elf = New-Object byte[] ($fileOffset + $code.Length)
    } else {
        $elf = New-Object byte[] 0
    }
    # e_ident
    $elf[0] = 0x7f; $elf[1] = 0x45; $elf[2] = 0x4c; $elf[3] = 0x46
    $elf[4] = 2      # ELFCLASS64
    $elf[5] = 1      # ELFDATA2LSB
    $elf[6] = 1      # EV_CURRENT
    PutU16 $elf 16 2      # e_type = ET_EXEC
    PutU16 $elf 18 62     # e_machine = EM_X86_64
    PutU32 $elf 20 1      # e_version
    PutU64 $elf 24 $LOAD_ADDR        # e_entry
    PutU64 $elf 32 64                # e_phoff
    PutU64 $elf 40 0                 # e_shoff
    PutU32 $elf 48 0                 # e_flags
    PutU16 $elf 52 64                # e_ehsize
    PutU16 $elf 54 56                # e_phentsize
    PutU16 $elf 56 1                 # e_phnum
    PutU16 $elf 58 0                 # e_shentsize
    PutU16 $elf 60 0                 # e_shnum
    PutU16 $elf 62 0                 # e_shstrndx
    # program header (PT_LOAD, RX)
    PutU32 $elf 64  1            # p_type
    PutU32 $elf 68  5            # p_flags = R+X
    PutU64 $elf 72  $fileOffset  # p_offset
    PutU64 $elf 80  $LOAD_ADDR   # p_vaddr
    PutU64 $elf 88  $LOAD_ADDR   # p_paddr
    PutU64 $elf 96  $code.Length # p_filesz
    PutU64 $elf 104 $code.Length # p_memsz
    PutU64 $elf 112 0x1000       # p_align
    [Array]::Copy($code, 0, $elf, $fileOffset, $code.Length)
    return $elf
}

if (-not (Test-Path $Artifact)) { throw "artefato do kernel nao encontrado: $Artifact (rode cargo build --release)" }
$kernel = Pad512 ([System.IO.File]::ReadAllBytes($Artifact))
$kernelSectors = [int]($kernel.Length / 512)

# ---- cabecalho da imagem (setor 1 = offset 512) ----
$userSector = $kernelSectors
$userSectors = 0
$userBytes = New-Object byte[] 0
if (-not $NoUser) {
    if (-not (Test-Path $UserBin)) { throw "binario de usuario nao encontrado: $UserBin" }
    $code = [System.IO.File]::ReadAllBytes($UserBin)
    $userBytes = Pad512 (New-Elf64 $code)
    $userSectors = [int]($userBytes.Length / 512)
}

$hdr = New-Object byte[] 28
PutU32 $hdr 0  0x4B534F21   # "KSO!"
PutU32 $hdr 4  $kernelSectors
PutU32 $hdr 8  $userSector
PutU32 $hdr 12 $userSectors
$initrdSector = $userSector + $userSectors
$initrdSectors = 0
$initrdBytes = New-Object byte[] 0
if ($Initrd -and (Test-Path $Initrd)) {
    $initrdBytes = Pad512 ([System.IO.File]::ReadAllBytes($Initrd))
    $initrdSectors = [int]($initrdBytes.Length / 512)
}
PutU32 $hdr 16 $initrdSector
PutU32 $hdr 20 $initrdSectors

# ---- regiao de log persistente (src/log.rs): 18 setores logo depois do
# initrd. Zerada = magica invalida = "sem log anterior" no boot; o kernel
# le/grava por ATA nos LBBA indicados por log_sector.
$logSector = $initrdSector + $initrdSectors
PutU32 $hdr 24 $logSector
$logBytes = New-Object byte[] (18 * 512)

[Array]::Copy($hdr, 0, $kernel, 512, $hdr.Length)

$parts = New-Object System.Collections.ArrayList
[void]$parts.Add($kernel)
if ($userSectors -gt 0) { [void]$parts.Add($userBytes) }
if ($initrdSectors -gt 0) { [void]$parts.Add($initrdBytes) }
[void]$parts.Add($logBytes)

$size = 0
foreach ($p in $parts) { $size += $p.Length }
$img = New-Object byte[] $size
$off = 0
foreach ($p in $parts) { [Array]::Copy($p, 0, $img, $off, $p.Length); $off += $p.Length }

New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Out) | Out-Null
[System.IO.File]::WriteAllBytes($Out, $img)

"imagem: $Out ($($img.Length) bytes, $([int]($img.Length/512)) setores)"
"  kernel: $kernelSectors setores | usuario: setor $userSector, $userSectors setores | initrd: setor $initrdSector, $initrdSectors setores"

# ---- caminho UEFI: loader com o kernel embutido + volume FAT (tools/make-esp.ps1). A
# imagem acima continua valendo para boot legado (BIOS/MBR); o UEFI nao roda setor
# de boot, precisa do BOOTX64.EFI num volume FAT.
& powershell -NoProfile -ExecutionPolicy Bypass -File "$root\tools\make-esp.ps1"
