//! Varredura do barramento PCI pelos registros de configuracao.
//!
//! Convention do hardware: endereco em 0xCF8 (bit 31 = enable,Bus/Dev/Func/Reg
//! nos bits 16..8) e dado em 0xCFC. Dispositivo ausente devolve 0xFFFF no
//! vendor, que encerra a busca pelo dispositivo inteiro.

use crate::arch::ports::{inl, outl};

const CONFIG_ADDR: u16 = 0x0CF8;
const CONFIG_DATA: u16 = 0x0CFC;

/// Le 32 bits do espaco de configuracao (offset alinhado em 4 bytes).
pub fn config_read32(bus: u8, device: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((device as u32) << 11)
        | ((function as u32) << 8)
        | (offset as u32 & 0xFC);
    outl(CONFIG_ADDR, address);
    inl(CONFIG_DATA)
}

/// Percorre bus/dev/func e imprime cada dispositivo encontrado.
/// Devolve quantos achou.
pub fn scan() -> usize {
    let mut found = 0usize;
    for bus in 0..=255u8 {
        for device in 0..32u8 {
            // vendor 0xFFFF = nao existe: nem olha as outras funcoes
            let word0 = config_read32(bus, device, 0, 0);
            if word0 == 0xFFFF_FFFF {
                continue;
            }
            for function in 0..8u8 {
                if function > 0 {
                    if config_read32(bus, device, function, 0) & 0xFFFF == 0xFFFF {
                        continue;
                    }
                }
                let word0 = config_read32(bus, device, function, 0);
                let word2 = config_read32(bus, device, function, 8);
                let vendor = word0 & 0xFFFF;
                let id = word0 >> 16;
                let class = word2 >> 24;
                let subclass = (word2 >> 16) & 0xFF;
                serial_println!(
                    "K7 pci {bus:02x}:{device:02x}.{function} vendor={vendor:#06x} device={id:#06x} classe={class:#04x}:{subclass:#04x}"
                );
                found += 1;
            }
        }
    }
    found
}