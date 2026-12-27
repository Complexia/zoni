/* Zoni C runtime. Generated programs include this verbatim.
 *
 * It implements the Core intrinsics with the exact meaning given in
 * docs/SPEC.md, trap reporting, a per-call bump arena for allocations, and
 * JavaScript's Number::toString for output. */
#include <math.h>
#include <setjmp.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifndef ZN_MAX_DEPTH
#define ZN_MAX_DEPTH 2000
#endif

/* Per-thread state. A Node-API addon defines ZN_TLS as _Thread_local, so
 * worker threads that load the same addon never share it. */
#ifndef ZN_TLS
#define ZN_TLS
#endif

typedef struct { const uint8_t *ptr; size_t len; } zn_slice_u8;
typedef struct { uint8_t *ptr; size_t len; } zn_vec_u8;

static ZN_TLS jmp_buf zn_trap_env;
static ZN_TLS const char *zn_trap_kind;
static ZN_TLS unsigned zn_depth;
static ZN_TLS unsigned long long zn_allocations;

__attribute__((noreturn, cold)) static void zn_trap(const char *kind) {
  zn_trap_kind = kind;
  longjmp(zn_trap_env, 1);
}

#define ZN_OVERFLOW "arithmetic overflow"
#define ZN_DIV0 "division by zero"
#define ZN_OOB "index out of bounds"
#define ZN_SHIFT "shift amount too large"
#define ZN_UNWRAP "unwrap of None"
#define ZN_CAST "value does not fit the target type"
#define ZN_STACK "call depth limit exceeded"
#define ZN_OOM "out of memory"

/* ---- arena ---------------------------------------------------------------- */

/* Blocks are chained so that zn_arena_reset can free them: within a call,
 * earlier blocks stay valid (views into them may still be live); between
 * calls nothing points into the arena. */
typedef union zn_block { struct { union zn_block *prev; size_t cap; } h; max_align_t align; } zn_block;
static ZN_TLS zn_block *zn_arena_block;
static ZN_TLS uint8_t *zn_arena;
static ZN_TLS size_t zn_arena_used, zn_arena_cap;

/* The largest block kept from one call to the next. */
#ifndef ZN_ARENA_RETAIN
#define ZN_ARENA_RETAIN ((size_t)1 << 18)
#endif

static void *zn_alloc(size_t n) {
  zn_allocations++;
  n = (n + 15) & ~(size_t)15;
  if (zn_arena_used + n > zn_arena_cap) {
    size_t cap = zn_arena_cap ? zn_arena_cap : 1 << 16;
    while (cap < zn_arena_used + n && cap <= SIZE_MAX / 4) cap *= 2;
    zn_block *fresh = cap < zn_arena_used + n ? NULL : malloc(sizeof(zn_block) + cap);
#ifdef ZN_ADDON
    /* Inside a host process: report it to the caller instead of exiting. */
    if (!fresh) zn_trap(ZN_OOM);
#else
    if (!fresh) { fputs("zoni: out of memory\n", stderr); exit(70); }
#endif
    fresh->h.prev = zn_arena_block;
    fresh->h.cap = cap;
    zn_arena_block = fresh;
    zn_arena = (uint8_t *)(fresh + 1); zn_arena_cap = cap; zn_arena_used = 0;
  }
  void *p = zn_arena + zn_arena_used;
  zn_arena_used += n;
  return p;
}

/* Start a new call (or end one): nothing points into the arena any more.
 * Frees every block but the newest, and that one too if it is larger than
 * ZN_ARENA_RETAIN (or `all`, when the thread's host is going away). */
static void zn_arena_release(bool all) {
  zn_block *keep = zn_arena_block;
  if (keep && (all || keep->h.cap > ZN_ARENA_RETAIN)) keep = NULL;
  zn_block *b = zn_arena_block;
  while (b) {
    zn_block *prev = b->h.prev;
    if (b != keep) free(b);
    b = prev;
  }
  if (keep) keep->h.prev = NULL;
  zn_arena_block = keep;
  zn_arena = keep ? (uint8_t *)(keep + 1) : NULL;
  zn_arena_cap = keep ? keep->h.cap : 0;
  zn_arena_used = 0;
}
static void zn_arena_reset(void) { zn_arena_release(false); }

static zn_vec_u8 zn_slice_to_vec_u8(zn_slice_u8 s) {
  zn_vec_u8 v = { zn_alloc(s.len ? s.len : 1), s.len };
  if (s.len) memcpy(v.ptr, s.ptr, s.len);
  return v;
}

/* ---- ECMAScript conversions -------------------------------------------------- */

static uint32_t zn_js_to_uint32(double x) {
  if (!isfinite(x)) return 0;
  double t = trunc(x);
  double m = fmod(t, 4294967296.0);
  if (m < 0) m += 4294967296.0;
  return (uint32_t)m;
}
static int32_t zn_js_to_int32(double x) { return (int32_t)zn_js_to_uint32(x); }

/* IsValidIntegerIndex: integral, in [0, len). -0 reads element 0. */
static bool zn_js_index_ok(double idx, size_t len, size_t *out) {
  if (!isfinite(idx) || trunc(idx) != idx) return false;
  if (idx < 0.0 || idx >= (double)len) return false;
  *out = (size_t)idx;
  return true;
}

static double zn_js_to_integer_or_infinity(double x) {
  if (isnan(x)) return 0.0;
  if (isinf(x)) return x;
  double t = trunc(x);
  return t == 0.0 ? 0.0 : t;
}

static size_t zn_js_clamp(double rel, size_t len) {
  rel = zn_js_to_integer_or_infinity(rel);
  double lenf = (double)len;
  if (rel == -INFINITY) return 0;
  if (rel < 0) { double v = lenf + rel; return v < 0 ? 0 : (size_t)v; }
  return rel < lenf ? (size_t)rel : len;
}

static zn_slice_u8 zn_js_subarray_u8(zn_slice_u8 s, double begin, double end) {
  size_t lo = zn_js_clamp(begin, s.len);
  size_t hi = zn_js_clamp(end, s.len);
  if (hi < lo) hi = lo;
  zn_slice_u8 r = { s.ptr + lo, hi - lo };
  return r;
}

static zn_slice_u8 zn_subslice_u8(zn_slice_u8 s, size_t lo, size_t hi) {
  if (lo > hi || hi > s.len) zn_trap(ZN_OOB);
  zn_slice_u8 r = { s.ptr + lo, hi - lo };
  return r;
}

static double zn_math_min(double a, double b) {
  if (isnan(a) || isnan(b)) return NAN;
  if (a == 0.0 && b == 0.0) return signbit(a) ? a : b;
  return a < b ? a : b;
}
static double zn_math_max(double a, double b) {
  if (isnan(a) || isnan(b)) return NAN;
  if (a == 0.0 && b == 0.0) return signbit(a) ? b : a;
  return a > b ? a : b;
}

/* ---- Number::toString(10) ---------------------------------------------------- */

static void zn_js_number(double x, char *out) {
  if (isnan(x)) { strcpy(out, "NaN"); return; }
  if (x == 0.0) { strcpy(out, "0"); return; }
  if (x < 0) { *out++ = '-'; x = -x; }
  if (isinf(x)) { strcpy(out, "Infinity"); return; }
  /* Shortest correctly rounded digits that round-trip. printf rounds the
   * exact binary value half-to-even, which is ECMA-262's tie rule. */
  char buf[40];
  int p;
  for (p = 0; p < 17; p++) {
    snprintf(buf, sizeof buf, "%.*e", p, x);
    if (strtod(buf, NULL) == x) break;
    /* The nearest decimal of this length can miss where one a digit away
     * does not: below a power of two, doubles lie twice as close as above.
     * If the nearest misses, only the one on x's other side can hit. */
    if (p < 16) {
      char *q = buf, *exp = strchr(buf, 'e');
      unsigned long long m = 0;
      for (; q < exp; q++) if (*q >= '0' && *q <= '9') m = m * 10 + (unsigned)(*q - '0');
      m += strtod(buf, NULL) < x ? 1 : -1;
      char near[40], digits[24];
      int e10 = atoi(exp + 1) - p;
      snprintf(near, sizeof near, "%llue%d", m, e10);
      if (strtod(near, NULL) == x) {
        int len = snprintf(digits, sizeof digits, "%llu", m);
        snprintf(buf, sizeof buf, "%c.%se%d", digits[0], digits + 1, e10 + len - 1);
        break;
      }
    }
  }
  char digits[24];
  int k = 0;
  char *e = buf;
  for (; *e && *e != 'e'; e++) if (*e >= '0' && *e <= '9') digits[k++] = *e;
  while (k > 1 && digits[k - 1] == '0') k--;
  digits[k] = 0;
  int n = atoi(e + 1) + 1;
  if (k <= n && n <= 21) {
    memcpy(out, digits, k);
    memset(out + k, '0', n - k);
    out[n] = 0;
  } else if (0 < n && n <= 21) {
    memcpy(out, digits, n);
    out[n] = '.';
    strcpy(out + n + 1, digits + n);
  } else if (-6 < n && n <= 0) {
    out[0] = '0'; out[1] = '.';
    memset(out + 2, '0', -n);
    strcpy(out + 2 - n, digits);
  } else {
    int ex = n - 1;
    char sign = ex >= 0 ? '+' : '-';
    if (ex < 0) ex = -ex;
    if (k == 1) sprintf(out, "%se%c%d", digits, sign, ex);
    else sprintf(out, "%c.%se%c%d", digits[0], digits + 1, sign, ex);
  }
}

/* ---- argument parsing for the entry protocol --------------------------------- */

static int zn_hex(int c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  return -1;
}

static bool zn_parse_bytes(const char *a, zn_slice_u8 *out) {
  if (strncmp(a, "hex:", 4) == 0) {
    a += 4;
    size_t n = strlen(a);
    uint8_t *b = malloc(n / 2 + 1);
    size_t k = 0;
    for (size_t i = 0; i < n;) {
      if (a[i] == '_' || a[i] == ' ') { i++; continue; }
      int hi = zn_hex(a[i]), lo = i + 1 < n ? zn_hex(a[i + 1]) : -1;
      if (hi < 0 || lo < 0) { free(b); return false; }
      b[k++] = (uint8_t)(hi * 16 + lo);
      i += 2;
    }
    out->ptr = b; out->len = k;
    return true;
  }
  if (a[0] == '@' || strcmp(a, "-") == 0) {
    FILE *f = a[0] == '@' ? fopen(a + 1, "rb") : stdin;
    if (!f) return false;
    size_t cap = 4096, k = 0;
    uint8_t *b = malloc(cap);
    size_t r;
    while ((r = fread(b + k, 1, cap - k, f)) > 0) {
      k += r;
      if (k == cap) { cap *= 2; b = realloc(b, cap); }
    }
    if (f != stdin) fclose(f);
    out->ptr = b; out->len = k;
    return true;
  }
  return false;
}

static bool zn_parse_number(const char *a, double *out) {
  if (strcmp(a, "NaN") == 0) { *out = NAN; return true; }
  if (strcmp(a, "Infinity") == 0) { *out = INFINITY; return true; }
  if (strcmp(a, "-Infinity") == 0) { *out = -INFINITY; return true; }
  char *end;
  *out = strtod(a, &end);
  return *a && *end == 0;
}

/* Parse a decimal integer and check it lies in [lo, hi]. */
static bool zn_parse_int(const char *a, __int128 lo, __int128 hi, __int128 *out) {
  const char *p = a;
  bool neg = false;
  if (*p == '-') { neg = true; p++; }
  if (!*p) return false;
  __int128 v = 0;
  for (; *p; p++) {
    if (*p < '0' || *p > '9') return false;
    v = v * 10 + (*p - '0');
    if (v > ((__int128)1 << 65)) return false;
  }
  if (neg) v = -v;
  if (v < lo || v > hi) return false;
  *out = v;
  return true;
}

static bool zn_parse_bool(const char *a, bool *out) {
  if (strcmp(a, "true") == 0) { *out = true; return true; }
  if (strcmp(a, "false") == 0) { *out = false; return true; }
  return false;
}
