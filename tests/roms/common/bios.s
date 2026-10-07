# BIOS calls for Fig's test EXEs (MIT): each jumps through the A0h/B0h/C0h vector with the
# function number in t1, leaving a0-a3 and the caller's stack (varargs) untouched.
	.set noreorder
	.text

.macro BIOS name, vec, num
	.global \name
	.type \name, @function
\name:
	li	$t2, \vec
	jr	$t2
	li	$t1, \num
.endm

	BIOS bios_printf,	0xa0, 0x3f
	BIOS bios_todigit,	0xa0, 0x0a
	BIOS bios_strtol,	0xa0, 0x0d
	BIOS bios_atoi,		0xa0, 0x10
	BIOS bios_setjmp,	0xa0, 0x13
	BIOS bios_longjmp,	0xa0, 0x14
	BIOS bios_strcmp,	0xa0, 0x17
	BIOS bios_strcpy,	0xa0, 0x19
	BIOS bios_strlen,	0xa0, 0x1b
	BIOS bios_strchr,	0xa0, 0x1e
	BIOS bios_strpbrk,	0xa0, 0x20
	BIOS bios_strstr,	0xa0, 0x24
	BIOS bios_toupper,	0xa0, 0x25
	BIOS bios_memcpy,	0xa0, 0x2a
	BIOS bios_memset,	0xa0, 0x2b
	BIOS bios_memcmp,	0xa0, 0x2d
	BIOS bios_rand,		0xa0, 0x2f
	BIOS bios_srand,	0xa0, 0x30
	BIOS bios_malloc,	0xa0, 0x33
	BIOS bios_free,		0xa0, 0x34
	BIOS bios_InitHeap,	0xa0, 0x39
	BIOS bios_GetSystemInfo, 0xa0, 0xb4

# syscall(n): a0 = n.
	.global bios_syscall
	.type bios_syscall, @function
bios_syscall:
	syscall 0
	jr	$ra
	nop

# A BREAK opcode, then return (the unresolved-exception handler under test skips it).
	.global do_break
	.type do_break, @function
do_break:
	break 0
	jr	$ra
	nop
