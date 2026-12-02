//! Escalonador round-robin com preempção pelo timer (PIT IRQ0).
//! Um tick = 10 ms; QUANTUM de 1 tick troca a tarefa a cada 10 ms.
//!
//! shortcut: sem SMP, então a fila é única e a troca acontece dentro da IRQ
//! (o quadro interrompido fica na pilha da tarefa e o iretq o devolve).

use crate::arch::gdt;
use crate::arch::{irq_restore, irq_save, without_interrupts};
use crate::interrupts;
use crate::mm::paging;
use crate::mm::pmm;
use crate::proc::switch::{switch_to, task_trampoline, user_trampoline};
use crate::proc::task::{Task, TaskState, MAX_TASKS, KERNEL_STACK_PAGES, USER_STACK_PAGES};
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU64, Ordering};
use spin::Mutex;

/// fatia de tempo em ticks (10 ms cada)
pub const QUANTUM: u64 = 1;
static LAST_SWITCH: AtomicU64 = AtomicU64::new(0);

/// tipo de entrada de tarefa de kernel
pub type KernelEntry = extern "C" fn(*mut ());

pub struct TaskTable {
    pub tasks: [Task; MAX_TASKS],
    pub current: usize,
    pub next_pid: u32,
}

static TASKS: Mutex<TaskTable> = Mutex::new(TaskTable {
    tasks: [Task::EMPTY; MAX_TASKS],
    current: 0,
    next_pid: 1,
});

/// o timer so passa a trocar tarefas depois do init()
static READY: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Lock da tabela de tarefas COM interrupções desligadas.
///
/// A IRQ do timer chama `tick()` → `wake_sleeping()` → pega esse mesmo lock.
/// Se uma tarefa pudesse ser interrompida com o lock na mão, a IRQ giraria para
/// sempre com IF=0 (deadlock). Por isso todo acesso passa por aqui.
pub struct TaskGuard {
    guard: spin::MutexGuard<'static, TaskTable>,
    flags: u64,
}

pub fn tasks() -> TaskGuard {
    let flags = irq_save();
    let guard = TASKS.lock();
    TaskGuard { guard, flags }
}

impl Deref for TaskGuard {
    type Target = TaskTable;
    fn deref(&self) -> &Self::Target {
        &self.guard
    }
}

impl DerefMut for TaskGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.guard
    }
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        irq_restore(self.flags);
    }
}

/// Endereco estavel para `switch_to` gravar o contexto da tarefa que morreu
/// (ela nunca volta a essa pilha). AtomicU64 so para ser Sync em um static.
static DEAD_CTX: AtomicU64 = AtomicU64::new(0);

/// Cria a tarefa 0: o `kernel_main` que está executando agora.
pub fn init() {
    let mut t = tasks();
    t.tasks[0] = Task {
        used: true,
        state: TaskState::Running,
        is_user: false,
        context: 0, // preenchido na primeira troca
        kstack: 0,
        kstack_pages: 0,
        space: paging::AddressSpace::empty(),
        sleep_until: 0,
        pid: 0,
    };
    t.current = 0;
    READY.store(true, Ordering::Relaxed);
    serial_println!("K5 escalonador: tarefa 0 (kernel) registrada");
}

/// Cria uma tarefa de kernel que começa em `f(arg)`.
pub fn spawn(f: KernelEntry, arg: *mut ()) -> Option<u32> {
    let kstack = pmm::alloc_contiguous(KERNEL_STACK_PAGES)?;
    // seguranca: nunca devolver a pilha que esta em uso
    let ctx = unsafe {
        crate::proc::task::build_context(
            kstack,
            KERNEL_STACK_PAGES,
            f as usize as u64,
            arg as usize as u64,
            core::ptr::addr_of!(task_trampoline) as u64,
        )
    };
    let pid = insert(Task {
        used: true,
        state: TaskState::Ready,
        is_user: false,
        context: ctx,
        kstack,
        kstack_pages: KERNEL_STACK_PAGES,
        space: paging::AddressSpace::empty(),
        sleep_until: 0,
        pid: 0,
    })?;
    serial_println!("K5 tarefa {pid} criada (kernel)");
    Some(pid)
}

/// Cria um processo ring 3 com espaço de endereços próprio e pilha de usuario
/// mapeada. Retorna o PID.
pub fn spawn_user(entry_rip: u64, space: paging::AddressSpace) -> Option<u32> {
    let kstack = pmm::alloc_contiguous(KERNEL_STACK_PAGES)?;
    let ctx = unsafe {
        crate::proc::task::build_context(
            kstack,
            KERNEL_STACK_PAGES,
            entry_rip,
            crate::proc::task::USER_STACK_TOP,
            core::ptr::addr_of!(user_trampoline) as u64,
        )
    };
    let pid = insert(Task {
        used: true,
        state: TaskState::Ready,
        is_user: true,
        context: ctx,
        kstack,
        kstack_pages: KERNEL_STACK_PAGES,
        space,
        sleep_until: 0,
        pid: 0,
    })?;
    gdt::set_kernel_stack(kstack + (KERNEL_STACK_PAGES as u64) * 4096);
    serial_println!("K5 processo {pid} criado (usuario, ring 3)");
    Some(pid)
}

fn insert(mut task: Task) -> Option<u32> {
    let mut t = tasks();
    let slot = t.tasks.iter().position(|x| !x.used);
    let Some(slot) = slot else {
        // tabela cheia: devolve a pilha que tinha sido alocada para a tarefa
        drop(t);
        for i in 0..task.kstack_pages as u64 {
            pmm::free_frame(task.kstack + i * 4096);
        }
        return None;
    };
    task.pid = t.next_pid;
    t.next_pid += 1;
    t.tasks[slot] = task;
    Some(task.pid)
}

/// Carrega o executavel de usuario embutido na imagem de disco e cria um
/// processo em ring 3 com espaço de endereços e pilha próprios.
pub fn run_user_program() -> Result<u32, &'static str> {
    let bytes = crate::image::user_program().ok_or("sem programa de usuario na imagem")?;
    let space = paging::AddressSpace::new().ok_or("sem memoria para o address space")?;
    let prog = match crate::proc::elf::load(&bytes, &space) {
        Some(p) => p,
        None => {
            space.destroy();
            return Err("ELF invalido");
        }
    };
    if crate::proc::elf::map_user_stack(&space, crate::proc::task::USER_STACK_TOP, USER_STACK_PAGES)
        .is_none()
    {
        space.destroy();
        return Err("sem memoria para a pilha de usuario");
    }
    spawn_user(prog.entry, space).ok_or("tabela de tarefas cheia")
}

/// proxima tarefa pronta depois de `from` (round-robin circular)
fn next_index_locked(t: &TaskTable, from: usize) -> Option<usize> {
    let len = MAX_TASKS;
    for step in 0..len {
        let idx = (from + 1 + step) % len;
        let task = &t.tasks[idx];
        if !task.used {
            continue;
        }
        if task.state == TaskState::Ready || task.state == TaskState::Running {
            return Some(idx);
        }
    }
    None
}

/// obtem o ponteiro do contexto da tarefa `idx` (para switch_to)
fn read_context(idx: usize) -> u64 {
    let t = tasks();
    t.tasks[idx].context
}

fn wake_sleeping(now: u64) {
    let mut t = tasks();
    for task in t.tasks.iter_mut() {
        if task.used && task.state == TaskState::Sleeping && now >= task.sleep_until {
            task.state = TaskState::Ready;
        }
    }
}

/// Acorda quem dormiu e, se a fatia de tempo acabou, troca de tarefa.
/// Chamado pela IRQ0 (interrupções desligadas pelo gate da IDT).
pub fn tick() {
    if !READY.load(Ordering::Relaxed) {
        return;
    }
    let now = interrupts::ticks();
    wake_sleeping(now);
    if now >= LAST_SWITCH.load(Ordering::Relaxed) + QUANTUM {
        LAST_SWITCH.store(now, Ordering::Relaxed);
        switch_now();
    }
}

/// Troca de tarefa. Deve ser chamada SEM segurar o lock de TASKS: o lock é
/// solto antes do `switch_to`, senão a tarefa que entrar travaria nele.
fn switch_now() {
    let (old_ptr, new_ctx, is_user, kstack_top, space) = {
        let mut t = tasks();
        let cur = t.current;
        let next = match next_index_locked(&t, cur) {
            Some(n) => n,
            None => return, // nada mais pronto: fica na mesma
        };
        if next == cur {
            return;
        }
        if t.tasks[cur].state == TaskState::Running {
            t.tasks[cur].state = TaskState::Ready;
        }
        t.tasks[next].state = TaskState::Running;
        t.current = next;
        let old_ptr = &mut t.tasks[cur].context as *mut u64;
        (old_ptr, t.tasks[next].context, t.tasks[next].is_user, t.tasks[next].kernel_stack_top(), t.tasks[next].space)
    };

    if is_user {
        // pilha em que a CPU entra em interrupcao vinda de ring 3 + mapa do
        // processo
        gdt::set_kernel_stack(kstack_top);
        if space.is_ready() {
            paging::set_cr3(space.phys());
        }
    } else {
        // saindo de um processo: volta ao mapa do kernel, senao a tarefa de
        // kernel roda sobre as tabelas do processo (que serao liberadas na
        // morte dele)
        paging::set_cr3(paging::kernel_cr3());
    }

    unsafe {
        switch_to(old_ptr, new_ctx);
    }
}

/// Dorme `ms` milissegundos e devolve a CPU.
pub fn sleep_ms(ms: u64) {
    let wait = (ms / 10).max(1);
    let deadline = interrupts::ticks() + wait;
    {
        let mut t = tasks();
        let cur = t.current;
        t.tasks[cur].state = TaskState::Sleeping;
        t.tasks[cur].sleep_until = deadline;
    }
    let now = interrupts::ticks();
    LAST_SWITCH.store(now, Ordering::Relaxed);
    // com interrupcao desligada: sem isso um timer entre soltar o lock e o
    // switch_now trocaria a tarefa, e a thread trocaria de novo ao voltar
    without_interrupts(|| switch_now());
}

/// Encerra a tarefa atual: libera memória e passa a outra.
pub fn exit_current() -> ! {
    // o CR3 pode ser o do processo que esta morrendo: volta ao mapa do kernel
    // ANTES de destruir as tabelas dele (os quadros ficam livres para reuso e o
    // CR3 nao pode continuar apontando para eles)
    paging::set_cr3(paging::kernel_cr3());
    let next = {
        let mut t = tasks();
        let cur = t.current;
        // encerra a tarefa com o lock na mao: ela nunca mais volta a essa pilha
        let task = &mut t.tasks[cur];
        if task.is_user {
            task.space.destroy();
        }
        if task.kstack_pages > 0 {
            for i in 0..task.kstack_pages as u64 {
                pmm::free_frame(task.kstack + i * 4096);
            }
            task.kstack = 0;
            task.kstack_pages = 0;
        }
        task.state = TaskState::Dead;
        task.used = false;
        let n = next_index_locked(&t, cur);
        if let Some(n) = n {
            t.tasks[n].state = TaskState::Running;
            t.current = n;
        }
        n
    };

    match next {
        Some(n) => {
            let (is_user, kstack_top, space) = {
                let t = tasks();
                (t.tasks[n].is_user, t.tasks[n].kernel_stack_top(), t.tasks[n].space)
            };
            if is_user {
                gdt::set_kernel_stack(kstack_top);
                if space.is_ready() {
                    paging::set_cr3(space.phys());
                }
            }
            let ctx = read_context(n);
            unsafe {
                switch_to(DEAD_CTX.as_ptr(), ctx);
            }
            // se voltar (não deve), trava
            loop {
                unsafe {
                    core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
                }
            }
        }
        None => {
            serial_println!("K5 nenhuma tarefa restante");
            loop {
                unsafe {
                    core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
                }
            }
        }
    }
}

/// entra uma tarefa de kernel: `f(arg)` e encerra quando voltar
#[unsafe(no_mangle)]
pub extern "C" fn enter_task(arg: *mut (), f: *mut ()) -> ! {
    let func: KernelEntry = unsafe { core::mem::transmute(f) };
    func(arg);
    exit_current();
}

/// quantidade de tarefas vivas
pub fn count() -> usize {
    let t = tasks();
    t.tasks.iter().filter(|x| x.used).count()
}

/// lista "pid estado prioridade" para o shell
pub fn list_lines() -> alloc::vec::Vec<alloc::string::String> {
    let t = tasks();
    let mut out = alloc::vec::Vec::new();
    for (i, task) in t.tasks.iter().enumerate() {
        if !task.used {
            continue;
        }
        out.push(alloc::format!(
            "  {i:>2} pid={} {} {}",
            task.pid,
            task.state.name(),
            if task.is_user { "usuario" } else { "kernel" }
        ));
    }
    out
}