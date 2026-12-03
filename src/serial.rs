//! Saída serial (UART 16550 na porta 0x3F8) — trilha de boot para diagnóstico.
//! `init()` programa o chip; o caminho BIOS tambem o faz no setor de boot.

use crate::arch::ports::{inb, outb};
use core::fmt;

const PORT: u16 = 0x3F8;
const LSR: u16 = PORT + 5;
/// IER (0x3F9): bit 0 = interromper quando chegar byte — sem isso a IRQ4
/// nunca dispara e a entrada volta a ser so por polling (perde alem do FIFO)
const IER: u16 = PORT + 1;

/// Programa o UART (115200 8N1, FIFO ligado).
///
/// O caminho BIOS ja programa no setor de boot; o caminho UEFI nao — o
/// firmware deixa o receptor com buffer de 1 byte e a entrada serial perdia
/// caracteres. Idempotente, entao chamar nos dois caminhos nao custa nada.
pub fn init() {
    outb(IER, 0x00); // sem interrupcao (o kernel liga depois, na IRQ4)
    outb(PORT + 3, 0x80); // LCR: DLAB on
    outb(PORT, 0x01); // divisor low  -> 115200
    outb(PORT + 1, 0x00); // divisor high
    outb(PORT + 3, 0x03); // 8N1
    outb(PORT + 2, 0xC7); // FCR: FIFO on
    outb(PORT + 4, 0x0B); // MCR: RTS/DSR
}

/// Liga a interrupcao de "dado disponivel" na UART (chamada apos a IDT/PIC).
pub fn enable_rx_interrupt() {
    outb(IER, 0x01);
}

fn write_byte(byte: u8) {
    // espera o transmissor esvaziar (LSR bit 5), com limite para nunca travar
    for _ in 0..1_000_000 {
        if inb(LSR) & 0x20 != 0 {
            outb(PORT, byte);
            return;
        }
    }
}

struct Writer;

impl fmt::Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            write_byte(byte);
        }
        Ok(())
    }
}

/// com interrupcao desligada: tarefas preemptadas e syscalls de ring 3 tambem
/// escrevem aqui — sem isso duas linhas podem se misturar no meio
#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use core::fmt::Write;
    crate::arch::without_interrupts(|| {
        let _ = Writer.write_fmt(args);
    });
}

/// escreve um byte cru na serial (sem lock nem formatacao)
pub fn _print_raw_byte(byte: u8) {
    crate::arch::without_interrupts(|| write_byte(byte));
}

macro_rules! serial_print {
    ($($arg:tt)*) => ($crate::log::to_serial(format_args!($($arg)*)));
}

macro_rules! serial_println {
    () => (serial_print!("\n"));
    ($($arg:tt)*) => (serial_print!("{}\n", format_args!($($arg)*)));
}