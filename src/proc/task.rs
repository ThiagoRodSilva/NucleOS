//! Tarefa/processo: estado, pilhas e espaÃ§o de endereÃ§os.

use crate::mm::paging::AddressSpace;

pub const MAX_TASKS: usize = 64;
/// pilha de kernel de cada tarefa (32 KiB)
pub const KERNEL_STACK_PAGES: usize = 8;
/// pilha do usuario, dentro do espaÃ§o de endereÃ§os dele (64 KiB)
pub const USER_STACK_PAGES: usize = 16;
/// topo da pilha de usuario dos processos (endereÃ§o virtual alto do usuario)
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
    /// processo em ring 3 (tem espaÃ§o de endereÃ§os prÃ³prio)
    pub is_user: bool,
    /// RSP salvo pela troca de contexto
    pub context: u64,
    /// base fisica da pilha de kernel (para liberar) e quantidade de paginas
    pub kstack: u64,
    pub kstack_pages: usize,
    
    /// espaÃ§o de endereÃ§os proprio (vazio = usa as tabelas do kernel)
    pub space: AddressSpace,
    pub sleep_until: u64,
    pub pid: u32,
}

impl Task {
    pub const EMPTY: Self = Task {
        used: false,
        state: TaskState::Dead,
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
/// `switch_to` desempilha do endereÃ§o MAIS BAIXO para o mais alto:
/// [0]=r15, [8]=r14, [16]=r13, [24]=r12, [32]=rbx, [40]=rbp, [48]=rip.
/// Errar essa ordem troca r12/r13 e o processo entra no endereÃ§o errado.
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

#[cfg(test)]
pub(crate) mod tests {
    /// pilha falsa de 8 paginas: build_context escreve no "topo"
    static mut STACK: [u64; 1024] = [0; 1024];

    pub(crate) fn context_frame() {
        let base = core::ptr::addr_of_mut!(STACK) as *mut u8 as u64;
        let ctx = unsafe { super::build_context(base, 2, 0xA11, 0xB22, 0xC33) };

        // topo da pilha (2 paginas) menos o quadro de 7 registradores
        assert_eq!(ctx, base + 2 * 4096 - 7 * 8);

        unsafe {
            let p = ctx as *const u64;
            assert_eq!(p.read(), 0, "r15"); // r15
            assert_eq!(p.add(1).read(), 0, "r14"); // r14
            assert_eq!(p.add(2).read(), 0xB22, "r13"); // r13
            assert_eq!(p.add(3).read(), 0xA11, "r12"); // r12 â€” trocar com r13 quebra
            assert_eq!(p.add(4).read(), 0, "rbx"); // rbx
            assert_eq!(p.add(5).read(), 0, "rbp"); // rbp
            assert_eq!(p.add(6).read(), 0xC33, "rip"); // rip (ret)
        }
    }
}