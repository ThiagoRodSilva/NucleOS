//! Escrita no buffer de texto VGA (0xb8000) â€” saida basica do kernel.

use core::fmt;
use spin::Mutex;

const VGA_BUFFER: *mut u16 = 0xb8000 as *mut u16;
const WIDTH: usize = 80;
const HEIGHT: usize = 25;
/// byte de cor: fundo preto, texto verde claro
const COLOR: u8 = 0x0a;

struct Writer {
    row: usize,
    column: usize,
}

impl Writer {
    const fn new() -> Self {
        Writer { row: 0, column: 0 }
    }

    fn write_byte(&mut self, byte: u8) {
        if byte == b'\n' {
            self.newline();
            return;
        }
        if self.column >= WIDTH {
            self.newline();
        }
        if self.row >= HEIGHT {
            self.scroll();
        }
        // write_volatile: o compilador nao pode remover a escrita na memoria de video
        unsafe {
            let offset = self.row * WIDTH + self.column;
            core::ptr::write_volatile(VGA_BUFFER.add(offset), (COLOR as u16) << 8 | byte as u16);
        }
        self.column += 1;
    }

    fn backspace(&mut self) {
        if self.column > 0 {
            self.column -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.column = WIDTH - 1;
        }
        unsafe {
            let offset = self.row * WIDTH + self.column;
            core::ptr::write_volatile(VGA_BUFFER.add(offset), (COLOR as u16) << 8 | b' ' as u16);
        }
    }

    fn newline(&mut self) {
        self.column = 0;
        self.row += 1;
        if self.row >= HEIGHT {
            self.scroll();
        }
    }

    fn scroll(&mut self) {
        unsafe {
            // sobe as linhas uma posicao
            for row in 1..HEIGHT {
                for col in 0..WIDTH {
                    let value = core::ptr::read_volatile(VGA_BUFFER.add(row * WIDTH + col));
                    core::ptr::write_volatile(VGA_BUFFER.add((row - 1) * WIDTH + col), value);
                }
            }
            // limpa a ultima linha
            for col in 0..WIDTH {
                core::ptr::write_volatile(
                    VGA_BUFFER.add((HEIGHT - 1) * WIDTH + col),
                    (COLOR as u16) << 8 | b' ' as u16,
                );
            }
        }
        self.row = HEIGHT - 1;
    }
}

impl fmt::Write for Writer {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for byte in s.bytes() {
            match byte {
                // ASCII imprimivel + quebra de linha; resto vira blocao Unicode do VGA
                b'\n' | 0x20..=0x7e => self.write_byte(byte),
                _ => self.write_byte(0xfe),
            }
        }
        Ok(())
    }
}

static WRITER: Mutex<Writer> = Mutex::new(Writer::new());

/// escreve um byte cru (usado pelo driver de teclado, dentro de ISR)
/// sem interrupcao: a ISR do teclado tambem usa o lock do VGA â€” sem isso ela
/// giraria para sempre se a thread fosse interrompida com o lock na mao
pub fn print(byte: u8) {
    crate::arch::without_interrupts(|| WRITER.lock().write_byte(byte));
}

pub fn backspace() {
    crate::arch::without_interrupts(|| WRITER.lock().backspace());
}

pub fn clear() {
    crate::arch::without_interrupts(|| {
        let mut writer = WRITER.lock();
        unsafe {
            for i in 0..(WIDTH * HEIGHT) {
                core::ptr::write_volatile(VGA_BUFFER.add(i), (COLOR as u16) << 8 | b' ' as u16);
            }
        }
        writer.row = 0;
        writer.column = 0;
    });
}



/// Copia o texto atualmente visivel na tela (para diagnostico pela serial).
/// Cada linha tem WIDTH bytes + '\n'.
pub fn visible_text() -> alloc::vec::Vec<alloc::string::String> {
    let mut lines = alloc::vec::Vec::with_capacity(HEIGHT);
    unsafe {
        for row in 0..HEIGHT {
            let mut s = alloc::string::String::with_capacity(WIDTH);
            for col in 0..WIDTH {
                let cell = core::ptr::read_volatile(VGA_BUFFER.add(row * WIDTH + col));
                let ch = (cell & 0xFF) as u8;
                s.push(if ch.is_ascii_graphic() || ch == b' ' { ch as char } else { ' ' });
            }
            lines.push(s);
        }
    }
    lines
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    use core::fmt::Write;
    // sessao critica: um IRQ que tente o lock do VGA no meio da impressao
    // esperaria para sempre (o lock nao e seguro contra interrupcao).
    // Preserva o estado anterior de IF: ligar interrupcao aqui, com a IDT
    // ainda nao carregada, provoca triple fault.
    crate::arch::without_interrupts(|| {
        WRITER.lock().write_fmt(args).unwrap();
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 80 colunas por linha: o 81o caractere desce para a linha seguinte.
    pub(crate) fn wrap() {
        clear();
        for _ in 0..WIDTH {
            print(b'a');
        }
        let lines = visible_text();
        assert_eq!(lines[0].trim_end().len(), WIDTH, "linha 0 nao encheu");
        assert!(lines[0].bytes().all(|b| b == b'a'), "linha 0 com outro caractere");
        assert_eq!(lines[1].trim_end(), "", "linha 1 deveria estar vazia");

        // proximo caractere: quebra de linha automatica
        print(b'X');
        let lines = visible_text();
        assert!(lines[1].starts_with('X'), "caractere nao foi para a linha 1");

        // \n explicito tambem desce
        print(b'\n');
        let lines = visible_text();
        assert_eq!(lines[2].trim_end(), "", "newline nao desceu duas linhas");
    }

    /// backspace apaga o ultimo caractere (e nao faz nada no canto 0,0).
    pub(crate) fn backspace_erases() {
        clear();
        for _ in 0..3 {
            print(b'x');
        }
        let lines = visible_text();
        assert_eq!(lines[0].trim_end(), "xxx");

        backspace();
        let lines = visible_text();
        assert_eq!(lines[0].trim_end(), "xx", "backspace nao apagou");
        assert_eq!(lines[0].as_bytes()[2], b' ', "posicao apagada nao ficou em branco");

        // dois backspaces de uma vez, e um no canto (nao pode panicular)
        backspace();
        backspace();
        backspace();
        clear();
    }
}

macro_rules! print {
    ($($arg:tt)*) => ($crate::vga_buffer::_print(format_args!($($arg)*)));
}

macro_rules! println {
    () => (print!("\n"));
    ($($arg:tt)*) => (print!("{}\n", format_args!($($arg)*)));
}