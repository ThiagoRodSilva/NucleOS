//! Dispositivos de bloco. O unico disco do sistema eh o master do canal ATA
//! primario - o mesmo em que a imagem foi gravada e que disk.rs ja fala.

use crate::disk;
use crate::drv::{self, Driver};

/// O que o resto do kernel pode pedir a um disco. (O nome do driver vem do
/// trait `Driver`; aqui so as operacoes de bloco.)
pub trait BlockDevice: Sync {
    fn read_sector(&self, lba: u32, buf: &mut [u8; 512]) -> Result<(), &'static str>;
    /// shortcut: nenhum sistema de arquivos gravavel ainda, entao ninguem
    /// escreve por aqui; a interface ja existe para quando gravar.
    #[allow(dead_code)]
    fn write_sector(&self, lba: u32, buf: &[u8; 512]) -> Result<(), &'static str>;
}

/// Master do canal primario: disk.rs so sabe esse.
pub static ATA: AtaDisk = AtaDisk;

pub struct AtaDisk;

impl BlockDevice for AtaDisk {
    fn read_sector(&self, lba: u32, buf: &mut [u8; 512]) -> Result<(), &'static str> {
        disk::read_sector(lba, buf)
    }
    fn write_sector(&self, lba: u32, buf: &[u8; 512]) -> Result<(), &'static str> {
        disk::write_sector(lba, buf)
    }
}

impl Driver for AtaDisk {
    fn name(&self) -> &'static str {
        "ata-pio-master (512 B/setor)"
    }
}

pub fn init() {
    drv::register(&ATA);
}