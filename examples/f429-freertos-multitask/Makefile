CC ?= arm-none-eabi-gcc
CFLAGS := -mcpu=cortex-m4 -mthumb -mfpu=fpv4-sp-d16 -mfloat-abi=hard \
          -g -O2 -ffreestanding -nostdlib -Wl,--build-id=none \
          -I. -Ifreertos/include -Ifreertos/portable/GCC/ARM_CM4F
LDSCRIPT := ../common/stm32f429.ld
TARGET := f429-freertos-multitask.elf

SRCS := ../common/startup_cm.c \
        main.c \
        freertos/tasks.c \
        freertos/list.c \
        freertos/queue.c \
        freertos/portable/GCC/ARM_CM4F/port.c

all: $(TARGET)

$(TARGET): $(SRCS) FreeRTOSConfig.h ../common/stm32f429.h $(LDSCRIPT)
	$(CC) $(CFLAGS) -ffile-prefix-map="$(CURDIR)"=. -T$(LDSCRIPT) $(SRCS) -o $(TARGET)

clean:
	rm -f $(TARGET)

.PHONY: all clean
