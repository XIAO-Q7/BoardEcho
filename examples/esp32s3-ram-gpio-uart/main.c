/* BoardEcho Example: ESP32-S3 RAM-ELF GPIO + USB-Serial/JTAG Console (Apache-2.0 / MIT).
 * Runs directly from IRAM/DRAM with zero Espressif ROM dependency.
 *
 * Wiring (circuit.json):
 *   - btn  (button, active-low, pull-up)  -> gpio.0
 *   - sw1  (switch, active-high, pull-dn) -> gpio.4
 *   - led1 (led, green)                   <- gpio.2 (lights when btn held, else heartbeat)
 *   - led2 (led, cyan)                    <- gpio.5 (mirrors sw1)
 *   - USB-Serial/JTAG (0x6003_8000)       -> Workbench UART console
 *
 * Toolchain: xtensa-esp32s3-elf-gcc (-mtext-section-literals -fno-pic -nostdlib)
 */
#include "../common/esp32s3_ram.h"

int main(void) {
    s3_gpio_input(0u, 1, 0); /* GPIO0: active-low BOOT/BTN with pull-up */
    s3_gpio_input(4u, 0, 1); /* GPIO4: SW1 with pull-down */
    s3_gpio_output(2u);      /* GPIO2: LED1 green */
    s3_gpio_output(5u);      /* GPIO5: LED2 cyan */

    s3_usb_puts("ESP32-S3 RAM-ELF GPIO + Console ready (ROM-free)\r\n");

    int last_btn = -1;
    int last_sw  = -1;
    uint32_t tick = 0;

    for (;;) {
        int btn_pressed = (s3_gpio_read(0u) == 0);
        int sw_on       = s3_gpio_read(4u);

        s3_gpio_write(2u, btn_pressed ? 1 : (int)((tick >> 4) & 1u));
        s3_gpio_write(5u, sw_on);

        if (btn_pressed != last_btn || sw_on != last_sw || (tick % 40u) == 0u) {
            s3_usb_puts("[S3] tick=");
            s3_usb_puti((int32_t)tick);
            s3_usb_puts(btn_pressed ? " BTN=HOLD" : " BTN=idle");
            s3_usb_puts(sw_on ? " SW1=ON\r\n" : " SW1=OFF\r\n");
            last_btn = btn_pressed;
            last_sw  = sw_on;
        }
        tick++;
        s3_delay_cycles(20000u);
    }
}
