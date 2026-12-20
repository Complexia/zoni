// The same header scanner in C++20 with std::span and std::optional.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <optional>
#include <span>
#include <string>
#include <vector>

using Bytes = std::span<const uint8_t>;

static std::optional<size_t> next_line(Bytes buf, size_t from) {
  for (size_t i = from; i + 1 < buf.size(); i++)
    if (buf[i] == 13 && buf[i + 1] == 10) return i + 2;
  return std::nullopt;
}

static bool field_matches(Bytes buf, size_t at, Bytes name) {
  if (name.size() >= buf.size() - at) return false;
  if (std::memcmp(buf.data() + at, name.data(), name.size()) != 0) return false;
  return buf[at + name.size()] == ':';
}

static std::optional<size_t> value_start(Bytes buf, Bytes name) {
  auto line = next_line(buf, 0);
  while (line) {
    size_t at = *line;
    if (at >= buf.size() || buf[at] == 13) return std::nullopt;
    if (field_matches(buf, at, name)) {
      size_t v = at + name.size() + 1;
      while (v < buf.size() && (buf[v] == ' ' || buf[v] == '\t')) v++;
      return v;
    }
    line = next_line(buf, at);
  }
  return std::nullopt;
}

static std::optional<uint64_t> parse_uint(Bytes buf) {
  const uint64_t max_safe = 9007199254740991ULL;
  if (buf.empty()) return std::nullopt;
  uint64_t n = 0;
  for (uint8_t c : buf) {
    if (c < '0' || c > '9') return std::nullopt;
    uint64_t d = c - '0';
    if (n > (max_safe - d) / 10) return std::nullopt;
    n = n * 10 + d;
  }
  return n;
}

static std::optional<uint64_t> content_length_of(Bytes buf, Bytes name) {
  auto s = value_start(buf, name);
  if (!s) return std::nullopt;
  size_t e = *s;
  while (e < buf.size() && buf[e] != 13) e++;
  return parse_uint(buf.subspan(*s, e - *s));
}

static std::vector<uint8_t> hex(const char *s) {
  if (!std::strncmp(s, "hex:", 4)) s += 4;
  std::vector<uint8_t> out;
  for (size_t i = 0; s[i] && s[i + 1]; i += 2) out.push_back((uint8_t)std::stoul(std::string(s + i, 2), nullptr, 16));
  return out;
}

int main(int argc, char **argv) {
  auto buf = hex(argv[1]);
  auto name = hex(argv[2]);
  uint64_t n = std::strtoull(argv[3], nullptr, 10), sum = 0;
  for (uint64_t i = 0; i < n; i++) {
    Bytes view(buf.data(), buf.size() - (i % 2));
    sum = (sum + content_length_of(view, Bytes(name)).value_or(0) % 1000000007) % 1000000007;
  }
  std::printf("%llu\n", (unsigned long long)sum);
}
