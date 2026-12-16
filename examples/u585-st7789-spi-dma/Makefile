CC ?= arm-none-eabi-gcc
CFLAGS := -mcpu=cortex-m33 -mthumb -g -O2 -ffreestanding -nostdlib -Wl,--build-id=none -Wall -Wextra
LDSCRIPT := ../common/stm32u585.ld
TARGET := u585-st7789-spi-dma.elf

all: $(TARGET)

$(TARGET): main.c ../common/startup_cm.c ../common/stm32u585.h $(LDSCRIPT)
	$(CC) $(CFLAGS) -ffile-prefix-map="$(CURDIR)"=. -T$(LDSCRIPT) ../common/startup_cm.c main.c -o $(TARGET)

clean:
	rm -f $(TARGET)

.PHONY: all clean
