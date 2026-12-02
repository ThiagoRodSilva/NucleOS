#![no_std] // kernel nao linka a std
#![no_main] // entry point e o setor de boot (ver boot.rs)

extern crate alloc;

#[macro_use]
mod serial;
mod arch;
#[macro_use]
mod vga_buffer;
mod boot;
mod disk;
mod drv;
mod fs;
mod image;
mod interrupts;
mod memory;
mod mm;
mod proc;
mod shell;
#[cfg(test)]
mod tests;

#[unsafe(no_mangle)]
pub extern "C" fn kernel_main() -> ! {
    serial_println!("K0 kernel_main");
    // feature `test`: em vez do boot normal, roda a suite no QEMU e sai pelo
    // isa-debug-exit (tools/test.ps1 le o codigo de saida)
    #[cfg(test)]
    #[allow(unreachable_code)]
    return tests::run();
    println!("kernel em long mode 64-bit");

    arch::gdt::init();
    serial_println!("K1 gdt ok");

    let free = mm::pmm::init();
    serial_println!(
        "K2 pmm ok: {} entradas, {} KiB usaveis, {} paginas livres",
        mm::pmm::entry_count(),
        mm::pmm::usable_bytes() / 1024,
        free
    );
    println!(
        "memoria: {} KiB de RAM livre",
        free * mm::pmm::FRAME_SIZE / 1024
    );

    let heap = memory::init_heap().expect("heap do kernel");
    serial_println!("K3 heap ok em {heap:#x}");
    println!("heap pronta - Box/Vec/String disponiveis");

    // a tela comeca com o que a BIOS/QEMU deixou nela: limpa para o shell
    vga_buffer::clear();

    proc::sched::init();
    serial_println!("K4 escalonador ok");

    interrupts::init();
    serial_println!("K5 interrupcoes ok");

    drv::init();
    fs::init();

    // duas tarefas de demonstracao: provam preempcao pelo timer
    // so serial: imprimir no VGA enterra o prompt do shell (a tela fica
    // varrida a cada volta) e a preempcao ja fica visivel na serial
    extern "C" fn tarefa_a(_: *mut ()) {
        let mut n = 0u64;
        loop {
            serial_println!("[A] volta {n} (tick {})", interrupts::ticks());
            n += 1;
            proc::sched::sleep_ms(200);
        }
    }
    extern "C" fn tarefa_b(_: *mut ()) {
        let mut n = 0u64;
        loop {
            serial_println!("[B] volta {n} (tick {})", interrupts::ticks());
            n += 1;
            proc::sched::sleep_ms(350);
        }
    }
    proc::sched::spawn(tarefa_a, core::ptr::null_mut());
    proc::sched::spawn(tarefa_b, core::ptr::null_mut());
    println!("multitarefa: 3 tarefas vivas (shell + 2 tarefas)");

    println!("digite 'help' para ver os comandos");
    shell::run();
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // so serial: o lock do VGA pode estar com o codigo que paniculou (travaria)
    serial_println!("PANIC: {info}");
    #[cfg(test)]
    {
        // um assert quebrou: codigo de falha pro isa-debug-exit
        crate::tests::exit(crate::tests::EXIT_FAIL);
    }
    #[cfg(not(test))]
    loop {
        unsafe { core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags)) };
    }
}