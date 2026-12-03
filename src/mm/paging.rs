//! PaginaÃ§Ã£o 4 KiB no x86-64: cada processo tem seu PML4. O kernel continua
//! identity-mapped nos primeiros 1 GiB (heranÃ§a do boot) e esse mapeamento eh
//! copiado para todo endereÃ§o de processo novo.

use crate::mm::pmm;
use core::arch::asm;

pub const PAGE_SIZE: u64 = 4096;

pub const PRESENT: u64 = 1 << 0;
pub const WRITABLE: u64 = 1 << 1;
pub const USER: u64 = 1 << 2;

/// regiao canonica baixa dos processos: 16 TiB, longe do kernel
pub const USER_BASE: u64 = 0x0000_1000_0000_0000;
const USER_PML4_FIRST: usize = (USER_BASE >> 39) as usize & 0x1FF;
const USER_PML4_LAST: usize = 0x1FF; // 0x7FFF_FFFF_FFFF >> 39

// PML4 montado pelo setor de boot (identity map de 1 GiB).
unsafe extern "C" {
    static pml4: core::ffi::c_void;
}

fn kernel_pml4_phys() -> u64 {
    core::ptr::addr_of!(pml4) as u64
}

pub fn cr3() -> u64 {
    let value: u64;
    unsafe {
        asm!("mov {}, cr3", out(reg) value, options(nostack, preserves_flags));
    }
    value
}

/// CR3 do kernel: o PML4 identity-mapped que o setor de boot montou. Tarefas de
/// kernel rodam neste mapa â€” sem ele o CR3 ficaria apontando para as tabelas do
/// ultimo processo de usuario (que saem da memoria quando ele morre).
pub fn kernel_cr3() -> u64 {
    kernel_pml4_phys()
}

pub fn set_cr3(addr: u64) {
    unsafe {
        asm!("mov cr3, {}", in(reg) addr, options(nostack, preserves_flags));
    }
}



/// Conjunto de tabelas de pagina de um processo.
#[derive(Clone, Copy)]
pub struct AddressSpace {
    pml4: u64,
}

impl AddressSpace {
    pub const fn empty() -> Self {
        AddressSpace { pml4: 0 }
    }

    pub fn is_ready(&self) -> bool {
        self.pml4 != 0
    }

    pub fn phys(&self) -> u64 {
        self.pml4
    }

    /// Novo espaÃ§o: PML4 zerado + copia do mapa do kernel.
    pub fn new() -> Option<Self> {
        let frame = pmm::alloc_frame()?;
        unsafe {
            core::ptr::write_bytes(frame as *mut u8, 0, pmm::FRAME_SIZE);
        }
        // herda o mapeamento do kernel (identity 1 GiB)
        unsafe {
            let src = kernel_pml4_phys() as *const u8;
            let dst = frame as *mut u8;
            core::ptr::copy_nonoverlapping(src, dst, pmm::FRAME_SIZE);
        }
        Some(AddressSpace { pml4: frame })
    }

    /// Entrada da tabela de paginas do ultimo nivel (com flags), ou None se o
    /// virtual nao estiver mapeado. Le por endereco fisico: nao depende do CR3.
    pub fn pte(&self, virt: u64) -> Option<u64> {
        // tres niveis de tabela + a folha: pml4 -> pdpt -> pd -> pt
        let e1 = read_entry(self.pml4, (virt >> 39) as usize & 0x1FF)?;
        let e2 = read_entry(e1, (virt >> 30) as usize & 0x1FF)?;
        let pt = read_entry(e2, (virt >> 21) as usize & 0x1FF)?;
        Some(*table_entry_mut(pt, (virt >> 12) as usize & 0x1FF))
    }

    pub fn map(&self, virt: u64, phys: u64, flags: u64) -> Option<()> {
        assert!(virt % PAGE_SIZE == 0, "virtual nao alinhado");
        assert!(phys % PAGE_SIZE == 0, "fisico nao alinhado");
        let pml4_idx = ((virt >> 39) & 0x1FF) as usize;
        let pdpt_idx = ((virt >> 30) & 0x1FF) as usize;
        let pd_idx = ((virt >> 21) & 0x1FF) as usize;
        let pt_idx = ((virt >> 12) & 0x1FF) as usize;

        let table_flags = PRESENT | WRITABLE | (flags & USER);
        let pdpt = ensure_table(self.pml4, pml4_idx, table_flags)?;
        let pd = ensure_table(pdpt, pdpt_idx, table_flags)?;
        let pt = ensure_table(pd, pd_idx, table_flags)?;

        let entry = table_entry_mut(pt, pt_idx);
        *entry = phys | flags | PRESENT;
        Some(())
    }

    

    /// Libera tudo que eh do usuario (paginas, tabelas intermediarias e o PML4).
    /// O mapa do kernel, copiado para dentro deste PML4, fica de fora.
    pub fn destroy(&self) {
        for idx in USER_PML4_FIRST..=USER_PML4_LAST {
            let entry = table_entry_mut(self.pml4, idx);
            if *entry & PRESENT == 0 {
                continue;
            }
            let pdpt_phys = *entry & 0x000F_FFFF_FFFF_F000;
            *entry = 0;
            free_table_recursive(pdpt_phys, 3);
        }
        pmm::free_frame(self.pml4);
    }
}



fn table_entry_mut(table_phys: u64, index: usize) -> &'static mut u64 {
    unsafe { &mut *((table_phys + (index * 8) as u64) as *mut u64) }
}

/// Endereco fisico da tabela do nivel seguinte (None se ausente).
fn read_entry(table_phys: u64, index: usize) -> Option<u64> {
    let entry = table_entry_mut(table_phys, index);
    if *entry & PRESENT == 0 {
        return None;
    }
    Some(*entry & 0x000F_FFFF_FFFF_F000)
}

/// Cria (ou devolve) a tabela do nivel seguinte com as flags pedidas.
fn ensure_table(parent_phys: u64, index: usize, flags: u64) -> Option<u64> {
    let entry = table_entry_mut(parent_phys, index);
    if *entry & PRESENT == 0 {
        let frame = pmm::alloc_frame()?;
        unsafe {
            core::ptr::write_bytes(frame as *mut u8, 0, pmm::FRAME_SIZE);
        }
        *entry = frame | flags;
    }
    Some(*entry & 0x000F_FFFF_FFFF_F000)
}

/// Libera a arvore: nivel 3 = pdpt, 2 = pd, 1 = pt (libera folhas).
fn free_table_recursive(table_phys: u64, level: u64) {
    for index in 0..512usize {
        let entry = table_entry_mut(table_phys, index);
        if *entry & PRESENT == 0 {
            continue;
        }
        let child = *entry & 0x000F_FFFF_FFFF_F000;
        let huge = *entry & (1 << 7) != 0;
        *entry = 0;
        if level > 1 {
            free_table_recursive(child, level - 1);
        } else if !huge {
            // folha: a pagina mapeada
            pmm::free_frame(child);
        }
    }
    pmm::free_frame(table_phys);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn roundtrip() {
        assert!(!AddressSpace::empty().is_ready());

        let space = AddressSpace::new().expect("address space");
        assert!(space.is_ready());
        assert!(
            space.phys() % pmm::FRAME_SIZE as u64 == 0,
            "PML4 nao alinhado em pagina"
        );

        let phys = crate::mm::pmm::alloc_frame().expect("quadro para a pagina");
        let virt = USER_BASE + 0x0010_0000; // pagina dentro da area de usuario

        // sem mapa nao existe entrada
        assert!(space.pte(virt).is_none(), "pagina nao mapeada apareceu");

        space
            .map(virt, phys, PRESENT | WRITABLE | USER)
            .expect("map");

        let pte = space.pte(virt).expect("pagina mapeada nao encontrada");
        assert_eq!(
            pte & 0x000F_FFFF_FFFF_F000,
            phys & 0x000F_FFFF_FFFF_F000,
            "pte aponta para outro fisico"
        );
        assert!(pte & PRESENT != 0, "pte sem presente");
        assert!(pte & WRITABLE != 0, "pte sem escrita");
        assert!(pte & USER != 0, "flag de usuario nao chegou na folha");

        // o mapa do kernel (identity) foi herdado pelo espaco novo
        assert!(space.pte(0x1000).is_some(), "mapa do kernel nao foi copiado");

        space.destroy(); // libera tabelas intermediarias e a pagina
    }
}