//! Layout da imagem de disco.
//!
//! O setor 1 (carregado pelo boot em 0x7E00) guarda um cabeçalho com os
//! setores dos payloads (usuário e initrd), que ficam depois do kernel e são
//! lidos por ATA. O kernel não precisa saber onde foram escritos: o cabeçalho
//! diz.

use crate::drv::block::{self, BlockDevice};

/// cabeçalho em 0x7E00 — dentro da folga entre o setor de boot e o kernel
pub const HEADER_ADDR: u64 = 0x7E00;
pub const MAGIC: u32 = 0x4B53_4F21; // "KSO!"

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ImageHeader {
    pub magic: u32,
    /// tamanho do kernel em setores (inclusive o setor de boot)
    pub kernel_sectors: u32,
    /// setor absoluto e quantidade de setores do executavel de usuario
    pub user_sector: u32,
    pub user_sectors: u32,
    /// setor absoluto e quantidade de setores do initrd
    pub initrd_sector: u32,
    pub initrd_sectors: u32,
    /// setor inicial da regiao de log persistente (0 = sem log no disco)
    pub log_sector: u32,
}

pub fn header() -> Option<ImageHeader> {
    unsafe {
        let h = *(HEADER_ADDR as *const ImageHeader);
        if h.magic == MAGIC {
            Some(h)
        } else {
            None
        }
    }
}

/// O master ATA é o disco de que bootamos? Compara o setor 1 (o cabeçalho, o
/// mesmo que o boot carregou em 0x7E00) lido pelo ATA com a nossa mágica.
/// Sem essa checagem, bootar de pendrive numa máquina com disco interno faria
/// o kernel ler/escrever em LBAs fixos DO OUTRO disco.
pub fn disk_is_image() -> bool {
    let mut s = [0u8; 512];
    if block::ATA.read_sector(1, &mut s).is_err() {
        return false;
    }
    let h = unsafe { &*(s.as_ptr() as *const ImageHeader) };
    h.magic == MAGIC
}

/// Lê `buf.len()` bytes do disco a partir do setor absoluto `sector`.
pub fn read_disk(sector: u32, buf: &mut [u8]) -> Result<(), &'static str> {
    if !disk_is_image() {
        return Err("disco ATA nao eh o da imagem");
    }
    let mut off = 0usize;
    let mut lba = sector;
    while off < buf.len() {
        let mut s = [0u8; 512];
        block::ATA.read_sector(lba, &mut s)?;
        let n = core::cmp::min(512, buf.len() - off);
        buf[off..off + n].copy_from_slice(&s[..n]);
        off += n;
        lba += 1;
    }
    Ok(())
}

/// Copia o payload de usuario para um buffer do heap (None se nao houver).
pub fn user_program() -> Option<alloc::vec::Vec<u8>> {
    let h = header()?;
    if h.user_sectors == 0 {
        return None;
    }
    let mut buf = alloc::vec![0u8; (h.user_sectors as usize) * 512];
    read_disk(h.user_sector, &mut buf).ok()?;
    Some(buf)
}

/// Copia o initrd (tar) para um buffer do heap (None se nao houver).
pub fn initrd() -> Option<alloc::vec::Vec<u8>> {
    let h = header()?;
    if h.initrd_sectors == 0 {
        return None;
    }
    let mut buf = alloc::vec![0u8; (h.initrd_sectors as usize) * 512];
    read_disk(h.initrd_sector, &mut buf).ok()?;
    Some(buf)
}