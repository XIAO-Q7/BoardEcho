// LSI clock, RTC wakeup + LPTIM, then software reboot. No SysTick.
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
void SystemInit(void){SCB->VTOR=FLASH_BASE;}
void RTC_IRQHandler(void){
    LOG[1]=RTC->MISR;
    RTC->SCR=RTC_SCR_CWUTF;
    RTC->CR=0;
}
void LPTIM1_IRQHandler(void){
    LOG[2]=LPTIM1->ISR;
    LPTIM1->ICR=LPTIM_ICR_ARRMCF;
    LPTIM1->CR=0;
}
int main(void){
    RCC->APB3ENR |= RCC_APB3ENR_RTCAPBEN | RCC_APB3ENR_LPTIM1EN;
    if (RCC->RSR & RCC_RSR_SFTRSTF) {
        LOG[3]=TAMP->BKP1R;
        TAMP->BKP1R=0;
        LOG[4]=TAMP->BKP1R;
        PWR->DBPCR=1;
        RCC->BDCR=RCC_BDCR_VSWRST;
        RCC->BDCR=0;
        LOG[5]=TAMP->BKP1R;
        LOG[6]=1;
        __BKPT(0);
        for (;;) {}
    }
    for (int i=0;i<7;i++) LOG[i]=0;
    PWR->DBPCR=1;
    RCC->BDCR=RCC_BDCR_LSION;
    while (!(RCC->BDCR & RCC_BDCR_LSIRDY)) {}
    RCC->BDCR |= RCC_BDCR_RTCSEL_1 | RCC_BDCR_RTCEN;
    TAMP->BKP1R=0x13572468;
    RTC->WPR=0xca;
    RTC->WPR=0x53;
    while (!(RTC->ICSR & RTC_ICSR_WUTWF)) {}
    RTC->WUTR=3;
    NVIC_EnableIRQ(RTC_IRQn);
    RTC->CR=RTC_CR_WUTE | RTC_CR_WUTIE;
    RCC->CCIPR2=RCC_CCIPR2_LPTIM1SEL_2;
    LPTIM1->CR=1;
    LPTIM1->ARR=15;
    LPTIM1->DIER=LPTIM_DIER_ARRMIE;
    NVIC_EnableIRQ(LPTIM1_IRQn);
    LPTIM1->CR|=LPTIM_CR_CNTSTRT;
    while (!LOG[1] || !LOG[2]) {LOG[0]++; __WFI();}
    NVIC_SystemReset();
}
