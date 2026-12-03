//! Interrupcoes (IDT + PIC 8259), excecoes com dump completo de registradores
//! e driver de teclado (IRQ1).
//!
//! O stub salva TODOS os registradores de proposito geral: o mesmo quadro serve
//! de base para a troca de contexto do escalonador e para as syscalls.

use crate::arch::ports::{inb, outb};
use crate::shell;
use crate::vga_buffer;
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use spin::Mutex;

core::arch::global_asm!(
    r#"
.section .text

# ---- 256 stubs uniformes de 16 bytes ----
# vetores com error code da CPU nao empurram o dummy (lista classica x86-64)
.align 16
.globl int_stubs
int_stubs:
.set vec, 0
.rept 256
    .if vec == 8 || vec == 10 || vec == 11 || vec == 12 || vec == 13 || vec == 14 || vec == 17 || vec == 21
    .else
        pushq $0                  # dummy de error code (nao lido pelo handler)
    .endif
    pushq $vec                   # numero do vetor
    jmp interrupt_common
    .align 16
    .set vec, vec + 1
.endr

.globl interrupt_common
interrupt_common:
    # salva os 15 registradores de proposito geral (ordem = TrapFrame)
    pushq %rax
    pushq %rcx
    pushq %rdx
    pushq %rbx
    pushq %rbp
    pushq %rsi
    pushq %rdi
    pushq %r8
    pushq %r9
    pushq %r10
    pushq %r11
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15

    movq %rsp, %rbx          # rbx = base do quadro (valor velho jah foi salvo)
    andq $-16, %rsp          # alinha para a chamada C
    movq %rbx, %rdi          # arg1: &TrapFrame
    movq 120(%rbx), %rsi     # arg2: vetor
    movq 128(%rbx), %rdx     # arg3: error code
    call interrupt_handler
    movq %rbx, %rsp
    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %r11
    popq %r10
    popq %r9
    popq %r8
    popq %rdi
    popq %rsi
    popq %rbp
    popq %rbx
    popq %rdx
    popq %rcx
    popq %rax
    addq $16, %rsp           # descarta vetor + error code
    iretq
"#,
    options(att_syntax),
);

/// Quadro completo de uma interrupcao/excecao.
///
/// A ORDEM DOS CAMPOS eh o INVERSO da ordem de push do `interrupt_common`:
/// rax eh o primeiro push, portanto fica no endereco MAIS ALTO (offset 112), e
/// r15 eh o ultimo push, no endereco mais baixo (offset 0). Declarar os campos
/// na ordem de push faz o handler ler r15 no lugar de rax (os valores chegam
/// embaralhados: o fd de um write aparece em r9, o ponteiro do buffer em r10).
/// Acima dos 15 registradores vem o que o stub e a CPU empurraram: vetor
/// (120), error code (128) e rip/cs/rflags/rsp/ss (136..).
#[repr(C)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}



/// porta de syscall do usuario: instrucao `syscall` (arch::syscall) e, no
/// kernel, o `int 0x80` interno deste vetor. u64 para servir de padrao no match
/// do handler.
pub const VEC_SYSCALL: u64 = 0x80;

// align(16): cada entrada precisa de 16 bytes e o array precisa de base alinhada
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    flags: u8,
    offset_mid: u16,
    offset_high: u32,
}

impl IdtEntry {
    const MISSING: Self = IdtEntry {
        offset_low: 0,
        selector: 0,
        ist: 0,
        flags: 0,
        offset_mid: 0,
        offset_high: 0,
    };

    fn new(handler: u64, dpl: u8) -> Self {
        IdtEntry {
            offset_low: handler as u16,
            selector: 0x08,
            ist: 0,
            // presente | interrupt gate (IF limpo no handler) | DPL
            flags: 0x80 | 0x0E | (dpl << 5),
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
        }
    }
}

#[repr(C, packed)]
struct DescriptorPointer {
    limit: u16,
    base: u64,
}

static IDT: Mutex<[IdtEntry; 256]> = Mutex::new([IdtEntry::MISSING; 256]);
static IDTR: Mutex<DescriptorPointer> = Mutex::new(DescriptorPointer {
    limit: 0,
    base: 0,
});

static SHIFT: AtomicBool = AtomicBool::new(false);
static EXTENDED: AtomicBool = AtomicBool::new(false);
static TICKS: AtomicU64 = AtomicU64::new(0);

/// 1193182/100 = 11931.82 truncado.
/// shortcut: derivada residual ~0,01% (~3,6 s/hora); relogio de parede exigiria RTC.
pub const PIT_DIVISOR: u16 = 11931;
/// ticks por segundo reais (1193182/11931 = 100), evita numero magico no uptime
pub const TICKS_PER_SEC: u32 = 1193182 / PIT_DIVISOR as u32;

/// ticks do timer (100 por segundo)
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// LÃª CR2 (endereÃ§o que causou o page fault).
pub fn read_cr2() -> u64 {
    let value: u64;
    unsafe {
        asm!("mov {}, cr2", out(reg) value, options(nostack, preserves_flags));
    }
    value
}

unsafe extern "C" {
    static int_stubs: core::ffi::c_void;
}

unsafe fn lidt(ptr: *const u8) {
    unsafe {
        asm!("lidt [{}]", in(reg) ptr, options(nostack));
    }
}

fn pic_init() {
    // ICW1: init em cascata + espera ICW4
    outb(0x20, 0x11);
    outb(0xA0, 0x11);
    // ICW2: offset dos vetores (master 0x20, slave 0x28)
    outb(0x21, 0x20);
    outb(0xA1, 0x28);
    // ICW3: slave no IRQ2 do master
    outb(0x21, 0x04);
    outb(0xA1, 0x02);
    // ICW4: modo 8086
    outb(0x21, 0x01);
    outb(0xA1, 0x01);
    // OCW1: mascaras â€” libera IRQ0 (timer), IRQ1 (teclado) e IRQ4 (serial) no
    // master (a serial so era lida por polling e perdia chars alÃ©m do FIFO)
    outb(0x21, 0xEC);
    outb(0xA1, 0xFF);
}

fn pit_init() {
    // canal 0, modo 3 (square wave), acesso lobyte/hibyte
    outb(0x43, 0x36);
    outb(0x40, (PIT_DIVISOR & 0xFF) as u8);
    outb(0x40, (PIT_DIVISOR >> 8) as u8);
}

pub fn pic_eoi(vector: u64) {
    if vector >= 40 {
        outb(0xA0, 0x20); // slave
    }
    outb(0x20, 0x20); // master
}

pub fn init() {
    let stub_base = core::ptr::addr_of!(int_stubs) as u64;
    let mut entries = [IdtEntry::MISSING; 256];
    for (vec, entry) in entries.iter_mut().enumerate() {
        // Todos os vetores com DPL 0: excecoes e IRQs sao coisa do kernel. O
        // usuario nao chama mais por `int 0x80` — ele passa pela instrucao
        // `syscall` (ver arch::syscall), que nao olha a IDT. Um `int 0x80` de
        // ring 3 agora da #GP, de proposito: pega userspace ainda preso a
        // convencao antiga em vez de atender silenciosamente.
        *entry = IdtEntry::new(stub_base + vec as u64 * 16, 0);
    }

    let base;
    {
        let mut idt = IDT.lock();
        idt.copy_from_slice(&entries);
        base = &idt[0] as *const IdtEntry as u64;
    }
    {
        let mut idtr = IDTR.lock();
        idtr.limit = (core::mem::size_of::<[IdtEntry; 256]>() - 1) as u16;
        idtr.base = base;
    }

    let idtr_ptr;
    {
        let idtr = IDTR.lock();
        idtr_ptr = &*idtr as *const DescriptorPointer as *const u8;
    }

    unsafe {
        lidt(idtr_ptr);
        serial_println!("K2 idt ok");
        pic_init();
        serial_println!("K3 pic ok");
        // long mode ativo e IF desligado: os MSR do syscall so existem aqui
        crate::arch::syscall::init();
        crate::serial::enable_rx_interrupt();
        serial_println!("K3c serial rx irq ok");
        pit_init();
        asm!("sti", options(nostack, preserves_flags));
        serial_println!("K3b sti ok");
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn interrupt_handler(frame: *mut TrapFrame, vector: u64, error: u64) {
    if vector < 32 {
        panic_exception(frame, vector, error);
        return;
    }
    match vector {
        0x20 => {
            TICKS.fetch_add(1, Ordering::Relaxed);
            pic_eoi(vector);
            crate::proc::sched::tick();
        }
        0x21 => {
            let scancode = inb(0x60);
            pic_eoi(vector);
            handle_scancode(scancode);
        }
        0x24 => {
            // serial (COM1 = IRQ4): dentro da ISR so `inb` — o processamento
            // (eco + tela) eh lento e a FIFO do 16550 tem 16 bytes: ecoar aqui
            // estoura a FIFO no meio de um comando comprido. Os bytes vao para
            // a fila do shell, que processa fora da interrupcao.
            while inb(0x3FD) & 0x01 != 0 {
                crate::shell::rx_push(inb(0x3F8));
            }
            pic_eoi(vector);
        }
        VEC_SYSCALL => {
            // porta de syscall: int 0x80 com DPL 3
            crate::proc::syscall::dispatch(unsafe { &mut *frame });
        }
        _ => {
            // spurious IRQ7/IRQ15 nao recebem EOI (regra do 8259)
            if vector != 0x27 && vector != 0x2F {
                pic_eoi(vector);
            }
        }
    }
}

fn panic_exception(frame: *mut TrapFrame, vector: u64, error: u64) {
    let f = unsafe { &*frame };
    let cr2 = read_cr2();
    // nivel Erro: fica filtravel no `log erro` e vai para o disco no flush
    log_erro!(
        "EXCECAO {vector} cod={error:#x} CR2={cr2:#x} RIP={rip:#x} CS={cs:#x} RFLAGS={fl:#x} RSP={rsp:#x} SS={ss:#x}",
        rip = f.rip,
        cs = f.cs,
        fl = f.rflags,
        rsp = f.rsp,
        ss = f.ss
    );
    log_erro!(
        "RAX={a:#x} RBX={b:#x} RCX={c:#x} RDX={d:#x} RSI={si:#x} RDI={di:#x} RBP={bp:#x} R8={r8:#x} R9={r9:#x} R10={ra:#x} R11={rb:#x} R12={rc:#x} R13={rd:#x} R14={re:#x} R15={rf:#x}",
        a = f.rax,
        b = f.rbx,
        c = f.rcx,
        d = f.rdx,
        si = f.rsi,
        di = f.rdi,
        bp = f.rbp,
        r8 = f.r8,
        r9 = f.r9,
        ra = f.r10,
        rb = f.r11,
        rc = f.r12,
        rd = f.r13,
        re = f.r14,
        rf = f.r15
    );

    // rabo do log: o que o kernel estava fazendo antes da falha. Byte cru
    // (sem passar pelo println!, que gravaria o dump dentro do proprio log).
    // 2 KiB comportam as ~15 linhas mais recentes (o snapshot comeca pela mais
    // nova, então o que cabe eh justamente o fim da historia).
    let mut buf = [0u8; 2048];
    let n = crate::log::snapshot(None, &mut buf);
    for &b in &buf[..n] {
        crate::serial::_print_raw_byte(b);
    }

    // ring 3: a falta de pagina EH do processo, nao da maquina â€” morre ele e
    // outra tarefa assume (o resto do kernel segue vivo)
    if f.cs & 3 == 3 {
        serial_println!("K6 excecao {vector} em ring 3: encerrando o processo");
        crate::proc::sched::exit_current();
    }
    loop {
        unsafe {
            asm!("cli; hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

fn handle_scancode(code: u8) {
    if code == 0xE0 {
        // prefixo de teclas estendidas: consome o proximo scancode
        EXTENDED.store(true, Ordering::Relaxed);
        return;
    }
    if EXTENDED.swap(false, Ordering::Relaxed) {
        return;
    }

    match code {
        0x2A | 0x36 => {
            SHIFT.store(true, Ordering::Relaxed);
            return;
        }
        0xAA | 0xB6 => {
            SHIFT.store(false, Ordering::Relaxed);
            return;
        }
        _ => {}
    }

    // break codes (soltou a tecla) nao produzem caractere
    if code & 0x80 != 0 {
        return;
    }

    let shift = SHIFT.load(Ordering::Relaxed);
    match code {
        0x0E => {
            vga_buffer::backspace();
            shell::pop_char();
        }
        0x1C => {
            vga_buffer::print(b'\n');
            shell::push_enter();
        }
        _ => {
            if let Some(c) = ascii_for(code, shift) {
                vga_buffer::print(c);
                shell::push_char(c);
            }
        }
    }
}

fn ascii_for(code: u8, shift: bool) -> Option<u8> {
    let c = match code {
        0x02 => b'1',
        0x03 => b'2',
        0x04 => b'3',
        0x05 => b'4',
        0x06 => b'5',
        0x07 => b'6',
        0x08 => b'7',
        0x09 => b'8',
        0x0A => b'9',
        0x0B => b'0',
        0x10 => b'q',
        0x11 => b'w',
        0x12 => b'e',
        0x13 => b'r',
        0x14 => b't',
        0x15 => b'y',
        0x16 => b'u',
        0x17 => b'i',
        0x18 => b'o',
        0x19 => b'p',
        0x1E => b'a',
        0x1F => b's',
        0x20 => b'd',
        0x21 => b'f',
        0x22 => b'g',
        0x23 => b'h',
        0x24 => b'j',
        0x25 => b'k',
        0x26 => b'l',
        0x27 => b';',
        0x28 => b'\'',
        0x29 => b'`',
        0x2B => b'\\',
        0x2C => b'z',
        0x2D => b'x',
        0x2E => b'c',
        0x2F => b'v',
        0x30 => b'b',
        0x31 => b'n',
        0x32 => b'm',
        0x33 => b',',
        0x34 => b'.',
        0x35 => b'/',
        0x39 => b' ',
        _ => return None,
    };
    if shift && c.is_ascii_lowercase() {
        return Some(c - 32);
    }
    Some(c)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn ascii_table() {
        // letras: sem shift minusculas, com shift maiusculas
        assert_eq!(super::ascii_for(0x1E, false), Some(b'a'));
        assert_eq!(super::ascii_for(0x1E, true), Some(b'A'));
        assert_eq!(super::ascii_for(0x30, true), Some(b'B')); // scancode de 'b'
        // shift nao altera nao-letras
        assert_eq!(super::ascii_for(0x27, true), Some(b';'));
        assert_eq!(super::ascii_for(0x39, true), Some(b' '));
        // break codes (soltou a tecla) e codigos sem mapa: None
        assert_eq!(super::ascii_for(0x8E, false), None);
        assert_eq!(super::ascii_for(0x00, false), None);
        assert_eq!(super::ascii_for(0xFF, true), None);
        // alguns fixos do mapa
        assert_eq!(super::ascii_for(0x02, false), Some(b'1'));
        assert_eq!(super::ascii_for(0x1C, false), None); // Enter: nao vira caractere aqui
    }

    pub(crate) fn idt_entry() {
        let e = IdtEntry::new(0x1234_5678_9ABC, 3); // syscall: DPL 3
        assert_eq!(e.offset_low, 0x9ABC);
        assert_eq!(e.offset_mid, 0x5678);
        assert_eq!(e.offset_high, 0x1234);
        assert_eq!(e.selector, 0x08, "seletor de codigo do kernel");
        assert_eq!(e.ist, 0);
        // presente | interrupt gate | DPL 3
        assert_eq!(e.flags, 0x80 | 0x0E | (3 << 5));

        let e0 = IdtEntry::new(0, 0); // excecao: DPL 0
        assert_eq!(e0.flags, 0x80 | 0x0E);
        assert_eq!(e0.offset_high, 0);

        // endereco apenas no meio: os outros campos ficam zerados
        let e1 = IdtEntry::new(0x0000_0001_0002_0003, 0);
        assert_eq!(e1.offset_low, 0x0003);
        assert_eq!(e1.offset_mid, 0x0002);
        assert_eq!(e1.offset_high, 0x0001);
    }
}