// Independent timing observations on nonsecure H563, no RTOS or HAL delays.
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
#define REG(x) (*(volatile uint32_t *)(x))
void SystemInit(void) { SCB->VTOR=FLASH_BASE; }
static volatile unsigned count, stamp;
void TIM6_IRQHandler(void) {
    stamp=DWT->CYCCNT;
    TIM6->SR=0;
    count++;
}
#define GAP(s) do { TIM6->EGR=1; __asm volatile(s ::: "memory"); TIM6->SR=0; \
    __asm volatile(".rept 24\n nop\n .endr" ::: "memory"); \
    LOG[k++]=TIM6->SR & 1; TIM6->SR=0; __DSB(); } while(0)
int main(void) {
    RCC->APB1LENR |= RCC_APB1LENR_TIM6EN;
    RCC->AHB1ENR |= RCC_AHB1ENR_GPDMA1EN;
    CoreDebug->DEMCR |= CoreDebug_DEMCR_TRCENA_Msk;
    DWT->CYCCNT=0; DWT->CTRL |= 1;
    TIM6->PSC=63; TIM6->ARR=2999;
    unsigned k=0;
    for(unsigned u=0;u<2;u++) {
        TIM6->CR1=u ? TIM_CR1_URS : 0;
        GAP(""); GAP("nop"); GAP("nop\nnop"); GAP("nop\nnop\nnop");
        GAP(".rept 8\n nop\n .endr"); GAP("dsb");
    }
    TIM6->CR1=0;
    TIM6->EGR=1; TIM6->SR=0; TIM6->DIER=1;
    NVIC_EnableIRQ(TIM6_IRQn);
    for(unsigned j=0;j<64;j++) __NOP();
    LOG[k++]=count;
    TIM6->DIER=0; TIM6->SR=0;
    for(unsigned j=0;j<4;j++) {
        unsigned t=DWT->CYCCNT;
        NVIC_SetPendingIRQ(TIM6_IRQn);
        __DSB(); __ISB();
        LOG[k++]=stamp-t;
    }
    for(unsigned bank=0;bank<2;bank++) {
        for(unsigned len=256;len<=1024;len*=2) {
            REG(0x4002005c)=0x7f00; REG(0x40020090)=0xa000a; REG(0x40020094)=512;
            REG(0x40020098)=len; REG(0x4002009c)=0x20001000;
            REG(0x400200a0)=bank ? 0x20050000 : 0x20002000;
            unsigned t=DWT->CYCCNT;
            REG(0x40020064)=1;
            while(!(REG(0x40020060)&256)) {}
            LOG[k++]=DWT->CYCCNT-t;
        }
    }
    LOG[k]=1;
    __BKPT(0);
    for(;;) __NOP();
}
