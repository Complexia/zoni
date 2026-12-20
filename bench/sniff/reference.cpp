// The same algorithm in C++20: std::span, size_t counters, a double ratio.
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <span>
#include <string>
#include <vector>

static bool looks_binary(std::span<const uint8_t> data) {
  size_t n = std::min<size_t>(data.size(), 8000);
  size_t control = 0;
  for (size_t k = 0; k < n; k++) {
    uint8_t c = data[k];
    if (c == 0) return true;
    if (c < 9 || (c > 13 && c < 32) || c == 127) control++;
  }
  return n > 0 && double(control) / double(n) > 0.3;
}

static std::vector<uint8_t> hex(std::string s) {
  if (s.rfind("hex:", 0) == 0) s = s.substr(4);
  std::vector<uint8_t> out;
  for (size_t i = 0; i + 1 < s.size(); i += 2) out.push_back(uint8_t(std::stoul(s.substr(i, 2), nullptr, 16)));
  return out;
}

int main(int argc, char** argv) {
  if (argc < 3) return 2;
  std::vector<uint8_t> buf = hex(argv[1]);
  unsigned long long n = std::strtoull(argv[2], nullptr, 10);
  unsigned long long hits = 0;
  std::span<const uint8_t> all(buf);
  for (unsigned long long i = 0; i < n; i++)
    if (looks_binary(all.subspan(i % 1024))) hits++;
  std::printf("%llu\n", hits);
}
