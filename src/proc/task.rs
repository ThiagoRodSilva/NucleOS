//! Tarefa/processo: estado, pilhas e espaço de endereços.

use crate::mm::paging::AddressSpace;

pub const MAX_TASKS: usize = 64;
/// pilha de kernel de cada tarefa (32 KiB)
pub const KERNEL_STACK_PAGES: usize = 8;
/// pilha do usuario, dentro do espaço de endereços dele (64 KiB)
pub const USER_STACK_PAGES: usize = 16;
/// topo da pilha de usuario dos processos (endereço virtual alto do usuario)
pub const USER_STACK_TOP: u64 = 0x0000_1000_0100_0000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Ready,
    Running,
    Sleeping,
    Dead,
}

impl TaskState {
    pub fn name(&self) -> &'static str {
        match self {
            TaskState::Ready => "pronto",
            TaskState::Running => "rodando",
            TaskState::Sleeping => "dormindo",
            TaskState::Dead => "morto",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Task {
    pub used: bool,
    pub state: TaskState,
    pub priority: u8,
    /// processo em ring 3 (tem espaço de endereços próprio)
    pub is_user: bool,
    /// RSP salvo pela troca de contexto
    pub context: u64,
    /// base fisica da pilha de kernel (para liberar) e quantidade de paginas
    pub kstack: u64,
    pub kstack_pages: usize,
    
    /// espaço de endereços proprio (vazio = usa as tabelas do kernel)
    pub space: AddressSpace,
    pub sleep_until: u64,
    pub pid: u32,
}

impl Task {
    pub const EMPTY: Self = Task {
        used: false,
        state: TaskState::Dead,
        priority: 1,
        is_user: false,
        context: 0,
        kstack: 0,
        kstack_pages: 0,
        
        space: AddressSpace::empty(),
        sleep_until: 0,
        pid: 0,
    };

    pub fn kernel_stack_top(&self) -> u64 {
        self.kstack + (self.kstack_pages as u64) * 4096
    }
}

/// Escreve o quadro de troca de contexto no topo da pilha nova.
/// `switch_to` desempilha do endereço MAIS BAIXO para o mais alto:
/// [0]=r15, [8]=r14, [16]=r13, [24]=r12, [32]=rbx, [40]=rbp, [48]=rip.
/// Errar essa ordem troca r12/r13 e o processo entra no endereço errado.
pub unsafe fn build_context(kstack: u64, pages: usize, r12: u64, r13: u64, rip: u64) -> u64 {
    let top = kstack + (pages as u64) * 4096;
    let ctx = top - 7 * 8;
    unsafe {
        let p = ctx as *mut u64;
        p.write(0); // r15
        p.add(1).write(0); // r14
        p.add(2).write(r13); // r13
        p.add(3).write(r12); // r12
        p.add(4).write(0); // rbx
        p.add(5).write(0); // rbp
        p.add(6).write(rip); // rip (ret)
    }
    ctx
}