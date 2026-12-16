/* BoardEcho: Orchard Run — STM32F429ZI, SPI1 ST7789 and five switches.
 * SPDX-License-Identifier: Apache-2.0 OR MIT
 */
#include "../common/stm32f429.h"

enum { COLS = 18, ROWS = 12, CELLS = COLS * ROWS, INITIAL = 5, TILE = 5 };
enum Direction { UP, RIGHT, DOWN, LEFT };
enum State { READY, RUN, PAUSED, OVER, WON };
static const char *const labels[] = {"READY", "GO", "PAUSE", "OVER", "WIN"};
static uint8_t snake[CELLS]; /* Head first, each entry is a flattened cell index. */
static unsigned length, food, best, delay, random_state;
static enum State state;
static enum Direction heading, turns[2];
static unsigned queued;
static volatile uint32_t ticks;

void systick_handler(void) { ++ticks; }

/* Tiny 3x5 font, one 3-bit row per octal digit. */
static const uint16_t glyphs[91] = {
    ['0']=075557, ['1']=026227, ['2']=071747, ['3']=071717, ['4']=055711,
    ['5']=074717, ['6']=074757, ['7']=071222, ['8']=075757, ['9']=075717,
    ['A']=025755, ['B']=065656, ['D']=065556, ['E']=074647, ['G']=034553, ['I']=072227,
    ['N']=057775, ['O']=025552, ['P']=075644, ['R']=065655, ['S']=034217,
    ['U']=055557, ['V']=055552, ['W']=055775, ['Y']=055222
};

static uint16_t backdrop(unsigned x, unsigned y) {
    return ((x + y) & 1) ? rgb565(16, 33, 44) : rgb565(20, 40, 50);
}

static void text(unsigned x, const char *s, uint16_t color) {
    for (; *s; ++s, x += 4) {
        uint16_t mask = glyphs[(unsigned char)*s];
        st7789_begin_window(x, 3, x+2, 7);
        for (unsigned bit = 1u << 14; bit; bit >>= 1)
            st7789_push_px((mask & bit) ? color : rgb565(7, 19, 31));
        st7789_end_window();
    }
}

static void fill(unsigned x, unsigned y, unsigned w, unsigned h, uint16_t color) {
    st7789_begin_window(x, y, x+w-1, y+h-1);
    for (unsigned i = 0; i < w*h; ++i) st7789_push_px(color);
    st7789_end_window();
}

static void number(unsigned x, unsigned n, uint16_t color) {
    const char digits[] = {'0'+n/100, '0'+n/10%10, '0'+n%10, 0};
    text(x, digits, color);
}

static void status(void) {
    unsigned score = length - INITIAL;
    if (score > best) best = score;
    const uint16_t mint = rgb565(118, 247, 182), gold = rgb565(255, 198, 85);
    text(3, "P", mint); number(9, score, mint);
    text(76, "B", gold); number(82, best, gold);
    fill(38, 3, 19, 5, rgb565(7, 19, 31));
    const char *label = labels[state];
    unsigned len = 0;
    while (label[len]) ++len;
    text(48 - 2*len, label, state == OVER ? rgb565(255, 100, 111) : rgb565(231, 244, 255));
    usart1_puts(label); usart1_puts(" score="); usart1_puti(score);
    usart1_puts(" best="); usart1_puti(best); usart1_puts("\r\n");
}

enum Sprite { CLEAR, BODY, HEAD, FRUIT, CRASH };
static void tile(unsigned index, enum Sprite kind) {
    unsigned x = index % COLS, y = index / COLS;
    unsigned sx = 3 + x*TILE, sy = 13 + y*TILE;
    uint16_t bg = backdrop(x,y);
    st7789_begin_window(sx, sy, sx+4, sy+4);
    for (unsigned j=0; j<TILE; ++j) for (unsigned i=0; i<TILE; ++i) {
        uint16_t px = bg;
        int corner = (i==0 || i==4) && (j==0 || j==4);
        if (kind == FRUIT) {
            if (j==0 && (i==2 || i==3)) px = rgb565(167, 235, 68);
            if (j && !corner) px = (i==1 && j==1) ? rgb565(255, 223, 175) : rgb565(255, 76, 87);
        } else if (kind == BODY && !corner) {
            px = (j==0) ? rgb565(115, 243, 175) : rgb565(36, 198, 146);
        } else if ((kind == HEAD || kind == CRASH) && !corner) {
            px = kind == HEAD ? rgb565(198, 255, 96) : rgb565(255, 99, 73);
            unsigned u = heading == UP || heading == DOWN ? j : i;
            unsigned v = heading == UP || heading == DOWN ? i : j;
            if (u == ((heading == RIGHT || heading == DOWN) ? 3u : 1u) && (v==1 || v==3)) px = 0;
        }
        st7789_push_px(px);
    }
    st7789_end_window();
}

static void reset_round(void) {
    for (unsigned i=0; i<length; ++i) tile(snake[i], CLEAR);
    if (length && length < CELLS) tile(food, CLEAR);
    length = INITIAL;
    heading = RIGHT;
    queued = 0;
    snake[0] = 6*COLS+7; snake[1] = 6*COLS+6; snake[2] = 6*COLS+5;
    snake[3] = 7*COLS+5; snake[4] = 8*COLS+5;
    food = 6*COLS+11;
    for (unsigned i=1; i<length; ++i) tile(snake[i], BODY);
    tile(snake[0], HEAD);
    tile(food, FRUIT);
}

static int occupied(unsigned index, unsigned count) {
    for (unsigned i=0; i<count; ++i) if (snake[i] == index) return 1;
    return 0;
}

static void move(void) {
    if (queued) {
        heading = turns[0];
        if (--queued) turns[0] = turns[1];
    }
    int x = snake[0] % COLS, y = snake[0] / COLS;
    x += (heading == RIGHT) - (heading == LEFT);
    y += (heading == DOWN) - (heading == UP);
    int next = y*COLS + x;
    int grow = next == (int)food;
    /* Moving onto the vacated tail is legal on a non-growing step. */
    if (x<0 || x>=COLS || y<0 || y>=ROWS || occupied(next, length-1+grow)) {
        state = OVER;
        tile(snake[0], CRASH);
        status();
        return;
    }
    if (grow) ++length;
    else tile(snake[length-1], CLEAR);
    tile(snake[0], BODY);
    for (unsigned i=length-1; i>0; --i) snake[i] = snake[i-1];
    snake[0] = next;
    tile(next, HEAD);
    if (grow) {
        if (length == CELLS) state = WON;
        else {
            random_state = random_state * 1664525u + 1013904223u;
            food = (random_state >> 8) % CELLS;
            while (occupied(food, length)) food = (food+1) % CELLS;
            tile(food, FRUIT);
        }
        status();
    }
}

static void control(unsigned key) {
    if (key == 4) {
        if (state == RUN) state = PAUSED;
        else {
            if (state == OVER || state == WON) reset_round();
            if (state != PAUSED) random_state = ticks;
            state = RUN;
            delay = 44;
        }
        status();
        return;
    }
    if (state != RUN || queued == 2) return;
    unsigned prev = queued ? turns[queued-1] : heading;
    if ((key & 1u) != (prev & 1u)) turns[queued++] = key;
}

int main(void) {
    RCC_AHB1ENR |= 1u << 2;
    /* IDR reads a whole port; bias even the unused inputs on this bare board. */
    for (unsigned i=0; i<16; ++i) {
        gpio_mode(GPIOC_BASE, i, 0);
        gpio_pupd(GPIOC_BASE, i, 2);
    }
    usart1_init();
    st7789_init(96, 76);
    fill(0, 0, 96, 11, rgb565(7, 19, 31));
    const uint16_t rim = rgb565(69, 121, 131);
    /* Explicitly initialize the entire glass, including the border. */
    st7789_begin_window(0, 11, 95, 75);
    for (unsigned y=11; y<76; ++y) {
        for (unsigned x=0; x<96; ++x) {
            uint16_t px = rgb565(7, 19, 31);
            if (x>=3 && x<93 && y>=13 && y<73) px = backdrop((x-3)/TILE, (y-13)/TILE);
            else if (x>=2 && x<=93 && y>=12 && y<=73) px = rim;
            st7789_push_px(px);
        }
    }
    st7789_end_window();
    reset_round();
    status();

    /* Five milliseconds per SysTick at the reset clock (16 MHz). */
    REG32(0xe000e014u) = 80000u - 1;
    REG32(0xe000e018u) = 0;
    REG32(0xe000e010u) = 7;
    unsigned held = 0;
    for (;;) {
        __asm__ volatile("wfi");
        unsigned buttons = GPIO_IDR(GPIOC_BASE) & 31u;
        unsigned pressed = buttons & ~held;
        held = buttons;
        for (unsigned i=0; i<5; ++i) if (pressed & (1u<<i)) control(i);
        char ch;
        while (usart1_try_getc(&ch)) {
            switch (ch) {
            case 'w': case 'W': control(UP); break;
            case 'd': case 'D': control(RIGHT); break;
            case 's': case 'S': control(DOWN); break;
            case 'a': case 'A': control(LEFT); break;
            case 'p': case 'P': case ' ': control(4); break;
            }
        }
        if (state == RUN && --delay == 0) {
            move();
            unsigned score = length - INITIAL;
            delay = 44 - (score < 18 ? score : 18);
        }
    }
}
