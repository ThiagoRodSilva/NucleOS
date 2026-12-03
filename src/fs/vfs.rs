//! Sistema de arquivos virtual.
//!
//! Uma tabela plana de caminho -> arquivo; ramfs e tarfs montam na mesma
//! arvore, e os descritores abertos guardam um cursor de leitura.
//! shortcut: somente leitura — nenhum sistema de arquivos gravavel ainda.

use alloc::string::String;
use alloc::vec::Vec;
use spin::Mutex;

pub struct File {
    pub path: String,
    pub data: Vec<u8>,
}

/// Descritor aberto: indice na tabela + cursor.
struct Handle {
    index: usize,
    offset: usize,
}

static FILES: Mutex<Vec<File>> = Mutex::new(Vec::new());
/// shortcut: descritores sao GLOBAIS (nao por processo) â€” com dois programas
/// de usuario ao mesmo tempo um close afeta o outro. Quando houver userland
/// simultaneo, HANDLES entra no Task.
static HANDLES: Mutex<Vec<Option<Handle>>> = Mutex::new(Vec::new());

/// Monta um arquivo na arvore.
pub fn mount(file: File) {
    FILES.lock().push(file);
}

pub fn lookup(path: &str) -> Option<usize> {
    FILES.lock().iter().position(|f| f.path == path)
}

/// Caminhos montados (para `ls`).
pub fn list() -> Vec<String> {
    FILES.lock().iter().map(|f| f.path.clone()).collect()
}

/// Conteudo inteiro de um caminho (para `cat`).
pub fn read_all(path: &str) -> Option<Vec<u8>> {
    let files = FILES.lock();
    let index = files.iter().position(|f| f.path == path)?;
    Some(files[index].data.clone())
}

/// Abre um caminho e devolve o descritor.
pub fn open(path: &str) -> Option<u32> {
    let index = lookup(path)?;
    let mut handles = HANDLES.lock();
    let fd = match handles.iter().position(|h| h.is_none()) {
        Some(i) => i,
        None => {
            handles.push(None);
            handles.len() - 1
        }
    };
    handles[fd] = Some(Handle { index, offset: 0 });
    Some(fd as u32)
}

pub fn read(fd: u32, buf: &mut [u8]) -> Option<usize> {
    let files = FILES.lock();
    let mut handles = HANDLES.lock();
    let handle = handles.get_mut(fd as usize)?.as_mut()?;
    let file = files.get(handle.index)?;
    let rest = file.data.len().saturating_sub(handle.offset);
    let n = rest.min(buf.len());
    buf[..n].copy_from_slice(&file.data[handle.offset..handle.offset + n]);
    handle.offset += n;
    Some(n)
}

pub fn close(fd: u32) {
    let mut handles = HANDLES.lock();
    if let Some(slot) = handles.get_mut(fd as usize) {
        *slot = None;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Roundtrip completo da API. Tudo em um unico teste: FILES/HANDLES sao
    /// globais e outros testes montariam arquivos por cima.
    pub(crate) fn roundtrip() {
        // ---- mount / lookup / read_all ----
        mount(File { path: "/t.txt".into(), data: b"abcdef".to_vec() });
        mount(File { path: "/ro.txt".into(), data: b"soleitura".to_vec() });
        assert_eq!(read_all("/t.txt").unwrap(), b"abcdef");
        assert_eq!(read_all("/naoexiste"), None);
        assert!(lookup("/t.txt").is_some());
        assert!(lookup("/naoexiste").is_none());

        let ro = open("/ro.txt").expect("abrir para leitura");

        // ---- leitura parcial: o cursor anda ----
        let fd = open("/t.txt").expect("abrir /t.txt");
        let mut buf = [0u8; 3];
        assert_eq!(read(fd, &mut buf), Some(3));
        assert_eq!(&buf, b"abc");
        let mut buf = [0u8; 10];
        assert_eq!(read(fd, &mut buf), Some(3), "deveria devolver o resto");
        assert_eq!(&buf[..3], b"def");
        assert_eq!(read(fd, &mut buf), Some(0), "leitura no fim do arquivo");

        // ---- cada descritor tem seu cursor; e o fim depende do tamanho ----
        let again = open("/t.txt").expect("reabrir /t.txt");
        assert_eq!(read(again, &mut buf), Some(6), "outro descritor leu o arquivo inteiro");
        assert_eq!(read(fd, &mut buf), Some(0), "o cursor anterior nao andou");

        // ---- descritor invalido: nunca panifica ----
        assert_eq!(read(999, &mut buf), None);
        close(999);

        // ---- close libera a vaga: o proximo open reusa o mesmo descritor ----
        close(again);
        let reused = open("/t.txt").expect("reabrir /t.txt");
        assert_eq!(reused, again, "descritor nao foi reutilizado");
        close(reused);
        close(fd);
        close(ro);
    }
}