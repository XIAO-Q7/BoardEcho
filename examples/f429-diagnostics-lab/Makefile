CC ?= arm-none-eabi-gcc
CFLAGS := -mcpu=cortex-m4 -mthumb -mfpu=fpv4-sp-d16 -mfloat-abi=hard -g -O2 -ffreestanding -nostdlib -Wl,--build-id=none -Wall -Wextra
LDSCRIPT := ../common/stm32f429.ld
TARGET := f429-diagnostics-lab.elf

all: $(TARGET)

$(TARGET): main.c ../common/startup_cm.c ../common/stm32f429.h $(LDSCRIPT)
	$(CC) $(CFLAGS) -ffile-prefix-map="$(CURDIR)"=. -T$(LDSCRIPT) ../common/startup_cm.c main.c -o $(TARGET)

clean:
	rm -f $(TARGET)

.PHONY: all clean
