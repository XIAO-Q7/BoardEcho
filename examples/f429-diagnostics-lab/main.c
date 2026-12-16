/* BoardEcho Example: STM32F429ZI White-Box Diagnostics Lab (Apache-2.0 / MIT).
 * Interactively demonstrates BoardEcho's white-box electrical & CPU diagnostics:
 *   1) 4-state GPIO bus contention: toggling SW1 (gpiod.0) or sending 'c' on
 *      USART1 drives gpiod.4 HIGH against gpiod.5 LOW on the tied net.
 *   2) IEEE-754 FPU invalid operation: holding B1 (gpioc.13) or sending 'f'
 *      computes 0.0f / 0.0f on Cortex-M4F (sets FPSCR.IOC & produces NaN).
 *   3) Send 'h' on USART1 for interactive status & command help.
 *
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m4 -mthumb -mfpu=fpv4-sp-d16 -mfloat-abi=hard)
 */
#include "../common/stm32f429.h"

#define SCB_CPACR REG32(0xE000ED88u)

static void fpu_enable(void) {
    SCB_CPACR |= (0xFu << 20);
    __asm__ volatile("dsb\nisb" ::: "memory");
}

static uint32_t trigger_fp_nan(uint32_t *fpscr_out) {
    volatile float zero_a = 0.0f;
    volatile float zero_b = 0.0f;
    float nan_v = zero_a / zero_b;
    uint32_t bits = 0, fpscr = 0;
    __asm__ volatile("vmov %0, %1" : "=r"(bits) : "t"(nan_v));
    __asm__ volatile("vmrs %0, fpscr" : "=r"(fpscr));
    *fpscr_out = fpscr;
    return bits;
}

static void set_contention(int active) {
    if (active) {
        /* Drive PD4 push-pull LOW against external bus_drv switch (HIGH) -> 4-state Contention */
        gpio_set(GPIOD_BASE, 4, 0);
        gpio_mode(GPIOD_BASE, 4, 1);
    } else {
        /* Safe state: release PD4 back to Hi-Z input */
        gpio_mode(GPIOD_BASE, 4, 0);
    }
}

static void print_help(int contention, uint32_t nan_count) {
    usart1_puts("[DiagLab] SW1/c=contention(");
    usart1_puts(contention ? "ON" : "OFF");
    usart1_puts(") B1/f=FPU-NaN(hits=");
    usart1_puti((int32_t)nan_count);
    usart1_puts(") h=help\r\n");
}

int main(void) {
    fpu_enable();
    RCC_AHB1ENR |= (1u << 1) | (1u << 2) | (1u << 3);
    gpio_mode(GPIOB_BASE, 0, 1);  /* LD1 green: healthy */
    gpio_mode(GPIOB_BASE, 7, 1);  /* LD2 blue: FPU NaN fired */
    gpio_mode(GPIOB_BASE, 14, 1); /* LD3 red: GPIO contention active */
    gpio_mode(GPIOC_BASE, 13, 0); /* B1 button */
    gpio_mode(GPIOD_BASE, 0, 0);  /* SW1 switch */
    gpio_mode(GPIOD_BASE, 1, 1);  /* PD1 aux orange LED */

    set_contention(0);
    usart1_init();
    usart1_puts("F429 White-Box Diagnostics Lab ready.\r\n");
    print_help(0, 0);

    int uart_contention = 0;
    int last_contention = 0;
    int last_b1 = 0;
    uint32_t nan_count = 0;
    uint32_t tick = 0;

    for (;;) {
        char ch;
        if (usart1_try_getc(&ch)) {
            if (ch == 'c' || ch == 'C') {
                uart_contention = !uart_contention;
            } else if (ch == 'f' || ch == 'F') {
                uint32_t fpscr = 0;
                uint32_t bits = trigger_fp_nan(&fpscr);
                nan_count++;
                usart1_puts("[DiagLab] FPU 0.0/0.0 -> NaN raw=");
                usart1_puti((int32_t)bits);
                usart1_puts(" FPSCR=");
                usart1_puti((int32_t)fpscr);
                usart1_puts("\r\n");
            } else if (ch == 'h' || ch == 'H') {
                print_help(last_contention, nan_count);
            }
        }

        int sw = (int)(GPIO_IDR(GPIOD_BASE) & 1u);
        int b1 = (int)((GPIO_IDR(GPIOC_BASE) >> 13u) & 1u);
        int contention = sw | uart_contention;

        if (contention != last_contention) {
            set_contention(contention);
            usart1_puts(contention
                ? "[DiagLab] CONTENTION ON: PD4=LOW vs bus_drv=HIGH -> check Diagnostics tab!\r\n"
                : "[DiagLab] Contention cleared (PD4 released to Hi-Z).\r\n");
            last_contention = contention;
        }

        if (b1 && !last_b1) {
            uint32_t fpscr = 0;
            uint32_t bits = trigger_fp_nan(&fpscr);
            nan_count++;
            usart1_puts("[DiagLab] B1 FPU NaN triggered: bits=");
            usart1_puti((int32_t)bits);
            usart1_puts(" FPSCR=");
            usart1_puti((int32_t)fpscr);
            usart1_puts("\r\n");
        }
        last_b1 = b1;

        gpio_set(GPIOB_BASE, 0, !contention && ((tick >> 10) & 1u));
        gpio_set(GPIOB_BASE, 7, nan_count > 0u);
        gpio_set(GPIOB_BASE, 14, contention);
        gpio_set(GPIOD_BASE, 1, contention);
        tick++;
        delay_cycles(4000u);
    }
}
