// Simulation probe. Destructive to the LAST sector of Bank 2. Do not flash to a board.
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
#define DEST ((volatile uint32_t *)0x081ffff0u)
void SystemInit(void) { SCB->VTOR = FLASH_BASE; }
void FLASH_IRQHandler(void) {
    uint32_t status=FLASH->NSSR;
    FLASH->NSCCR=status;
    LOG[1] |= status;
    ++LOG[2];
}
static void wait_irq(unsigned n) {
    while (LOG[2]<n) __WFI();
}
int main(void) {
    if (RCC->RSR & RCC_RSR_SFTRSTF) {
        LOG[6]=DEST[0];
        LOG[7]=FLASH->NSCR;
        LOG[8]=((unsigned (*)(void))((uintptr_t)DEST | 1u))();
        LOG[9]=1;
        __BKPT(0);
        for (;;) {}
    }
    for (unsigned i=0;i<10;i++) LOG[i]=0;
    FLASH->NSKEYR=0x45670123;
    FLASH->NSKEYR=0xcdef89ab;
    NVIC_EnableIRQ(FLASH_IRQn);
    FLASH->NSCR=FLASH_CR_EOPIE | FLASH_CR_SER | FLASH_CR_BKSEL | (127u<<FLASH_CR_SNB_Pos) | FLASH_CR_START;
    LOG[0]=FLASH->NSSR;
    wait_irq(1);
    FLASH->NSCR=FLASH_CR_EOPIE | FLASH_CR_PG;
    DEST[0]=0x4770202au; // movs r0,#42 ; bx lr
    LOG[3]=FLASH->NSSR;
    DEST[1]=123;
    DEST[2]=456;
    DEST[3]=789;
    LOG[4]=FLASH->NSSR;
    wait_irq(2);
    LOG[5]=DEST[3];
    NVIC_SystemReset();
}
