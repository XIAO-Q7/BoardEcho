// The FreeRTOS Cortex-M33 port owns SVC, PendSV and SysTick (no HAL ticks).
#include "stm32h563xx.h"
#include "FreeRTOS.h"
#include "task.h"
#include "queue.h"
#include "semphr.h"
#define LOG ((volatile uint32_t *)SRAM2_BASE)
static QueueHandle_t messages;
static SemaphoreHandle_t pulse;
static volatile float seed=1.25f;
void SystemInit(void) { SCB->VTOR=FLASH_BASE; SCB->CPACR |= 0xfu << 20; }
void vApplicationIdleHook(void) { __WFI(); }
void TIM6_IRQHandler(void) {
    BaseType_t wake=pdFALSE;
    TIM6->SR=0;
    ++LOG[1];
    xSemaphoreGiveFromISR(pulse,&wake);
    if (wake) ++LOG[2];
    portYIELD_FROM_ISR(wake);
}
static void sender(void *arg) {
    (void)arg;
    float x=seed;
    for (unsigned i=1;;i++) {
        configASSERT(xSemaphoreTake(pulse,portMAX_DELAY)==pdTRUE);
        x+=seed;
        LOG[3]=(uint32_t)(x*4);
        LOG[4]=__get_PSP();
        configASSERT(xQueueSend(messages,&i,0)==pdTRUE);
        vTaskDelay(1);
    }
}
static void receiver(void *arg) {
    (void)arg;
    float x=seed*2;
    for(unsigned i=0;i<5;i++) {
        unsigned msg;
        configASSERT(xQueueReceive(messages,&msg,portMAX_DELAY)==pdTRUE);
        x+=seed*2;
        LOG[5]=(uint32_t)(x*4);
        LOG[6]=__get_PSP();
        LOG[7+i]=msg;
        LOG[12+i]=xTaskGetTickCount();
    }
    LOG[17]=1;
    __BKPT(0);
    for (;;) {}
}
int main(void) {
    for (int i=0;i<18;i++) LOG[i]=0;
    pulse=xSemaphoreCreateBinary();
    messages=xQueueCreate(2,sizeof(unsigned));
    configASSERT(pulse && messages);
    configASSERT(xTaskCreate(sender,"sender",384,NULL,2,NULL)==pdPASS);
    configASSERT(xTaskCreate(receiver,"receiver",384,NULL,3,NULL)==pdPASS);
    RCC->APB1LENR |= RCC_APB1LENR_TIM6EN;
    TIM6->PSC=63;
    TIM6->ARR=2999;
    TIM6->EGR=1;
    TIM6->SR=0;
    TIM6->DIER=1;
    NVIC_SetPriority(TIM6_IRQn,7);
    NVIC_EnableIRQ(TIM6_IRQn);
    TIM6->CR1=1;
    LOG[0]=1;
    vTaskStartScheduler();
    __BKPT(2);
}
