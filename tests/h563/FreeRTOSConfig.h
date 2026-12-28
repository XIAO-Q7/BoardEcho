#pragma once
#define configENABLE_FPU 1
#define configENABLE_MPU 0
#define configENABLE_TRUSTZONE 0
#define configRUN_FREERTOS_SECURE_ONLY 0
#define configUSE_PREEMPTION 1
#define configCPU_CLOCK_HZ 64000000UL
#define configTICK_RATE_HZ 1000
#define configTICK_TYPE_WIDTH_IN_BITS TICK_TYPE_WIDTH_32_BITS
#define configMAX_PRIORITIES 5
#define configMAX_TASK_NAME_LEN 12
#define configMINIMAL_STACK_SIZE 256
#define configTOTAL_HEAP_SIZE 16384
#define configUSE_IDLE_HOOK 1
#define configUSE_TICK_HOOK 0
#define configMAX_SYSCALL_INTERRUPT_PRIORITY 0x50
#define configUSE_TIMERS 0
#define configUSE_MUTEXES 1
#define INCLUDE_vTaskDelay 1
#define configASSERT(x) do { if (!(x)) { __asm volatile ("bkpt #1"); for (;;) {} } } while (0)
