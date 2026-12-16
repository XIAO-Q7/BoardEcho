CC ?= arm-none-eabi-gcc
CFLAGS := -mcpu=cortex-m4 -mthumb -g -Os -ffreestanding -nostdlib -Wl,--build-id=none -Wall -Wextra
LDSCRIPT := ../common/stm32f429.ld
TARGET := f429-button-led-uart.elf

all: $(TARGET)

$(TARGET): main.c $(LDSCRIPT)
	$(CC) $(CFLAGS) -ffile-prefix-map="$(CURDIR)"=. -T$(LDSCRIPT) main.c -o $(TARGET)

clean:
	rm -f $(TARGET)

.PHONY: all clean
