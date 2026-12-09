/* The C half of the example.
 *
 * midad's `number` is a 64-bit integer, so `int64_t` is the type that matches
 * it exactly. The name is the one the .md file declares `extern "C"`. */
#include <stdint.h>

int64_t mx_add(int64_t a, int64_t b) {
    return a + b;
}
