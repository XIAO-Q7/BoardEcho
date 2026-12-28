// Application probe using unmodified CubeH5 drivers; no direct PHY or NOR emulation.
#include "stm32h5xx_hal.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
static ETH_HandleTypeDef eth;
static ETH_DMADescTypeDef tx[ETH_TX_DESC_CNT], rx[ETH_RX_DESC_CNT];
static XSPI_HandleTypeDef xspi;
static uint8_t mac[6]={2,0,0,0,0,1};
void SysTick_Handler(void){HAL_IncTick();}
static void pin(GPIO_TypeDef *port,unsigned n,unsigned af){
    GPIO_InitTypeDef cfg={.Pin=1u<<n,.Mode=GPIO_MODE_AF_PP,.Speed=GPIO_SPEED_FREQ_VERY_HIGH,.Alternate=af};
    HAL_GPIO_Init(port,&cfg);
}
int main(void){
    for(unsigned i=0;i<10;i++) LOG[i]=0xffffffff;
    SystemCoreClockUpdate();
    if(HAL_Init()!=HAL_OK)__BKPT(1);
    RCC->AHB2ENR |= 0x67;
    pin(GPIOA,1,11);pin(GPIOA,2,11);pin(GPIOA,7,11);pin(GPIOC,1,11);pin(GPIOC,4,11);pin(GPIOC,5,11);
    pin(GPIOG,11,11);pin(GPIOG,13,11);pin(GPIOB,15,11);
    RCC->AHB1ENR |= RCC_AHB1ENR_ETHEN|RCC_AHB1ENR_ETHRXEN|RCC_AHB1ENR_ETHTXEN;
    eth.Instance=ETH;eth.Init.MACAddr=mac;eth.Init.MediaInterface=HAL_ETH_RMII_MODE;
    eth.Init.TxDesc=tx;eth.Init.RxDesc=rx;eth.Init.RxBuffLen=1536;
    LOG[0]=HAL_ETH_Init(&eth);
    uint32_t id=0;
    LOG[1]=HAL_ETH_ReadPHYRegister(&eth,0,2,&id);LOG[2]=id;
    LOG[3]=HAL_ETH_ReadPHYRegister(&eth,0,3,&id);LOG[4]=id;
    RCC->AHB4ENR |= RCC_AHB4ENR_OCTOSPI1EN;
    pin(GPIOB,10,9);pin(GPIOF,10,9);
    for(unsigned i=6;i<10;i++)pin(GPIOF,i,10);
    xspi.Instance=OCTOSPI1;xspi.Init.FifoThresholdByte=1;
    xspi.Init.MemorySize=HAL_XSPI_SIZE_8MB;xspi.Init.ChipSelectHighTimeCycle=2;xspi.Init.ClockPrescaler=1;
    LOG[5]=HAL_XSPI_Init(&xspi);
    XSPI_RegularCmdTypeDef cmd={0};
    cmd.OperationType=HAL_XSPI_OPTYPE_COMMON_CFG;cmd.InstructionMode=HAL_XSPI_INSTRUCTION_1_LINE;
    cmd.Instruction=0x9f;cmd.DataMode=HAL_XSPI_DATA_1_LINE;cmd.DataLength=3;
    uint8_t jedec[3]={0};
    LOG[6]=HAL_XSPI_Command(&xspi,&cmd,5);
    LOG[7]=HAL_XSPI_Receive(&xspi,jedec,5);
    LOG[8]=(jedec[0]<<16)|(jedec[1]<<8)|jedec[2];
    LOG[9]=1;__BKPT(0);for(;;){}
}
