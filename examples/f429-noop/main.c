/* BoardEcho Example: STM32F429ZI No-op Negative Control (Apache-2.0 / MIT).
 * Executes NOP forever without driving GPIO or UART — verifies that LEDs stay off.
 * Toolchain: arm-none-eabi-gcc (-mcpu=cortex-m4 -mthumb)
 */
#include <stdint.h>

void reset_handler(void) {
    for (;;) __asm__ volatile("nop");
}

__attribute__((used, section(".vectors")))
const uintptr_t vectors[] = { 0x20010000u, (uintptr_t)reset_handler };
