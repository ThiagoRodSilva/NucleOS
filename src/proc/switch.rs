//! Troca de contexto em asm. O quadro salvo tem 6 callee-saved + rip, na ordem
//! de push usada aqui.

use core::arch::global_asm;

global_asm!(
    r#"
.section .text

# void switch_to(u64 *old_ctx, u64 new_ctx)
#   rdi = &contexto da tarefa velha, rsi = rsp novo
.globl switch_to
switch_to:
    pushq %rbp
    pushq %rbx
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15
    movq  %rsp, (%rdi)        # salva o rsp da tarefa velha
    movq  %rsi, %rsp          # entra na pilha nova
    popq  %r15
    popq  %r14
    popq  %r13
    popq  %r12
    popq  %rbx
    popq  %rbp
    ret                       # salta para o rip salvo na pilha nova

# entrada de tarefa de kernel nova: r12 = funcao, r13 = argumento (vieram do
# quadro montado pelo spawn). enter_task recebe (arg, f) pela ABI.
.globl task_trampoline
task_trampoline:
    movq %r13, %rdi           # arg
    movq %r12, %rsi           # funcao
    call enter_task           # extern "C" fn(*mut (), *mut ()) -> !
    # enter_task nunca retorna; se voltar, trava
1:  cli
    hlt
    jmp 1b

# entrada de processo novo em ring 3: monta o quadro do iretq
#   r12 = rip do usuario, r13 = rsp do usuario
# iretq desempilha, do ENDERECO MAIS BAIXO para o mais alto:
#   rip, cs, rflags, rsp, ss
.globl user_trampoline
user_trampoline:
    subq $40, %rsp                 # 5 qwords do quadro do iretq
    movq %r12,  0(%rsp)            # rip do usuario
    movq $0x33,  8(%rsp)           # cs  = codigo usuario (0x30 | RPL 3)
    movq $0x202, 16(%rsp)          # rflags (IF ligada)
    movq %r13, 24(%rsp)            # rsp do usuario
    movq $0x2b, 32(%rsp)           # ss  = dados usuario (0x28 | RPL 3)
    iretq
"#,
    options(att_syntax)
);

unsafe extern "C" {
    pub fn switch_to(old_ctx: *mut u64, new_ctx: u64);
    pub static task_trampoline: core::ffi::c_void;
    pub static user_trampoline: core::ffi::c_void;
}