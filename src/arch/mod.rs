//! Suporte de arquitetura x86_64: portas, GDT/TSS, syscall e sessões críticas.

pub mod gdt;
pub mod ports;
pub mod syscall;

use core::arch::asm;

/// Desliga interrupções e devolve o RFLAGS anterior (bit 9 = IF).
pub fn irq_save() -> u64 {
    let flags: u64;
    unsafe {
        // sintaxe Intel (padrao do asm! inline do Rust): pushfq/pop r64
        asm!("pushfq; pop {}", out(reg) flags, options(nostack, preserves_flags));
        asm!("cli", options(nostack, preserves_flags));
    }
    flags
}

/// Restaura IF conforme o valor devolvido por `irq_save`.
pub fn irq_restore(flags: u64) {
    if flags & 0x200 != 0 {
        unsafe {
            asm!("sti", options(nostack, preserves_flags));
        }
    }
}

/// Executa `f` com interrupções desligadas e devolve o estado de IF que havia
/// antes. Necessário porque a preempção acontece dentro da IRQ do timer: um
/// lock de spin não pode ser atravessado por uma troca de tarefa, senão a
/// próxima tarefa gira para sempre.
pub fn without_interrupts<T>(f: impl FnOnce() -> T) -> T {
    let flags = irq_save();
    let value = f();
    irq_restore(flags);
    value
}