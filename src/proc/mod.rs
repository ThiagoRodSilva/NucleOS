//! Processos e tarefas: escalonador, troca de contexto, syscalls, ELF.

pub mod elf;
pub mod sched;
pub mod switch;
pub mod syscall;
pub mod task;