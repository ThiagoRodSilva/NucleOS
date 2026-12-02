//! Shell minima: le uma linha do teclado e executa comandos.

use crate::arch::without_interrupts;
use crate::{disk, interrupts, vga_buffer};
use alloc::string::String;
use alloc::vec::Vec;
use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};
use spin::Mutex;

/// linha em buffer fixo: a ISR do teclado nao pode alocar no heap
const LINE_MAX: usize = 128;

/// tabela do `help`: comando -> o que faz
const HELP: &[(&str, &str)] = &[
    ("help", "esta lista"),
    ("clear", "limpa a tela"),
    ("uptime", "segundos desde o boot"),
    ("ticks", "interrupcoes do timer (100 por segundo)"),
    ("echo <texto>", "repete o texto"),
    ("ps", "tarefas vivas com pid e estado"),
    ("mem", "paginas de RAM livres"),
    ("drv", "drivers registrados no boot"),
    ("pci", "varre o PCI e lista os dispositivos"),
    ("tela", "joga a tela na serial (diagnostico remoto)"),
    ("ls", "arquivos montados (ramfs + initrd)"),
    ("cat <arquivo>", "mostra o conteudo do arquivo"),
    ("sector <lba>", "dump hexadecimal de um setor do disco"),
    ("run", "carrega o programa de usuario e roda em ring 3"),
    ("fault", "provoca um page fault (trava a maquina)"),
];

#[derive(Clone, Copy)]
struct Line {
    buf: [u8; LINE_MAX],
    len: usize,
}

static INPUT: Mutex<Line> = Mutex::new(Line {
    buf: [0; LINE_MAX],
    len: 0,
});
static LINE_READY: AtomicBool = AtomicBool::new(false);

/// chamado pelo handler de teclado em cada caractere imprimivel
pub fn push_char(c: u8) {
    without_interrupts(|| {
        let mut input = INPUT.lock();
        let len = input.len;
        if len < LINE_MAX {
            input.buf[len] = c;
            input.len = len + 1;
        }
    });
}

pub fn pop_char() {
    without_interrupts(|| {
        let mut input = INPUT.lock();
        input.len = input.len.saturating_sub(1);
    });
}

/// chamado pelo handler de teclado no Enter
pub fn push_enter() {
    LINE_READY.store(true, Ordering::Relaxed);
}

/// byte vindo da serial: mesmo tratamento do teclado, com CR/LF normalizado
/// (chamada pelo polling da shell E pela ISR da IRQ4)
pub fn handle_byte(c: u8) {
    match c {
        b'\r' | b'\n' => {
            vga_buffer::print(b'\n');
            serial_println!(); // eco do terminal remoto
            push_enter();
        }
        0x08 | 0x7F => {
            vga_buffer::backspace();
            pop_char();
        }
        0x20..=0x7E => {
            vga_buffer::print(c);
            serial_print!("{}", c as char);
            push_char(c);
        }
        _ => {}
    }
}

pub fn run() -> ! {
    print_prompt();
    loop {
        // entrada remota pela serial: a IRQ4 ja entrega os bytes durante a
        // execucao dos comandos; este polling cobre o que chegar com a IRQ
        // mascarada e esvazia o FIFO antes do proximo hlt
        while crate::arch::ports::inb(0x3FD) & 0x01 != 0 {
            let byte = crate::arch::ports::inb(0x3F8);
            handle_byte(byte);
        }

        if LINE_READY.swap(false, Ordering::Relaxed) {
            // drena a linha digitada (chars durante a execucao vao pra proxima)
            let line = without_interrupts(|| {
                let mut input = INPUT.lock();
                let len = input.len;
                input.len = 0;
                Line {
                    buf: input.buf,
                    len,
                }
            });
            let text = core::str::from_utf8(&line.buf[..line.len]).unwrap_or("");
            execute(text);
            print_prompt();
        }
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

fn print_prompt() {
    print!("os> ");
}

pub(crate) fn execute(line: &str) {
    let mut parts = line.split_whitespace();
    match parts.next() {
        None => {}
        Some("help") => {
            println!("comandos:");
            for (cmd, desc) in HELP {
                println!("  {cmd:<16} {desc}");
            }
        }
        Some("clear") => vga_buffer::clear(),
        Some("uptime") => {
            let s = interrupts::ticks() / interrupts::TICKS_PER_SEC as u64;
            println!("uptime: {s}s");
        }
        Some("ticks") => {
            let t = interrupts::ticks();
            println!("ticks: {t}");
        }
        Some("echo") => {
            let args = parts.collect::<Vec<&str>>().join(" ");
            println!("{args}");
        }
        Some("ps") => {
            println!("tarefas vivas: {}", crate::proc::sched::count());
            for line in crate::proc::sched::list_lines() {
                println!("{line}");
            }
        }
        Some("mem") => {
            let frames = crate::mm::pmm::free_frames();
            println!(
                "paginas livres: {} ({} KiB)",
                frames,
                frames * crate::mm::pmm::FRAME_SIZE / 1024
            );
        }
        Some("fault") => {
            // prova o tratamento de excecao: page fault com endereço conhecido
            let ptr = 0xDEAD_0000 as *const u64;
            println!("lendo {:#x} para provocar page fault...", ptr as u64);
            let value = unsafe { core::ptr::read_volatile(ptr) };
            println!("leu {value:#x} (nao deveria chegar aqui)");
        }
        Some("tela") => {
            // espelha o conteudo do VGA na serial (diagnostico remoto)
            for line in vga_buffer::visible_text() {
                serial_println!("{line}");
            }
        }
        Some("drv") => {
            for name in crate::drv::names() {
                println!("  {name}");
            }
        }
        Some("pci") => {
            let found = crate::drv::pci::scan();
            println!("pci: {found} dispositivos");
        }
        Some("ls") => {
            let files = crate::fs::vfs::list();
            println!("{} arquivos montados", files.len());
            for path in files {
                println!("  {path}");
            }
        }
        Some("cat") => match parts.next() {
            Some(path) => match crate::fs::vfs::read_all(path) {
                Some(data) => {
                    // imprime como texto; bytes nao imprimiveis viram '.'
                    let text = String::from_utf8_lossy(&data);
                    println!("{text}");
                }
                None => println!("arquivo nao encontrado: {path}"),
            },
            None => println!("uso: cat <arquivo>"),
        },
        Some("run") => {
            // carrega o executavel de usuario da imagem e o poe em ring 3
            match crate::proc::sched::run_user_program() {
                Ok(pid) => {
                    serial_println!("K6 processo {pid} em ring 3 iniciado");
                    println!("processo {pid} em ring 3 iniciado")
                }
                Err(e) => {
                    serial_println!("K6 run falhou: {e}");
                    println!("falha: {e}")
                }
            }
        }
        Some("sector") => match parts.next().and_then(|s| s.parse::<u32>().ok()) {
            Some(lba) => {
                let mut buf = [0u8; 512];
                match disk::read_sector(lba, &mut buf) {
                    Ok(()) => {
                        // monta o dump inteiro no heap e imprime uma vez so
                        let mut dump = String::with_capacity(512 * 3);
                        for (i, b) in buf.iter().enumerate() {
                            use core::fmt::Write;
                            write!(dump, "{b:02x} ").expect("fmt falhou");
                            if i % 32 == 31 {
                                dump.push('\n');
                            }
                        }
                        println!("setor {lba}: ({} bytes)", dump.len());
                        println!("{dump}");
                    }
                    Err(e) => println!("falha ao ler setor {lba}: {e}"),
                }
            }
            None => println!("uso: sector <lba>"),
        },
        Some(other) => println!("comando desconhecido: {other}"),
    }
}