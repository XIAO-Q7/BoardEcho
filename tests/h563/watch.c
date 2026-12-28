// Two watchdog resets, with EWI and legal refresh before starvation.
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
void SystemInit(void) { SCB->VTOR=FLASH_BASE; }
void WWDG_IRQHandler(void) {
    WWDG->SR = 0;
    if (++LOG[1] == 1) WWDG->CR=0x43;
}
void IWDG_IRQHandler(void) {
    IWDG->EWCR |= IWDG_EWCR_EWIC;
    if (++LOG[3] == 1) IWDG->KR=0xaaaa;
}
int main(void) {
    uint32_t cause=RCC->RSR;
    RCC->RSR |= RCC_RSR_RMVF;
    if (cause & RCC_RSR_IWDGRSTF) {
        LOG[4]=cause;
        LOG[5]=RCC->RSR;
        LOG[6]=1;
        __BKPT(0);
    } else if (cause & RCC_RSR_WWDGRSTF) {
        LOG[2]=cause;
        NVIC_EnableIRQ(IWDG_IRQn);
        IWDG->KR=0xcccc;
        IWDG->KR=0x5555;
        IWDG->PR=0;
        IWDG->RLR=8;
        IWDG->EWCR=IWDG_EWCR_EWIE | 4;
        while (IWDG->SR & 15) {}
        IWDG->KR=0xaaaa;
    } else {
        for(int i=0;i<7;i++) LOG[i]=0;
        LOG[0]=cause;
        RCC->APB1LENR |= RCC_APB1LENR_WWDGEN;
        NVIC_EnableIRQ(WWDG_IRQn);
        WWDG->CFR=WWDG_CFR_EWI | 0x41;
        WWDG->CR=0xc3;
    }
    for (;;) __WFI();
}
