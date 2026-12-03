; Programa de usuario de demonstracao (ring 3).
; Convencao de syscall: rax = numero, rdi/rsi/rdx = argumentos, instrucao
; `syscall`. A ABI dessa instrucao clausura RCX e R11 (volta para o usuario com
; o endereco de retorno e o RFLAGS), por isso este programa guarda o fd em rbx.
;   exit(code)      = 0
;   write(fd,p,len) = 1   (fd 1/2 = console; outros = arquivo do VFS)
;   sleep(ms)       = 2
;   open(caminho)      = 3
;   read(fd, buf, len)   = 4   (devolve bytes lidos)
;   close(fd)       = 5
; Montado com `nasm -f bin`: imagem plana, enderecamento rip-relativo, entao a
; colocacao do ELF pode ser qualquer (o kernel poe em 0x1_0000_0000_0000).

[bits 64]
default rel

_start:
    ; write(1, msg, len)
    mov     rax, 1
    mov     rdi, 1
    lea     rsi, [msg]
    mov     rdx, msglen
    syscall

    ; sleep(1000)
    mov     rax, 2
    mov     rdi, 1000
    syscall

    ; write(1, msg2, len)
    mov     rax, 1
    mov     rdi, 1
    lea     rsi, [msg2]
    mov     rdx, msg2len
    syscall

    ; ---- arquivos: open/read/write/close em ring 3 ----
    mov     rax, 3          ; open
    lea     rdi, [caminho]
    syscall
    cmp     rax, -1
    je      falhou
    mov     rbx, rax        ; fd

    mov     rax, 4          ; read(fd, buf, 64)
    mov     rdi, rbx
    lea     rsi, [buf]
    mov     rdx, 64
    syscall
    mov     rdx, rax        ; bytes lidos

    mov     rax, 1          ; write(1, buf, lidos)
    mov     rdi, 1
    lea     rsi, [buf]
    syscall

    mov     rax, 5          ; close(fd)
    mov     rdi, rbx
    syscall
    jmp     fim

falhou:
    mov     rax, 1
    mov     rdi, 1
    lea     rsi, [msgerro]
    mov     rdx, msgerrolen
    syscall

; ---- prova da validacao de ponteiro ----
    ; read com endereco FORA da area do usuario: o kernel tem que recusar
    ; (devolver -1) em vez de copiar memoria do kernel
    mov     rax, 4          ; read
    mov     rdi, 3          ; fd arbitrario: o ponteiro falha primeiro
    mov     rsi, 0x10       ; abaixo de USER_BASE
    mov     rdx, 8
    syscall
    cmp     rax, -1
    jne     validacao_ruim
    mov     rax, 1
    mov     rdi, 1
    lea     rsi, [msgval]
    mov     rdx, msgvallen
    syscall
    jmp     fim

validacao_ruim:
    mov     rax, 1
    mov     rdi, 1
    lea     rsi, [msgbad]
    mov     rdx, msgbadlen
    syscall

fim:
    ; exit(0)
    mov     rax, 0
    xor     edi, edi
    syscall

halt:
    hlt
    jmp     halt

msg:    db      "ola do ring 3!", 10
msglen  equ     $ - msg
msg2:   db      "acordei depois de dormir", 10
msg2len equ     $ - msg2
msgerro:db      "nao consegui abrir o arquivo", 10
msgerrolen equ  $ - msgerro
caminho:db      "/bemvindo.txt", 0
msgval: db      "ponteiro ruim recusado (ok)", 10
msgvallen equ   $ - msgval
msgbad: db      "VALIDACAO FALHOU: kernel aceitou ponteiro invalido", 10
msgbadlen equ   $ - msgbad
buf:    resb    64