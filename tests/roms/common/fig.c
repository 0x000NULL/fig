// Fig test EXE helpers (MIT).
#include "fig.h"

int fig_passed, fig_failed;

void fig_check(int cond, const char *name, const char *detail, uint32_t got, uint32_t want) {
	if (cond) {
		fig_passed++;
		bios_printf("ok - %s\n", name);
	} else {
		fig_failed++;
		bios_printf("FAIL - %s: %s = %08x, want %08x\n", name, detail, got, want);
	}
}

void fig_done(const char *suite) {
	bios_printf("%s: %d/%d passed\n", suite, fig_passed, fig_passed + fig_failed);
}
