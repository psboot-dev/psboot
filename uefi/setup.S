/* Real-mode setup (SYSLINUX, GRUB linux16, QEMU -kernel): build boot_params
 * with an int 15h e820 map, then enter the 32-bit entry at code32_start.
 * Started from a disk's MBR (psboot_bios copies bytes 0 to 0x1b7 there,
 * with the shim's first sector in lba), the shim loads itself: disk below. */
	.code16
	.text
	.globl _start
_start:
	/* The MBR: the shim's first 16 sectors to 0x9000:0, then disk. */
	ljmp	$0x07c0, $1f
1:	xor	%ax, %ax
	mov	%ax, %ss
	mov	$0x7c00, %sp
	mov	%cs, %ax
	mov	%ax, %ds
	mov	$dap, %si
	mov	$16, %cx
	call	read
	jc	fail
	mov	lba, %eax
	mov	lba + 4, %ebx
	ljmp	$0x9000, $disk
fail:	mov	$msg, %si
2:	lodsb
	test	%al, %al
	jz	3f
	mov	$0x0e, %ah
	xor	%bx, %bx
	int	$0x10
	jmp	2b
3:	hlt
	jmp	3b
/* cx sectors by the packet si, from the drive dl, in three tries, the drive
 * reset after each: a BIOS may change the packet's count and any register.
 * Carry: not read. */
read:	mov	$3, %bx
1:	mov	%cx, 2(%si)
	pushal
	mov	$0x42, %ah
	int	$0x13
	popal
	jnc	2f
	pushal
	xor	%ax, %ax
	int	$0x13
	popal
	dec	%bx
	jnz	1b
	stc
2:	ret
msg:	.asciz	"psboot: cannot read the shim\r\n"
	.org	0x1a8
dap:	.byte	16, 0
	.word	16, 0, 0x9000
lba:	.quad	0
	.org 0x1f1
	.byte 5				/* setup_sects */
	.word 0				/* root_flags */
	.long 0				/* syssize (psboot-build bzimage) */
	.word 0, 0, 0			/* ram_size, vid_mode, root_dev */
	.word 0xaa55
	.byte 0xeb, start16 - 1f	/* 0x200 */
1:	.ascii "HdrS"
	.word 0x020f
	.long 0				/* realmode_swtch */
	.word 0, 0			/* start_sys_seg, kernel_version */
	.byte 0				/* type_of_loader */
	.byte 1				/* loadflags: LOADED_HIGH */
	.word 0x8000			/* setup_move_size */
	.long 0x100000			/* code32_start */
	.long 0, 0, 0			/* ramdisk_image, ramdisk_size, bootsect_kludge */
	.word 0				/* heap_end_ptr */
	.byte 0, 0			/* ext_loader_ver, ext_loader_type */
	.long 0				/* cmd_line_ptr */
	.long 0x7fffffff		/* initrd_addr_max */
	.long 0x200000			/* kernel_alignment */
	.byte 1				/* relocatable_kernel */
	.byte 21			/* min_alignment */
	.word 0x23			/* xloadflags: KERNEL_64 | ABOVE_4G | 5LEVEL */
	.long 2047			/* cmdline_size */
	.long 0				/* hardware_subarch */
	.quad 0				/* hardware_subarch_data */
	.long 0, 0			/* payload_offset, payload_length */
	.quad 0				/* setup_data */
	.quad 0x1000000			/* pref_address */
	.long 0				/* init_size (psboot-build bzimage) */
	.long 0, 0			/* handover_offset, kernel_info_offset */

#define BP 0x1000			/* boot_params, relative to the setup segment */
start16:
	cli
	cld
	mov	%ds, %ax
	mov	%ax, %es
	mov	%ax, %ss
	mov	$0x3000, %sp
	sti
	/* boot_params: zero, header from the loader */
	mov	$BP, %di
	xor	%ax, %ax
	mov	$0x800, %cx
	rep stosw
	mov	$0x1f1, %si
	mov	$BP + 0x1f1, %di
	mov	$0x290 - 0x1f1, %cx
	rep movsb
	/* int 15h e820 */
	xor	%ebx, %ebx
	mov	$BP + 0x2d0, %di
2:	mov	$0xe820, %eax
	mov	$0x534d4150, %edx
	mov	$20, %ecx
	int	$0x15
	jc	3f
	cmp	$0x534d4150, %eax
	jne	3f
	incb	BP + 0x1e8
	add	$20, %di
	test	%ebx, %ebx
	jz	3f
	cmpb	$128, BP + 0x1e8
	jb	2b
3:	cmpb	$0xff, 0x210
	jne	4f
	call	vesa
4:	cli
	in	$0x92, %al		/* fast A20 */
	or	$2, %al
	and	$0xfe, %al
	out	%al, $0x92
	/* patch GDT base and far jump with the segment's physical address */
	xor	%ebx, %ebx
	mov	%ds, %bx
	shl	$4, %ebx
	lea	gdt(%ebx), %eax
	mov	%eax, gdt_desc + 2
	lea	pm32(%ebx), %eax
	mov	%eax, jmpvec
	lgdtl	gdt_desc
	mov	%cr0, %eax
	or	$1, %al
	mov	%eax, %cr0
	.byte 0x66, 0xea		/* ljmpl $0x10, pm32 */
jmpvec:	.long 0
	.word 0x10

	.code32
pm32:
	mov	$0x18, %eax
	mov	%eax, %ds
	mov	%eax, %es
	mov	%eax, %ss
	mov	%eax, %fs
	mov	%eax, %gs
	lea	BP(%ebx), %esi
	jmp	*0x214(%esi)		/* code32_start */

	.balign 8
gdt:	.quad 0, 0
	.quad 0x00cf9a000000ffff	/* 0x10: 32-bit code */
	.quad 0x00cf92000000ffff	/* 0x18: data */
gdt_desc:
	.word 4 * 8 - 1
	.long 0

/* From the MBR, at 0x9000:0 with the boot sector and this setup: ebx:eax =
 * the shim's first LBA, dl = the drive. Reads the 32-bit part through a
 * buffer at 0x10000 to code32_start, then psboot.efi (int 15h 87h copies above 1 MiB). */
	.code16
#define BUF 0x1000			/* its segment */
disk:
	cli
	mov	%cs, %cx
	mov	%cx, %ds
	mov	%cx, %es
	mov	%cx, %ss
	mov	$0x3000, %sp
	sti
	movzbl	0x1f1, %ecx		/* setup_sects */
	inc	%ecx
	add	%ecx, %eax
	adc	$0, %ebx
	mov	0x1f4, %ebp		/* syssize: 16-byte units, to sectors */
	add	$31, %ebp
	shr	$5, %ebp
	mov	0x214, %edi		/* code32_start */
	call	load
	jc	fail
	mov	0x218, %edi		/* ramdisk_image: psboot.efi, by its extents */
	mov	$extents, %si
1:	mov	8(%si), %ebp
	test	%ebp, %ebp
	jz	2f
	mov	(%si), %eax
	mov	4(%si), %ebx
	push	%si
	call	load
	pop	%si
	jc	2f			/* what is there then is not it: efi_crc= */
	add	$12, %si
	cmp	$extents + 42 * 12, %si
	jb	1b
2:	movb	$0xff, 0x210		/* type_of_loader */
	cmpb	$0, cmdline
	je	start16
	xor	%eax, %eax
	mov	%ds, %ax
	shl	$4, %eax
	add	$cmdline, %eax
	mov	%eax, 0x228		/* cmd_line_ptr */
	jmp	start16

/* %ebp sectors from ebx:eax on, of the drive dl, to %edi, which it leaves
 * after them; carry: not read. */
load:
	mov	%eax, dlba
	mov	%ebx, dlba + 4
1:	mov	$64, %ecx
	cmp	%ecx, %ebp
	jae	2f
	mov	%ebp, %ecx
2:	mov	$ddap, %si
	call	read
	jc	3f
	mov	%edi, %eax		/* the copy's destination */
	mov	%ax, mgdt + 0x1a
	shr	$16, %eax
	mov	%al, mgdt + 0x1c
	mov	%ah, mgdt + 0x1f
	mov	$mgdt, %si
	pushal
	shl	$8, %cx			/* words */
	mov	$0x87, %ah
	int	$0x15
	popal
	jc	3f
	add	%ecx, dlba
	adcl	$0, dlba + 4
	sub	%ecx, %ebp
	shl	$9, %ecx
	add	%ecx, %edi
	test	%ebp, %ebp
	jnz	1b
3:	ret

	.balign 4
ddap:	.byte	16, 0
	.word	0
	.word	0, BUF
dlba:	.quad	0
mgdt:	.quad	0, 0
	.word	0xffff			/* source: BUF */
	.byte	0, 0, BUF >> 12, 0x93, 0, 0
	.word	0xffff			/* destination, set above */
	.byte	0, 0, 0, 0x93, 0, 0
	.quad	0, 0

/* From the MBR nothing has set a mode, and psboot's menu needs a framebuffer: the
 * largest one of 32 bits a pixel within the display's own (EDID; else 1024x768),
 * into boot_params' screen_info. */
#define VI 0x3000			/* VbeInfoBlock */
#define MI 0x3200			/* ModeInfoBlock */
#define EDID 0x3300
#define WIDTH 0x3400
#define HEIGHT 0x3402
#define MODE 0x3404
#define AREA 0x3408
vesa:
	movl	$0x32454256, VI		/* "VBE2" */
	mov	$0x4f00, %ax
	mov	$VI, %di
	int	$0x10
	cmp	$0x4f, %ax
	jne	9f
	movl	$768 << 16 | 1024, WIDTH
	movl	$0, AREA
	mov	$0x4f15, %ax
	mov	$1, %bx
	xor	%cx, %cx
	xor	%dx, %dx
	mov	$EDID, %di
	int	$0x10
	cmp	$0x4f, %ax
	jne	1f
	cmpw	$0, EDID + 54		/* the first detailed timing's clock */
	je	1f
	mov	EDID + 56, %al
	mov	EDID + 58, %ah
	shr	$4, %ah
	mov	%ax, WIDTH
	mov	EDID + 59, %al
	mov	EDID + 61, %ah
	shr	$4, %ah
	mov	%ax, HEIGHT
1:	lfs	VI + 14, %si
2:	mov	%fs:(%si), %cx
	add	$2, %si
	cmp	$0xffff, %cx
	je	3f
	call	mode
	jne	2b
	mov	MI, %al			/* there, color, graphics, linear */
	and	$0x99, %al
	cmp	$0x99, %al
	jne	2b
	cmpb	$32, MI + 25
	jne	2b
	cmpb	$6, MI + 27		/* direct color */
	jne	2b
	movzwl	MI + 18, %eax
	cmp	WIDTH, %ax
	ja	2b
	movzwl	MI + 20, %ebx
	cmp	HEIGHT, %bx
	ja	2b
	imul	%ebx, %eax
	cmp	AREA, %eax
	jbe	2b
	mov	%eax, AREA
	mov	%cx, MODE
	jmp	2b
3:	cmpl	$0, AREA
	je	9f
	mov	MODE, %cx
	call	mode
	jne	9f
	mov	%cx, %bx
	or	$0x4000, %bx
	mov	$0x4f02, %ax
	int	$0x10
	cmp	$0x4f, %ax
	jne	9f
	mov	MI + 18, %eax		/* width, height */
	mov	%eax, BP + 0x12
	movw	$32, BP + 0x16
	mov	MI + 40, %eax
	mov	%eax, BP + 0x18
	movzwl	VI + 18, %eax		/* memory, in 64 KiB */
	mov	%eax, BP + 0x1c
	mov	MI + 16, %ax
	cmpb	$3, VI + 5
	jb	4f
	mov	MI + 50, %ax
4:	mov	%ax, BP + 0x24
	mov	MI + 31, %eax		/* red, green, blue, reserved: size, position */
	mov	%eax, BP + 0x26
	mov	MI + 35, %eax
	mov	%eax, BP + 0x2a
	movb	$0x23, BP + 0x0f		/* VIDEO_TYPE_VLFB */
9:	ret

/* The mode cx's ModeInfoBlock; ne: none. */
mode:	push	%cx
	push	%si
	push	%fs
	mov	$0x4f01, %ax
	mov	$MI, %di
	int	$0x10
	pop	%fs
	pop	%si
	pop	%cx
	cmp	$0x4f, %ax
	ret

	.org 4 * 512
/* psboot.efi on the disk (psboot_bios), up to 42: first LBA, sectors (4
 * bytes; 0: no more). */
extents:
	.org 5 * 512
/* The kernel command line from the MBR, NUL-terminated. Lines after it are for uboot-shim
 * (efi_crc=) and U-Boot's environment (bootopt=). */
cmdline:
	.org 6 * 512
