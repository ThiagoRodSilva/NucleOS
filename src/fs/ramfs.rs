//! ramfs: arquivos que nascem no kernel (constantes), montados na raiz.
//! Ficam na RAM do heap: gravaveis e perdidos no reboot.

use crate::fs::vfs::{self, File};

const BEMVINDO: &[u8] = b"Ola do ramfs!\nEste arquivo nasceu no kernel e vive na RAM.\n";
const LEIAME: &[u8] = b"Kernel OS - arquivos:\n  /bemvindo.txt  constante do kernel (ramfs)\n  /initrd/*      vieram do initrd no disco (tar, somente leitura)\n";

pub fn mount() {
    vfs::mount(File {
        path: "/bemvindo.txt".into(),
        data: BEMVINDO.to_vec(),
        writable: true,
    });
    vfs::mount(File {
        path: "/leiame".into(),
        data: LEIAME.to_vec(),
        writable: true,
    });
}