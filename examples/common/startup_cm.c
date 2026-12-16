/* Minimal freestanding startup for Cortex-M4/M33 examples (Apache-2.0 / MIT). */
#include <stdint.h>

extern uint32_t _sidata, _sdata, _edata, _sbss, _ebss, _estack;
extern int main(void);

void __attribute__((weak)) default_handler(void) {
    for (;;) __asm__ volatile("nop");
}

void __attribute__((weak)) svc_handler(void)     { default_handler(); }
void __attribute__((weak)) pendsv_handler(void)  { default_handler(); }
void __attribute__((weak)) systick_handler(void) { default_handler(); }

void reset_handler(void) {
    uint32_t *src = &_sidata;
    uint32_t *dst = &_sdata;
    while (dst < &_edata) *dst++ = *src++;
    for (dst = &_sbss; dst < &_ebss; dst++) *dst = 0u;
    (void)main();
    for (;;) __asm__ volatile("nop");
}

__attribute__((used, section(".vectors")))
const uintptr_t vectors[16] = {
    (uintptr_t)&_estack,
    (uintptr_t)reset_handler,
    (uintptr_t)default_handler, /* NMI */
    (uintptr_t)default_handler, /* HardFault */
    (uintptr_t)default_handler, /* MemManage */
    (uintptr_t)default_handler, /* BusFault */
    (uintptr_t)default_handler, /* UsageFault */
    0, 0, 0, 0,
    (uintptr_t)svc_handler,     /* SVCall */
    (uintptr_t)default_handler, /* DebugMon */
    0,
    (uintptr_t)pendsv_handler,  /* PendSV */
    (uintptr_t)systick_handler, /* SysTick */
};
