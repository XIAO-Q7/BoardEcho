// STM32H563ZIT6 at reset HSI. GPIO AF, full-duplex SPI DMA, I2C repeated START.
// The fixture only records observations. The host checks identities and disconnects.
#include <stdint.h>
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
#define DR8(x) (*(volatile uint8_t *)&(x))
static uint8_t command[4] = {0x9f, 0, 0, 0};
static volatile uint8_t result[4];

void SystemInit(void) { SCB->VTOR = FLASH_BASE; }
static uint32_t wait_mask(volatile uint32_t *reg, uint32_t mask) {
    for (unsigned i = 0; i < 10000; ++i) {
        uint32_t v = *reg;
        if (v & mask) return v;
    }
    return 0;
}
static void spi(void) {
    RCC->CCIPR3 = RCC_CCIPR3_SPI1SEL_2; // CLKP = HSI
    RCC->APB2ENR |= RCC_APB2ENR_SPI1EN;
    RCC->AHB1ENR |= RCC_AHB1ENR_GPDMA1EN | RCC_AHB1ENR_GPDMA2EN;
    GPIOA->BSRR = 1u << 4;
    GPIOA->AFR[0] = (GPIOA->AFR[0] & 0x000fffffu) | 0x55500000u;
    GPIOA->MODER = (GPIOA->MODER & ~0xff00u) | 0xa900u;
    SPI1->CFG1 = 7u | (3u << SPI_CFG1_MBR_Pos) | SPI_CFG1_RXDMAEN | SPI_CFG1_TXDMAEN;
    SPI1->CR1 = SPI_CR1_SSI;
    SPI1->CFG2 = SPI_CFG2_MASTER | SPI_CFG2_SSM;
    SPI1->CR2 = 4;
    GPDMA1_Channel0->CTR1 = DMA_CTR1_SINC;
    GPDMA1_Channel0->CTR2 = DMA_CTR2_DREQ | 7;
    GPDMA1_Channel0->CBR1 = 4;
    GPDMA1_Channel0->CSAR = (uintptr_t)command;
    GPDMA1_Channel0->CDAR = (uintptr_t)&SPI1->TXDR;
    GPDMA2_Channel0->CTR1 = DMA_CTR1_DINC;
    GPDMA2_Channel0->CTR2 = 6;
    GPDMA2_Channel0->CBR1 = 4;
    GPDMA2_Channel0->CSAR = (uintptr_t)&SPI1->RXDR;
    GPDMA2_Channel0->CDAR = (uintptr_t)result;
    GPDMA2_Channel0->CCR = DMA_CCR_EN;
    GPDMA1_Channel0->CCR = DMA_CCR_EN;
    SPI1->CR1 = SPI_CR1_SPE | SPI_CR1_SSI;
    GPIOA->BSRR = 1u << 20;
    SPI1->CR1 |= SPI_CR1_CSTART;
    LOG[0] = wait_mask(&GPDMA1_Channel0->CSR, DMA_CSR_TCF);
    LOG[1] = SPI1->SR;
    LOG[2] = wait_mask(&SPI1->SR, SPI_SR_EOT);
    LOG[3] = wait_mask(&GPDMA2_Channel0->CSR, DMA_CSR_TCF);
    GPIOA->BSRR = 1u << 4;
    LOG[4] = (result[1] << 16) | (result[2] << 8) | result[3];
}
static void i2c(void) {
    RCC->APB1LENR |= RCC_APB1LENR_I2C1EN;
    GPIOB->OTYPER |= 0xc0u;
    // Retain a pull when SDA is disconnected from the external sensor.
    GPIOB->PUPDR = (GPIOB->PUPDR & ~0xf000u) | 0x5000u;
    GPIOB->AFR[0] = (GPIOB->AFR[0] & 0x00ffffffu) | 0x44000000u;
    GPIOB->MODER = (GPIOB->MODER & ~0xf000u) | 0xa000u;
    I2C1->TIMINGR = 0x00304f4f;
    I2C1->CR1 = I2C_CR1_PE;
    const uint32_t start = (0x76u << 1) | (1u << 16) | I2C_CR2_START;
    I2C1->CR2 = start;
    LOG[5] = wait_mask(&I2C1->ISR, I2C_ISR_TXIS | I2C_ISR_NACKF);
    if (!(LOG[5] & I2C_ISR_TXIS)) return;
    DR8(I2C1->TXDR) = 0xd0;
    LOG[6] = wait_mask(&I2C1->ISR, I2C_ISR_TC | I2C_ISR_NACKF);
    if (!(LOG[6] & I2C_ISR_TC)) return;
    I2C1->CR2 = start | I2C_CR2_RD_WRN | I2C_CR2_AUTOEND;
    LOG[7] = wait_mask(&I2C1->ISR, I2C_ISR_RXNE | I2C_ISR_NACKF);
    if (LOG[7] & I2C_ISR_RXNE) LOG[8] = DR8(I2C1->RXDR);
    LOG[9] = wait_mask(&I2C1->ISR, I2C_ISR_STOPF);
}
int main(void) {
    RCC->AHB2ENR |= RCC_AHB2ENR_GPIOAEN | RCC_AHB2ENR_GPIOBEN;
    spi();
    i2c();
    LOG[10] = 1;
    for (;;) __WFI();
}
