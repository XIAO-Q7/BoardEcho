// Isolate RTC write protection from the calendar driver and from DBGMCU.
// Dedicated test board only. No calendar, backup-register or option changes.
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
void SystemInit(void) { SCB->VTOR = FLASH_BASE; }
int main(void) {
    RCC->APB3ENR |= RCC_APB3ENR_RTCAPBEN;
    PWR->DBPCR = PWR_DBPCR_DBP;
    while (!(PWR->DBPCR & PWR_DBPCR_DBP)) {}
    RCC->BDCR |= RCC_BDCR_LSION;
    while (!(RCC->BDCR & RCC_BDCR_LSIRDY)) {}
    if (!(RCC->BDCR & RCC_BDCR_RTCSEL))
        RCC->BDCR |= RCC_BDCR_RTCSEL_1 | RCC_BDCR_RTCEN;
    RTC->WPR = 0xca;
    RTC->WPR = 0x53;
    RTC->CR &= ~(RTC_CR_ALRAE | RTC_CR_ALRAIE | RTC_CR_ALRBE | RTC_CR_ALRBIE | RTC_CR_WUTE | RTC_CR_WUTIE);
    while (!(RTC->ICSR & RTC_ICSR_WUTWF)) {}
    RTC->WPR = 0xff;
    RTC->ALRMAR = 0x01000101;
    RTC->ALRMASSR = 0x33;
    RTC->ALRMBR = 0x01000102;
    RTC->ALRMBSSR = 0x44;
    RTC->WUTR = 0x1234;
    LOG[0] = RTC->ALRMAR;
    LOG[1] = RTC->ALRMASSR;
    LOG[2] = RTC->ALRMBR;
    LOG[3] = RTC->ALRMBSSR;
    LOG[4] = RTC->WUTR;
    const uint32_t enables = RTC_CR_ALRAE | RTC_CR_ALRAIE | RTC_CR_ALRBE | RTC_CR_ALRBIE | RTC_CR_WUTE | RTC_CR_WUTIE;
    RTC->CR |= enables;
    LOG[5] = RTC->CR & enables;
    RTC->ALRMAR = 0x01000202;
    LOG[6] = RTC->ALRMAR;
    RTC->CR &= ~enables;
    LOG[7] = RTC->CR & enables;
    PWR->DBPCR = 0;
    RTC->ALRMAR = 0x01000303;
    LOG[8] = RTC->ALRMAR;
    LOG[9] = 1;
    for (;;) __NOP();
}
