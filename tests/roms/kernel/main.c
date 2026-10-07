// kernel (MIT): Fig's HLE kernel and system checks. Every expected value comes from psx-spx's
// description of the function or register, not from an emulator. Prints one line per check and
// "kernel: N/M passed"; the harness also matches the printf lines against expected.txt.
// Avoids PSn00bSDK's GPU library (its ResetGraph installs its own IRQ hooks): only the kernel's
// default handlers are involved.
#include <stdint.h>
#include <psxapi.h>
#include <psxgpu.h>
#include "fig.h"

#define I_STAT 0x1F801070
#define I_MASK 0x1F801074
#define DPCR 0x1F8010F0
#define DICR 0x1F8010F4
#define T2_COUNT 0x1F801120
#define T2_MODE 0x1F801124
#define T2_TARGET 0x1F801128

static void strings(void) {
	CHECK_EQ("strlen", bios_strlen("fig"), 3);
	CHECK_EQ("strlen null", bios_strlen(0), 0);
	CHECK_EQ("strcmp diff", bios_strcmp("abc", "abd"), -1);
	CHECK_EQ("strcmp equal", bios_strcmp("fig", "fig"), 0);
	CHECK_EQ("strcmp null str1", bios_strcmp(0, "a"), -1);
	CHECK_EQ("strcmp null str2", bios_strcmp("a", 0), 1);
	char buf[16];
	CHECK_EQ("strcpy returns dst", (uint32_t)bios_strcpy(buf, "seed"), (uint32_t)buf);
	CHECK_EQ("strcpy copies", bios_strcmp(buf, "seed"), 0);
	CHECK_EQ("strchr", (uint32_t)bios_strchr(buf, 'e'), (uint32_t)(buf + 1));
	CHECK_EQ("strchr nul", (uint32_t)bios_strchr(buf, 0), (uint32_t)(buf + 4));
	// psx-spx bugs, reproduced:
	CHECK_EQ("strstr misses aab in aaab", (uint32_t)bios_strstr("aaab", "aab"), 0);
	static const char xyz[] = "xyz";
	CHECK_EQ("strpbrk no match returns src", (uint32_t)bios_strpbrk(xyz, "q"), (uint32_t)xyz);
	static const uint8_t m1[] = {'a', 'b', 5, 0x10}, m2[] = {'a', 'b', 6, 0x20};
	CHECK_EQ("memcmp returns the byte after the mismatch", bios_memcmp(m1, m2, 4), 0x10 - 0x20);
	CHECK_EQ("memset len 0 returns 0", (uint32_t)bios_memset(buf, 1, 0), 0);
	CHECK_EQ("memcpy returns dst", (uint32_t)bios_memcpy(buf, "ab", 2), (uint32_t)buf);
	CHECK_EQ("todigit 7", bios_todigit('7'), 7);
	CHECK_EQ("todigit b", bios_todigit('b'), 11);
	CHECK_EQ("todigit other", bios_todigit('#'), 9999999);
	CHECK_EQ("toupper", bios_toupper('q'), 'Q');
	char *end = 0;
	static const char num[] = "  -0x1F!";
	CHECK_EQ("strtol hex prefix", bios_strtol(num, &end, 10), -31);
	CHECK_EQ("strtol end", (uint32_t)end, (uint32_t)(num + 7));
	CHECK_EQ("strtol 0b prefix", bios_strtol("0b101", 0, 10), 5);
	CHECK_EQ("strtol o prefix", bios_strtol("o17", 0, 10), 15);
	CHECK_EQ("strtol plus ends", bios_strtol("+5", 0, 10), 0);
	CHECK_EQ("atoi leading 0 is octal", bios_atoi("017"), 15);
	bios_srand(1);
	CHECK_EQ("rand", bios_rand(), ((1u * 0x41C64E6Du + 0x3039u) >> 16) & 0x7FFF);
}

static uint32_t heap[1024];

static void memory(void) {
	bios_InitHeap(heap, sizeof(heap));
	uint8_t *p = bios_malloc(10), *q = bios_malloc(20);
	CHECK("malloc", p != 0 && q != 0 && p != q);
	CHECK_EQ("malloc aligned", (uint32_t)p & 3, 0);
	CHECK("malloc inside the heap", (uint32_t)p >= (uint32_t)heap && (uint32_t)q < (uint32_t)heap + sizeof(heap));
	CHECK("malloc no overlap", q >= p + 12 || p >= q + 20);
	CHECK_EQ("malloc too big", (uint32_t)bios_malloc(0x10000), 0);
	bios_free(p);
	CHECK_EQ("free sets bit 0 of [buf-4]", ((uint32_t *)p)[-1] & 1, 1);
	CHECK_EQ("GetSystemInfo RAM", bios_GetSystemInfo(5), 2048);
	void *b0 = GetB0Table(), *c0 = GetC0Table();
	CHECK("GetB0Table/GetC0Table in RAM", ((uint32_t)b0 & 0x1FFFFFFF) < 0x10000 && ((uint32_t)c0 & 0x1FFFFFFF) < 0x10000);
	CHECK_EQ("A table at 200h", peek32(0x200 + 0x3F * 4) != 0, 1);
	CHECK_EQ("RAM size at 60h", peek32(0x60), 2);
}

static uint32_t jb[12];
static volatile int jumps;

static void jumps_test(void) {
	int v = bios_setjmp(jb);
	if (v == 0) {
		jumps++;
		bios_longjmp(jb, 5);
	}
	CHECK_EQ("setjmp/longjmp", v, 5);
	CHECK_EQ("longjmp once", jumps, 1);
}

static volatile int callbacks;
static void on_event(void) { callbacks++; }

static void events(void) {
	EnterCriticalSection();
	int e = OpenEvent(0xF3000001, 0x0001, EvMdNOINTR, 0);
	ExitCriticalSection();
	CHECK_EQ("OpenEvent handle", (uint32_t)e >> 24, 0xF1);
	CHECK_EQ("TestEvent disabled", TestEvent(e), 0);
	CHECK_EQ("WaitEvent disabled", WaitEvent(e), 0);
	DeliverEvent(0xF3000001, 0x0001);
	CHECK_EQ("disabled events stay", TestEvent(e), 0);
	CHECK_EQ("EnableEvent", EnableEvent(e), 1);
	CHECK_EQ("TestEvent busy", TestEvent(e), 0);
	DeliverEvent(0xF3000001, 0x0002);
	CHECK_EQ("spec must match", TestEvent(e), 0);
	DeliverEvent(0xF3000001, 0x0001);
	CHECK_EQ("TestEvent ready", TestEvent(e), 1);
	CHECK_EQ("TestEvent back to busy", TestEvent(e), 0);
	DeliverEvent(0xF3000001, 0x0001);
	CHECK_EQ("WaitEvent ready", WaitEvent(e), 1);
	DeliverEvent(0xF3000001, 0x0001);
	UnDeliverEvent(0xF3000001, 0x0001);
	CHECK_EQ("UnDeliverEvent", TestEvent(e), 0);
	CHECK_EQ("DisableEvent", DisableEvent(e), 1);
	CHECK_EQ("CloseEvent", CloseEvent(e), 1);

	EnterCriticalSection();
	int c = OpenEvent(0xF3000002, 0x0004, EvMdINTR, on_event);
	ExitCriticalSection();
	EnableEvent(c);
	DeliverEvent(0xF3000002, 0x0004);
	DeliverEvent(0xF3000002, 0x0004);
	CHECK_EQ("callback events run", callbacks, 2);
	CHECK_EQ("callback events never ready", TestEvent(c), 0);
	CloseEvent(c);
}

static volatile int in_thread;
static uint32_t thread_stack[256];

static uint32_t thread_main(void) {
	in_thread = 1;
	ChangeTh(0xFF000000);
	in_thread = 2;
	ChangeTh(0xFF000000);
	return 0;
}

static void threads(void) {
	uint32_t gp;
	__asm__ volatile("move %0, $gp" : "=r"(gp)); // built GPREL: the thread needs our GP
	EnterCriticalSection();
	int t = OpenTh(thread_main, (uint32_t)&thread_stack[254], gp);
	ExitCriticalSection();
	CHECK_EQ("OpenTh handle", (uint32_t)t, 0xFF000001);
	CHECK_EQ("ChangeTh returns 1", ChangeTh(t), 1);
	CHECK_EQ("the thread ran", in_thread, 1);
	ChangeTh(t);
	CHECK_EQ("the thread resumed", in_thread, 2);
	CHECK_EQ("CloseTh", CloseTh(t), 1);
	CHECK_EQ("TCB status at the PCB", ((TCB *)((PCB *)peek32(0x108))->thread)->status, 0x4000);
}

static void critical(void) {
	CHECK_EQ("EnterCriticalSection from enabled", EnterCriticalSection(), 1);
	CHECK_EQ("EnterCriticalSection again", EnterCriticalSection(), 0);
	ExitCriticalSection();
	uint32_t sr;
	__asm__ volatile("mfc0 %0, $12" : "=r"(sr));
	CHECK_EQ("ExitCriticalSection sets IEc and Im2", sr & 0x401, 0x401);
}

static volatile uint32_t vblanks;
static int vblank_func1(void) {
	if (peek32(I_STAT) & peek32(I_MASK) & 1) vblanks++;
	return 0;
}
static INT_RP rp = {0, 0, (uint32_t *)vblank_func1, 0};

static void irqs(void) {
	EnterCriticalSection();
	SysEnqIntRP(0, &rp);
	int ev = OpenEvent(RCntCNT3, 0x0002, EvMdNOINTR, 0);
	EnableEvent(ev);
	poke32(I_MASK, peek32(I_MASK) | 1);
	ExitCriticalSection();
	while (vblanks < 5) {
	}
	CHECK("a chain element sees every VBlank", vblanks >= 5);
	CHECK_EQ("VBlank root counter event", TestEvent(ev), 1);
	EnterCriticalSection();
	SysDeqIntRP(0, &rp);
	CloseEvent(ev);
	ExitCriticalSection();
	uint32_t n = vblanks;
	for (volatile int i = 0; i < 200000; i++) {
	}
	CHECK_EQ("SysDeqIntRP removes it", vblanks, n);
}

static void timers(void) {
	EnterCriticalSection();
	int ev = OpenEvent(RCntCNT2, 0x0002, EvMdNOINTR, 0);
	EnableEvent(ev);
	// Timer 2: system clock / 8, reset at target, IRQ on target, repeat.
	poke16(T2_TARGET, 0x2000);
	poke16(T2_MODE, 0x0200 | 0x0040 | 0x0010 | 0x0008);
	poke32(I_MASK, peek32(I_MASK) | (1 << 6));
	ExitCriticalSection();
	int seen = 0;
	for (int i = 0; i < 2000000 && !seen; i++) seen = TestEvent(ev);
	CHECK_EQ("timer 2 target IRQ delivers F2000002h", seen, 1);
	CHECK("timer 2 counts below its target", peek16(T2_COUNT) <= 0x2000);
	uint16_t mode = peek16(T2_MODE);
	CHECK_EQ("timer mode reads back", mode & 0x3FF, 0x0258);
	CHECK_EQ("EQUF set then cleared by reading", peek16(T2_MODE) & 0x0800, 0);
	EnterCriticalSection();
	poke32(I_MASK, peek32(I_MASK) & ~(1 << 6));
	poke16(T2_MODE, 0);
	CloseEvent(ev);
	ExitCriticalSection();
}

static uint32_t ot[8];

static void dma(void) {
	poke32(DPCR, peek32(DPCR) | 0x08000000); // DMA6 master enable
	poke32(DICR, (1 << 23) | (1 << 22));     // master + channel 6 IRQ enable
	ClearOTagR(ot, 8);
	CHECK_EQ("OTC end marker", ot[0], 0x00FFFFFF);
	CHECK_EQ("OTC links backwards", ot[7], ((uint32_t)&ot[6]) & 0xFFFFFF);
	CHECK_EQ("OTC links backwards 2", ot[3], ((uint32_t)&ot[2]) & 0xFFFFFF);
	CHECK_EQ("DICR channel 6 flag", (peek32(DICR) >> 30) & 1, 1);
	CHECK_EQ("DICR master flag", peek32(DICR) >> 31, 1);
	CHECK_EQ("I_STAT DMA", (peek32(I_STAT) >> 3) & 1, 1);
	poke32(DICR, 0x7F000000); // acknowledge
	CHECK_EQ("DICR acknowledged", peek32(DICR) >> 24, 0);
	poke32(I_STAT, ~(1u << 3));
	CHECK_EQ("D6_CHCR reads 2 when idle", peek32(0x1F8010E8), 2);
}

static volatile int unresolved, syscall_events;

static void on_unresolved(void) {
	TCB *t = ((PCB *)peek32(0x108))->thread;
	unresolved = (t->cop0r13 >> 2) & 0x1F;
	t->cop0r14 += 4; // skip the BREAK
}

static void exceptions(void) {
	uint32_t old = peek32(0x200 + 0x40 * 4);
	EnterCriticalSection();
	poke32(0x200 + 0x40 * 4, (uint32_t)on_unresolved);
	int ev = OpenEvent(HwCPU, 0x1000, EvMdNOINTR, 0);
	EnableEvent(ev);
	int sev = OpenEvent(HwCPU, 0x4000, EvMdNOINTR, 0);
	EnableEvent(sev);
	ExitCriticalSection();
	do_break();
	CHECK_EQ("BREAK reaches A(40h) through the table", unresolved, 9);
	CHECK_EQ("unresolved exception event F0000010h/1000h", TestEvent(ev), 1);
	bios_syscall(4);
	CHECK_EQ("SYS(04h) delivers F0000010h/4000h", TestEvent(sev), 1);
	EnterCriticalSection();
	poke32(0x200 + 0x40 * 4, old);
	CloseEvent(ev);
	CloseEvent(sev);
	ExitCriticalSection();
}

static void printf_formats(void) {
	// Expected text (expected.txt) follows psx-spx "Printf" rules.
	bios_printf("fmt [%5d][%-5d][%05x][%+d][%#X][%s][%c][%3.2s][%o]\n", 42, 42, 0xBEE, 7, 0xF16, "fig", '!', "seed", 8);
}

int main(void) {
	bios_printf("\nfig kernel test\n");
	strings();
	memory();
	jumps_test();
	events();
	threads();
	critical();
	irqs();
	timers();
	dma();
	exceptions();
	printf_formats();
	fig_done("kernel");
	for (;;) {
	}
	return 0;
}
