// Synthetic expansion board: serial NOR attached to OCTOSPI1, not populated on Nucleo.
#include "stm32h563xx.h"
#define X(o) (*(volatile uint32_t *)(0x47001400u+(o)))
#define D(o) (*(volatile uint32_t *)(0x4600f000u+(o)))
#define LOG ((volatile uint32_t *)SRAM2_BASE)
#define ADDRESS (1u<<8 | 2u<<12)
#define DATA (1u<<24)
void SystemInit(void){ SCB->VTOR=FLASH_BASE; }
static void pin(GPIO_TypeDef *port,unsigned n,unsigned af){
    port->AFR[n/8]=(port->AFR[n/8]&~(15u<<(4*(n%8))))|(af<<(4*(n%8)));
    port->MODER=(port->MODER&~(3u<<(2*n)))|(2u<<(2*n));
}
void OCTOSPI1_IRQHandler(void){LOG[6]++;X(0x24)=2;}
static void issue(unsigned op,unsigned flags,unsigned mode,unsigned len){
    X(0x24)=0x1b; X(0)=1|(mode<<28); X(0x40)=len?len-1:0;
    X(0x100)=1|flags;X(0x110)=op;
    if(flags&ADDRESS) X(0x48)=0x100;
}
static void finish(void){while(!(X(0x20)&3)){} if(X(0x20)&1)__BKPT(1);}
static void ready(void){
    X(0x80)=1;X(0x88)=0;X(0x90)=8;
    X(0x24)=0x1b; X(0)=1|(2u<<28)|(1u<<22);X(0x40)=0;X(0x100)=1|DATA;X(0x110)=5;
    while(!(X(0x20)&8)){}
}
static void program(unsigned code){
    issue(6,0,0,0);finish();
    issue(2,ADDRESS|DATA,0,4);X(0x50)=code;finish();ready();
}
static unsigned call(void){
    X(0)=1;X(0x100)=1|ADDRESS|DATA;X(0x110)=3;X(0)=1|(3u<<28);
    __DSB();__ISB();
    unsigned result=((unsigned (*)(void))0x90000101u)();
    X(0)|=2;while(X(0x20)&32){}return result;
}
int main(void){
    for(unsigned i=0;i<9;i++)LOG[i]=0;
    RCC->AHB2ENR |= (1<<1)|(1<<5);RCC->AHB4ENR|=RCC_AHB4ENR_OCTOSPI1EN;
    pin(GPIOB,10,9);pin(GPIOF,10,9);for(unsigned i=6;i<10;i++)pin(GPIOF,i,10);
    X(8)=(19u<<16)|2; X(12)=1;X(0)=1;
    D(0)=3;D(4)=0x201;while(!(D(4)&0x80000000)){}LOG[0]=D(4);
    issue(0x9f,DATA,1,3);finish();
    for(unsigned i=0;i<3;i++)LOG[1]=(LOG[1]<<8)|*(volatile uint8_t*)0x47001450;
    if(LOG[1]==0xffffff) __BKPT(2);
    program(0x4770202a);
    issue(3,ADDRESS|DATA,1,4);finish();LOG[2]=X(0x50);
    // 1-1-4 read, eight dummy clocks, hardware RX request 57. Check that the
    // controller and the GPDMA report completion independently.
    RCC->AHB1ENR |= RCC_AHB1ENR_GPDMA1EN;
    GPDMA1_Channel0->CTR1=DMA_CTR1_DINC;
    GPDMA1_Channel0->CTR2=57;
    GPDMA1_Channel0->CBR1=4;
    GPDMA1_Channel0->CSAR=0x47001450;
    GPDMA1_Channel0->CDAR=(uintptr_t)&LOG[8];
    GPDMA1_Channel0->CCR=DMA_CCR_EN;
    X(0x108)=8;
    issue(0x6b,ADDRESS|(3u<<24),1,4);
    X(0)|=4;
    while(!(GPDMA1_Channel0->CSR & DMA_CSR_TCF)){}
    finish();X(0x108)=0;
    LOG[3]=call();
    issue(6,0,0,0);finish();issue(0x20,ADDRESS,0,0);finish();ready();
    issue(3,ADDRESS|DATA,1,4);finish();LOG[4]=X(0x50);
    program(0x47702017); LOG[5]=call();
    NVIC_EnableIRQ(OCTOSPI1_IRQn);X(0x24)=0x1b; X(0)=1|(1<<17);X(0x100)=1;X(0x110)=4;
    while(!LOG[6]){}
    LOG[7]=1; __BKPT(0);for(;;){}
}
