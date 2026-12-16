/* LX7 borrows SoftFloat's per-thread environment for exactly one synchronous
 * operation. No guest state (including sticky flags) lives here between calls. */
#include <stdint.h>
#include "softfloat.h"

struct sf_env {
    uint_fast8_t rounding, tininess, flags;
};

static struct sf_env enter(uint8_t rm)
{
    struct sf_env saved = { softfloat_roundingMode, softfloat_detectTininess,
                            softfloat_exceptionFlags };
    softfloat_roundingMode = rm;
    softfloat_detectTininess = softfloat_tininess_afterRounding;
    softfloat_exceptionFlags = 0;
    return saved;
}

static uint64_t leave(struct sf_env saved, uint32_t bits)
{
    uint64_t result = bits | ((uint64_t)softfloat_exceptionFlags << 32);
    softfloat_roundingMode = saved.rounding;
    softfloat_detectTininess = saved.tininess;
    softfloat_exceptionFlags = saved.flags;
    return result;
}

/* op is the FP0 op2 field. Input NaN policy belongs to the Rust adapter. */
uint64_t sim_xt_sf_arith(uint8_t op, uint8_t rm, uint32_t s, uint32_t t, uint32_t r)
{
    struct sf_env saved = enter(rm);
    float32_t a = {s}, b = {t}, acc = {r}, out;
    switch (op) {
    case 0: out = f32_add(a, b); break;
    case 1: out = f32_sub(a, b); break;
    case 2: out = f32_mul(a, b); break;
    case 5: a.v ^= UINT32_C(0x80000000); /* acc - a*b */
            /* fall through */
    default: out = f32_mulAdd(a, b, acc); break;
    }
    return leave(saved, out.v);
}

uint64_t sim_xt_sf_convert(uint8_t op, uint8_t rm, uint32_t bits, uint8_t k)
{
    struct sf_env saved = enter(rm);
    uint32_t out;
    if (op == 12 || op == 13) {
        float32_t f = op == 12 ? i32_to_f32((int32_t)bits) : ui32_to_f32(bits);
        /* Nonzero 32-bit integers remain normal for every legal k (0..15). */
        out = f.v ? f.v - ((uint32_t)k << 23) : 0;
    } else {
        /* Binary64 represents every scaled binary32 exactly, including its
         * subnormals. Only the final integer conversion can raise flags. */
        float32_t f = {bits};
        float64_t scale = {(uint64_t)(1023 + k) << 52};
        float64_t scaled = f64_mul(f32_to_f64(f), scale);
        if (op == 14 && !(bits >> 31)) {
            out = f64_to_ui32(scaled, rm, true);
        } else {
            out = (uint32_t)f64_to_i32(scaled, rm, true);
        }
    }
    return leave(saved, out);
}

/* divn's widened normalized operands and scale fit in binary64, even
 * across binary32 underflow/overflow. Round-to-odd at the wide precision
 * preserves sticky for the final, guest-directed binary32 rounding. */
uint64_t sim_xt_sf_finish(uint32_t r, uint32_t s, uint32_t t, int32_t scale, uint8_t rm)
{
    struct sf_env saved = enter(softfloat_round_odd);
    float64_t acc = f32_to_f64((float32_t){r});
    float64_t rem = f32_to_f64((float32_t){s});
    float64_t mul = f32_to_f64((float32_t){t});
    float64_t wide = f64_mulAdd(rem, mul, acc);
    if (!(wide.v << 1)) {
        wide.v = (uint64_t)(1023 - 50) << 52;
    }
    wide = f64_mul(wide, (float64_t){(uint64_t)(1023 + scale) << 52});
    softfloat_roundingMode = rm;
    softfloat_exceptionFlags = 0;
    return leave(saved, f64_to_f32(wide).v);
}
