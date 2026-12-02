//! Gerenciador de quadros fisicos: bitmap sobre o mapa E820 capturado pelo setor
//! de boot. Um bit por pagina de 4 KiB.
//!
//! Alocação sempre a partir do fim do .bss do kernel: nada abaixo disso (setor
//! de boot, buffer do E820, paginas do kernel) pode ser entregue.

use spin::Mutex;

/// 512 MiB de RAM endereçavel paginavel → 131072 bits → 16 KiB de bitmap.
/// shortcut: teto de 128 MiB de RAM real; passar disso exige bitmap maior.
pub const MAX_RAM: usize = 512 * 1024 * 1024;
pub const FRAME_SIZE: usize = 4096;
const FRAMES: usize = MAX_RAM / FRAME_SIZE;
const BITMAP_BYTES: usize = FRAMES / 8;

/// contagem de entradas E820 (u16) gravada pelo setor de boot
const E820_COUNT: *const u16 = 0x4000 as *const u16;
/// entradas E820 de 20 bytes, a partir daqui
const E820_BUF: *const u8 = 0x4004 as *const u8;

pub const E820_USABLE: u32 = 1;

#[derive(Clone, Copy)]
pub struct E820Entry {
    pub base: u64,
    pub len: u64,
    pub kind: u32,
}

/// le a entrada i do mapa (copia nao alinhada: o BIOS escreveu cru)
pub fn entry(i: u16) -> E820Entry {
    let p = unsafe { E820_BUF.add(i as usize * 20) };
    E820Entry {
        base: unsafe { core::ptr::read_unaligned(p as *const u64) },
        len: unsafe { core::ptr::read_unaligned(p.add(8) as *const u64) },
        kind: unsafe { core::ptr::read_unaligned(p.add(16) as *const u32) },
    }
}

pub fn entry_count() -> u16 {
    unsafe { core::ptr::read_volatile(E820_COUNT) }
}

static BITMAP: Mutex<[u8; BITMAP_BYTES]> = Mutex::new([0; BITMAP_BYTES]);

// primeira pagina entregável: logo acima do fim do .bss do kernel
unsafe extern "C" {
    static __bss_end: core::ffi::c_void;
}

fn first_allowed_frame() -> usize {
    let end = core::ptr::addr_of!(__bss_end) as usize;
    (end + FRAME_SIZE - 1) / FRAME_SIZE
}

#[inline]
fn frame_index(addr: u64) -> usize {
    (addr / FRAME_SIZE as u64) as usize
}

/// Marca como livres as regioes usaveis do E820 e devolve quantas paginas ficaram
/// disponiveis para alocação.
pub fn init() -> usize {
    let count = entry_count();
    let mut free = 0usize;
    {
        let mut bitmap = BITMAP.lock();
        // comeca tudo ocupado (tambem cobre frames sem entrada E820)
        for byte in bitmap.iter_mut() {
            *byte = 0xFF;
        }
        for i in 0..count {
            let e = entry(i);
            if e.kind != E820_USABLE {
                continue;
            }
            // so regioes alinhadas em pagina entram no bitmap
            let start = (e.base + FRAME_SIZE as u64 - 1) / FRAME_SIZE as u64 * FRAME_SIZE as u64;
            let end = (e.base + e.len) / FRAME_SIZE as u64 * FRAME_SIZE as u64;
            let mut frame = start;
            while frame < end {
                let idx = frame_index(frame);
                if idx >= FRAMES || idx < first_allowed_frame() {
                    frame += FRAME_SIZE as u64;
                    continue;
                }
                bitmap[idx / 8] &= !(1 << (idx % 8));
                free += 1;
                frame += FRAME_SIZE as u64;
            }
        }
    }
    free
}

pub fn free_frames() -> usize {
    let bitmap = BITMAP.lock();
    let mut free = 0;
    for (byte_idx, byte) in bitmap.iter().enumerate() {
        for bit in 0..8 {
            let idx = byte_idx * 8 + bit;
            if idx >= FRAMES {
                return free;
            }
            if byte & (1 << bit) == 0 && idx >= first_allowed_frame() {
                free += 1;
            }
        }
    }
    free
}

/// Uma pagina fisica livre.
pub fn alloc_frame() -> Option<u64> {
    alloc_contiguous(1)
}

/// `count` paginas fisicas contiguas (necessario para o heap alocado inteiro).
pub fn alloc_contiguous(count: usize) -> Option<u64> {
    let min = first_allowed_frame();
    let mut bitmap = BITMAP.lock();
    let mut run = 0usize;
    let mut start = 0usize;
    for idx in min..FRAMES {
        let busy = bitmap[idx / 8] & (1 << (idx % 8)) != 0;
        if busy {
            run = 0;
            continue;
        }
        if run == 0 {
            start = idx;
        }
        run += 1;
        if run == count {
            for k in start..start + count {
                bitmap[k / 8] |= 1 << (k % 8);
            }
            return Some(start as u64 * FRAME_SIZE as u64);
        }
    }
    None
}

pub fn free_frame(addr: u64) {
    let idx = frame_index(addr);
    let mut bitmap = BITMAP.lock();
    if idx < FRAMES {
        bitmap[idx / 8] &= !(1 << (idx % 8));
    }
}

/// Usado apenas no diagnostico: quantos bytes de RAM o E820 reportou como usaveis.
pub fn usable_bytes() -> u64 {
    let count = entry_count();
    let mut total = 0;
    for i in 0..count {
        let e = entry(i);
        if e.kind == E820_USABLE {
            total += e.len;
        }
    }
    total
}