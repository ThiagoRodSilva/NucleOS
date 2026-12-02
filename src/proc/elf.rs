//! Carregador de ELF64 estatico: so PT_LOAD, endereço fixo no cabeçalho.

use crate::mm::paging::{self, AddressSpace, PRESENT, USER, WRITABLE};

const PT_LOAD: u32 = 1;
const ET_EXEC: u16 = 2;
const EM_X86_64: u16 = 62;

fn u16_at(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}
fn u32_at(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}
fn u64_at(bytes: &[u8], off: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&bytes[off..off + 8]);
    u64::from_le_bytes(b)
}

/// Programa carregado: ponto de entrada.
pub struct Program {
    pub entry: u64,
}

/// Segmento PT_LOAD com endereço já alinhado em pagina.
#[derive(Clone, Copy)]
struct Segment {
    vaddr: u64,
    filesz: u64,
    memsz: u64,
    file_off: u64,
}

/// Carrega o ELF no espaço de endereços do processo e devolve o ponto de
/// entrada. `bytes` precisa ser uma imagem ELF64 completa.
pub fn load(bytes: &[u8], space: &AddressSpace) -> Option<Program> {
    if bytes.len() < 64 || bytes[0..4] != [0x7f, b'E', b'L', b'F'] {
        return None;
    }
    if bytes[4] != 2 || bytes[5] != 1 || u16_at(bytes, 18) != EM_X86_64 {
        return None; // pouco endian
    }
    if u16_at(bytes, 16) != ET_EXEC {
        return None;
    }

    let entry = u64_at(bytes, 24);
    let phoff = u64_at(bytes, 32) as usize;
    let phentsize = u16_at(bytes, 54) as usize;
    let phnum = u16_at(bytes, 56) as usize;
    if phoff == 0 || phentsize < 56 {
        return None;
    }

    // 1. coleta os segmentos e os mapeia (escreve nas tabelas, CR3 irrelevante)
    let mut segs = [Segment { vaddr: 0, filesz: 0, memsz: 0, file_off: 0 }; 32];
    let mut n = 0usize;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if ph + 56 > bytes.len() {
            return None;
        }
        if u32_at(bytes, ph) != PT_LOAD {
            continue;
        }
        let s = Segment {
            file_off: u64_at(bytes, ph + 8),
            vaddr: u64_at(bytes, ph + 16),
            filesz: u64_at(bytes, ph + 32),
            memsz: u64_at(bytes, ph + 40),
        };
        if n < segs.len() {
            segs[n] = s;
            n += 1;
        }
    }

    // 2. mapeia tudo com paginas de usuario
    for s in &segs[..n] {
        let start = s.vaddr & !0xFFF;
        let end = (s.vaddr + s.memsz + 0xFFF) & !0xFFF;
        let mut page = start;
        while page < end {
            let phys = pmm::alloc_frame()?;
            // zero: o restante do segmento alem do arquivo precisa ser zero
            unsafe { core::ptr::write_bytes(phys as *mut u8, 0, 4096) };
            space.map(page, phys, PRESENT | WRITABLE | USER)?;
            page += 4096;
        }
    }

    // 3. copia os dados com o CR3 do processo ativo (os endereços de usuario só
    //    existem nas tabelas dele)
    let old = paging::cr3();
    let flags = crate::arch::irq_save();
    paging::set_cr3(space.phys());
    for s in &segs[..n] {
        let src = &bytes[s.file_off as usize..(s.file_off + s.filesz) as usize];
        unsafe {
            core::ptr::copy_nonoverlapping(src.as_ptr(), s.vaddr as *mut u8, s.filesz as usize);
        }
    }
    paging::set_cr3(old);
    crate::arch::irq_restore(flags);

    Some(Program { entry })
}

/// Mapeia a pilha de usuario (topo em `top`, `pages` paginas abaixo).
pub fn map_user_stack(space: &AddressSpace, top: u64, pages: usize) -> Option<()> {
    let start = top - (pages as u64) * 4096;
    let mut page = start;
    while page < top {
        let phys = pmm::alloc_frame()?;
        unsafe { core::ptr::write_bytes(phys as *mut u8, 0, 4096) };
        space.map(page, phys, PRESENT | WRITABLE | USER)?;
        page += 4096;
    }
    Some(())
}

use crate::mm::pmm;