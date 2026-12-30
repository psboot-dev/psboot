# A Multiboot 1 kernel for tests/direct.sh and tests/qemu.sh: it says on the serial port what its command line is, and
# turns QEMU's q35 or pc off.
    .set FLAGS, 2 # wants the memory's size, and with it the information
    .align 4
    .long 0x1badb002, FLAGS, -(0x1badb002 + FLAGS)
    .globl _start
_start:
    mov $0x3f8, %dx
    mov $before, %esi
    call print
    mov 16(%ebx), %esi # cmdline
    call print
    mov $after, %esi
    call print
    mov $0x2000, %ax # S5 to PM1a_CNT, where OVMF has it
    mov $0x604, %dx
    outw %ax, %dx
    mov $0xb004, %dx
    outw %ax, %dx
1:  hlt
    jmp 1b
2:  outb %al, %dx
print:
    lodsb
    test %al, %al
    jnz 2b
    ret
before: .asciz "\r\nFOUND cmdline="
after: .asciz "\r\nEND\r\n"
