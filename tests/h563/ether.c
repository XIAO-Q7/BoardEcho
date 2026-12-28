// Virtual RMII peer supplies an ARP request. The guest owns the response.
#include "stm32h563xx.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
#define E(o) (*(volatile uint32_t *)(0x40028000UL+(o)))
static volatile uint32_t tx[2][6], rx[2][6];
static uint8_t in[1536] __attribute__((aligned(4)));
static uint8_t out[60] __attribute__((aligned(4)));
static const uint8_t mac[6]={2,0,0,0,0,1};
void SystemInit(void){SCB->VTOR=FLASH_BASE;}
void ETH_IRQHandler(void){uint32_t s=E(0x1160);E(0x1160)=s;LOG[4]|=s;}
static void pin(GPIO_TypeDef *p,unsigned n){
    p->AFR[n/8]=(p->AFR[n/8]&~(15u<<(4*(n%8))))|(11u<<(4*(n%8)));
    p->OSPEEDR |= 3u<<(2*n);
    p->MODER=(p->MODER&~(3u<<(2*n)))|(2u<<(2*n));
}
static uint32_t mdio(unsigned phy,unsigned reg){
    E(0x200)=(phy<<21)|(reg<<16)|(2<<8)|13;
    while(E(0x200)&1){}
    return E(0x204)&65535;
}
int main(void){
    for(unsigned i=0;i<8;i++)LOG[i]=0;
    RCC->AHB2ENR|=0x47; RCC->APB3ENR|=2;
    pin(GPIOA,1);pin(GPIOA,2);pin(GPIOA,7);pin(GPIOC,1);pin(GPIOC,4);pin(GPIOC,5);
    pin(GPIOG,11);pin(GPIOG,13);pin(GPIOB,15);
    SBS->PMCR |= SBS_PMCR_ETH_SEL_PHY_2;
    RCC->AHB1ENR |= RCC_AHB1ENR_ETHEN|RCC_AHB1ENR_ETHRXEN|RCC_AHB1ENR_ETHTXEN;
    E(0x1000)=1; while(E(0x1000)&1){}
    LOG[0]=mdio(0,2);LOG[1]=mdio(0,3);LOG[2]=mdio(1,2);
    E(0x300)=0x80000100; E(0x304)=2;
    E(0x1100)=2u<<18;
    rx[0][0]=(uint32_t)in;rx[0][3]=0xc1000000;
    E(0x1130)=1;E(0x111c)=(uint32_t)rx;E(0x1128)=(uint32_t)rx[1];
    E(0x112c)=1;E(0x1114)=(uint32_t)tx;E(0x1120)=(uint32_t)tx;
    E(0x1134)=0x8041;NVIC_EnableIRQ(ETH_IRQn);
    E(0)=0x6003;E(0x1108)=3073;E(0x1104)=1;
    LOG[3]=1;
    while(!(LOG[4]&64)){}
    __DMB(); LOG[5]=rx[0][3];
    if((LOG[5]&0xb0007fff)!=0x30000040 || in[12]!=8 || in[13]!=6 || in[21]!=1 || in[41]!=1) __BKPT(1);
    for(unsigned i=0;i<42;i++)out[i]=in[i];
    for(unsigned i=0;i<6;i++){out[i]=in[i+6];out[i+6]=out[i+22]=mac[i];out[i+32]=in[i+22];}
    for(unsigned i=0;i<4;i++){out[i+28]=in[i+38];out[i+38]=in[i+28];}
    out[21]=2;tx[0][0]=(uint32_t)out;tx[0][2]=0x8000003c;tx[0][3]=0xb000003c;
    __DMB(); E(0x1120)=(uint32_t)tx[1];
    while(!(LOG[4]&1)){}
    LOG[6]=tx[0][3];LOG[7]=1;__BKPT(0);for(;;){}
}
