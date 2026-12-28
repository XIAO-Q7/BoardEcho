// DMA1 -> DAC1_OUT1 -> PA4 (ADC2_INP18) -> DMA2. One shared TIM6 trigger.
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
static uint16_t next[] = {512,1024,1536,2048,2560,3072,3584,4095};
static volatile uint16_t samples[8];
void SystemInit(void) { SCB->VTOR=FLASH_BASE; }
int main(void) {
    for (unsigned i=0;i<15;i++) LOG[i]=0;
    RCC->AHB2ENR |= RCC_AHB2ENR_GPIOAEN | RCC_AHB2ENR_ADCEN | RCC_AHB2ENR_DAC1EN;
    RCC->AHB1ENR |= RCC_AHB1ENR_GPDMA1EN | RCC_AHB1ENR_GPDMA2EN;
    RCC->APB1LENR |= RCC_APB1LENR_TIM6EN;
    GPIOA->MODER |= 3u<<8;
    TIM6->ARR=8191;
    TIM6->EGR=TIM_EGR_UG;
    TIM6->CR2=TIM_CR2_MMS_1;
    ADC12_COMMON->CCR = ADC_CCR_CKMODE;
    ADC2->CR=ADC_CR_ADVREGEN;
    for (volatile int n=0;n<500;n++) {}
    ADC2->CR |= ADC_CR_ADCAL;
    while (ADC2->CR & ADC_CR_ADCAL) {}
    ADC2->SMPR2 = ADC_SMPR2_SMP18_2 | ADC_SMPR2_SMP18_1;
    ADC2->SQR1 = 18u << ADC_SQR1_SQ1_Pos;
    ADC2->CFGR = ADC_CFGR_DMAEN | ADC_CFGR_DMACFG | ADC_CFGR_EXTEN_0 | (13u<<ADC_CFGR_EXTSEL_Pos);
    ADC2->CR |= ADC_CR_ADEN;
    while (!(ADC2->ISR & ADC_ISR_ADRDY)) {}
    DAC1->CR = DAC_CR_DMAEN1 | (5u<<DAC_CR_TSEL1_Pos) | DAC_CR_TEN1 | DAC_CR_EN1;
    DAC1->DHR12R1=128;
    const uint32_t halfword=DMA_CTR1_DDW_LOG2_0 | DMA_CTR1_SDW_LOG2_0;
    GPDMA1_Channel0->CTR1=halfword | DMA_CTR1_SINC;
    GPDMA1_Channel0->CTR2=DMA_CTR2_DREQ | 2;
    GPDMA1_Channel0->CBR1=sizeof(next);
    GPDMA1_Channel0->CSAR=(uintptr_t)next;
    GPDMA1_Channel0->CDAR=(uintptr_t)&DAC1->DHR12R1;
    GPDMA2_Channel0->CTR1=halfword | DMA_CTR1_DINC;
    GPDMA2_Channel0->CTR2=1;
    GPDMA2_Channel0->CBR1=sizeof(samples);
    GPDMA2_Channel0->CSAR=(uintptr_t)&ADC2->DR;
    GPDMA2_Channel0->CDAR=(uintptr_t)samples;
    GPDMA2_Channel0->CCR=DMA_CCR_EN;
    GPDMA1_Channel0->CCR=DMA_CCR_EN;
    ADC2->CR |= ADC_CR_ADSTART;
    LOG[0]=GPDMA1_Channel0->CBR1;
    LOG[1]=GPDMA2_Channel0->CBR1;
    TIM6->CR1=TIM_CR1_CEN;
    for (unsigned i=0;i<60000 && !(GPDMA2_Channel0->CSR & DMA_CSR_TCF);i++) {}
    TIM6->CR1=0;
    for (unsigned i=0;i<8;i++) LOG[i+2]=samples[i];
    LOG[10]=GPDMA1_Channel0->CSR;
    LOG[11]=GPDMA2_Channel0->CSR;
    LOG[12]=DAC1->DOR1;
    LOG[13]=DAC1->DHR12R1;
    LOG[14]=1;
    __BKPT(0);
    for (;;) {}
}
