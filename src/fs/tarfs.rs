//! tarfs: initrd em formato tar (ustar) lido da imagem de disco.
//! Cada arquivo regular vira /initrd/<nome>, somente leitura — o initrd eh
//! dado pelo disco e nao ha sistema de arquivos gravavel por enquanto.

use crate::fs::vfs::{self, File};

const BLOCK: usize = 512;

/// Monta o initrd; devolve quantos arquivos entraram (None se nao existir).
pub fn mount() -> Option<usize> {
    let bytes = crate::image::initrd()?;
    let mut count = 0usize;
    let mut off = 0usize;
    while off + BLOCK <= bytes.len() {
        let header = &bytes[off..off + BLOCK];
        // bloco inteiro de zeros = fim do arquivo tar
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let name = cstr(&header[0..100]);
        let size = octal(&header[124..136]);
        let typeflag = header[156];
        let data_start = off + BLOCK;
        // dados ocupam blocos inteiros: o proximo cabecalho vem no bloco
        // seguinte ao ultimo bloco de dados
        let next = (data_start + size + BLOCK - 1) / BLOCK * BLOCK;

        // '0'/NUL = arquivo regular; '5' = diretorio; nome vazio = "./" do tar
        let regular = (typeflag == b'0' || typeflag == 0) && !name.is_empty();
        if regular && size > 0 && data_start + size <= bytes.len() {
            vfs::mount(File {
                path: alloc::format!("/initrd/{name}"),
                data: bytes[data_start..data_start + size].to_vec(),
                writable: false,
            });
            count += 1;
        }
        off = next;
    }
    Some(count)
}

/// nome do cabecalho: C string, sem o "./" que o tar poe no inicio
fn cstr(raw: &[u8]) -> &str {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    let text = core::str::from_utf8(&raw[..end]).unwrap_or("");
    text.strip_prefix("./").unwrap_or(text)
}

/// campo de tamanho do tar: octal ASCII terminado em NUL ou espaco
fn octal(raw: &[u8]) -> usize {
    let mut value = 0usize;
    for &b in raw {
        if !(b'0'..=b'7').contains(&b) {
            break;
        }
        value = value * 8 + (b - b'0') as usize;
    }
    value
}