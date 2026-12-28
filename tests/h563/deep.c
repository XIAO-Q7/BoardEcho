// No HAL shortcuts: wake from Stop via RTC, enter Standby and check retention.
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
#define KEEP ((volatile uint32_t *)BKPSRAM_BASE)
void SystemInit(void){SCB->VTOR=FLASH_BASE;}
void RTC_IRQHandler(void){
    RTC->SCR=RTC_SCR_CWUTF;
    RTC->CR=0;
    KEEP[0]++;
}
static void arm(void){
    while (!(RTC->ICSR & RTC_ICSR_WUTWF)) {}
    RTC->WUTR=5;
    RTC->CR=RTC_CR_WUTE|RTC_CR_WUTIE;
    NVIC_EnableIRQ(RTC_IRQn);
    SCB->SCR=SCB_SCR_SLEEPDEEP_Msk;
    __DSB();__WFI();
}
int main(void){
    RCC->APB3ENR |= RCC_APB3ENR_RTCAPBEN;
    RCC->AHB1ENR |= RCC_AHB1ENR_BKPRAMEN | RCC_AHB1ENR_RAMCFGEN;
    PWR->DBPCR=1;
    if (PWR->PMSR & PWR_PMSR_SBF) {
        for(int i=0;i<4;i++) LOG[i]=KEEP[i];
        LOG[4]=PWR->PMSR;
        LOG[5]=TAMP->BKP2R;
        LOG[6]=LOG[8];
        LOG[7]=1;
        __BKPT(0);
        for (;;) {}
    }
    PWR->BDCR=PWR_BDCR_BREN;
    while (!(PWR->BDSR & PWR_BDSR_BRRDY)) {}
    LOG[8]=0x73317731;
    RAMCFG_SRAM2->ERKEYR=0xca;
    RAMCFG_SRAM2->ERKEYR=0x53;
    RAMCFG_SRAM2->CR |= RAMCFG_CR_SRAMER;
    while (RAMCFG_SRAM2->ISR & RAMCFG_ISR_SRAMBUSY) {}
    KEEP[3]=LOG[8];
    LOG[8]=0x11118888;
    KEEP[0]=0;
    RCC->BDCR=RCC_BDCR_LSION;
    while (!(RCC->BDCR & RCC_BDCR_LSIRDY)) {}
    RCC->BDCR |= RCC_BDCR_RTCSEL_1 | RCC_BDCR_RTCEN;
    TAMP->BKP2R=0x56789abc;
    RTC->WPR=0xca;RTC->WPR=0x53;
    RCC->CFGR1 |= RCC_CFGR1_STOPWUCK;
    arm();
    KEEP[1]=PWR->PMSR;
    KEEP[2]=(RCC->CFGR1 & RCC_CFGR1_SWS)>>RCC_CFGR1_SWS_Pos;
    PWR->PMCR |= PWR_PMCR_LPMS;
    arm();
    __BKPT(1);
    for (;;) {}
}
