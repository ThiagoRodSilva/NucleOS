//! Chamadas de sistema (int 0x80, porta com DPL 3).
//!
//! Registros na entrada: rax = numero, rdi/rsi/rdx = argumentos.
//! Ponteiros vindos do usuario só existem no espaço de endereços do processo,
//! então a cópia troca o CR3 temporariamente (1 CPU: interrupções desligadas).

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

/// Copia `len` bytes do espaço de usuario para um buffer do kernel.
unsafe fn copy_from_user(ptr: u64, len: usize) -> Option<alloc::vec::Vec<u8>> {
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
        // descritor de arquivo: grava no VFS
        _ => match crate::fs::vfs::write(fd as u32, &buf) {
            Some(n) => n as u64,
            None => !0,
        },
    }
}

/// open(caminho, flags) -> descritor (ou -1)
unsafe fn sys_open(path: u64, flags: u64) -> u64 {
    let path = match unsafe { path_from_user(path) } {
        Some(p) => p,
        None => return !0,
    };
    match crate::fs::vfs::open(&path, flags) {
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
        SYS_OPEN => unsafe { sys_open(a, b) },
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