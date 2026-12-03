//! Chamadas de sistema (int 0x80, porta com DPL 3).
//!
//! Registros na entrada: rax = numero, rdi/rsi/rdx = argumentos.
//! Ponteiros vindos do usuario só existem no espaço de endereços do processo,
//! portanto a cópia troca o CR3 temporariamente (1 CPU: interrupções desligadas).

use crate::arch::{irq_restore, irq_save};
use crate::interrupts::TrapFrame;
use crate::mm::paging;
use crate::proc::sched::{self, exit_current};

pub const SYS_EXIT: u64 = 0;
pub const SYS_WRITE: u64 = 1;
pub const SYS_SLEEP: u64 = 2;
pub const SYS_OPEN: u64 = 3;
pub const SYS_READ: u64 = 4;
pub const SYS_CLOSE: u64 = 5;

/// O ponteiro do usuario aponta para memoria que existe e eh dele?
/// Sem esta checagem um programa ring 3 passaria um endereco do kernel: as
/// tabelas do processo copiam o mapa identity do kernel, entao o kernel
/// copiaria/sob escreveria a propria memoria. Um endereco sem mapa, alem
/// disso, provoca page fault DENTRO do handler — a maquina inteira trava.
fn user_ptr_ok(ptr: u64, len: usize) -> bool {
    if len == 0 {
        return true;
    }
    let end = match ptr.checked_add(len as u64) {
        Some(e) => e,
        None => return false,
    };
    if ptr < paging::USER_BASE || end > crate::proc::task::USER_STACK_TOP {
        return false;
    }
    let task = current_task();
    if !task.space.is_ready() {
        return false;
    }
    let mut page = ptr & !0xFFF;
    while page < end {
        match task.space.pte(page) {
            Some(e) if e & (paging::PRESENT | paging::USER) == paging::PRESENT | paging::USER => {}
            _ => return false,
        }
        page += 4096;
    }
    true
}

/// Copia `len` bytes do espaço de usuario para um buffer do kernel.
unsafe fn copy_from_user(ptr: u64, len: usize) -> Option<alloc::vec::Vec<u8>> {
    if !user_ptr_ok(ptr, len) {
        return None;
    }
    let mut buf = alloc::vec![0u8; len];
    let task = current_task();
    let old = paging::cr3();
    let flags = irq_save();
    if task.space.is_ready() {
        paging::set_cr3(task.space.phys());
    }
    unsafe {
        core::ptr::copy_nonoverlapping(ptr as *const u8, buf.as_mut_ptr(), len);
    }
    paging::set_cr3(old);
    irq_restore(flags);
    Some(buf)
}

/// Copia `buf` para o espaço de usuario (inverso de copy_from_user).
unsafe fn copy_to_user(ptr: u64, buf: &[u8]) -> bool {
    if !user_ptr_ok(ptr, buf.len()) {
        return false;
    }
    let task = current_task();
    let old = paging::cr3();
    let flags = irq_save();
    if task.space.is_ready() {
        paging::set_cr3(task.space.phys());
    }
    unsafe {
        core::ptr::copy_nonoverlapping(buf.as_ptr(), ptr as *mut u8, buf.len());
    }
    paging::set_cr3(old);
    irq_restore(flags);
    true
}

/// String terminada em NUL no espaco de usuario (caminho de arquivo).
unsafe fn path_from_user(ptr: u64) -> Option<alloc::string::String> {
    // o caminho pode terminar antes dos 64 bytes, mas a copia precisa que a
    // pagina inteira exista: sem isso um caminho no fim da pilha estouraria
    if !user_ptr_ok(ptr, 64) {
        return None;
    }
    let raw = unsafe { copy_from_user(ptr, 64) }?;
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    alloc::string::String::from_utf8(raw[..end].to_vec()).ok()
}

fn current_task() -> crate::proc::task::Task {
    let t = sched::tasks();
    t.tasks[t.current]
}

fn sys_write(fd: u64, ptr: u64, len: u64) -> u64 {
    if len > 4096 {
        return !0;
    }
    let buf = match unsafe { copy_from_user(ptr, len as usize) } {
        Some(b) => b,
        None => return !0,
    };
    match fd {
        1 | 2 => {
            // console: tela (e serial, que nao trava)
            for &b in &buf {
                match b {
                    b'\n' => {
                        crate::vga_buffer::print(b'\n');
                        crate::serial::_print_raw_byte(b);
                    }
                    0x20..=0x7e => {
                        crate::vga_buffer::print(b);
                        crate::serial::_print_raw_byte(b);
                    }
                    _ => {}
                }
            }
            len
        }
        // VFS somente leitura: escrever em descritor de arquivo nao existe
        _ => !0,
    }
}

/// open(caminho) -> descritor (ou -1)
unsafe fn sys_open(path: u64) -> u64 {
    let path = match unsafe { path_from_user(path) } {
        Some(p) => p,
        None => return !0,
    };
    match crate::fs::vfs::open(&path) {
        Some(fd) => fd as u64,
        None => !0,
    }
}

/// read(descritor, buffer, len) -> bytes lidos (ou -1)
unsafe fn sys_read(fd: u64, ptr: u64, len: u64) -> u64 {
    if len > 4096 {
        return !0;
    }
    let mut buf = alloc::vec![0u8; len as usize];
    match crate::fs::vfs::read(fd as u32, &mut buf) {
        Some(n) if n > 0 => {
            if unsafe { copy_to_user(ptr, &buf[..n]) } {
                n as u64
            } else {
                !0
            }
        }
        Some(_) => 0,
        None => !0,
    }
}

pub fn dispatch(frame: &mut TrapFrame) {
    // SAFETY do sysret: um RSP de usuario fora da area de usuario faria o page
    // fault sair com CS de kernel e travar a maquina em vez de matar o
    // processo. Antes de devolver a CPU, confere que ela pode voltar. No
    // `int 0x80` o campo tambem existe (a CPU empurra o RSP do usuario), entao
    // a checagem vale para os dois caminhos.
    if frame.rsp < paging::USER_BASE {
        exit_current();
    }

    let number = frame.rax;
    let (a, b, c) = (frame.rdi, frame.rsi, frame.rdx);
    let result = match number {
        SYS_EXIT => {
            let code = a as i32;
            serial_println!("K6 tarefa {} saiu com codigo {code}", current_task().pid);
            exit_current();
        }
        SYS_WRITE => sys_write(a, b, c),
        SYS_SLEEP => {
            sched::sleep_ms(a);
            0
        }
        SYS_OPEN => unsafe { sys_open(a) },
        SYS_READ => unsafe { sys_read(a, b, c) },
        SYS_CLOSE => {
            crate::fs::vfs::close(a as u32);
            0
        }
        other => {
            serial_println!("K6 syscall desconhecida: {other}");
            !0u64
        }
    };
    frame.rax = result;
}