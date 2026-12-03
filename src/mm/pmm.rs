//! Gerenciador de quadros fisicos: bitmap sobre o mapa E820 capturado pelo setor
//! de boot. Um bit por pagina de 4 KiB.
//!
//! AlocaÃ§Ã£o sempre a partir do fim do .bss do kernel: nada abaixo disso (setor
//! de boot, buffer do E820, paginas do kernel) pode ser entregue.

use crate::arch::without_interrupts;
use spin::Mutex;

/// 512 MiB de RAM endereÃ§avel paginavel â†’ 131072 bits â†’ 16 KiB de bitmap.
/// shortcut: teto de 512 MiB de RAM real (o QEMU roda com -m 512M); passar
/// disso exige bitmap maior.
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

// primeira pagina entregÃ¡vel: logo acima do fim do .bss do kernel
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
/// disponiveis para alocaÃ§Ã£o.
pub fn init() -> usize {
    let count = entry_count();
    // com interrupcao desligada: o lock do bitmap nao sobrevive a uma troca de
    // tarefa (a tarefa que entraria alocaria e giraria para sempre)
    without_interrupts(|| {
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
    })
}

pub fn free_frames() -> usize {
    without_interrupts(|| {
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
    })
}

/// Uma pagina fisica livre.
pub fn alloc_frame() -> Option<u64> {
    alloc_contiguous(1)
}

/// `count` paginas fisicas contiguas (necessario para o heap alocado inteiro).
pub fn alloc_contiguous(count: usize) -> Option<u64> {
    without_interrupts(|| {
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
    })
}

pub fn free_frame(addr: u64) {
    without_interrupts(|| {
    let idx = frame_index(addr);
    let mut bitmap = BITMAP.lock();
    if idx < FRAMES {
        bitmap[idx / 8] &= !(1 << (idx % 8));
    }
    })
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn frame_index_edges() {
        assert_eq!(super::frame_index(0), 0);
        assert_eq!(super::frame_index(FRAME_SIZE as u64 - 1), 0);
        assert_eq!(super::frame_index(FRAME_SIZE as u64), 1);
        assert_eq!(super::frame_index(4096 * 100), 100);
        assert_eq!(super::frame_index(MAX_RAM as u64), FRAMES);
    }

    /// O bitmap so entrega pagina do kernel se alguem pedir e devolve tudo que
    /// tira. Roda depois de pmm::init() (o runner faz isso antes dos testes).
    pub(crate) fn bitmap() {
        let before = free_frames();
        let a = alloc_frame().expect("quadro livre");
        assert!(a % FRAME_SIZE as u64 == 0, "quadro nao alinhado em pagina");
        assert!(
            frame_index(a) >= first_allowed_frame(),
            "entregou pagina do kernel/boot"
        );
        assert_eq!(free_frames() + 1, before, "alloc nao marcou o bit");
        free_frame(a);
        assert_eq!(free_frames(), before, "free nao devolveu a pagina");

        // contiguos: 4 paginas em sequencia, todas marcadas
        let c = alloc_contiguous(4).expect("4 quadros contiguos");
        assert!(c % FRAME_SIZE as u64 == 0, "inicio nao alinhado");
        assert_eq!(free_frames() + 4, before, "run contiguo nao marcou 4 bits");
        for i in 0..4u64 {
            free_frame(c + i * FRAME_SIZE as u64);
        }
        assert_eq!(free_frames(), before, "run contiguo nao foi liberado");
    }
}