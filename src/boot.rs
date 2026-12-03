//! Boot do kernel em duas partes:
//! 1. `.boot`  — setor de 512 bytes em modo real 16-bit, carregado pelo BIOS
//!    em 0x7C00. Captura o mapa de memoria (INT 15h AX=E820), le o restante da
//!    imagem (kernel) para 0x10000 via INT 13h (AH=42h, LBA) e salta para la.
//! 2. `.text.entry` — codigo 32-bit ligado em 0x10000: zera o .bss, monta as
//!    tabelas de pagina (identity map de 1 GiB), ativa o long mode 64-bit e
//!    chama `kernel_main`.
//!
//! Registros de comunicacao com o kernel (enderecos fisicos absolutos):
//!   0x4000: u16  — quantidade de entradas E820
//!   0x4004: []u32[] de 20 bytes — entradas E820 (base u64, len u64, tipo u32)
//! A area 0x4000..0x4100 nao eh tocada pelo carregamento da imagem (que comeca
//! em 0x7E00), entao sobrevive a transicao para long mode.

core::arch::global_asm!(
    r#"
# ================= setor 0: modo real, 16-bit =================
.section .boot,"ax"
.code16                  # modo real ate a troca para protegido
.globl _start
_start:
    cli
    cld
    # a BIOS entrega o drive de boot em DL: salvar ANTES do init da serial,
    # que usa DX. Com DL fixo em 0x80, um boot de pendrive numa maquina com
    # disco interno leria o kernel do disco errado
    mov %dl, boot_drive
    xor %ax, %ax
    mov %ax, %ds
    mov %ax, %es
    mov %ax, %ss
    mov $0x7000, %sp

    # serial: programa o UART 16550 em 0x3F8 (115200 8N1)
    mov $0x3F9, %dx
    xor %al, %al
    out %al, %dx          # sem interrupcoes
    mov $0x3FB, %dx
    mov $0x80, %al
    out %al, %dx          # DLAB on
    mov $0x3F8, %dx
    mov $0x01, %al
    out %al, %dx          # divisor low = 1 (115200)
    mov $0x3F9, %dx
    xor %al, %al
    out %al, %dx          # divisor high
    mov $0x3FB, %dx
    mov $0x03, %al
    out %al, %dx          # 8N1
    mov $0x3FA, %dx
    mov $0xC7, %al
    out %al, %dx          # FIFO on
    mov $0x3FC, %dx
    mov $0x0B, %al
    out %al, %dx          # RTS/DSR

    # ---- mapa de memoria: INT 15h AX=E820 ----
    # entradas de 20 bytes (base u64, len u64, tipo u32) a partir de 0x4004,
    # contagem em 0x4000. EBX começa em 0 e vem da BIOS na volta de cada chamada.
    mov $0x4004, %di
    mov $0, %ebx
1:
    mov $20, %ecx
    mov $0xE820, %eax
    mov $0x534D4150, %edx     # 'SMAP'
    push %di
    int $0x15
    pop %di
    jc 2f                     # carry fim/erro: para
    cmp $0x534D4150, %eax
    jne 2f
    test %ebx, %ebx           # EBX==0: ultima entrada
    jz 2f
    add $20, %di
    jmp 1b
2:
    # contador = (di - 0x4004) / 20 — tudo em 16 bits (div de DX:AX por CX)
    mov %di, %ax
    sub $0x4004, %ax
    xor %dx, %dx
    mov $20, %cx
    div %cx
    mov %ax, 0x4000

    # estado da leitura (na memoria do setor carregado)
    # cada LBA vai para seu endereco de link real: 0x7C00 + LBA*512
    # le exatamente os setores da imagem (nao "ate erro": num pendrive
    # grande o INT 13h nunca erra e smasharia a memoria do kernel)
    movl $1, read_lba
    movl $0x7E00, read_dest
    mov $__image_sectors, %cx
    sub $1, %cx                 # o setor 0 ja esta carregado

.read_loop:
    # destino fisico -> ES:BX
    mov read_dest, %eax
    shr $4, %eax
    and $0xF000, %eax
    mov %ax, %es
    mov read_dest, %eax
    and $0xFFFF, %eax
    mov %ax, %bx

    # Disk Address Packet: 16 bytes, 1 setor, LBA atual
    movb $16, dap_size
    movb $0, dap_reserved
    movw $1, dap_count
    mov %bx, dap_offset
    mov %es, dap_segment
    movl read_lba, %eax
    mov %eax, dap_lba
    movl $0, dap_lba_high

    # drive de boot (o que a BIOS entregou), nao 0x80 fixo
    mov boot_drive, %dl
    mov $0x42, %ah          # INT 13h: extended read (LBA)
    mov $dap, %si
    int $0x13
    jc .boot_done           # erro real de leitura -> segue com o que deu

    incl read_lba
    addl $512, read_dest
    loop .read_loop         # dec %cx; repete enquanto houver setores

.boot_done:
    # marca serial: 'B' = kernel carregado
    mov $0x3F8, %dx
    mov $0x42, %al
    out %al, %dx

    # ---- entra em modo protegido 32-bit (GDT plana) ----
    lgdt boot_gdt_ptr
    mov %cr0, %eax
    or $1, %eax             # CR0.PE
    mov %eax, %cr0
    ljmp $0x08, $.pm

.pm:
    .code32
    mov $0x10, %ax
    mov %ax, %ds
    mov %ax, %es
    mov %ax, %fs
    mov %ax, %gs
    mov %ax, %ss
    mov $0x7000, %esp
    jmp kernel_entry        # ja em 32-bit, base plana

read_lba:  .long 0
read_dest: .long 0
boot_drive: .byte 0

dap:
dap_size:     .byte 16
dap_reserved: .byte 0
dap_count:    .word 1
dap_offset:   .word 0
dap_segment:  .word 0
dap_lba:      .long 0
dap_lba_high: .long 0

# GDT plana 32-bit usada so para sair do modo real
boot_gdt:
    .quad 0                          # 0x00: descritor nulo
    .quad 0x00CF9A000000FFFF         # 0x08: codigo 32-bit
    .quad 0x00CF92000000FFFF         # 0x10: dados
boot_gdt_ptr:
    .short boot_gdt_end - boot_gdt - 1
    .long boot_gdt
boot_gdt_end:

    .org 510
    .byte 0x55, 0xAA        # assinatura de boot

# ====== entrada UEFI: 64-bit (long mode ja ativo, paginacao da EFI) ======
# Primeira secao de .text, ligada em 0x8000 (ver boot.ld): o loader EFI
# (boot-efi/) chama esse endereco fixo depois de copiar a imagem para
# 0x7C00 e de ExitBootServices. Recebe tudo pronto em memoria, nao usa
# chamada alguma da EFI depois daqui.
.section .text.uefi_entry,"ax"
.globl uefi_entry
uefi_entry:
    .code64
    cli
    cld

    # marca serial: 'U' = entrou por UEFI (o caminho BIOS marca B/E/Z/L).
    # O UART 16550 nao eh programado aqui: quem faz isso eh o kernel, em
    # serial::init(), chamado no comeco de kernel_main — sob UEFI o firmware
    # deixou o receptor com 1 byte so, e a entrada serial perdia caracteres.
    mov $0x3F8, %edx
    mov $0x55, %al
    out %al, %dx

    # zera o .bss (64-bit): os Mutex/Atomic do kernel dependem disso
    mov $__bss_start, %rdi
    mov $__bss_end, %rcx
    sub %rdi, %rcx
    shr $3, %rcx           # bytes -> quadwords
    xor %eax, %eax
    rep stosq

    # tabelas de pagina: identity map dos primeiros 1 GiB (2 MiB paginas)
    mov $pd, %rdi
    xor %ecx, %ecx
    xor %ebx, %ebx
1:  cmp $512, %ecx
    je 2f
    mov %ebx, %eax
    or $0x83, %eax
    mov %eax, (%rdi)
    add $8, %rdi
    add $0x200000, %ebx
    inc %ecx
    jmp 1b
2:
    mov $pd, %rax
    or $3, %rax
    mov $pdpt, %rdi
    mov %rax, (%rdi)

    mov $pdpt, %rax
    or $3, %rax
    mov $pml4, %rdi
    mov %rax, (%rdi)

    # GDT do kernel (64-bit) + CS do kernel: push selector + push endereco +
    # far return equivale ao ljmp (a sintaxe AT&T de ljmp nao agrada o
    # assembler inline em 64-bit)
    lgdt gdt64_ptr
    pushq $0x08
    pushq $.Luefi
    lretq

.Luefi:
    mov $0x10, %ax
    mov %ax, %ds
    mov %ax, %es
    mov %ax, %fs
    mov %ax, %gs
    mov %ax, %ss

    # pilha do kernel (em .bss, memoria baixa, identidade sob a EFI)
    lea stack_top(%rip), %rsp
    xor %ebp, %ebp

    # nossas tabelas de pagina: so agora o RSP ja nao depende mais das
    # tabelas da EFI (que cobrem memoria alta)
    mov $pml4, %rax
    mov %rax, %cr3

    call kernel_main

# ================= kernel: entrada 32-bit em 0x10000 =================
.section .text.entry,"ax"
kernel_entry:
    .code32
    cli
    cld

    # marca serial: 'E' = entrada 32-bit
    mov $0x3F8, %edx
    mov $0x45, %al
    out %al, %dx

    # zera o .bss (Atomic/Mutex do kernel dependem de memoria zerada)
    mov $__bss_start, %edi
    mov $__bss_end, %ecx
    sub %edi, %ecx
    shr $2, %ecx
    xor %eax, %eax
    rep stosl

    # marca serial: 'Z' = bss zerado
    mov $0x3F8, %edx
    mov $0x5A, %al
    out %al, %dx

    # ---- tabelas de pagina: identity map dos primeiros 1 GiB ----
    mov $pd, %edi
    xor %ecx, %ecx
    xor %ebx, %ebx
1:  cmp $512, %ecx
    je 2f
    mov %ebx, %eax
    or $0x83, %eax          # present | writable | huge page (2 MiB)
    mov %eax, (%edi)
    add $8, %edi
    add $0x200000, %ebx
    inc %ecx
    jmp 1b
2:
    mov $pd, %eax
    or $3, %eax
    mov $pdpt, %edi
    mov %eax, (%edi)

    mov $pdpt, %eax
    or $3, %eax
    mov $pml4, %edi
    mov %eax, (%edi)

    mov $pml4, %eax
    mov %eax, %cr3

    mov %cr4, %eax          # PAE (bit 5)
    or $0x20, %eax
    mov %eax, %cr4

    mov $0xC0000080, %ecx   # EFER.LME (bit 8)
    rdmsr
    or $0x100, %eax
    wrmsr

    mov %cr0, %eax          # CR0.PG (bit 31) -> ativa o long mode
    or $0x80000000, %eax
    mov %eax, %cr0

    lgdt gdt64_ptr
    ljmp $0x08, $.Llong

.Llong:
    .code64
    mov $0x10, %ax
    mov %ax, %ds
    mov %ax, %es
    mov %ax, %fs
    mov %ax, %gs
    mov %ax, %ss

    lea stack_top(%rip), %rsp
    xor %ebp, %ebp

    # marca serial: 'L' = long mode OK
    mov $0x3F8, %edx
    mov $0x4C, %al
    out %al, %dx

    call kernel_main

.section .rodata
.align 16
gdt64:
    .quad 0                          # 0x00: descritor nulo
    .quad 0x00AF9A000000FFFF         # 0x08: codigo 64-bit
    .quad 0x00CF92000000FFFF         # 0x10: dados
gdt64_ptr:
    .short gdt64_end - gdt64 - 1
    .long gdt64
gdt64_end:

.section .bss,"aw",@nobits
.balign 4096
.globl pml4
pml4: .zero 4096
.balign 4096
pdpt: .zero 4096
.balign 4096
pd:   .zero 4096
.balign 16
stack_bottom: .zero 65536
stack_top:
"#,
    options(att_syntax),
);