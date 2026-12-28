// Non-secure H563 boot observations. No vendor clock setup or debug writes.
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)

void SystemInit(void) {
    LOG[0] = RCC->CR;
    LOG[1] = RCC->CFGR1;
    LOG[2] = FLASH->ACR;
    LOG[3] = SCB->CPUID;
    LOG[4] = DBGMCU->IDCODE;
    LOG[5] = *(volatile const uint32_t *)FLASHSIZE_BASE;
    LOG[6] = MPU->TYPE;
    LOG[7] = SCnSCB->ICTR;
    LOG[8] = SysTick->CALIB;
    LOG[9] = FPU->MVFR0;
    LOG[10] = FPU->MVFR1;
    LOG[11] = FPU->MVFR2;
    LOG[12] = SCB->ID_PFR[0];
    LOG[13] = SCB->ID_PFR[1];
    SCB->VTOR = FLASH_BASE;
}

void SysTick_Handler(void) { ++LOG[15]; }
int main(void) {
    LOG[15] = 0;
    LOG[14] = SysTick_Config(32000u) ? 0 : 0x563ca11b;
    // Busy loop so the AHB debug port can observe the counter without halting.
    for (;;) __NOP();
}
