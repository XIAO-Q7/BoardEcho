/* Independent test load: STM32F429, HSI 16 MHz. A=PD0, B=PD1. */
#include <stdint.h>
#define R(a) (*(volatile uint32_t *)(a))
static void send(char c) {
  while (!(R(0x40011000u)&0x80u)) {}
  R(0x40011004u)=(uint8_t)c;
}
void reset_handler(void) {
  R(0x40023830u)|=11u; /* A, B, D */
  (void)R(0x40023830u);
  R(0x40020c00u)&=~15u; R(0x40020c0cu)=(R(0x40020c0cu)&~15u)|10u;
  R(0x40020400u)=(R(0x40020400u)&~0xc003u)|0x4001u;
  R(0x40020414u)=0;
  R(0x40020024u)=(R(0x40020024u)&~0xf0u)|0x70u;
  R(0x40020000u)=(R(0x40020000u)&~(3u<<18))|(2u<<18);
  R(0x40023844u)|=16u;
  (void)R(0x40023844u);
  R(0x40011008u)=139u;
  R(0x4001100cu)=0x2008u;
  unsigned old=R(0x40020c10u)&3u;
  int quarters=0;
  send('R');
  for(;;) {
    unsigned cur=R(0x40020c10u)&3u;
    if(cur==old)continue;
    if((cur^old)==3u) quarters=0; /* lost phase */
    else quarters+=((cur&1u)^(old>>1))?1:-1;
    old=cur;
    if(quarters==4 || quarters==-4){
      R(0x40020414u)=quarters>0 ? 1u : 128u;
      send(quarters>0 ? '+' : '-');
      quarters=0;
    }
  }
}
__attribute__((used,section(".vectors")))
const uintptr_t vectors[] = {0x20010000u,(uintptr_t)reset_handler};
