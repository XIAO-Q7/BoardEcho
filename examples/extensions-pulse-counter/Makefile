CC ?= arm-none-eabi-gcc
CFLAGS := -mcpu=cortex-m4 -mthumb -g -O2 -ffreestanding -nostdlib -Wl,--build-id=none -Wall -Wextra
LDSCRIPT := stm32f407.ld
TARGET := extensions-pulse-counter.elf

all: $(TARGET)

$(TARGET): main.c ../common/startup_cm.c ../common/stm32f429.h $(LDSCRIPT)
	$(CC) $(CFLAGS) -ffile-prefix-map="$(CURDIR)"=. -T$(LDSCRIPT) ../common/startup_cm.c main.c -o $(TARGET)

clean:
	rm -f $(TARGET)

.PHONY: all clean
