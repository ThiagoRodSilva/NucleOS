# NucleOS

Kernel x86_64 bare-metal (`no_std`, `no_main`): setor de boot proprio, long
mode, GDT/IDT, PIC + PIT, teclado e serial, memória (PMM + paginação + heap),
escalonador de tarefas preemptivo, VFS com ramfs + initrd em tar, programa de
usuario em ring 3 com syscall (`syscall`/`sysretq`), shell, log em anel na RAM
e um loader UEFI.

## Pré-requisitos

| Ferramenta | Para quê |
|---|---|
| Rust **nightly** (`x86_64-pc-windows-gnu`) | compilar o kernel |
| alvo `x86_64-unknown-none` | `rustup target add x86_64-unknown-none` |
| alvo `x86_64-unknown-uefi` | `rustup target add x86_64-unknown-uefi` (loader UEFI) |
| `nasm` | binário de usuario (`user/hello.asm`) |
| `tar` | initrd |
| QEMU (`C:\Program Files\qemu\qemu-system-x86_64.exe`) | rodar e testar |

## Compilar e criar a imagem

```
nasm -f bin user\hello.asm -o build\hello.bin      # binario de usuario
cargo build --release                              # kernel -> target\...\release\os
powershell -File tools\build.ps1                   # monta a imagem
```

O `build.ps1` escreve em `build\`:

- **`os.img`** — imagem crua para boot **legado** (MBR + setor de boot). É ela
  que o boot sector BIOS carrega.
- **`esp.img`** — imagem **GPT + FAT** com `\EFI\BOOT\BOOTX64.EFI` para boot
  **UEFI**. O loader compila sozinho (crate `boot-efi/`, alvo
  `x86_64-unknown-uefi`) com o kernel embutido.

Sem `nasm`/`tar` dá para pular o payload: `tools\build.ps1 -NoUser`.

## Rodar

```
powershell -File tools\run.ps1          # QEMU boot legado, shell na serial/VGA
powershell -File tools\run-uefi.ps1     # QEMU com firmware UEFI (OVMF)
```

Argumentos iguais nos dois: `-Seconds N -Commands "tela,log"`. A saida da serial
e a serial cru fica em `build\serial-*.log`.

## Testar

```
cargo test                # ou: powershell -File tools\test.ps1
```

A suite (23 testes: unidade + integracao) roda **dentro** do QEMU e sai com
codigo 0 se todas passarem. O `cargo test` usa um runner proprio
(`tools\qemu-test.ps1`): o harness do Rust nao existe para alvo bare-metal.

## Gravar num pendrive (maquina real)

As imagens sao cruas: gravam no **disco inteiro**, sem particao.

- **Legado:** Rufus em modo **DD** com `build\os.img` (ou `wsl dd if=build/os.img of=/dev/sdX bs=512`).
- **UEFI:** Rufus em modo **DD** com `build\esp.img`. **Secure Boot precisa
  estar desligado** (o loader nao eh assinado). Alternativa sem ferramenta:
  formatar o pendrive em FAT32 e copiar o `BOOTX64.EFI` para `\EFI\BOOT\`.

## Comandos do shell

`help` lista tudo: `ls`, `cd`, `cat`, `echo`, `ps`, `mem`, `tela`, `uptime`,
`ticks`, `sector`, `log [erro]`, `run`, `clear`.

## Onde as coisas ficam

| Caminho | O que eh |
|---|---|
| `src/boot.rs` | setor de boot 16-bit + entradas 32-bit (BIOS) e 64-bit (UEFI) |
| `boot-efi/` | loader UEFI (BOOTX64.EFI) |
| `tools/build.ps1` | monta `os.img` e `esp.img` |
| `tools/make-esp.ps1` | volume GPT + FAT com o loader |
| `tools/run.ps1` / `run-uefi.ps1` | QEMU interativo |
| `tools/make-image.ps1` | payloads + imagem de disco (usado pelos runners) |
| `tools/qemu-test.ps1` | runner do `cargo test` |
| `src/arch/syscall.rs` | porta `syscall`/`sysretq` (MSRs + entrada em asm) |
| `src/log.rs` | anel de log em RAM (64 linhas, sai pela serial) |
| `build/` | saida (imagens, logs) — gitignored |
