//! Saída serial (UART 16550 na porta 0x3F8) — trilha de boot para diagnóstico.
//! O UART e programado pelo setor de boot (ver boot.rs); aqui so escrevemos.

use crate::arch::ports::{inb, outb};
use core::fmt;

const PORT: u16 = 0x3F8;
const LSR: u16 = PORT + 5;
/// IER (0x3F9): bit 0 = interromper quando chegar byte — sem isso a IRQ4
/// nunca dispara e a entrada volta a ser so por polling (perde alem do FIFO)
const IER: u16 = PORT + 1;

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