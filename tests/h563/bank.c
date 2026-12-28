// 3 x 3 SRAM matrix. Measure slopes, not CPU cycles spent setting up DMA.
#include "stm32h563xx.h"
#define REG(a) (*(volatile uint32_t *)(a))
void SystemInit(void) { SCB->VTOR=FLASH_BASE; }
int main(void) {
    volatile uint32_t *out=(volatile uint32_t *)SRAM2_BASE;
    const uint32_t mem[]={SRAM1_BASE,SRAM2_BASE,SRAM3_BASE};
    RCC->AHB1ENR |= RCC_AHB1ENR_GPDMA1EN;
    CoreDebug->DEMCR |= CoreDebug_DEMCR_TRCENA_Msk;
    DWT->CYCCNT=0; DWT->CTRL |= 1;
    for(unsigned i=0;i<3;i++) {
        for(unsigned w=0;w<512;w++)REG(mem[i]+0x1000+4*w)=w+1;
        for(unsigned j=0;j<3;j++)for(unsigned n=512;n<=2048;n*=4){
            REG(0x4002005c)=0x7f00;
            REG(0x40020090)=0xa000a; REG(0x40020094)=512;
            REG(0x40020098)=n; REG(0x4002009c)=mem[i]+0x1000;
            REG(0x400200a0)=mem[j]+0x2000;
            unsigned t=DWT->CYCCNT;
            REG(0x40020064)=1;
            while(!(REG(0x40020060)&256)) {}
            *out++=DWT->CYCCNT-t;
            if(REG(mem[j]+0x2000+n-4)!=n/4) __BKPT(1);
        }
    }
    *out=1; __BKPT(0);
    for (;;) __NOP();
}
