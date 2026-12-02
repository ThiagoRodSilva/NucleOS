//! Sistemas de arquivos: VFS com ramfs e tarfs montados no boot.

pub mod ramfs;
pub mod tarfs;
pub mod vfs;

/// Monta a arvore: raiz (ramfs) + initrd (tarfs).
pub fn init() {
    ramfs::mount();
    match tarfs::mount() {
        Some(n) => serial_println!("K8 fs ok: ramfs + {n} arquivos do initrd"),
        None => serial_println!("K8 fs ok: ramfs (sem initrd na imagem)"),
    }
}