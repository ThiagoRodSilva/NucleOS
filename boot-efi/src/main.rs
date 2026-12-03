//! Loader UEFI: BOOTX64.EFI com o kernel embutido.
//!
//! O firmware chama `efi_main`. Pegamos o mapa de memoria, convertemos para o
//! formato que o kernel espera (E820 em 0x4004, contagem em 0x4000), copiamos
//! a imagem (build/os.img, embutida) para os endereços de link, saímos dos
//! Boot Services e chamamos a entrada 64-bit do kernel em 0x8000.
//!
//! Nada de chamada EFI depois daqui: o kernel toca hardware direto.

#![no_std]
#![no_main]

use core::panic::PanicInfo;

const EFI_SUCCESS: usize = 0;
const EFI_INVALID_PARAMETER: usize = 2; // bit 31 (erro) | 2
const E820_COUNT: usize = 0x4000;
const E820_BUF: usize = 0x4004;
const KERNEL_BASE: usize = 0x7C00;
/// entrada do kernel: primeiro byte de .text (ver boot.ld)
const KERNEL_ENTRY: usize = 0x8000;
/// descritores UEFI de 40 bytes; folga para mapas grandes
const MAP_CAP: usize = 768;

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
struct BootServices {
    _hdr: TableHeader,
    raise_tpl: usize,
    restore_tpl: usize,
    allocate_pages: usize,
    free_pages: usize,
    get_memory_map: usize,
    allocate_pool: usize,
    free_pool: usize,
    // create_event .. exit: 19 ponteiros (80..=224)
    _padding: [usize; 19],
    exit_boot_services: usize,
}

#[repr(C)]
struct SystemTable {
    _hdr: TableHeader,
    firmware_vendor: *const u16,
    _firmware_revision: u32,
    console_in_handle: usize,
    _con_in: usize,
    console_out_handle: usize,
    _con_out: usize,
    _standard_error_handle: usize,
    _std_err: usize,
    _runtime_services: usize,
    boot_services: *const BootServices,
    _number_of_table_entries: usize,
    _configuration_table: usize,
}

/// Descritor de memoria UEFI (40 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
struct MemDesc {
    r#type: u32,
    _pad: u32,
    phys: usize,
    _virt: usize,
    pages: usize,
    _attr: usize,
}

// conferem os offsets usados pelo kernel contra o ABI da EFI
const _: () = assert!(core::mem::offset_of!(BootServices, get_memory_map) == 56);
const _: () = assert!(core::mem::offset_of!(BootServices, exit_boot_services) == 232);
const _: () = assert!(core::mem::size_of::<MemDesc>() == 40);
const _: () = assert!(core::mem::offset_of!(SystemTable, boot_services) == 96);

static mut MAP: [u8; MAP_CAP * 40] = [0; MAP_CAP * 40];

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    loop {}
}

type GetMemoryMapFn = extern "win64" fn(
    &mut usize,
    *mut u8,
    &mut usize,
    &mut usize,
    &mut u32,
) -> usize;
type ExitBootServicesFn = extern "win64" fn(usize, usize) -> usize;

/// Tipo UEFI -> tipo E820 do kernel.
fn e820_type(t: u32) -> u32 {
    match t {
        // loader/codigo+dados e boot services: livres depois do ExitBootServices
        1..=4 | 7 | 14 => 1,
        9 => 3,  // ACPI reclaim
        10 => 4, // ACPI NVS
        _ => 2,  // runtime, MMIO, port space, pal code, nao utilizavel
    }
}

/// Escreve o mapa convertido em 0x4004 e a contagem em 0x4000.
fn write_e820(buf: *const u8, count: usize) {
    unsafe {
        core::ptr::write_volatile(E820_COUNT as *mut u16, count as u16);
        for i in 0..count {
            let d = &*((buf as usize + i * 40) as *const MemDesc);
            let e = (E820_BUF + i * 20) as *mut u8;
            core::ptr::write_unaligned(e as *mut u64, d.phys as u64);
            core::ptr::write_unaligned(e.add(8) as *mut u64, (d.pages * 4096) as u64);
            core::ptr::write_unaligned(e.add(16) as *mut u32, e820_type(d.r#type));
        }
    }
}

#[unsafe(no_mangle)]
pub extern "win64" fn efi_main(image: usize, st: *const SystemTable) -> usize {
    let st = unsafe { &*st };
    let bs = unsafe { &*st.boot_services };
    let get_map: GetMemoryMapFn = unsafe { core::mem::transmute(bs.get_memory_map) };

    // 1) mapa de memoria (a chama da que depende o ExitBootServices)
    let map = unsafe { core::ptr::addr_of_mut!(MAP) as *mut u8 };
    let mut size = MAP_CAP * 40;
    let mut key = 0usize;
    let mut desc_size = 0usize;
    let mut desc_ver = 0u32;
    if get_map(&mut size, map, &mut key, &mut desc_size, &mut desc_ver) != EFI_SUCCESS {
        return EFI_INVALID_PARAMETER; // mapa grande demais para o buffer
    }
    unsafe { write_e820(map, size / desc_size) };

    // 2) imagem do kernel nos enderecos de link (setor 0 em 0x7C00, com o
    //    cabecalho em 0x7E00 e o codigo em 0x8000)
    let kernel_img = include_bytes!("../../build/os.img");
    unsafe { core::ptr::copy_nonoverlapping(kernel_img.as_ptr(), KERNEL_BASE as *mut u8, kernel_img.len()) };

    // 3) ExitBootServices: a chave tem que ser da ultima chamada do mapa
    let exit: ExitBootServicesFn = unsafe { core::mem::transmute(bs.exit_boot_services) };
    for _ in 0..3 {
        let r = exit(image, key);
        if r == EFI_SUCCESS {
            break;
        }
        if r != EFI_INVALID_PARAMETER {
            return r;
        }
        // chave velha: algum driver alocou memoria; pegamos a chave nova
        if get_map(&mut size, map, &mut key, &mut desc_size, &mut desc_ver) != EFI_SUCCESS {
            return EFI_INVALID_PARAMETER;
        }
    }

    // 4) entrada 64-bit do kernel (0x8000): nunca volta
    let entry: extern "win64" fn() -> ! = unsafe { core::mem::transmute(KERNEL_ENTRY) };
    entry()
}
