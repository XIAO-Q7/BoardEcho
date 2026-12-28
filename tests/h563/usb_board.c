// H563ZI board support for the upstream, unmodified TinyUSB device examples.
#include "stm32h563xx.h"
#include "tusb.h"
static volatile uint32_t ticks;
void SystemInit(void){SCB->VTOR=FLASH_BASE;SCB->CPACR |= 0xfu<<20;}
void board_init(void){
    RCC->CR |= RCC_CR_HSI48ON;
    while (!(RCC->CR & RCC_CR_HSI48RDY)) {}
    RCC->CCIPR4 |= RCC_CCIPR4_USBSEL;
    PWR->USBSCR |= PWR_USBSCR_USB33DEN;
    while (!(PWR->VMSR & PWR_VMSR_USB33RDY)) {}
    PWR->USBSCR |= PWR_USBSCR_USB33SV;
    RCC->AHB2ENR |= RCC_AHB2ENR_GPIOAEN | RCC_AHB2ENR_GPIOBEN;
    GPIOB->MODER=(GPIOB->MODER & ~3u)|1;
    RCC->APB2ENR |= RCC_APB2ENR_USBEN;
    SysTick_Config(64000);
}
void SysTick_Handler(void){++ticks;}
uint32_t board_millis(void){return ticks;}
void board_led_write(bool on){GPIOB->BSRR=on?1u:1u<<16;}
void USB_DRD_FS_IRQHandler(void){tud_int_handler(0);}
