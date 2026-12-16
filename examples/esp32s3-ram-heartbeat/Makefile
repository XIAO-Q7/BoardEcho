CC := xtensa-esp32s3-elf-gcc
CFLAGS := -mabi=call0 -mtext-section-literals -fno-pic -g -O2 -ffreestanding -nostdlib -nostartfiles -Wl,--build-id=none -Wall -Wextra
LDSCRIPT := ../common/esp32s3_ram.ld
TARGET := esp32s3-ram-heartbeat.elf

all: $(TARGET)

$(TARGET): main.c ../common/esp32s3_start.S ../common/esp32s3_ram.h $(LDSCRIPT) Makefile
	$(CC) $(CFLAGS) -ffile-prefix-map=$(CURDIR)=. -T$(LDSCRIPT) ../common/esp32s3_start.S main.c -o $(TARGET)

clean:
	rm -f $(TARGET)

.PHONY: all clean
