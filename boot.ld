ENTRY(_start)

SECTIONS {
    . = 0x7C00;
    .boot : { KEEP(*(.boot)) }

    # 1 setor de folga apos o setor de boot: o cabecalho da imagem mora em 0x7E00
    . = 0x8000;
    # atendendo a ordem exigida pelo loader EFI (boot-efi/): a entrada
    # primeiro, assim o endereço 0x8000 é sempre uefi_entry
    .text   : { KEEP(*(.text.uefi_entry)) KEEP(*(.text.entry)) KEEP(*(.text)) }
    .rodata : { *(.rodata .rodata.*) }
    .data   : { *(.data .data.*) *(.got .got.*) }

    # fim do conteudo carregavel = fim da imagem binaria (o .bss nao vai no arquivo)
    __image_end = .;
    __image_sectors = (__image_end - 0x7C00 + 511) / 512;

    . = ALIGN(16);
    __bss_start = .;
    .bss : { *(.bss .bss.*) *(COMMON) }
    . = ALIGN(16);
    __bss_end = .;

    /DISCARD/ : { *(.eh_frame*) *(.note*) *(.comment) }
}