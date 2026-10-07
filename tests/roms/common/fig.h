// Fig test EXE helpers (MIT). Results are printed through the kernel's printf, one line per
// check ("ok - name" / "FAIL - name: detail"), then a summary line the harness matches.
#pragma once
#include <stdint.h>

extern int fig_passed, fig_failed;

void fig_check(int cond, const char *name, const char *detail, uint32_t got, uint32_t want);
// Each operand is evaluated once (checks call stateful functions like TestEvent).
#define CHECK_EQ(name, got, want)                                  \
	do {                                                           \
		uint32_t got_ = (uint32_t)(got), want_ = (uint32_t)(want); \
		fig_check(got_ == want_, name, #got, got_, want_);         \
	} while (0)
#define CHECK(name, cond)                  \
	do {                                   \
		uint32_t c_ = (cond) != 0;         \
		fig_check(c_, name, #cond, c_, 1); \
	} while (0)

// Prints the summary line: "<suite>: N/M passed".
void fig_done(const char *suite);

// Raw I/O.
static inline uint32_t peek32(uint32_t a) { return *(volatile uint32_t *)a; }
static inline void poke32(uint32_t a, uint32_t v) { *(volatile uint32_t *)a = v; }
static inline uint16_t peek16(uint32_t a) { return *(volatile uint16_t *)a; }
static inline void poke16(uint32_t a, uint16_t v) { *(volatile uint16_t *)a = v; }

// The BIOS printf (A(3Fh)), as test programs on hardware log through it.
int bios_printf(const char *fmt, ...);

// Direct BIOS calls (bios.s).
int bios_todigit(int c);
long bios_strtol(const char *s, char **end, int base);
int bios_atoi(const char *s);
int bios_setjmp(uint32_t *buf);
void bios_longjmp(uint32_t *buf, int v);
int bios_strcmp(const char *a, const char *b);
char *bios_strcpy(char *d, const char *s);
int bios_strlen(const char *s);
char *bios_strchr(const char *s, int c);
char *bios_strpbrk(const char *s, const char *list);
char *bios_strstr(const char *s, const char *sub);
int bios_toupper(int c);
void *bios_memcpy(void *d, const void *s, int n);
void *bios_memset(void *d, int c, int n);
int bios_memcmp(const void *a, const void *b, int n);
int bios_rand(void);
void bios_srand(uint32_t s);
void *bios_malloc(int n);
void bios_free(void *p);
void bios_InitHeap(void *p, int n);
int bios_GetSystemInfo(int i);
int bios_syscall(int n);
void do_break(void);
