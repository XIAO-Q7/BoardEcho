// Freestanding, reset-clock test for STM32F429ZI / U585CI / H563ZI.
// The interrupt handler observes the remaining count at HT; no simulator API.
#include <stdint.h>
#define REG(a) (*(volatile uint32_t *)(uintptr_t)(a))
#define OUT ((volatile uint32_t *)0x20000000)
#define SRC ((volatile uint32_t *)0x20001000)
#define DST ((volatile uint32_t *)0x20002000)
#define WORDS 256u
#if defined(F429)
#define IRQ 56u
#define SR REG(0x40026400)
#define CLEAR REG(0x40026408)
#define LEFT (REG(0x40026414) * 4u)
#define HT 16u
#define TC 32u
#else
#if defined(U585)
#define IRQ 29u
#define ENR REG(0x46020c88)
#elif defined(H563)
#define IRQ 27u
#define ENR REG(0x44020c88)
#else
#error unknown part
#endif
#define SR REG(0x40020060)
#define CLEAR REG(0x4002005c)
#define LEFT (REG(0x40020098) & 0xffffu)
#define HT 512u
#define TC 256u
#endif

static void dma_irq(void) {
    uint32_t flags = SR;
    CLEAR = flags & (HT | TC);
    if (flags & HT) OUT[0] = LEFT;
    if (flags & TC) OUT[1] = LEFT;
    OUT[2]++;
    __asm volatile ("dsb" ::: "memory");
}

void reset(void) {
    REG(0xe000ed08) = 0x08000000;
    OUT[0] = OUT[1] = 0xffffffff;
    OUT[2] = OUT[3] = 0;
    for (unsigned i = 0; i < WORDS; i++) {
        SRC[i] = 0x5a5a0001u + 3u * i;
        DST[i] = 0;
    }
    REG(0xe000e100 + 4u * (IRQ / 32u)) = 1u << (IRQ % 32u);
#if defined(F429)
    REG(0x40023830) |= 1u << 22;
    (void)REG(0x40023830);
    REG(0x40026414) = WORDS;
    REG(0x40026418) = (uintptr_t)SRC;
    REG(0x4002641c) = (uintptr_t)DST;
    REG(0x40026424) = 4;
    REG(0x40026410) = 0x5699; // DMA2 Stream0 word copy, MINC/PINC, HTIE/TCIE
#else
    ENR |= 1;
    (void)ENR;
    REG(0x40020090) = 0x000a000a;
    REG(0x40020094) = 1u << 9; // software request
    REG(0x40020098) = 4u * WORDS;
    REG(0x4002009c) = (uintptr_t)SRC;
    REG(0x400200a0) = (uintptr_t)DST;
    REG(0x40020064) = HT | TC | 1;
#endif
    while (OUT[1] != 0) __asm volatile ("nop");
    for (unsigned i = 0; i < WORDS; i++) if (DST[i] != SRC[i]) goto stop;
    OUT[3] = 1;
stop:
    for (;;) __asm volatile ("nop");
}

__attribute__((section(".vectors"), used))
const uintptr_t vectors[17 + IRQ] = {
    0x20010000, (uintptr_t)reset, [16 + IRQ] = (uintptr_t)dma_irq
};
