#include <stdint.h>
#include "stm32h563xx.h"

static volatile uint32_t initialized = 0x543210ab;
static volatile uint32_t cleared;
static volatile uint32_t ticks;
static volatile float factor = 1.5f;

void SystemInit(void) {
    SCB->CPACR |= 0xfu << 20;
    SCB->VTOR = FLASH_BASE;
}
void SysTick_Handler(void) { ++ticks; }
static __attribute__((noinline)) float mul(float a, float b) { return a * b; }

int main(void) {
    volatile uint32_t *log = (volatile uint32_t *)SRAM2_BASE;
    volatile uint32_t *buffer = (volatile uint32_t *)SRAM3_BASE;
    log[0] = initialized;
    log[1] = cleared;
    log[2] = *(volatile uint16_t *)FLASHSIZE_BASE;
    log[3] = SCB->VTOR;
    *buffer = (uint32_t)mul(factor, 28.0f);
    log[4] = *buffer;
    SysTick_Config(1024);
    while (ticks < 3) __WFI();
    log[5] = ticks;
    __BKPT(0);
    for (;;) __WFI();
}
