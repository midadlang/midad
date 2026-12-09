/* The C++ half of the example.
 *
 * Compiled by `c++`, and it uses the standard library on purpose: a project
 * with a C++ source is linked by `c++`, not `cc`, so libstdc++ is there. What
 * it must not do is export a C++ name: `extern "C"` is the only way a C++
 * definition carries the name midad calls. Without it the object would export
 * `_Z7mx_scalell` and the link would fail with a message saying so. */
#include <cstdint>
#include <vector>

extern "C" int64_t mx_scale(int64_t value, int64_t by) {
    std::vector<int64_t> parts(static_cast<std::size_t>(by), value);
    int64_t total = 0;
    for (int64_t part : parts) {
        total += part;
    }
    return total;
}
