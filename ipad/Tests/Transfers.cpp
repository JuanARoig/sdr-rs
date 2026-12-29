// Compare the exact publication predicate used by ReadComplete to Lean.
#include "../USB/Protocol.h"
#include <cstdio>

int main() {
    unsigned live, ok, bytes, expected;
    unsigned cases = 0;
    while (std::scanf("%u %u %u %u", &live, &ok, &bytes, &expected) == 4) {
        if (live > 1 || ok > 1 || expected > 1 ||
            sdr_complete_pairs(live, ok, bytes) != expected) {
            std::fprintf(stderr, "Unexpected USB decision for %u %u %u\n", live, ok, bytes);
            return 1;
        }
        ++cases;
    }
    if (!std::feof(stdin) || cases != 4 * 8196) return 1;
    std::printf("Matched Lean on %u USB transfer cases\n", cases);
    return 0;
}
