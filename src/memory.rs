//! Heap do kernel: bloco contiguo entregue pelo gerenciador de quadros.
//! O alocador global é protegido contra interrupção (a troca de tarefa acontece
//! dentro da IRQ do timer).

use crate::arch::without_interrupts;
use crate::mm::pmm;
use core::alloc::{GlobalAlloc, Layout};
use linked_list_allocator::LockedHeap;

/// 1 MiB — o QEMU tem RAM de sobra nessa regiao
pub const HEAP_SIZE: usize = 1024 * 1024;

struct Heap(LockedHeap);

#[global_allocator]
static HEAP: Heap = Heap(LockedHeap::empty());

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // sem interrupcao: a preempcao acontece dentro da IRQ do timer e o lock
        // de spin do heap nao sobrevive a uma troca de tarefa
        without_interrupts(|| unsafe { GlobalAlloc::alloc(&self.0, layout) })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        without_interrupts(|| unsafe { GlobalAlloc::dealloc(&self.0, ptr, layout) })
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        without_interrupts(|| unsafe { GlobalAlloc::realloc(&self.0, ptr, layout, new_size) })
    }
}

/// Inicia o heap com paginas fisicas contiguas vindas do PMM.
/// Retorna a base do heap, ou None se nao houve memoria contigua suficiente.
pub fn init_heap() -> Option<u64> {
    let frames = pmm::alloc_contiguous(HEAP_SIZE / pmm::FRAME_SIZE)?;
    unsafe {
        HEAP.0.lock().init(frames as *mut u8, HEAP_SIZE);
    }
    Some(frames)
}