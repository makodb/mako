#include <stdint.h>
#include <string.h>
#include "bid_conf.h"
#include "bid_functions.h"

_Static_assert(sizeof(BID_UINT128) == 16, "decimal width");

// @unsafe - Fixed-size copies bridge to the pinned third-party arithmetic API.
void mako_decimal_math(uint32_t operation, const uint8_t input[16],
                      const uint8_t base[16], uint8_t output[16]) {
    BID_UINT128 value, radix, result;
    unsigned int status = 0;
    memcpy(&value, input, 16);
    memcpy(&radix, base, 16);
    if (operation == 0) result = bid128_log(value, 0, &status);
    else if (operation == 1) result = bid128_log10(value, 0, &status);
    else if (operation == 2) result = bid128_log2(value, 0, &status);
    else if (operation == 3) {
        BID_UINT128 numerator = bid128_log(value, 0, &status);
        BID_UINT128 denominator = bid128_log(radix, 0, &status);
        result = bid128_div(numerator, denominator, 0, &status);
    }
    else if (operation == 4) result = bid128_exp(value, 0, &status);
    else {
        BID_UINT128 two = {{2, 0x3040000000000000ULL}};
        BID_UINT128 ten = {{10, 0x3040000000000000ULL}};
        BID_UINT128 zero = {{0, 0}};
        if (bid128_quiet_equal(value, two, &status)) result = bid128_exp2(radix, 0, &status);
        else if (bid128_quiet_equal(value, ten, &status)) result = bid128_exp10(radix, 0, &status);
        else result = bid128_pow(value, radix, 0, &status);
        result = bid128_add(result, zero, 0, &status);
    }
    memcpy(output, &result, 16);
}
