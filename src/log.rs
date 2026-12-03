//! Log do kernel: anel de linhas em RAM.
//!
//! Todo texto que o kernel imprime (serial_println!/println!) passa por aqui
//! antes de chegar no driver: o anel guarda as últimas 64 linhas para leitura
//! pós-morte (comando `log`). A cópia do anel vai para a serial, não para o
//! disco — persistir exigiria o caminho de escrita do ATA e mais um layout
//! codificado em 3 lugares.

use core::fmt;
use core::fmt::Write as _;
use spin::Mutex;

/// linhas guardadas no anel
const LINES: usize = 64;
/// bytes de texto por linha (o resto da linha eh truncado)
const WIDTH: usize = 125;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Erro,
}

/// Uma linha do log: 8 (tick) + 2 (len) + 1 (nivel) + 125 (texto) = 136 bytes.
#[derive(Clone, Copy)]
#[repr(C)]
struct Line {
    tick: u64,
    len: u16,
    level: u8,
    text: [u8; WIDTH],
}

impl Line {
    const EMPTY: Self = Line {
        tick: 0,
        len: 0,
        level: 0,
        text: [0; WIDTH],
    };
}

// o anel cabe em 8,5 KiB e o layout eh fixo: quebra o build se alguem mexer
const _: () = assert!(core::mem::size_of::<Line>() == 136);

struct Log {
    slots: [Line; LINES],
    /// proximo slot a escrever (o mais antigo quando o anel ja deu a volta)
    next: usize,
    /// total de linhas escritas (para saber se ja deu a volta)
    total: u64,
}

static LOG: Mutex<Log> = Mutex::new(Log {
    slots: [Line::EMPTY; LINES],
    next: 0,
    total: 0,
});

/// escritor de texto na linha: estoura no limite, o resto da linha se perde
struct Writer<'a> {
    text: &'a mut [u8],
    len: &'a mut u16,
}

impl fmt::Write for Writer<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for &b in s.as_bytes() {
            let i = *self.len as usize;
            if i >= self.text.len() {
                return Err(fmt::Error);
            }
            self.text[i] = b;
            *self.len += 1;
        }
        Ok(())
    }
}

fn level_of(byte: u8) -> Level {
    match byte {
        1 => Level::Erro,
        _ => Level::Info,
    }
}

/// Grava uma linha. A formatacao acontece ANTES do lock de proposito: se um
/// Display panicular no meio, o lock nunca fica pendurado — e o panic_handler
/// precisa dele (e do serial) para dar o ultimo flush.
fn push(level: Level, args: fmt::Arguments) {
    let tick = crate::interrupts::ticks();
    let mut line = Line::EMPTY;
    line.tick = tick;
    line.level = level as u8;
    {
        let mut w = Writer {
            text: &mut line.text,
            len: &mut line.len,
        };
        let _ = w.write_fmt(args);
    }
    // os macros formatam com "\n" no fim: o snapshot ja quebra a linha, entao
    // guardar sem ele (senao o arquivo exportado sai com linha em branco entre
    // cada entrada)
    if line.len > 0 && line.text[line.len as usize - 1] == b'\n' {
        line.len -= 1;
    }
    let mut log = LOG.lock();
    let slot = log.next;
    log.slots[slot] = line;
    log.next = (slot + 1) % LINES;
    log.total = log.total.saturating_add(1);
}

/// Caminho dos macros de serial: grava (Info) e manda para a UART.
pub fn to_serial(args: fmt::Arguments) {
    push(Level::Info, args);
    crate::serial::_print(args);
}

/// Caminho dos macros de tela: grava (Info) e manda para o VGA.
pub fn to_vga(args: fmt::Arguments) {
    push(Level::Info, args);
    crate::vga_buffer::_print(args);
}

/// Falha: grava com nivel Erro e imprime na serial.
pub fn erro(args: fmt::Arguments) {
    push(Level::Erro, args);
    crate::serial::_print(args);
}

macro_rules! log_erro {
    () => ($crate::log::erro(format_args!("\n")));
    ($($arg:tt)*) => ($crate::log::erro(format_args!("{}\n", format_args!($($arg)*))));
}

/// (testes) esvazia o anel sem tocar no disco
#[cfg(test)]
fn clear() {
    let mut log = LOG.lock();
    log.slots = [Line::EMPTY; LINES];
    log.next = 0;
    log.total = 0;
}

/// destino dos bytes de um snapshot formatado
struct Sink<'a>(&'a mut [u8], usize);

impl fmt::Write for Sink<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let rest = &mut self.0[self.1..];
        let n = core::cmp::min(rest.len(), s.len());
        rest[..n].copy_from_slice(&s.as_bytes()[..n]);
        self.1 += n;
        if n < s.len() {
            Err(fmt::Error) // buffer cheio: o resto se perde
        } else {
            Ok(())
        }
    }
}

/// Formata as linhas do anel da mais NOVA para a mais antiga em `buf`
/// (novo-primeiro: se o buffer acabar, o que se perde eh o que menos importa).
/// `Some(nivel)` filtra so as linhas daquele nivel. Devolve os bytes escritos.
pub fn snapshot(level: Option<Level>, buf: &mut [u8]) -> usize {
    let log = LOG.lock();
    let filled = core::cmp::min(log.total as usize, LINES);
    let mut sink = Sink(buf, 0);
    for k in 0..filled {
        // k = 0 eh a linha mais nova
        let idx = if log.total < LINES as u64 {
            filled - 1 - k
        } else {
            (log.next + LINES - 1 - k) % LINES
        };
        let line = &log.slots[idx];
        if let Some(want) = level {
            if level_of(line.level) != want {
                continue;
            }
        }
        let text = core::str::from_utf8(&line.text[..line.len as usize]).unwrap_or("");
        let lvl = match level_of(line.level) {
            Level::Erro => 'E',
            Level::Info => 'i',
        };
        if write!(sink, "{:>8} {lvl} {text}\n", line.tick).is_err() {
            break;
        }
    }
    sink.1
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alloc::format;
    use alloc::vec::Vec;

    pub(crate) fn record_order() {
        clear();
        for i in 0..3 {
            push(Level::Info, format_args!("linha {i}"));
        }
        let mut buf = [0u8; 4096];
        let n = snapshot(None, &mut buf);
        let text = core::str::from_utf8(&buf[..n]).unwrap();
        assert_eq!(text.lines().count(), 3, "deveriam existir 3 linhas");
        assert!(
            text.find("linha 2").unwrap() < text.find("linha 0").unwrap(),
            "a linha mais nova deveria vir primeiro: {text}"
        );
    }

    pub(crate) fn wrap() {
        clear();
        for i in 0..(LINES + 6) {
            push(Level::Info, format_args!("volta {i}"));
        }
        let mut buf = [0u8; 9 * 1024];
        let n = snapshot(None, &mut buf);
        let text = core::str::from_utf8(&buf[..n]).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), LINES, "anel cheio deveria ter {LINES} linhas");
        assert!(lines[0].ends_with(&format!("volta {}", LINES + 5)), "mais nova: {lines:?}");
        assert!(lines[LINES - 1].ends_with("volta 6"), "mais antiga: {lines:?}");
    }

    pub(crate) fn truncate() {
        clear();
        push(Level::Info, format_args!("{}", "x".repeat(WIDTH + 100)));
        let mut buf = [0u8; 4096];
        let n = snapshot(None, &mut buf);
        let text = core::str::from_utf8(&buf[..n]).unwrap();
        let line = text.lines().next().expect("linha");
        assert_eq!(line.matches('x').count(), WIDTH, "texto deveria parar em {WIDTH}");
    }

    pub(crate) fn levels() {
        clear();
        push(Level::Info, format_args!("info um"));
        push(Level::Erro, format_args!("erro um"));
        push(Level::Info, format_args!("info dois"));
        let mut buf = [0u8; 4096];
        let n = snapshot(Some(Level::Erro), &mut buf);
        let text = core::str::from_utf8(&buf[..n]).unwrap();
        assert_eq!(text.lines().count(), 1, "so a linha de erro deveria passar");
        assert!(text.contains("erro um"), "conteudo: {text}");
        assert!(!text.contains("info"), "vazou linha de info: {text}");
    }
}