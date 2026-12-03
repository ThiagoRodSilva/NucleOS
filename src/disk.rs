//! Leitura e escrita de setores via ATA PIO (canal primario, master).

use crate::arch::ports::{inb, inw, outb};
use core::arch::asm;

const DATA: u16 = 0x1F0;
const SECTOR_COUNT: u16 = 0x1F2;
const LBA_LOW: u16 = 0x1F3;
const LBA_MID: u16 = 0x1F4;
const LBA_HIGH: u16 = 0x1F5;
const DRIVE_HEAD: u16 = 0x1F6;
const COMMAND: u16 = 0x1F7;
const STATUS: u16 = 0x1F7;

const STATUS_BSY: u8 = 0x80;
const STATUS_DRQ: u8 = 0x08;
const STATUS_ERR: u8 = 0x01;

/// limite dos polls — nunca travar se o disco nao responder
const POLL_LIMIT: u32 = 1_000_000;

fn wait_not_bsy() -> Result<(), &'static str> {
    for _ in 0..POLL_LIMIT {
        if inb(STATUS) & STATUS_BSY == 0 {
            return Ok(());
        }
    }
    Err("disco nao respondeu (BSY)")
}

fn wait_drq() -> Result<(), &'static str> {
    for _ in 0..POLL_LIMIT {
        let status = inb(STATUS);
        if status & STATUS_ERR != 0 {
            return Err("erro do disco (ERR)");
        }
        if status & STATUS_DRQ != 0 {
            return Ok(());
        }
    }
    Err("disco nao respondeu (DRQ)")
}

fn select_drive(lba: u32) {
    outb(DRIVE_HEAD, 0xE0 | ((lba >> 24) & 0x0F) as u8); // master + bits altos do LBA
}

/// le um setor de 512 bytes do LBA informado
pub fn read_sector(lba: u32, buf: &mut [u8; 512]) -> Result<(), &'static str> {
    wait_not_bsy()?;

    select_drive(lba);
    outb(SECTOR_COUNT, 1);
    outb(LBA_LOW, lba as u8);
    outb(LBA_MID, (lba >> 8) as u8);
    outb(LBA_HIGH, (lba >> 16) as u8);
    outb(COMMAND, 0x20); // READ SECTORS

    wait_not_bsy()?;
    wait_drq()?;

    for i in 0..256 {
        let word = inw(DATA);
        buf[i * 2] = word as u8;
        buf[i * 2 + 1] = (word >> 8) as u8;
    }

    Ok(())
}

/// escreve um setor de 512 bytes no LBA informado
/// shortcut: nenhum sistema de arquivos gravavel, entao ninguem chama — o
/// caminho fica pronto (com o flush_cache abaixo) para quando houver.
#[allow(dead_code)]
pub fn write_sector(lba: u32, buf: &[u8; 512]) -> Result<(), &'static str> {
    wait_not_bsy()?;

    select_drive(lba);
    outb(SECTOR_COUNT, 1);
    outb(LBA_LOW, lba as u8);
    outb(LBA_MID, (lba >> 8) as u8);
    outb(LBA_HIGH, (lba >> 16) as u8);
    outb(COMMAND, 0x30); // WRITE SECTORS

    wait_not_bsy()?;
    wait_drq()?;

    for i in 0..256 {
        let word = (buf[i * 2] as u16) | ((buf[i * 2 + 1] as u16) << 8);
        unsafe {
            asm!("out dx, ax", in("dx") DATA, in("ax") word, options(nostack, preserves_flags));
        }
    }

    wait_not_bsy()?;
    Ok(())
}

/// Força a saída do cache do disco (FLUSH CACHE, 0xE7). Uma escrita só garante
/// a transferência dos dados: sem o flush, desligar a máquina pode perder
/// justamente os últimos setores — os do crash.
#[allow(dead_code)]
pub fn flush_cache() -> Result<(), &'static str> {
    wait_not_bsy()?;
    outb(COMMAND, 0xE7);
    wait_not_bsy()?;
    Ok(())
}