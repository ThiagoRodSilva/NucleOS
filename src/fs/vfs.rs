//! Sistema de arquivos virtual.
//!
//! Uma tabela plana de caminho -> arquivo; ramfs e tarfs montam na mesma
//! arvore, e os descritores abertos guardam um cursor de leitura/escrita.
//! Sistema de arquivos so cresce (escritas estendem o arquivo), entao o
//! tamanho do heap e o limite real.

use alloc::string::String;
use alloc::vec::Vec;
use spin::Mutex;

pub struct File {
    pub path: String,
    pub data: Vec<u8>,
    /// tarfs (initrd) vem do disco: somente leitura
    pub writable: bool,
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

/// bit 0 das flags = escrita; arquivos de initrd nao aceitam
pub const FLAG_WRITE: u64 = 1;

/// Abre um caminho e devolve o descritor.
pub fn open(path: &str, flags: u64) -> Option<u32> {
    let index = lookup(path)?;
    if flags & FLAG_WRITE != 0 && !FILES.lock()[index].writable {
        return None;
    }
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

/// Escreve no cursor, estendendo o arquivo se necessario.
pub fn write(fd: u32, buf: &[u8]) -> Option<usize> {
    let mut files = FILES.lock();
    let mut handles = HANDLES.lock();
    let handle = handles.get_mut(fd as usize)?.as_mut()?;
    let file = files.get_mut(handle.index)?;
    if !file.writable {
        return None;
    }
    if file.data.len() < handle.offset + buf.len() {
        file.data.resize(handle.offset + buf.len(), 0);
    }
    file.data[handle.offset..handle.offset + buf.len()].copy_from_slice(buf);
    handle.offset += buf.len();
    Some(buf.len())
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
        mount(File { path: "/t.txt".into(), data: b"abcdef".to_vec(), writable: true });
        mount(File { path: "/ro.txt".into(), data: b"soleitura".to_vec(), writable: false });
        assert_eq!(read_all("/t.txt").unwrap(), b"abcdef");
        assert_eq!(read_all("/naoexiste"), None);
        assert!(lookup("/t.txt").is_some());
        assert!(lookup("/naoexiste").is_none());

        // ---- somente leitura: abrir para escrita recusa ----
        let ro = open("/ro.txt", FLAG_WRITE);
        assert!(ro.is_none(), "arquivo de initrd aceitou abertura para escrita");
        let ro = open("/ro.txt", 0).expect("abrir para leitura");

        // ---- leitura parcial: o cursor anda ----
        let fd = open("/t.txt", 0).expect("abrir /t.txt");
        let mut buf = [0u8; 3];
        assert_eq!(read(fd, &mut buf), Some(3));
        assert_eq!(&buf, b"abc");
        let mut buf = [0u8; 10];
        assert_eq!(read(fd, &mut buf), Some(3), "deveria devolver o resto");
        assert_eq!(&buf[..3], b"def");
        assert_eq!(read(fd, &mut buf), Some(0), "leitura no fim do arquivo");

        // ---- escrita estende o arquivo, no cursor do descritor ----
        // cada descritor tem seu cursor: `fd` ja consumiu os 6 bytes, entao
        // escrever continua no fim (e o arquivo cresce)
        assert_eq!(write(fd, b"gh"), Some(2));
        assert_eq!(read_all("/t.txt").unwrap(), b"abcdefgh");
        assert_eq!(read(fd, &mut buf), Some(0), "cursor no fim apos escrever");

        // ---- escrita sem permissao / descritor invalido ----
        let wfd = open("/t.txt", FLAG_WRITE).expect("abrir /t.txt para escrita");
        assert_eq!(read(wfd, &mut buf), Some(8), "outro descritor nao ve a extensao");
        assert_eq!(write(ro, b"x"), None, "escreveu em arquivo somente leitura");
        assert_eq!(read(999, &mut buf), None);
        assert_eq!(write(999, b"x"), None);
        close(999); // nao pode panicular

        // ---- close libera a vaga: o proximo open reusa o mesmo descritor ----
        close(wfd);
        let again = open("/t.txt", FLAG_WRITE).expect("reabrir /t.txt");
        assert_eq!(again, wfd, "descritor nao foi reutilizado");
        close(again);
        close(fd);
        close(ro);
    }
}