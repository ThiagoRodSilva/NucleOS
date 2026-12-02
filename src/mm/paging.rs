//! Paginação 4 KiB no x86-64: cada processo tem seu PML4. O kernel continua
//! identity-mapped nos primeiros 1 GiB (herança do boot) e esse mapeamento eh
//! copiado para todo endereço de processo novo.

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
/// kernel rodam neste mapa — sem ele o CR3 ficaria apontando para as tabelas do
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

    /// Novo espaço: PML4 zerado + copia do mapa do kernel.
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