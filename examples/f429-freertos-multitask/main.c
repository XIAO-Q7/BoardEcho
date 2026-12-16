/* BoardEcho Example: STM32F429ZI FreeRTOS V11.3.1 (MIT) 3-Task Multitasking Demo.
 * Runs three real static FreeRTOS tasks with preemptive SysTick scheduling:
 *   1) led_task     - blinks LD1, mirrors B1->LD3, sends heartbeat count via Queue
 *   2) display_task - receives queue messages & updates 64x48 ST7789 activity monitor
 *   3) console_task - prints periodic RTOS tick telemetry & handles UART commands
 *
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m4 -mthumb -mfpu=fpv4-sp-d16 -mfloat-abi=hard)
 */
#include <stddef.h>
#include <stdint.h>
#include "../common/stm32f429.h"
#include "FreeRTOS.h"
#include "task.h"
#include "queue.h"

#define SCB_CPACR REG32(0xE000ED88u)
#define LCD_W 64u
#define LCD_H 48u

/* Minimal freestanding libc primitives required by FreeRTOS static kernel */
void *memset(void *dst, int c, size_t n) {
    uint8_t *p = (uint8_t *)dst;
    while (n--) *p++ = (uint8_t)c;
    return dst;
}

void *memcpy(void *dst, const void *src, size_t n) {
    uint8_t *d = (uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    while (n--) *d++ = *s++;
    return dst;
}

/* Static allocation hooks for FreeRTOS Idle task */
static StaticTask_t idle_tcb;
static StackType_t idle_stack[configMINIMAL_STACK_SIZE];

void vApplicationGetIdleTaskMemory(StaticTask_t **tcb, StackType_t **stack, uint32_t *stack_sz) {
    *tcb = &idle_tcb;
    *stack = idle_stack;
    *stack_sz = configMINIMAL_STACK_SIZE;
}

typedef struct {
    uint32_t seq;
    uint32_t button;
} HeartbeatMsg;

static StaticQueue_t hb_queue_buf;
static uint8_t hb_queue_storage[8 * sizeof(HeartbeatMsg)];
static QueueHandle_t hb_queue;

static volatile uint32_t g_led_beats = 0;
static volatile uint32_t g_lcd_frames = 0;
static volatile uint32_t g_uart_cmds = 0;

static void render_rtos_strip(uint32_t seq, uint32_t button) {
    uint32_t bar1 = 8u + ((g_led_beats * 7u) % 48u);
    uint32_t bar2 = 8u + ((g_lcd_frames * 9u) % 48u);
    uint32_t bar3 = button ? 52u : (8u + (((uint32_t)xTaskGetTickCount() / 4u) % 48u));

    st7789_begin_window(0, 0, LCD_W - 1u, LCD_H - 1u);
    for (uint32_t y = 0; y < LCD_H; y++) {
        for (uint32_t x = 0; x < LCD_W; x++) {
            uint16_t px = rgb565(13, 18, 26);
            if (y < 8u) {
                px = button ? rgb565(214, 92, 56) : rgb565(32, 110, 146);
                uint32_t cursor = (seq * 4u) % LCD_W;
                if (x >= cursor && x < cursor + 5u && y >= 2u && y <= 5u) px = rgb565(250, 246, 210);
            } else if (y >= 12u && y <= 18u && x >= 6u && x < 58u) {
                px = (x - 6u < bar1) ? rgb565(82, 232, 148) : rgb565(28, 38, 48);
            } else if (y >= 23u && y <= 29u && x >= 6u && x < 58u) {
                px = (x - 6u < bar2) ? rgb565(92, 178, 250) : rgb565(28, 38, 48);
            } else if (y >= 34u && y <= 40u && x >= 6u && x < 58u) {
                px = (x - 6u < bar3) ? rgb565(246, 194, 72) : rgb565(28, 38, 48);
            } else if (x == 0u || x == LCD_W - 1u || y == LCD_H - 1u) {
                px = rgb565(62, 82, 102);
            }
            st7789_push_px(px);
        }
    }
    st7789_end_window();
}

static void led_task(void *arg) {
    (void)arg;
    uint32_t seq = 0;
    for (;;) {
        uint32_t b1 = (GPIO_IDR(GPIOC_BASE) >> 13u) & 1u;
        g_led_beats++;
        gpio_set(GPIOB_BASE, 0, (seq & 1u) != 0u);
        gpio_set(GPIOB_BASE, 14, b1 != 0u);

        HeartbeatMsg msg = { seq++, b1 };
        (void)xQueueSend(hb_queue, &msg, 0);
        vTaskDelay(pdMS_TO_TICKS(10));
    }
}

static void display_task(void *arg) {
    (void)arg;
    st7789_init(LCD_W, LCD_H);
    for (;;) {
        HeartbeatMsg msg;
        if (xQueueReceive(hb_queue, &msg, pdMS_TO_TICKS(10)) == pdTRUE) {
            g_lcd_frames++;
            render_rtos_strip(msg.seq, msg.button);
        }
    }
}

static void console_task(void *arg) {
    (void)arg;
    uint32_t report = 0;
    int ld2_state = 0;
    for (;;) {
        char ch;
        while (usart1_try_getc(&ch)) {
            g_uart_cmds++;
            if (ch == 'b' || ch == 'B') {
                ld2_state = !ld2_state;
                gpio_set(GPIOB_BASE, 7, ld2_state);
                usart1_puts("[RTOS] toggled LD2\r\n");
            } else {
                usart1_puts("[RTOS] rx='");
                usart1_putc(ch);
                usart1_puts("'\r\n");
            }
        }
        if ((report++ % 4u) == 0u) {
            usart1_puts("[FreeRTOS] tick=");
            usart1_puti((int32_t)xTaskGetTickCount());
            usart1_puts(" led=");
            usart1_puti((int32_t)g_led_beats);
            usart1_puts(" lcd=");
            usart1_puti((int32_t)g_lcd_frames);
            usart1_puts("\r\n");
        }
        vTaskDelay(pdMS_TO_TICKS(5));
    }
}

static StaticTask_t led_tcb, disp_tcb, con_tcb;
static StackType_t led_stk[192], disp_stk[256], con_stk[256];

int main(void) {
    /* Enable Cortex-M4F FPU before ARM_CM4F FreeRTOS port starts */
    SCB_CPACR |= (0xFu << 20);
    __asm__ volatile("dsb\nisb" ::: "memory");

    RCC_AHB1ENR |= (1u << 1) | (1u << 2) | (1u << 3);
    gpio_mode(GPIOB_BASE, 0, 1);  /* LD1 */
    gpio_mode(GPIOB_BASE, 7, 1);  /* LD2 */
    gpio_mode(GPIOB_BASE, 14, 1); /* LD3 */
    gpio_mode(GPIOC_BASE, 13, 0); /* B1 */

    usart1_init();
    usart1_puts("F429 FreeRTOS V11.3.1 (MIT) 3-Task Demo starting...\r\n");

    hb_queue = xQueueCreateStatic(8u, sizeof(HeartbeatMsg), hb_queue_storage, &hb_queue_buf);

    xTaskCreateStatic(led_task,     "led",     192u, 0, 2u, led_stk,  &led_tcb);
    xTaskCreateStatic(display_task, "display", 256u, 0, 1u, disp_stk, &disp_tcb);
    xTaskCreateStatic(console_task, "console", 256u, 0, 2u, con_stk,  &con_tcb);

    vTaskStartScheduler();
    for (;;) {}
}
