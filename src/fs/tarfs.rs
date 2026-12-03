//! tarfs: initrd em formato tar (ustar) lido da imagem de disco.
//! Cada arquivo regular vira /initrd/<nome>, somente leitura â€” o initrd eh
//! dado pelo disco e nao ha sistema de arquivos gravavel por enquanto.

use crate::fs::vfs::{self, File};
use alloc::vec::Vec;

const BLOCK: usize = 512;

/// Monta o initrd; devolve quantos arquivos entraram (None se nao existir).
pub fn mount() -> Option<usize> {
    let bytes = crate::image::initrd()?;
    let entries = parse(&bytes);
    let count = entries.len();
    for file in entries {
        vfs::mount(file);
    }
    Some(count)
}

/// Extrai os arquivos regulares de uma imagem tar (ustar) em memoria.
/// Pura: da para testar sem disco.
pub(crate) fn parse(bytes: &[u8]) -> Vec<File> {
    let mut files = Vec::new();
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
            files.push(File {
                path: alloc::format!("/initrd/{name}"),
                data: bytes[data_start..data_start + size].to_vec(),
                writable: false,
            });
        }
        off = next;
    }
    files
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use alloc::vec::Vec;

    pub(crate) fn octal_field() {
        assert_eq!(super::octal(b"00000000015\0 "), 13); // tar real: 11 digitos + NUL
        assert_eq!(super::octal(b"00000001000"), 512);
        assert_eq!(super::octal(b"777"), 511);
        assert_eq!(super::octal(b"123\0 456"), 83); // para no terminador
        assert_eq!(super::octal(b"1234"), 668);
        assert_eq!(super::octal(b"9"), 0); // nao eh octal
        assert_eq!(super::octal(b""), 0);
    }

    pub(crate) fn cstr_field() {
        assert_eq!(super::cstr(b"abc\0resto"), "abc");
        assert_eq!(super::cstr(b"abc"), "abc"); // sem NUL: usa tudo
        assert_eq!(super::cstr(b"./ola\0"), "ola"); // prefixo do tar removido
        assert_eq!(super::cstr(b"\0vazio"), "");
        assert_eq!(super::cstr(&[0xff, 0xfe]), ""); // UTF-8 invalido nao derruba
    }

    /// cabecalho ustar sintetico: nome + tamanho octal + typeflag
    fn header(name: &str, size: usize, typeflag: u8) -> Vec<u8> {
        let mut h = Vec::new();
        h.resize(BLOCK, 0);
        h[..name.len()].copy_from_slice(name.as_bytes());
        let octal = alloc::format!("{size:011o}");
        h[124..135].copy_from_slice(octal.as_bytes());
        h[135] = 0; // terminador do campo (NUL)
        h[156] = typeflag;
        h
    }

    pub(crate) fn parse_tar() {
        // ---- tar com 2 arquivos + 1 diretorio, terminado no bloco zero ----
        // (dados sempre preenchendo o bloco de 512, como o tar de verdade)
        let mut tar = Vec::new();
        tar.extend_from_slice(&header("ola.txt", 14, b'0'));
        tar.extend_from_slice(b"conteudo do aq");
        tar.resize(tar.len() + 512 - 14, 0);
        tar.extend_from_slice(&header("./pref.txt", 3, b'0')); // com "./" do tar
        tar.extend_from_slice(b"xyz");
        tar.resize(tar.len() + 512 - 3, 0);
        tar.extend_from_slice(&header("sub", 0, b'5')); // diretorio: ignorado
        tar.extend_from_slice(&[0u8; BLOCK]); // fim do tar

        let files = super::parse(&tar);
        assert_eq!(files.len(), 2, "so os 2 arquivos regulares deveriam entrar");
        assert_eq!(files[0].path, "/initrd/ola.txt");
        assert_eq!(files[0].data, b"conteudo do aq");
        assert!(!files[0].writable, "initrd eh somente leitura");
        assert_eq!(files[1].path, "/initrd/pref.txt", "./ precisa ser removido");
        assert_eq!(files[1].data, b"xyz");

        // ---- tamanho nao multiplo do bloco: o proximo cabecalho vem no ----
        // bloco seguinte ao ultimo bloco de dados (o tar preenche o bloco)
        let mut tar = Vec::new();
        tar.extend_from_slice(&header("a", 600, b'0'));
        tar.resize(512 + 1024, b'a'); // 600 bytes de dados + padding do bloco
        tar.extend_from_slice(&header("b", 1, b'0'));
        tar.resize(tar.len() + 512, b'b'); // 1 byte de dados + padding
        let files = super::parse(&tar);
        assert_eq!(files.len(), 2, "padding de bloco calculado errado");
        assert_eq!(files[1].data, b"b");

        // ---- dados prometidos alem do buffer: o arquivo nao entra ----
        let mut tar = Vec::new();
        tar.extend_from_slice(&header("grande", 1000, b'0'));
        tar.extend_from_slice(&[b'x'; 512]); // so 1 bloco de dados
        assert!(super::parse(&tar).is_empty());

        // ---- tar vazio (primeiro bloco zerado) ----
        assert!(super::parse(&[0u8; BLOCK]).is_empty());
        assert!(super::parse(&[]).is_empty());
    }
}