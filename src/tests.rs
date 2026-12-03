//! Suite de testes do kernel: unidade + integracao, rodando DENTRO do QEMU.
//!
//! Habilitada pela feature `test`; o runner espelha o boot de producao (sem as
//! tarefas de demonstracao e sem o shell), executa cada teste e sai pelo device
//! isa-debug-exit (porta 0xF4): QEMU encerra com `(valor << 1) | 1`, ou seja
//! 0x10 -> 33 (passou) e 0x11 -> 35 (falhou). tools/test.ps1 faz a traducao.
//!
//! panic = "abort": o primeiro teste que quebra chama o panic_handler, que sai
//! com EXIT_FAIL — os demais nao rodam e o nome do teste fica na serial antes.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// passou (QEMU termina com 33)
pub const EXIT_PASS: u8 = 0x10;
/// falhou (QEMU termina com 35)
pub const EXIT_FAIL: u8 = 0x11;

/// Termina o QEMU pelo isa-debug-exit com o codigo informado.
pub fn exit(code: u8) -> ! {
    crate::arch::ports::outb(0xF4, code);
    loop {
        unsafe { core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags)) };
    }
}

static TESTS: &[(&str, fn())] = &[
    // ---- unidade: logica pura ----
    ("vga::wrap", crate::vga_buffer::tests::wrap),
    ("vga::backspace_erases", crate::vga_buffer::tests::backspace_erases),
    ("tarfs::octal_field", crate::fs::tarfs::tests::octal_field),
    ("tarfs::cstr_field", crate::fs::tarfs::tests::cstr_field),
    ("tarfs::parse_tar", crate::fs::tarfs::tests::parse_tar),
    ("elf::header_checks", crate::proc::elf::tests::header_checks),
    ("task::context_frame", crate::proc::task::tests::context_frame),
    ("interrupts::ascii_table", crate::interrupts::tests::ascii_table),
    ("interrupts::idt_entry", crate::interrupts::tests::idt_entry),
    ("vfs::roundtrip", crate::fs::vfs::tests::roundtrip),
    ("shell::path_resolve", crate::shell::tests::path_resolve),
    ("pmm::frame_index_edges", crate::mm::pmm::tests::frame_index_edges),
    ("pmm::bitmap", crate::mm::pmm::tests::bitmap),
    ("paging::roundtrip", crate::mm::paging::tests::roundtrip),
    ("log::record_order", crate::log::tests::record_order),
    ("log::wrap", crate::log::tests::wrap),
    ("log::truncate", crate::log::tests::truncate),
    ("log::levels", crate::log::tests::levels),
    ("log::disk_roundtrip", crate::log::tests::disk_roundtrip),
    // ---- integracao: kernel montado, disco real, anel 3 ----
    ("integration::boot_state", integration::boot_state),
    ("integration::fs_from_disk", integration::fs_from_disk),
    ("integration::shell_vga", integration::shell_vga),
    ("integration::heap", integration::heap),
    // ultimo: cria um processo ring 3 e so encerra depois que ele sair
    ("integration::ring3_user", integration::ring3_user),
];

pub fn run() -> ! {
    // log da sessao anterior, se houver (mesma ordem do kernel_main)
    crate::log::restore();
    serial_println!("T0 runner: {} testes", TESTS.len());

    // boot de producao, exceto as tarefas de demonstracao e o loop do shell
    crate::arch::gdt::init();
    let free = crate::mm::pmm::init();
    crate::memory::init_heap().expect("T1 heap de teste");
    serial_println!("T1 pmm ok: {free} quadros, heap ok");
    crate::proc::sched::init();
    crate::interrupts::init();
    crate::drv::init();
    crate::fs::init();
    serial_println!("T2 boot de teste completo (timer ligado)");

    for (name, f) in TESTS {
        serial_print!("T3 {name} ... ");
        f();
        serial_println!("PASS");
    }

    serial_println!("T4 {} testes, todos PASS", TESTS.len());
    // persiste a sessao inteira: o runner exporta para build/test.log
    crate::log::flush();
    exit(EXIT_PASS)
}

/// alguma linha visivel na tela contem o texto?
fn visible_contains(needle: &str) -> bool {
    crate::vga_buffer::visible_text()
        .iter()
        .any(|line| line.contains(needle))
}

/// espera `cond` ficar verdadeira, com limite em ticks (1 tick = 10 ms).
/// `hlt` deixa a tarefa atual dormir ate a IRQ do timer (e o ring 3 rodar).
fn wait_for(cond: impl Fn() -> bool, what: &str) {
    let deadline = crate::interrupts::ticks() + 2000; // 20 s emulados
    while !cond() {
        assert!(
            crate::interrupts::ticks() < deadline,
            "timeout esperando {what}"
        );
        unsafe { core::arch::asm!("hlt", options(nomem, nostack, preserves_flags)) };
    }
}

mod integration {
    use super::*;

    /// o boot de teste deixou o kernel num estado consistente?
    pub(crate) fn boot_state() {
        assert!(crate::mm::pmm::free_frames() > 0, "nenhum quadro livre");
        assert_eq!(crate::proc::sched::count(), 1, "so a tarefa 0 deveria existir");
        assert!(
            crate::drv::names().iter().any(|n| n.contains("ata")),
            "driver ATA nao registrado"
        );
        assert!(crate::fs::vfs::lookup("/bemvindo.txt").is_some(), "ramfs nao montou");
        assert!(crate::fs::vfs::lookup("/leiame").is_some(), "ramfs nao montou");

        // PIT/PIC vivos: em 10 ms um tick chega
        let t0 = crate::interrupts::ticks();
        let deadline = t0 + 2000;
        while crate::interrupts::ticks() == t0 {
            assert!(crate::interrupts::ticks() < deadline, "timer nao disparou");
            unsafe { core::arch::asm!("hlt", options(nomem, nostack, preserves_flags)) };
        }
    }

    /// ponta a ponta: header da imagem -> ATA -> tar -> VFS
    pub(crate) fn fs_from_disk() {
        let h = crate::image::header().expect("cabecalho da imagem nao encontrado");
        assert_eq!(h.magic, crate::image::MAGIC);
        assert!(h.initrd_sectors > 0, "imagem de teste sem initrd");
        assert!(crate::image::initrd().is_some(), "initrd nao foi lido do disco");

        let leiame = crate::fs::vfs::read_all("/initrd/leiame.txt").expect("leiame nao montado");
        assert!(leiame.starts_with(b"initrd (ramfs inicial)"), "conteudo errado: {leiame:?}");
        let verso = crate::fs::vfs::read_all("/initrd/verso.txt").expect("verso nao montado");
        assert!(verso.starts_with(b"Um kernel pequeno"), "conteudo errado");
        assert!(
            crate::fs::vfs::list().iter().any(|p| p == "/initrd/leiame.txt"),
            "/initrd/leiame.txt nao esta na listagem"
        );
    }

    /// comandos do shell + leitura real de setor pelo ATA, conferidos na tela
    pub(crate) fn shell_vga() {
        crate::vga_buffer::clear();
        crate::shell::execute("echo ola do teste");
        assert!(visible_contains("ola do teste"), "echo nao apareceu na tela");

        crate::vga_buffer::clear();
        crate::shell::execute("help");
        assert!(visible_contains("comandos:"), "help nao apareceu na tela");

        crate::vga_buffer::clear();
        crate::shell::execute("sector 0"); // le o setor 0 (setor de boot) via ATA
        // o dump tem 32 linhas de 96 colunas: estoura as 80 do VGA e tudo rola
        // para fora. O que sobra eh a ultima linha do hex, que termina na
        // assinatura 0x55 0xAA do setor de boot (offset 510)
        let lines = crate::vga_buffer::visible_text();
        let last = lines
            .iter()
            .rev()
            .find(|l| !l.trim().is_empty())
            .expect("tela vazia");
        assert!(
            last.trim_end().ends_with("55 aa"),
            "fim do dump nao bate com o setor de boot: {last:?}"
        );
    }

    /// alocador global: Vec/String/Box crescem e encolhem sem quebrar
    pub(crate) fn heap() {
        let mut v: Vec<u8> = Vec::with_capacity(1024);
        for i in 0..1024u32 {
            v.push(i as u8);
        }
        let b: Box<String> = Box::new(String::from("teste de heap"));
        assert_eq!(b.as_str(), "teste de heap");
        let big: Vec<u8> = alloc::vec![0x5A; 100 * 1024]; // estende muito: realoca
        assert_eq!(big.len(), 100 * 1024);
        assert_eq!(big[99 * 1024], 0x5A);
        assert_eq!(v.pop(), Some(255));
        assert_eq!(v.len(), 1023);
        assert_eq!(v[0], 0);
    }

    /// ponta a ponta: ELF do disco real -> ring 3 -> syscalls (write/sleep/open/
    /// read/close) -> exit. A mensagem "VALIDACAO FALHOU" do programa de usuario
    /// (que so aparece se o kernel aceitar um ponteiro invalido) nao pode surgir.
    pub(crate) fn ring3_user() {
        // limpa a tela ANTES de o processo comecar a imprimir
        crate::vga_buffer::clear();
        let pid = crate::proc::sched::run_user_program().expect("processo de usuario");
        assert_ne!(pid, 0, "pid 0 eh a tarefa do kernel");

        wait_for(|| visible_contains("ola do ring 3!"), "mensagem do ring 3");
        wait_for(|| visible_contains("acordei depois de dormir"), "sleep do ring 3");
        // leu /bemvindo.txt pelo VFS com syscalls de ring 3
        assert!(visible_contains("Ola do ramfs!"), "read do ring 3 nao voltou pro VFS");
        assert!(
            !visible_contains("VALIDACAO FALHOU"),
            "kernel aceitou ponteiro invalido do usuario"
        );
        wait_for(|| crate::proc::sched::count() == 1, "exit do processo");
    }
}