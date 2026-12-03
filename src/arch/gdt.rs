//! GDT completa (com seletores de usuario) + TSS para pilha de kernel em ring 0.
//!
//! Seletores (fixos pelo hardware na troca de privilegio):
//!   0x08 codigo kernel | 0x10 dados kernel | 0x18 TSS | 0x28 dados usuario |
//!   0x30 codigo usuario

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{compiler_fence, Ordering};

pub const TSS_SEL: u16 = 0x18;

/// TSS no layout do hardware (AMD64): RSP0 fica no offset **4**, logo depois de
/// um u32 reservado — eh onde a CPU le a pilha para entrar em interrupcao vinda
/// de ring 3. Colocar RSP0 no offset 0 (alinhamento natural do Rust) faz a CPU
/// ler zero e empurrar o quadro em -8 (#SS/#PF).
/// Acesso por bytes porque o campo nao tem alinhamento natural em Rust.
#[repr(C, align(16))]
pub struct Tss {
    bytes: [u8; TSS_LIMIT],
}

/// `pub` + `#[unsafe(no_mangle)]`: o entry de `syscall` (arch::syscall) le o
/// RSP0 direto deste simbolo por endereco RIP-relative.
#[unsafe(no_mangle)]
pub static TSS: SyncCell<Tss> = SyncCell::new(Tss::new());

impl Tss {
    pub const fn new() -> Self {
        let mut tss = Tss {
            bytes: [0; TSS_LIMIT],
        };
        // iomap_base = tamanho do TSS: sem mapa de I/O de usuario
        tss.bytes[96] = (TSS_LIMIT & 0xFF) as u8;
        tss.bytes[97] = (TSS_LIMIT >> 8) as u8;
        tss
    }

    /// RSP0 (offset 4): pilha de ring 0 para interrupcoes vindas de ring 3.
    pub fn set_rsp0(&mut self, addr: u64) {
        unsafe {
            core::ptr::write_unaligned(self.bytes.as_mut_ptr().add(4) as *mut u64, addr);
        }
    }

    
}

/// 104 bytes = tamanho canônico do TSS no x86-64; iomap_base == tamanho = sem
/// mapa de I/O de usuário.
pub const TSS_LIMIT: usize = 104;

/// Celula estatica mutavel: sem lock porque o RSP0 so eh escrito pelo
/// escalonador, na mesma CPU, sem interrupcao aninhada.
#[repr(transparent)]
pub struct SyncCell<T>(UnsafeCell<T>);
unsafe impl<T> Sync for SyncCell<T> {}

impl<T> SyncCell<T> {
    const fn new(value: T) -> Self {
        SyncCell(UnsafeCell::new(value))
    }

    #[allow(clippy::mut_from_ref)]
    fn get(&self) -> &mut T {
        unsafe { &mut *self.0.get() }
    }
}

static GDT: SyncCell<[u64; 8]> = SyncCell::new([0; 8]);

#[repr(C, packed)]
struct GdtPtr {
    limit: u16,
    base: u64,
}

static GDT_PTR: SyncCell<GdtPtr> = SyncCell::new(GdtPtr {
    limit: (8 * 8 - 1) as u16,
    base: 0,
});

/// Entrada descritora do x86-64: limite[15:0], base[23:0], byte de acesso,
/// limite[19:16]+flags, base[31:24]. O byte de acesso fica nos bits 40-47 —
/// no lugar errado ele zera o bit de "presente" e a CPU recusa o seletor.
fn descriptor(base: u64, limit: u64, access: u64, flags: u64) -> u64 {
    (limit & 0xFFFF)
        | ((base & 0x00FF_FFFF) << 16)
        | (access << 40)
        | (((limit >> 16) & 0xF) << 48)
        | (flags << 52)
}

/// Descritor de sistema (TSS) 64-bit ocupa 2 slots: base de 64 bits.
fn tss_descriptor(tss_ptr: u64) -> [u64; 2] {
    let limit = (TSS_LIMIT - 1) as u64;
    let low = (limit & 0xFFFF)
        | ((tss_ptr & 0x00FF_FFFF) << 16)
        | (0x89u64 << 40) // presente, DPL 0, tipo 1001 (TSS disponivel 64-bit)
        | (((limit >> 16) & 0xF) << 48);
    let high = (tss_ptr >> 32) & 0xFFFF_FFFF;
    [low, high]
}

/// Monta as 8 entradas em runtime: os endereços só existem depois do link.
fn descriptor_array(tss_ptr: u64) -> [u64; 8] {
    let tss = tss_descriptor(tss_ptr);
    [
        descriptor(0, 0, 0, 0),             // 0x00 nulo
        descriptor(0, 0xFFFFF, 0x9A, 0xA),  // 0x08 codigo kernel (L=1, G=1)
        descriptor(0, 0xFFFFF, 0x92, 0xC),  // 0x10 dados kernel
        tss[0],                             // 0x18 TSS (metade baixa)
        tss[1],                             // 0x20 TSS (metade alta)
        descriptor(0, 0xFFFFF, 0xF2, 0xC),  // 0x28 dados usuario (DPL 3)
        descriptor(0, 0xFFFFF, 0xFA, 0xA),  // 0x30 codigo usuario (DPL 3, L=1)
        0,                                  // folga para 16 bytes alinhados
    ]
}

unsafe fn lgdt(ptr: *const u8) {
    unsafe {
        asm!("lgdt [{}]", in(reg) ptr, options(nostack));
    }
}

/// Carrega o registrador de tarefa com o seletor do TSS. Sem isso o descritor
/// existe na GDT mas nenhum endereço de pilha de ring 0 fica disponível, e uma
/// interrupção vinda de ring 3 falha com #SS.
unsafe fn ltr(selector: u16) {
    unsafe {
        asm!("ltr ax", in("ax") selector, options(nostack, preserves_flags));
    }
}

/// Carrega a GDT definitiva (a que o boot montou em modo real so tem 3
/// entradas e nao serve para ring 3). Os seletores 0x08/0x10 ja usados pelo
/// kernel continuam validos, entao nao ha recarregamento de segmento.
pub fn init() {
    let tss_ptr = &TSS as *const SyncCell<Tss> as u64;
    let gdt_ptr = &GDT as *const SyncCell<[u64; 8]> as u64;
    *GDT.get() = descriptor_array(tss_ptr);
    *GDT_PTR.get() = GdtPtr {
        limit: (7 * 8 - 1) as u16,
        base: gdt_ptr,
    };
    unsafe {
        lgdt(&GDT_PTR as *const SyncCell<GdtPtr> as *const u8);
        ltr(TSS_SEL);
        // impede o lgdt/ltr de deslizar para depois das escritas nas tabelas
        compiler_fence(Ordering::SeqCst);
    }
    serial_println!("A1 gdt ok (0x08/0x10/0x18/0x28/0x30, TR carregado)");
}

/// Define a pilha em que a CPU entra quando uma interrupcao vem de ring 3.
pub fn set_kernel_stack(addr: u64) {
    TSS.get().set_rsp0(addr);
}