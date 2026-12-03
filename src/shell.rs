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
    ("tela", "joga a tela na serial (diagnostico remoto)"),
    ("ls", "arquivos montados (ramfs + initrd)"),
    ("cd <dir>", "entra no diretorio (sem arg: mostra onde esta)"),
    ("cat <arquivo>", "mostra o conteudo do arquivo"),
    ("sector <lba>", "dump hexadecimal de um setor do disco"),
    ("log [erro]", "mostra o log (erro: so falhas)"),
    ("run", "carrega o programa de usuario e roda em ring 3"),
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

/// Diretorio atual do shell. A VFS eh plana (caminho -> arquivo), nao existe
/// entidade "diretorio": o cd eh so um prefixo que o shell aplica nos
/// caminhos relativos de ls/cat.
static CWD: Mutex<String> = Mutex::new(String::new());

/// Fila de bytes recebidos pela serial.
///
/// A ISR da IRQ4 so faz `inb` e guarda aqui; o loop do shell processa (eco +
/// tela), o que eh lento demais para acontecer dentro da interrupcao — a FIFO
/// do 16550 tem 16 bytes e estourava no meio de um comando comprido.
/// Tamanho fixo: a ISR nao pode alocar no heap.
const RX_MAX: usize = 256;

#[derive(Clone, Copy)]
struct RxQueue {
    buf: [u8; RX_MAX],
    head: usize,
    tail: usize,
}

static RX: Mutex<RxQueue> = Mutex::new(RxQueue {
    buf: [0; RX_MAX],
    head: 0,
    tail: 0,
});

/// chamado pela ISR da serial (e pelo polling do shell): guarda um byte
pub(crate) fn rx_push(byte: u8) {
    without_interrupts(|| {
        let mut q = RX.lock();
        let next = (q.head + 1) % RX_MAX;
        let head = q.head;
        if next != q.tail {
            q.buf[head] = byte;
            q.head = next;
        }
        // fila cheia: o byte se perde. Melhor que travar a ISR (ou o shell)
        // esperando por espaco.
    });
}

/// Processa o que esta na fila, na ordem de chegada. Um byte por vez e com o
/// lock solto entre eles: a ISR precisa conseguir dar `rx_push` enquanto o eco
/// (lento) acontece — se nao, ela giraria com IF=0.
fn rx_drain(mut f: impl FnMut(u8)) {
    loop {
        let byte = without_interrupts(|| {
            let mut q = RX.lock();
            let tail = q.tail;
            if tail != q.head {
                let b = q.buf[tail];
                q.tail = (tail + 1) % RX_MAX;
                Some(b)
            } else {
                None
            }
        });
        match byte {
            Some(b) => f(b),
            None => return,
        }
    }
}

/// Junta cwd + path (relativo) ou normaliza path (absoluto), removendo '.'
/// e '..'. Funcao pura — o cwd entra por parametro para ser testavel.
fn resolve(cwd: &str, path: &str) -> String {
    let joined = if path.starts_with('/') {
        String::from(path)
    } else {
        let mut s = String::from(cwd);
        if !s.ends_with('/') {
            s.push('/');
        }
        s.push_str(path);
        s
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop(); // '..' na raiz fica na raiz, como no Unix
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return String::from("/");
    }
    let mut out = String::new();
    for p in parts {
        out.push('/');
        out.push_str(p);
    }
    out
}

/// Nome de um caminho montado visto de dentro do cwd (None se nao está sob
/// ele). Raiz sempre vale.
fn under_cwd<'a>(cwd: &str, path: &'a str) -> Option<&'a str> {
    if cwd == "/" {
        return path.strip_prefix('/').or(Some(path));
    }
    path.strip_prefix(cwd)?.strip_prefix('/')
}

/// Um "diretorio" existe se algum caminho montado comeca por ele + '/' — eh a
/// unica nocao de diretorio que a VFS plana oferece.
fn dir_exists(path: &str) -> bool {
    if path == "/" {
        return true;
    }
    let mut prefix = String::from(path);
    prefix.push('/');
    crate::fs::vfs::list().iter().any(|f| f.starts_with(&prefix))
}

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
            // eco cru: se passasse pelo serial_print!, cada tecla viraria uma
            // linha de log e o anel (64 linhas) encheria de caracteres soltos;
            // o comando inteiro eh registrado uma vez, no Enter
            crate::serial::_print_raw_byte(c);
            push_char(c);
        }
        _ => {}
    }
}

pub fn run() -> ! {
    print_prompt();
    loop {
        // o que chegou com a IRQ4 desligada (durante o boot) ainda esta na FIFO
        // do UART: puxa para a fila antes de dormir
        while crate::arch::ports::inb(0x3FD) & 0x01 != 0 {
            rx_push(crate::arch::ports::inb(0x3F8));
        }
        // processa a fila (eco + tela): devagar, e por isso fora da ISR
        rx_drain(handle_byte);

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
            // uma linha por comando: a serial e o log mostram o que foi
            // digitado, sem o eco caractere a caractere
            crate::log::to_serial(format_args!("os> {text}\n"));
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

/// Imprime o log na tela, do mais novo para o mais antigo.
/// Byte a byte de proposito: passar pelo println! gravaria o proprio log
/// dentro do log (e a cada `log` o anel ficaria cheio de copia dele mesmo).
fn dump_log(level: Option<crate::log::Level>) {
    let mut buf = alloc::vec![0u8; 9 * 1024]; // 64 linhas x ~137 bytes
    let n = match level {
        Some(l) => crate::log::snapshot(Some(l), &mut buf),
        None => crate::log::snapshot(None, &mut buf),
    };
    for &b in &buf[..n] {
        vga_buffer::print(b);
    }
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
        Some("cd") => match parts.next() {
            // sem argumento: mostra onde esta (evita um comando pwd so para
            // isso)
            None => println!("{}", CWD.lock()),
            Some(dir) => {
                let target = resolve(&CWD.lock(), dir);
                if dir_exists(&target) {
                    *CWD.lock() = target;
                } else {
                    println!("cd: diretorio nao encontrado: {dir}");
                }
            }
        },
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
        Some("tela") => {
            // espelha o conteudo do VGA na serial (diagnostico remoto)
            for line in vga_buffer::visible_text() {
                serial_println!("{line}");
            }
        }
        Some("ls") => {
            let cwd = CWD.lock().clone();
            let files = crate::fs::vfs::list();
            let mut n = 0;
            // so o que esta sob o cwd, e sem o prefixo: o cd precisa ter
            // efeito visivel aqui
            for path in &files {
                if let Some(name) = under_cwd(&cwd, path) {
                    n += 1;
                    println!("  {name}");
                }
            }
            println!("{n} arquivos em {cwd}");
        }
        Some("cat") => match parts.next() {
            Some(arg) => {
                let path = resolve(&CWD.lock(), arg);
                match crate::fs::vfs::read_all(&path) {
                    Some(data) => {
                        // imprime como texto; bytes nao imprimiveis viram '.'
                        let text = String::from_utf8_lossy(&data);
                        println!("{text}");
                    }
                    None => println!("arquivo nao encontrado: {path}"),
                }
            }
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
        Some("log") => match parts.next() {
            None => dump_log(None),
            Some("erro") => dump_log(Some(crate::log::Level::Erro)),
            Some(_) => println!("uso: log [erro]"),
        },
        Some(other) => println!("comando desconhecido: {other}"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::resolve;

    pub(crate) fn path_resolve() {
        // relativo cola no cwd
        assert_eq!(resolve("/", "ola.txt"), "/ola.txt");
        assert_eq!(resolve("/initrd", "ola.txt"), "/initrd/ola.txt");
        assert_eq!(resolve("/a/b", "c"), "/a/b/c");
        // absoluto ignora o cwd
        assert_eq!(resolve("/a/b", "/x/y"), "/x/y");
        // '.' desaparece, '..' sobe um nivel
        assert_eq!(resolve("/a/b", "./c"), "/a/b/c");
        assert_eq!(resolve("/a/b", "../c"), "/a/c");
        // '..' acima da raiz faz clamping, como no Unix
        assert_eq!(resolve("/", ".."), "/");
        assert_eq!(resolve("/", "../x"), "/x");
        // barras repetidas e barra final nao criam nivel vazio
        assert_eq!(resolve("/", "//a//b/"), "/a/b");
    }
}