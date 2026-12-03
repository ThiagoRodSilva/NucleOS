//! Carregador de ELF64 estatico: so PT_LOAD, endereÃ§o fixo no cabeÃ§alho.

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

/// Segmento PT_LOAD com endereÃ§o jÃ¡ alinhado em pagina.
#[derive(Clone, Copy)]
pub(crate) struct Segment {
    vaddr: u64,
    filesz: u64,
    memsz: u64,
    file_off: u64,
}

/// Cabecalho validado + segmentos PT_LOAD coletados (nada de memoria ainda).
pub(crate) struct Header {
    pub(crate) entry: u64,
    pub(crate) segs: [Segment; MAX_SEGS],
    pub(crate) n: usize,
}

const MAX_SEGS: usize = 32;

/// Valida o ELF64 e coleta os segmentos PT_LOAD. Pura: da para testar sem
/// mapa de paginas.
pub(crate) fn parse_header(bytes: &[u8]) -> Option<Header> {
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

    // segmentos DENTRO da area de usuario: um p_vaddr de kernel faria a copia
    // sobrescrever a memoria do kernel
    let mut segs = [Segment { vaddr: 0, filesz: 0, memsz: 0, file_off: 0 }; MAX_SEGS];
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
        // limites: dentro da area de usuario e o arquivo precisa conter os dados
        if s.vaddr < paging::USER_BASE
            || s.memsz < s.filesz
            || s.file_off + s.filesz > bytes.len() as u64
            || s.vaddr.checked_add(s.memsz).map_or(true, |e| e > crate::proc::task::USER_STACK_TOP)
        {
            return None;
        }
        if n < segs.len() {
            segs[n] = s;
            n += 1;
        }
    }
    Some(Header { entry, segs, n })
}

/// Carrega o ELF no espaÃ§o de endereÃ§os do processo e devolve o ponto de
/// entrada. `bytes` precisa ser uma imagem ELF64 completa.
pub fn load(bytes: &[u8], space: &AddressSpace) -> Option<Program> {
    let h = parse_header(bytes)?;

    // 2. mapeia tudo com paginas de usuario
    for s in &h.segs[..h.n] {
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

    // 3. copia os dados com o CR3 do processo ativo (os endereÃ§os de usuario sÃ³
    //    existem nas tabelas dele)
    let old = paging::cr3();
    let flags = crate::arch::irq_save();
    paging::set_cr3(space.phys());
    for s in &h.segs[..h.n] {
        let src = &bytes[s.file_off as usize..(s.file_off + s.filesz) as usize];
        unsafe {
            core::ptr::copy_nonoverlapping(src.as_ptr(), s.vaddr as *mut u8, s.filesz as usize);
        }
    }
    paging::set_cr3(old);
    crate::arch::irq_restore(flags);

    Some(Program { entry: h.entry })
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alloc::vec::Vec;
    use crate::mm::paging::USER_BASE;
    use crate::proc::task::USER_STACK_TOP;

    /// Monta um ELF64 ET_EXEC com os segmentos (file_off, vaddr, filesz, memsz)
    /// informados; o buffer ja embute os dados nos offsets pedidos.
    fn elf(
        entry: u64,
        segs: &[(u64, u64, u64, u64)],
        etype: u16,
        machine: u16,
    ) -> Vec<u8> {
        let mut size = 64 + segs.len() * 56;
        for (off, _, filesz, _) in segs {
            size = core::cmp::max(size, (off + filesz) as usize);
        }
        let mut b = alloc::vec![0u8; size];
        b[0..4].copy_from_slice(&[0x7f, b'E', b'L', b'F']);
        b[4] = 2; // ELFCLASS64
        b[5] = 1; // ELFDATA2LSB
        b[6] = 1; // EV_CURRENT
        b[16..18].copy_from_slice(&etype.to_le_bytes());
        b[18..20].copy_from_slice(&machine.to_le_bytes());
        b[20..24].copy_from_slice(&1u32.to_le_bytes()); // e_version
        b[24..32].copy_from_slice(&entry.to_le_bytes());
        b[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        b[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        b[56..58].copy_from_slice(&(segs.len() as u16).to_le_bytes()); // e_phnum
        for (i, (off, vaddr, filesz, memsz)) in segs.iter().enumerate() {
            let ph = 64 + i * 56;
            b[ph..ph + 4].copy_from_slice(&PT_LOAD.to_le_bytes()); // p_type
            b[ph + 8..ph + 16].copy_from_slice(&off.to_le_bytes()); // p_offset
            b[ph + 16..ph + 24].copy_from_slice(&vaddr.to_le_bytes()); // p_vaddr
            b[ph + 32..ph + 40].copy_from_slice(&filesz.to_le_bytes()); // p_filesz
            b[ph + 40..ph + 48].copy_from_slice(&memsz.to_le_bytes()); // p_memsz
        }
        b
    }

    const VALID: u64 = USER_BASE + 0x0010_0000; // outra pagina da area de usuario

    pub(crate) fn header_checks() {
        // ---- ELF valido de 1 segmento ----
        let entry = USER_BASE + 0x2000;
        let bytes = elf(entry, &[(128, USER_BASE, 4, 4)], ET_EXEC, EM_X86_64);
        let h = super::parse_header(&bytes).expect("ELF valido rejeitado");
        assert_eq!(h.entry, entry);
        assert_eq!(h.n, 1);
        assert_eq!(h.segs[0].vaddr, USER_BASE);
        assert_eq!(h.segs[0].filesz, 4);
        assert_eq!(h.segs[0].memsz, 4);
        assert_eq!(h.segs[0].file_off, 128);

        // ---- sem segmentos: cabeÃ§alho valido, nada a carregar ----
        let h = super::parse_header(&elf(entry, &[], ET_EXEC, EM_X86_64)).expect("ELF sem phnum");
        assert_eq!(h.n, 0);

        // ---- dois PT_LOAD: entradas nao-PT_LOAD seriam ignoradas no laco ----
        let two = elf(entry, &[(128, USER_BASE, 4, 4), (200, VALID, 8, 8)], ET_EXEC, EM_X86_64);
        let h = super::parse_header(&two).expect("dois segmentos");
        assert_eq!(h.n, 2);
        assert_eq!(h.segs[1].vaddr, VALID);

        // ---- rejeicoes ----
        let mut b = elf(entry, &[(128, USER_BASE, 4, 4)], ET_EXEC, EM_X86_64);
        b[0] = 0x00; // magic
        assert!(super::parse_header(&b).is_none(), "magic ruim aceito");

        let mut b = elf(entry, &[(128, USER_BASE, 4, 4)], ET_EXEC, EM_X86_64);
        b[4] = 1; // ELFCLASS32
        assert!(super::parse_header(&b).is_none(), "32-bit aceito");

        let mut b = elf(entry, &[(128, USER_BASE, 4, 4)], ET_EXEC, EM_X86_64);
        b[5] = 2; // big endian
        assert!(super::parse_header(&b).is_none(), "big endian aceito");

        assert!(super::parse_header(&elf(entry, &[], 3, EM_X86_64)).is_none(), "ET_DYN aceito");
        assert!(super::parse_header(&elf(entry, &[], ET_EXEC, 40)).is_none(), "EM_386 aceito");

        let mut b = elf(entry, &[(128, USER_BASE, 4, 4)], ET_EXEC, EM_X86_64);
        b[32..40].copy_from_slice(&0u64.to_le_bytes()); // e_phoff = 0
        assert!(super::parse_header(&b).is_none(), "phoff 0 aceito");

        let mut b = elf(entry, &[(128, USER_BASE, 4, 4)], ET_EXEC, EM_X86_64);
        b[54..56].copy_from_slice(&32u16.to_le_bytes()); // phentsize < 56
        assert!(super::parse_header(&b).is_none(), "phentsize 32 aceito");

        let mut b = elf(entry, &[(128, USER_BASE, 4, 4)], ET_EXEC, EM_X86_64);
        b[32..40].copy_from_slice(&1000u64.to_le_bytes()); // phoff alem do arquivo
        assert!(super::parse_header(&b).is_none(), "phoff fora do arquivo aceito");

        // segmento na area do kernel: a copia sobrescreveria o kernel
        assert!(
            parse_header(&elf(entry, &[(128, 0x1000, 4, 4)], ET_EXEC, EM_X86_64)).is_none(),
            "p_vaddr de kernel aceito"
        );

        // memsz < filesz
        assert!(
            parse_header(&elf(entry, &[(128, USER_BASE, 8, 4)], ET_EXEC, EM_X86_64)).is_none(),
            "memsz < filesz aceito"
        );

        // dados prometidos alem do arquivo
        let mut b = elf(entry, &[(128, USER_BASE, 4, 4)], ET_EXEC, EM_X86_64);
        b.truncate(64 + 56 + 1);
        assert!(super::parse_header(&b).is_none(), "dados fora do arquivo aceitos");

        // vaddr + memsz estoura u64
        assert!(
            parse_header(&elf(
                entry,
                &[(128, u64::MAX - 100, 0, 200)],
                ET_EXEC,
                EM_X86_64
            ))
            .is_none(),
            "overflow de endereco aceito"
        );

        // segmento invadindo a area da pilha do usuario
        assert!(
            parse_header(&elf(
                entry,
                &[(128, USER_STACK_TOP + 4096, 0, 8)],
                ET_EXEC,
                EM_X86_64
            ))
            .is_none(),
            "segmento acima da pilha aceito"
        );
    }
}
