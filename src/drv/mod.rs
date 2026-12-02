//! Modelo de drivers: trait comum + registro do que o boot reconheceu.
//!
//! O registro existe para o log e para o shell (`drv`, `pci`); nenhum outro
//! codigo consulta a lista — cada driver tem seu ponto de entrada estatico
//! (drv::block::ATA) porque ha um unico disco.

use spin::Mutex;

/// Driver: so precisa se identificar pelo nome.
pub trait Driver: Sync {
    fn name(&self) -> &'static str;
}

/// Drivers inicializados, na ordem do boot.
const MAX_DRIVERS: usize = 8;
static REGISTRY: Mutex<[Option<&'static dyn Driver>; MAX_DRIVERS]> =
    Mutex::new([None; MAX_DRIVERS]);

pub fn register(driver: &'static dyn Driver) {
    let mut reg = REGISTRY.lock();
    if let Some(slot) = reg.iter_mut().find(|s| s.is_none()) {
        *slot = Some(driver);
    }
    serial_println!("K7 driver registrado: {}", driver.name());
}

/// Nomes dos drivers registrados (para o shell).
pub fn names() -> alloc::vec::Vec<&'static str> {
    REGISTRY
        .lock()
        .iter()
        .filter_map(|s| *s)
        .map(|d| d.name())
        .collect()
}

/// Inicializa os subsistemas de driver: varre o PCI e registra o disco.
pub fn init() {
    let found = pci::scan();
    serial_println!("K7 pci ok: {found} dispositivos");
    block::init();
}

pub mod block;
pub mod pci;