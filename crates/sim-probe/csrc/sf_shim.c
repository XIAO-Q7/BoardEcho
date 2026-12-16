/* SimulationSystem: tiny shim around Berkeley SoftFloat 3e global state (thread-local), so Rust
 * does not need to access C thread-local variables directly.
 * SPDX-License-Identifier: Apache-2.0 */
#include <stdbool.h>
#include <stdint.h>
#include "softfloat.h"

/* Start an operation: select rounding mode, ARM tininess detection (before rounding), clear flags. */
void sim_sf_begin(uint8_t rounding)
{
    softfloat_roundingMode = rounding;
    softfloat_detectTininess = softfloat_tininess_beforeRounding;
    softfloat_exceptionFlags = 0;
}

/* Exception flags raised since sim_sf_begin (softfloat_flag_* bit set). */
uint8_t sim_sf_flags(void)
{
    return softfloat_exceptionFlags;
}
