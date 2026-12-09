#include <dlfcn.h>
#include <errno.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <pthread.h>
#include <time.h>
#include <unistd.h>

/* `par` jobs: one per worker thread, with its own partial accumulator. */
typedef struct { long lo, hi, acc; } MxParJobL;
typedef struct { long lo, hi; double acc; } MxParJobD;

/* Safety checks in generated code, off by default. `MX_CHECKS=1` in the
   environment makes the backend emit the checked arithmetic below; the
   benchmark in BENCHMARKS.md measures what they cost. */
#ifndef MX_CHECKS
#define MX_CHECKS 0
#endif

/* How many threads a `par` loop should use: MIDAD_THREADS if it is set to a
   positive number, otherwise the machine's online CPUs, never more than the
   loop has iterations. */
static long mx_threads(long iters) {
  long n = 1;
  const char *e = getenv("MIDAD_THREADS");
  if (e && *e) {
    n = strtol(e, NULL, 10);
    if (n < 1) n = 1;
  } else {
    long c = sysconf(_SC_NPROCESSORS_ONLN);
    n = c > 0 ? c : 1;
  }
  if (n > 256) n = 256;
  if (iters < 1) return 1;
  if (n > iters) n = iters;
  return n;
}

#ifdef MX_LIB
/* In a shared library a runtime error must not end the host process: it jumps
   back to the call that entered the library, which reports it. */
static __thread jmp_buf *mx_lib_jb;
static __thread char mx_lib_err[256];
#endif
/* Recursion in a compiled function is bounded by a counter, the way the
   interpreter bounds it. The C stack is the wrong thing to measure: it holds a
   few hundred frames, and running out of it aborts the process instead of
   answering. The limit is the interpreter's, from the same variable, so one
   number describes both lanes. */
static void mx_trap(const char *what);

static _Thread_local long mx_depth = 0;
static _Thread_local long mx_depth_max = 0;

static long mx_depth_limit(void) {
  if (mx_depth_max == 0) {
    long m = 4096;
    const char *e = getenv("MIDAD_MAX_DEPTH");
    if (e && *e) {
      long v = strtol(e, NULL, 10);
      if (v >= 8) m = v;
    }
    mx_depth_max = m;
  }
  return mx_depth_max;
}

static void mx_enter(void) {
  long max = mx_depth_limit();
  if (++mx_depth > max) {
    char buf[160];
    snprintf(buf, sizeof buf,
             "call depth limit (%ld) exceeded: this run allows %ld nested calls; "
             "MIDAD_MAX_DEPTH raises it and the stack grows with it", max, max);
    mx_depth = 0;
    mx_trap(buf);
  }
}

static void mx_leave(void) {
  if (mx_depth > 0) mx_depth--;
}

static void mx_trap(const char *what) {
#ifdef MX_LIB
  if (mx_lib_jb) {
    snprintf(mx_lib_err, sizeof mx_lib_err, "%s", what);
    /* the frames that were running are gone; the counter goes with them */
    mx_depth = 0;
    longjmp(*mx_lib_jb, 1);
  }
#endif
  fprintf(stderr, "midad runtime error: %s\n", what);
  exit(1);
}

#ifdef MX_LIB
/* The loop budget of a served handler.
   A host that calls a compiled handler sets the numbers the interpreter would
   spend on the same request (`mx_ffi_budget_set`): the steps one request may
   use and the wall-clock deadline it may run to. Every loop iteration spends
   one step, and `MX_BUDGET_TICK()` at the top of each loop checks the numbers
   once every MX_TICK_EVERY iterations, which is what keeps a hot loop from
   paying for a call on every pass. A thread that starts with no budget of its
   own - a `par` worker - takes the request's numbers on its first iteration, so
   a loop inside a `par` body is bounded too. A program built into an executable
   never sets them and runs unbounded, exactly like `midad run` on interpreted
   code. A handler blocked inside an external call (a slow `http_get`) is not
   bounded by either number: the check happens between loop iterations. */
#define MX_TICK_EVERY 1024
static long mx_budget_steps = -1;         /* the request's step budget, -1 for none */
static long mx_budget_deadline;           /* CLOCK_MONOTONIC ns, 0 for none */
static __thread long mx_budget_left = -1; /* this thread's remaining steps */
static __thread long mx_tick_n;           /* iterations since the last check */

static long mx_now_ns(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (long)ts.tv_sec * 1000000000L + (long)ts.tv_nsec;
}

static void mx_budget_tick(void) {
  if (mx_budget_left < 0) {
    if (mx_budget_steps < 0) return; /* nothing set: a standalone build */
    mx_budget_left = mx_budget_steps;
  }
  mx_budget_left -= MX_TICK_EVERY;
  if (mx_budget_left < 0) mx_trap("step budget exhausted (possible infinite loop)");
  if (mx_budget_deadline && mx_now_ns() > mx_budget_deadline) mx_trap("time budget exhausted");
}
#define MX_BUDGET_TICK() do { if (++mx_tick_n == MX_TICK_EVERY) { mx_tick_n = 0; mx_budget_tick(); } } while (0)
#else
#define MX_BUDGET_TICK() ((void)0)
#endif

#if MX_CHECKS
static long mx_chk_add(long a, long b) {
  long r;
  if (__builtin_add_overflow(a, b, &r)) mx_trap("integer overflow");
  return r;
}
static long mx_chk_sub(long a, long b) {
  long r;
  if (__builtin_sub_overflow(a, b, &r)) mx_trap("integer overflow");
  return r;
}
static long mx_chk_mul(long a, long b) {
  long r;
  if (__builtin_mul_overflow(a, b, &r)) mx_trap("integer overflow");
  return r;
}
/* `/` is real division on every pair of numbers, so an integer pair divides as
   doubles; only a zero denominator is an error, as it was before. */
static double mx_div(long a, long b) {
  if (b == 0) mx_trap("division by zero");
  return (double)a / (double)b;
}
/* `idiv(a, b)` floors: -7 / 2 is -4, not -3. */
static long mx_idiv(long a, long b) {
  if (b == 0) mx_trap("division by zero");
  if (a == (-9223372036854775807L - 1) && b == -1) mx_trap("integer overflow");
  long q = a / b;
  long r = a % b;
  if (r != 0 && ((r < 0) != (b < 0))) q -= 1;
  return q;
}
static long mx_chk_div(long a, long b) {
  if (b == 0) mx_trap("division by zero");
  if (a == (-9223372036854775807L - 1) && b == -1) mx_trap("integer overflow");
  return a / b;
}
static long mx_chk_rem(long a, long b) {
  if (b == 0) mx_trap("division by zero");
  if (a == (-9223372036854775807LL - 1) && b == -1) mx_trap("integer overflow");
  return a % b;
}
#endif

/* Memory model: reference counting. Every heap object (string, list, map, the
   box inside an option or result) carries `rc`. A new object starts at 1, and
   that one reference belongs to the autorelease pool, which gives it up when the
   statement that made it ends. A variable, a list slot, a map slot or a state
   cell that keeps an object takes its own reference (`mx_rs`, `mx_rl`, ...) and
   gives it back when it is overwritten, when its scope ends, or when the
   container holding it is freed. String literals are static and start at
   MX_IMMORTAL, so they are never freed. */
#define MX_IMMORTAL (1u << 30)
#ifdef MX_PAR
#define MX_INC(r) __atomic_add_fetch(&(r), 1, __ATOMIC_RELAXED)
#define MX_DEC(r) __atomic_sub_fetch(&(r), 1, __ATOMIC_ACQ_REL)
#else
#define MX_INC(r) (++(r))
#define MX_DEC(r) (--(r))
#endif
typedef struct MxBlk MxBlk;
/* `blk` is set on a piece of `split`: the pieces of one split share a block
   with the source string, and a piece's reference count is the block's. */
typedef struct MxStr { long len, cap; char *p; int heap; unsigned rc; MxBlk *blk; } MxStr;
/* The numbers are a wire protocol: a compiled handler's value tag is read by
   the host, whose T_* constants in crates/midad-cli/src/native_routes.rs are
   the same numbers. A new tag goes at the end. */
typedef enum { MX_INT, MX_FLOAT, MX_BOOL, MX_STR, MX_NONE, MX_LIST, MX_MAP, MX_ERR, MX_SOME, MX_NULL } MxTag;
typedef struct MxVal MxVal;
typedef struct MxList { long len, cap; MxVal *items; unsigned rc; int inblk; } MxList;
typedef struct MxMap { long len, cap; MxStr **keys; MxVal *vals; unsigned char *state; unsigned rc; } MxMap;
typedef struct MxBox MxBox;

/* One value: a tag and exactly one payload. The payload is a union so a value
   is 16 bytes instead of 56, which is what a list of 200 pieces actually costs
   in memory traffic. Only the field the tag names is ever read. */
struct MxVal {
  MxTag tag;
  union {
    long i;
    double f;
    MxStr *s;
    MxList *l;
    MxMap *m;
    MxBox *inner; /* payload of an option or an error value */
  };
};

static MxVal mx_none(void);
static MxList *mx_list_new(void);
static MxMap *mx_map_new(void);

/* ---- the request arena (MX_ARENA) ----
   A request that builds maps, lists and strings pays one malloc and one free
   for each object. With MX_ARENA those objects come from a bump arena: the
   allocation is a pointer add on a block this thread already holds, and every
   object the call made is given back at once, in `mx_arena_reset`, when the
   call ends. Each allocation carries its size in the sixteen bytes before it,
   because a buffer that grows (`mx_realloc`) has to copy the old bytes and the
   arena has no other way to know how many there are.
   Every shared library that has no `par` gets this: a `par` program allocates
   on other threads, and a program built into an executable has no call to
   reset at. `MIDAD_ARENA=0` at build time keeps malloc, for measuring. */
/* Set while something that outlives one call is being allocated: the request
   maps the bridge keeps between calls, which a reset would take away. */
static __thread int mx_arena_off;
#ifdef MX_ARENA
typedef struct MxArenaBlk {
  struct MxArenaBlk *next;
  size_t cap, used;
  size_t pad; /* the payload stays 16-aligned, which MxVal needs */
} MxArenaBlk;
static __thread MxArenaBlk *mx_arena_first, *mx_arena_last;
#define MX_ARENA_BLK (256u * 1024u)

static void mx_arena_alloc_fail(void) {
  fprintf(stderr, "midad runtime error: out of memory\n");
  exit(1);
}

static void *mx_arena_alloc(size_t n) {
  size_t need = (n + 16u + 15u) & ~(size_t)15u;
  MxArenaBlk *b = mx_arena_first;
  for (; b; b = b->next)
    if (b->cap - b->used >= need) break;
  if (!b) {
    size_t cap = need > MX_ARENA_BLK ? need : MX_ARENA_BLK;
    b = (MxArenaBlk *)malloc(sizeof(MxArenaBlk) + cap);
    if (!b) mx_arena_alloc_fail();
    b->next = NULL;
    b->cap = cap;
    b->used = 0;
    if (mx_arena_last) mx_arena_last->next = b; else mx_arena_first = b;
    mx_arena_last = b;
  }
  unsigned char *p = (unsigned char *)(b + 1) + b->used;
  b->used += need;
  *(size_t *)p = n;
  return p + 16;
}

static int mx_arena_holds(const void *p) {
  for (MxArenaBlk *b = mx_arena_first; b; b = b->next) {
    const unsigned char *lo = (const unsigned char *)(b + 1);
    if ((const unsigned char *)p >= lo && (const unsigned char *)p < lo + b->cap) return 1;
  }
  return 0;
}

/* Everything one call made goes back at once. The blocks stay for the next
   call, so a server answering the same shapes keeps the memory it has. */
static void mx_arena_reset(void) {
  for (MxArenaBlk *b = mx_arena_first; b; b = b->next) b->used = 0;
}

/* A pointer either came from the arena, and goes back with the reset, or it
   came from malloc, and this is its free. */
static void mx_free(void *p) {
  if (p && !mx_arena_holds(p)) free(p);
}
#else
static void mx_free(void *p) { free(p); }
#endif

/* Like mx_alloc but without zeroing: only for buffers where every byte is
   written before it is read (a hot allocation path). */
static void *mx_alloc_raw(size_t n) {
#ifdef MX_ARENA
  if (!mx_arena_off) return mx_arena_alloc(n ? n : 1);
#endif
  {
  void *p = malloc(n ? n : 1);
  if (!p) { fprintf(stderr, "midad runtime error: out of memory\n"); exit(1); }
  return p;
  }
}

static void *mx_alloc(size_t n) {
#ifdef MX_ARENA
  if (!mx_arena_off) {
    void *p = mx_arena_alloc(n ? n : 1);
    memset(p, 0, n ? n : 1);
    return p;
  }
#endif
  {
  void *p = calloc(1, n ? n : 1);
  if (!p) { fprintf(stderr, "midad runtime error: out of memory\n"); exit(1); }
  return p;
  }
}

/* Never the arena: for the blocks a call reuses from one request to the next. */
static void *mx_alloc_sys(size_t n) {
  void *p = malloc(n ? n : 1);
  if (!p) { fprintf(stderr, "midad runtime error: out of memory\n"); exit(1); }
  return p;
}

/* Grows a buffer. In the arena the old bytes are copied to a new allocation,
   because there is nothing to grow in place; what the old copy held is left
   for the reset. */
static void *mx_realloc(void *p, size_t n) {
#ifdef MX_ARENA
  if (p && !mx_arena_off && mx_arena_holds(p)) {
    size_t old = *(size_t *)((char *)p - 16);
    void *q = mx_arena_alloc(n ? n : 1);
    memcpy(q, p, old < n ? old : n);
    return q;
  }
#endif
  void *q = realloc(p, n ? n : 1);
  if (!q) { fprintf(stderr, "midad runtime error: out of memory\n"); exit(1); }
  return q;
}

/* The pool array outlives every call, so it is never the arena's. */
static void *mx_sys_realloc(void *p, size_t n) {
  void *q = realloc(p, n ? n : 1);
  if (!q) { fprintf(stderr, "midad runtime error: out of memory\n"); exit(1); }
  return q;
}

struct MxBox { unsigned rc; MxVal v; };
/* The pieces of one `split` share one allocation with this header; the source
   string is kept alive for as long as any piece is. */
struct MxBlk { unsigned rc; MxStr *src; };

enum { MXK_STR, MXK_LIST, MXK_MAP, MXK_BOX };
typedef struct { void *p; int k; } MxPoolEnt;
/* The autorelease pool: one per thread. */
static __thread MxPoolEnt *mx_pool_e;
static __thread size_t mx_pool_n, mx_pool_cap;

#ifdef MX_STATS
static long mx_live_objs, mx_made_objs;
#define MX_MADE() (mx_live_objs++, mx_made_objs++)
#define MX_FREED() (mx_live_objs--)
#else
#define MX_MADE() ((void)0)
#define MX_FREED() ((void)0)
#endif

#ifdef MX_STATS
static void mx_stats_report(void) {
  fprintf(stderr, "mx-stats: made=%ld live=%ld\n", mx_made_objs, mx_live_objs);
  FILE *f = fopen("/proc/self/status", "r");
  if (f) {
    char line[256];
    while (fgets(line, sizeof line, f))
      if (strncmp(line, "VmHWM:", 6) == 0) fprintf(stderr, "mx-stats: %s", line);
    fclose(f);
  }
}
__attribute__((constructor)) static void mx_stats_init(void) { atexit(mx_stats_report); }
#endif

static void mx_rel_s(MxStr *s);
static void mx_rel_l(MxList *l);
static void mx_rel_m(MxMap *m);
static void mx_rel_b(MxBox *b);

static inline MxStr *mx_rs(MxStr *s) {
  if (s) { if (s->blk) MX_INC(s->blk->rc); else MX_INC(s->rc); }
  return s;
}
static inline MxList *mx_rl(MxList *l) { if (l) MX_INC(l->rc); return l; }
static inline MxMap *mx_rm(MxMap *m) { if (m) MX_INC(m->rc); return m; }
static inline MxBox *mx_rb(MxBox *b) { if (b) MX_INC(b->rc); return b; }
static inline MxVal mx_rv(MxVal v) {
  switch (v.tag) {
    case MX_STR: mx_rs(v.s); break;
    case MX_LIST: mx_rl(v.l); break;
    case MX_MAP: mx_rm(v.m); break;
    case MX_ERR: case MX_SOME: mx_rb(v.inner); break;
    default: break;
  }
  return v;
}
static void mx_rel_v(MxVal v) {
  switch (v.tag) {
    case MX_STR: mx_rel_s(v.s); break;
    case MX_LIST: mx_rel_l(v.l); break;
    case MX_MAP: mx_rel_m(v.m); break;
    case MX_ERR: case MX_SOME: mx_rel_b(v.inner); break;
    default: break;
  }
}

static void mx_rel_s(MxStr *s) {
  if (!s) return;
  if (s->blk) {
    MxBlk *b = s->blk;
    if (MX_DEC(b->rc) == 0) { mx_rel_s(b->src); mx_free(b); MX_FREED(); }
    return;
  }
  if (MX_DEC(s->rc) == 0) { mx_free(s); MX_FREED(); }
}
static void mx_rel_l(MxList *l) {
  if (!l) return;
  if (MX_DEC(l->rc) != 0) return;
  for (long i = 0; i < l->len; i++) mx_rel_v(l->items[i]);
  if (!l->inblk) mx_free(l->items);
  mx_free(l);
  MX_FREED();
}
static void mx_rel_m(MxMap *m) {
  if (!m) return;
  if (MX_DEC(m->rc) != 0) return;
  for (long i = 0; i < m->cap; i++) {
    if (!m->state[i]) continue;
    mx_rel_s(m->keys[i]);
    mx_rel_v(m->vals[i]);
  }
  mx_free(m->keys);
  mx_free(m);
  MX_FREED();
}
static void mx_rel_b(MxBox *b) {
  if (!b) return;
  if (MX_DEC(b->rc) != 0) return;
  mx_rel_v(b->v);
  mx_free(b);
  MX_FREED();
}

static void mx_pool_push(void *p, int k) {
  if (mx_pool_n == mx_pool_cap) {
    mx_pool_cap = mx_pool_cap ? mx_pool_cap * 2 : 256;
    mx_pool_e = (MxPoolEnt *)mx_sys_realloc(mx_pool_e, sizeof(MxPoolEnt) * mx_pool_cap);
  }
  mx_pool_e[mx_pool_n].p = p;
  mx_pool_e[mx_pool_n].k = k;
  mx_pool_n++;
}
static void mx_pool_drain(size_t mark) {
  while (mx_pool_n > mark) {
    MxPoolEnt e = mx_pool_e[--mx_pool_n];
    switch (e.k) {
      case MXK_STR: mx_rel_s((MxStr *)e.p); break;
      case MXK_LIST: mx_rel_l((MxList *)e.p); break;
      case MXK_MAP: mx_rel_m((MxMap *)e.p); break;
      default: mx_rel_b((MxBox *)e.p); break;
    }
  }
}
#define MX_MARK() (mx_pool_n)
#define MX_DRAIN(m) do { if (mx_pool_n > (m)) mx_pool_drain(m); } while (0)
/* A thread that is about to exit gives back everything its pool holds. */
static void mx_pool_done(void) {
  mx_pool_drain(0);
  free(mx_pool_e);
  mx_pool_e = NULL;
  mx_pool_cap = 0;
}

/* Give a value a reference that the pool drops at the end of the statement:
   what an accessor returns when the thing it hands out lives in a container
   the same statement might change. */
static MxVal mx_hold(MxVal v) {
  switch (v.tag) {
    case MX_STR: mx_rs(v.s); mx_pool_push(v.s, MXK_STR); break;
    case MX_LIST: mx_rl(v.l); mx_pool_push(v.l, MXK_LIST); break;
    case MX_MAP: mx_rm(v.m); mx_pool_push(v.m, MXK_MAP); break;
    case MX_ERR: case MX_SOME: mx_rb(v.inner); mx_pool_push(v.inner, MXK_BOX); break;
    default: break;
  }
  return v;
}
static MxStr *mx_hold_s(MxStr *s) { if (s) { mx_rs(s); mx_pool_push(s, MXK_STR); } return s; }
static MxList *mx_hold_l(MxList *l) { if (l) { mx_rl(l); mx_pool_push(l, MXK_LIST); } return l; }
static MxMap *mx_hold_m(MxMap *m) { if (m) { mx_rm(m); mx_pool_push(m, MXK_MAP); } return m; }
/* The value a function returns: it already holds one reference for the caller
   (taken before the function's locals were released), which the caller's pool
   now owns. */
static MxStr *mx_ret_s(MxStr *s) { if (s) mx_pool_push(s, MXK_STR); return s; }
static MxList *mx_ret_l(MxList *l) { if (l) mx_pool_push(l, MXK_LIST); return l; }
static MxMap *mx_ret_m(MxMap *m) { if (m) mx_pool_push(m, MXK_MAP); return m; }
static MxVal mx_ret_v(MxVal v) {
  switch (v.tag) {
    case MX_STR: mx_pool_push(v.s, MXK_STR); break;
    case MX_LIST: mx_pool_push(v.l, MXK_LIST); break;
    case MX_MAP: mx_pool_push(v.m, MXK_MAP); break;
    case MX_ERR: case MX_SOME: mx_pool_push(v.inner, MXK_BOX); break;
    default: break;
  }
  return v;
}

/* The header and the characters share one allocation: a string costs one
   allocation instead of two, which is most of what the map and split/join rows
   spend their time on. `cap` is the room for characters, not counting the NUL.
   The string starts empty with one reference, owned by the pool. */
static MxStr *mx_str_alloc(long cap) {
  MxStr *s = (MxStr *)mx_alloc_raw(sizeof(MxStr) + (size_t)cap + 1);
  s->len = 0;
  s->cap = cap;
  s->heap = 1;
  s->p = (char *)(s + 1);
  s->rc = 1;
  s->blk = NULL;
  s->p[0] = 0;
  MX_MADE();
  mx_pool_push(s, MXK_STR);
  return s;
}

static MxStr *mx_str_new(const char *src, long len) {
  MxStr *s = mx_str_alloc(len);
  s->len = len;
  if (len > 0) memcpy(s->p, src, (size_t)len);
  s->p[len] = 0;
  return s;
}


/* ---- SHA-256, HMAC-SHA-256, hex and OS randomness ----
   The interpreter answers these from `sha256.rs`; this is the same four
   answers in C, so a compiled program needs no crypto library and the two
   paths can be compared byte for byte. Both sides are checked against the
   published vectors: FIPS 180-4 for SHA-256, RFC 4231 for HMAC. */
#define MX_ROTR(x, n) (((x) >> (n)) | ((x) << (32 - (n))))

static const unsigned int mx_sha_k[64] = {
    0x428a2f98u, 0x71374491u, 0xb5c0fbcfu, 0xe9b5dba5u, 0x3956c25bu, 0x59f111f1u, 0x923f82a4u, 0xab1c5ed5u,
    0xd807aa98u, 0x12835b01u, 0x243185beu, 0x550c7dc3u, 0x72be5d74u, 0x80deb1feu, 0x9bdc06a7u, 0xc19bf174u,
    0xe49b69c1u, 0xefbe4786u, 0x0fc19dc6u, 0x240ca1ccu, 0x2de92c6fu, 0x4a7484aau, 0x5cb0a9dcu, 0x76f988dau,
    0x983e5152u, 0xa831c66du, 0xb00327c8u, 0xbf597fc7u, 0xc6e00bf3u, 0xd5a79147u, 0x06ca6351u, 0x14292967u,
    0x27b70a85u, 0x2e1b2138u, 0x4d2c6dfcu, 0x53380d13u, 0x650a7354u, 0x766a0abbu, 0x81c2c92eu, 0x92722c85u,
    0xa2bfe8a1u, 0xa81a664bu, 0xc24b8b70u, 0xc76c51a3u, 0xd192e819u, 0xd6990624u, 0xf40e3585u, 0x106aa070u,
    0x19a4c116u, 0x1e376c08u, 0x2748774cu, 0x34b0bcb5u, 0x391c0cb3u, 0x4ed8aa4au, 0x5b9cca4fu, 0x682e6ff3u,
    0x748f82eeu, 0x78a5636fu, 0x84c87814u, 0x8cc70208u, 0x90befffau, 0xa4506cebu, 0xbef9a3f7u, 0xc67178f2u,
};

static void mx_sha_block(unsigned int *h, const unsigned char *b) {
  unsigned int w[64];
  int i;
  for (i = 0; i < 16; i++) {
    w[i] = ((unsigned int)b[i * 4] << 24) | ((unsigned int)b[i * 4 + 1] << 16) |
           ((unsigned int)b[i * 4 + 2] << 8) | (unsigned int)b[i * 4 + 3];
  }
  for (i = 16; i < 64; i++) {
    unsigned int s0 = MX_ROTR(w[i - 15], 7) ^ MX_ROTR(w[i - 15], 18) ^ (w[i - 15] >> 3);
    unsigned int s1 = MX_ROTR(w[i - 2], 17) ^ MX_ROTR(w[i - 2], 19) ^ (w[i - 2] >> 10);
    w[i] = w[i - 16] + s0 + w[i - 7] + s1;
  }
  unsigned int a = h[0], bb = h[1], c = h[2], d = h[3];
  unsigned int e = h[4], f = h[5], g = h[6], hh = h[7];
  for (i = 0; i < 64; i++) {
    unsigned int s1 = MX_ROTR(e, 6) ^ MX_ROTR(e, 11) ^ MX_ROTR(e, 25);
    unsigned int ch = (e & f) ^ ((~e) & g);
    unsigned int t1 = hh + s1 + ch + mx_sha_k[i] + w[i];
    unsigned int s0 = MX_ROTR(a, 2) ^ MX_ROTR(a, 13) ^ MX_ROTR(a, 22);
    unsigned int maj = (a & bb) ^ (a & c) ^ (bb & c);
    unsigned int t2 = s0 + maj;
    hh = g; g = f; f = e; e = d + t1;
    d = c; c = bb; bb = a; a = t1 + t2;
  }
  h[0] += a; h[1] += bb; h[2] += c; h[3] += d;
  h[4] += e; h[5] += f; h[6] += g; h[7] += hh;
}

static void mx_sha256(const unsigned char *msg, long len, unsigned char out[32]) {
  unsigned int h[8] = {0x6a09e667u, 0xbb67ae85u, 0x3c6ef372u, 0xa54ff53au,
                       0x510e527fu, 0x9b05688cu, 0x1f83d9abu, 0x5be0cd19u};
  unsigned char block[64];
  unsigned long long bits = (unsigned long long)len * 8ull;
  long i = 0;
  int k;
  while (len - i >= 64) { mx_sha_block(h, msg + i); i += 64; }
  long rem = len - i;
  memset(block, 0, sizeof block);
  if (rem > 0) memcpy(block, msg + i, (size_t)rem);
  block[rem] = 0x80;
  if (rem >= 56) { mx_sha_block(h, block); memset(block, 0, sizeof block); }
  for (k = 0; k < 8; k++) block[63 - k] = (unsigned char)(bits >> (8 * k));
  mx_sha_block(h, block);
  for (k = 0; k < 8; k++) {
    out[k * 4] = (unsigned char)(h[k] >> 24);
    out[k * 4 + 1] = (unsigned char)(h[k] >> 16);
    out[k * 4 + 2] = (unsigned char)(h[k] >> 8);
    out[k * 4 + 3] = (unsigned char)h[k];
  }
}

static void mx_hmac_sha256(const unsigned char *key, long klen,
                           const unsigned char *msg, long mlen, unsigned char out[32]) {
  unsigned char k[64];
  unsigned char pad[64];
  unsigned char inner[32];
  unsigned char tail[64 + 32];
  int i;
  memset(k, 0, sizeof k);
  if (klen > 64) {
    mx_sha256(key, klen, k);
  } else if (klen > 0) {
    memcpy(k, key, (size_t)klen);
  }
  for (i = 0; i < 64; i++) pad[i] = (unsigned char)(k[i] ^ 0x36);
  /* The inner hash is over pad || msg; a 64-byte pad plus the message is
     built in one buffer so the message is hashed once. */
  unsigned char *buf = (unsigned char *)mx_alloc_raw((size_t)(64 + mlen));
  memcpy(buf, pad, 64);
  if (mlen > 0) memcpy(buf + 64, msg, (size_t)mlen);
  mx_sha256(buf, 64 + mlen, inner);
  mx_free(buf);
  for (i = 0; i < 64; i++) pad[i] = (unsigned char)(k[i] ^ 0x5c);
  memcpy(tail, pad, 64);
  memcpy(tail + 64, inner, 32);
  mx_sha256(tail, 96, out);
}

/* Lowercase hex of `n` bytes, two characters per byte. */
static MxStr *mx_hex_of(const unsigned char *bytes, long n) {
  static const char *D = "0123456789abcdef";
  MxStr *s = mx_str_alloc(n * 2);
  long i;
  for (i = 0; i < n; i++) {
    s->p[i * 2] = D[bytes[i] >> 4];
    s->p[i * 2 + 1] = D[bytes[i] & 0x0f];
  }
  s->len = n * 2;
  s->p[s->len] = 0;
  return s;
}

static MxStr *mx_sha256_hex(MxStr *s) {
  unsigned char d[32];
  mx_sha256((const unsigned char *)s->p, s->len, d);
  return mx_hex_of(d, 32);
}

static MxStr *mx_hmac_sha256_hex(MxStr *key, MxStr *msg) {
  unsigned char d[32];
  mx_hmac_sha256((const unsigned char *)key->p, key->len, (const unsigned char *)msg->p, msg->len, d);
  return mx_hex_of(d, 32);
}

static MxStr *mx_hex_encode(MxStr *s) {
  return mx_hex_of((const unsigned char *)s->p, s->len);
}

/* random.hex(n): n bytes from the kernel's generator, hex encoded. There is no
   fallback: a program that cannot read /dev/urandom stops rather than handing
   out a token that looks random. */
static MxStr *mx_random_hex(long n) {
  if (n < 0) n = 0;
  if (n > 1024) n = 1024;
  unsigned char *buf = (unsigned char *)mx_alloc_raw((size_t)(n ? n : 1));
  FILE *f = fopen("/dev/urandom", "rb");
  size_t got = 0;
  if (f) {
    got = fread(buf, 1, (size_t)n, f);
    fclose(f);
  }
  if (got != (size_t)n) {
    mx_free(buf);
    fprintf(stderr, "midad runtime error: random.hex cannot read /dev/urandom\n");
    exit(1);
  }
  MxStr *s = mx_hex_of(buf, n);
  mx_free(buf);
  return s;
}

/* The same per-operation caps as the interpreter (MAX_STRING_BYTES and
   MAX_LIST_LEN in runtime.rs): a program that doubles a string or grows a list
   without end stops with an error instead of being killed by the OS. */
#define MX_MAX_STR (64L * 1024 * 1024)
#define MX_MAX_LIST (4L * 1024 * 1024)
static void mx_check_str(long n) {
  if (n > MX_MAX_STR || n < 0) mx_trap("string would exceed the 64 MiB limit");
}

static MxStr *mx_concat(MxStr *a, MxStr *b) {
  long n = a->len + b->len;
  mx_check_str(n);
  /* spare capacity, so a loop that appends to this string can grow in place */
  long cap = n + n / 2 + 16;
  MxStr *s = mx_str_alloc(cap);
  s->len = n;
  if (a->len > 0) memcpy(s->p, a->p, (size_t)a->len);
  if (b->len > 0) memcpy(s->p + a->len, b->p, (size_t)b->len);
  s->p[n] = 0;
  return s;
}

/* `*slot = *slot + b`. Appends in place when the string in the slot is a plain
   heap string that nothing else holds (one reference, which is the slot's) and
   the compiler has proved it is the only holder of the buffer (see `sole` in
   c_backend.rs); otherwise it builds a new string, takes a reference for the
   slot and gives the old one back. The reference count is checked at run time
   as well, so the analysis cannot make this unsound by being wrong. */
static void mx_concat_own(MxStr **slot, MxStr *b) {
  MxStr *a = *slot;
  if (!a->heap || a->blk || a->rc != 1 || b == a) {
    MxStr *n = mx_rs(mx_concat(a, b));
    mx_rel_s(a);
    *slot = n;
    return;
  }
  long need = a->len + b->len;
  mx_check_str(need);
  if (a->cap < need) {
    long cap = a->cap * 2;
    if (cap < need) cap = need;
    if (cap < 32) cap = 32;
    a = (MxStr *)mx_realloc(a, sizeof(MxStr) + (size_t)cap + 1);
    a->cap = cap;
    a->p = (char *)(a + 1);
  }
  if (b->len > 0) memcpy(a->p + a->len, b->p, (size_t)b->len);
  a->len = need;
  a->p[need] = 0;
  *slot = a;
}

/* One growable output buffer for a template render. Every literal and hole
   appends into it: a render used to allocate a string per hole (escape) and
   copy the whole accumulated text per append (concat), which is what made
   rendering several times slower than Go. `hint` pre-sizes it from the
   template's static text, so the common case never grows. */
typedef struct MxBuf { long len, cap; char *p; } MxBuf;

static void mx_buf_init(MxBuf *b, long hint) {
  long cap = hint > 0 ? hint + 16 : 64;
  b->len = 0;
  b->cap = cap;
  b->p = mx_alloc_raw((size_t)cap + 1);
  b->p[0] = 0;
}

static void mx_buf_put(MxBuf *b, const char *s, long n) {
  if (n <= 0) return;
  long need = b->len + n;
  if (need > b->cap) {
    long cap = b->cap * 2;
    while (cap < need) cap *= 2;
    b->p = mx_realloc(b->p, (size_t)cap + 1);
    b->cap = cap;
  }
  memcpy(b->p + b->len, s, (size_t)n);
  b->len = need;
  b->p[need] = 0;
}

static void mx_buf_put_str(MxBuf *b, MxStr *s) {
  if (s && s->len > 0) mx_buf_put(b, s->p, s->len);
}

/* Escaped in place, straight into the buffer: no intermediate string, and the
   common case of a piece with nothing to escape is one memcpy. */
static void mx_buf_put_escaped(MxBuf *b, MxStr *s) {
  if (!s) return;
  long start = b->len;
  int clean = 1;
  for (long i = 0; i < s->len; i++) {
    unsigned char c = (unsigned char)s->p[i];
    if (c == '&' || c == '<' || c == '>' || c == '"' || c == '\'') { clean = 0; break; }
  }
  if (clean) { mx_buf_put_str(b, s); return; }
  for (long i = 0; i < s->len; i++) {
    unsigned char c = (unsigned char)s->p[i];
    switch (c) {
      case '&': mx_buf_put(b, "&amp;", 5); break;
      case '<': mx_buf_put(b, "&lt;", 4); break;
      case '>': mx_buf_put(b, "&gt;", 4); break;
      case '"': mx_buf_put(b, "&quot;", 6); break;
      case '\'': mx_buf_put(b, "&#39;", 5); break;
      default: mx_buf_put(b, (const char *)&c, 1);
    }
  }
}

static MxStr *mx_to_str(MxVal v);

/* A value formatted straight into the buffer: no string per hole. */
static void mx_buf_put_val(MxBuf *b, MxVal v) {
  char tmp[64];
  switch (v.tag) {
    case MX_STR: mx_buf_put_str(b, v.s); return;
    case MX_INT: { int n = snprintf(tmp, sizeof tmp, "%ld", v.i); mx_buf_put(b, tmp, n); return; }
    case MX_FLOAT: { int n = snprintf(tmp, sizeof tmp, "%g", v.f); mx_buf_put(b, tmp, n); return; }
    case MX_BOOL: if (v.i) mx_buf_put(b, "true", 4); else mx_buf_put(b, "false", 5); return;
    default: { MxStr *s = mx_to_str(v); mx_buf_put_str(b, s); return; }
  }
}

static void mx_buf_put_val_escaped(MxBuf *b, MxVal v) {
  if (v.tag == MX_STR) { mx_buf_put_escaped(b, v.s); return; }
  mx_buf_put_val(b, v);
}

/* The string a render returns. The buffer's characters are handed to the new
   string rather than copied, so a render costs one allocation for the string
   and none for the pieces that went into it. */
static MxStr *mx_buf_finish(MxBuf *b) {
  MxStr *s = mx_str_alloc(b->len);
  s->len = b->len;
  if (b->len > 0) memcpy(s->p, b->p, (size_t)b->len);
  s->p[b->len] = 0;
  mx_free(b->p);
  b->p = NULL;
  b->len = b->cap = 0;
  return s;
}

/* Escape a string for HTML text and attribute positions: the same table as
   midad_core::html::escape and midad_rt_html_escape, so an interpolated value
   renders identically on every path. */
static MxStr *mx_html_escape(MxStr *s) {
  long n = 0;
  for (long i = 0; i < s->len; i++) {
    unsigned char c = (unsigned char)s->p[i];
    n += (c == '&') ? 5 : (c == '<' || c == '>') ? 4 : (c == '"') ? 6 : (c == '\'') ? 5 : 1;
  }
  char *buf = mx_alloc((size_t)n + 1);
  long k = 0;
  for (long i = 0; i < s->len; i++) {
    unsigned char c = (unsigned char)s->p[i];
    switch (c) {
      case '&': memcpy(buf + k, "&amp;", 5); k += 5; break;
      case '<': memcpy(buf + k, "&lt;", 4); k += 4; break;
      case '>': memcpy(buf + k, "&gt;", 4); k += 4; break;
      case '"': memcpy(buf + k, "&quot;", 6); k += 6; break;
      case '\'': memcpy(buf + k, "&#39;", 5); k += 5; break;
      default: buf[k++] = (char)c;
    }
  }
  MxStr *out = mx_str_new(buf, k);
  mx_free(buf);
  return out;
}

static MxStr *mx_of_bool(long v) {
  return v ? mx_str_new("true", 4) : mx_str_new("false", 5);
}

/* Decimal digits of `v` into `buf`, returning the length. snprintf with "%ld"
   was most of the cost of `str(i)` in a loop: it parses a format string and
   goes through the locale machinery to print a number. The text is the same,
   including a leading `-` and LONG_MIN, which is done without overflowing. */
static int mx_fmt_long(char *buf, long v) {
  char tmp[24];
  int n = 0;
  int k = 0;
  unsigned long u = v < 0 ? (unsigned long)(-(v + 1)) + 1 : (unsigned long)v;
  do {
    tmp[n++] = (char)('0' + (int)(u % 10));
    u /= 10;
  } while (u);
  if (v < 0) buf[k++] = '-';
  while (n > 0) buf[k++] = tmp[--n];
  return k;
}

/* A float the way JSON writes one: `null` for NaN and the infinities, and the
   fraction kept on a whole number, which mx_of_double drops for `print`. */
static MxStr *mx_of_json_double(double v) {
  char buf[400];
  int n, i, frac = 0;
  if (v != v || v - v != 0) return mx_str_new("null", 4);
  n = mx_fmt_f64_into(v, buf);
  for (i = 0; i < n; i++) {
    if (buf[i] == '.' || buf[i] == 'e' || buf[i] == 'E') { frac = 1; break; }
  }
  if (!frac) { buf[n++] = '.'; buf[n++] = '0'; }
  return mx_str_new(buf, n);
}

/* A string the way JSON writes one: quoted, serde_json's escape table, and
   every other byte (non-ASCII included) passed through unchanged. */
static MxStr *mx_of_json_str(MxStr *s) {
  char *buf = mx_alloc((size_t)s->len * 6 + 3);
  long k = 0, i;
  buf[k++] = '"';
  for (i = 0; i < s->len; i++) {
    unsigned char c = (unsigned char)s->p[i];
    switch (c) {
      case '"': buf[k++] = '\\'; buf[k++] = '"'; break;
      case '\\': buf[k++] = '\\'; buf[k++] = '\\'; break;
      case '\n': buf[k++] = '\\'; buf[k++] = 'n'; break;
      case '\r': buf[k++] = '\\'; buf[k++] = 'r'; break;
      case '\t': buf[k++] = '\\'; buf[k++] = 't'; break;
      case 8: buf[k++] = '\\'; buf[k++] = 'b'; break;
      case 12: buf[k++] = '\\'; buf[k++] = 'f'; break;
      default:
        if (c < 0x20) { k += snprintf(buf + k, 8, "\\u%04x", c); }
        else buf[k++] = (char)c;
    }
  }
  buf[k++] = '"';
  { MxStr *out = mx_str_new(buf, k); mx_free(buf); return out; }
}

/* The same escape table as mx_of_json_str, straight into a buffer, so a list
   element and a bare string cannot drift apart. */
static void mx_buf_put_json_str(MxBuf *b, MxStr *s) {
  mx_buf_put(b, "\"", 1);
  for (long i = 0; i < s->len; i++) {
    unsigned char c = (unsigned char)s->p[i];
    switch (c) {
      case '"': mx_buf_put(b, "\\\"", 2); break;
      case '\\': mx_buf_put(b, "\\\\", 2); break;
      case '\n': mx_buf_put(b, "\\n", 2); break;
      case '\r': mx_buf_put(b, "\\r", 2); break;
      case '\t': mx_buf_put(b, "\\t", 2); break;
      case 8: mx_buf_put(b, "\\b", 2); break;
      case 12: mx_buf_put(b, "\\f", 2); break;
      default:
        if (c < 0x20) {
          char t[8];
          int n = snprintf(t, sizeof t, "\\u%04x", c);
          mx_buf_put(b, t, n);
        } else {
          mx_buf_put(b, (const char *)&s->p[i], 1);
        }
    }
  }
  mx_buf_put(b, "\"", 1);
}

/* A float the way JSON writes one: `null` for NaN and the infinities, and the
   fraction kept on a whole number. The same rule as mx_of_json_double. */
static void mx_buf_put_json_double(MxBuf *b, double v) {
  char buf[400];
  int n, i, frac = 0;
  if (v != v || v - v != 0) { mx_buf_put(b, "null", 4); return; }
  n = mx_fmt_f64_into(v, buf);
  for (i = 0; i < n; i++) {
    if (buf[i] == '.' || buf[i] == 'e' || buf[i] == 'E') { frac = 1; break; }
  }
  if (!frac) { buf[n++] = '.'; buf[n++] = '0'; }
  mx_buf_put(b, buf, n);
}

static void mx_buf_put_json_long(MxBuf *b, long v) {
  char t[32];
  int n = mx_fmt_long(t, v);
  mx_buf_put(b, t, n);
}

static MxStr *mx_buf_finish_json(MxBuf *b) {
  MxStr *out = mx_str_new(b->p, b->len);
  mx_free(b->p);
  return out;
}

/* Map entries sorted by key bytes: the order the interpreter prints, so a
   native program writes the same JSON text for the same map. */
typedef struct MxJsonKV { MxStr *k; MxVal v; } MxJsonKV;

static int mx_json_kv_cmp(const void *a, const void *b) {
  const MxStr *x = ((const MxJsonKV *)a)->k, *y = ((const MxJsonKV *)b)->k;
  long n = x->len < y->len ? x->len : y->len;
  int c = n > 0 ? memcmp(x->p, y->p, (size_t)n) : 0;
  if (c) return c;
  return (x->len > y->len) - (x->len < y->len);
}

static MxJsonKV *mx_json_sorted_kv(MxMap *m, long *out_n) {
  MxJsonKV *kv = mx_alloc_raw((size_t)(m->len > 0 ? m->len : 1) * sizeof(MxJsonKV));
  long n = 0;
  for (long i = 0; i < m->cap; i++) {
    if (!m->state[i]) continue;
    kv[n].k = m->keys[i];
    kv[n].v = m->vals[i];
    n++;
  }
  if (n > 1) qsort(kv, (size_t)n, sizeof(MxJsonKV), mx_json_kv_cmp);
  *out_n = n;
  return kv;
}

/* One value as JSON text, the way the interpreter writes it: a list and a map
   walk their elements, a whole float keeps its `.0`, `None` and a non-finite
   float are `null`, and an option or a result is its payload. The C values
   carry their tag, so this one walk covers every shape a C build can hold,
   nesting included. The depth is bounded because serde_json's is: past 128
   levels the interpreter refuses, and so does this. */
#define MX_JSON_MAX_DEPTH 128

static MxVal mx_some_payload(MxVal v);
static MxVal mx_err_payload(MxVal v);

static void mx_json_val_into(MxBuf *b, MxVal v, int depth) {
  if (depth > MX_JSON_MAX_DEPTH) {
    mx_trap("json.stringify: nesting deeper than 128 levels");
  }
  switch (v.tag) {
    case MX_INT: mx_buf_put_json_long(b, v.i); break;
    case MX_FLOAT: mx_buf_put_json_double(b, v.f); break;
    case MX_BOOL: mx_buf_put_str(b, mx_of_bool(v.i)); break;
    case MX_STR: mx_buf_put_json_str(b, v.s); break;
    case MX_NONE:
    case MX_NULL: mx_buf_put(b, "null", 4); break;
    case MX_SOME: mx_json_val_into(b, mx_some_payload(v), depth + 1); break;
    case MX_ERR: mx_json_val_into(b, mx_err_payload(v), depth + 1); break;
    case MX_LIST:
      mx_buf_put(b, "[", 1);
      for (long i = 0; i < v.l->len; i++) {
        if (i) mx_buf_put(b, ",", 1);
        mx_json_val_into(b, v.l->items[i], depth + 1);
      }
      mx_buf_put(b, "]", 1);
      break;
    case MX_MAP: {
      long n = 0;
      MxJsonKV *kv = mx_json_sorted_kv(v.m, &n);
      mx_buf_put(b, "{", 1);
      for (long i = 0; i < n; i++) {
        if (i) mx_buf_put(b, ",", 1);
        mx_buf_put_json_str(b, kv[i].k);
        mx_buf_put(b, ":", 1);
        mx_json_val_into(b, kv[i].v, depth + 1);
      }
      mx_buf_put(b, "}", 1);
      mx_free(kv);
      break;
    }
  }
}

static MxStr *mx_of_json_list(MxList *l) {
  MxBuf b;
  mx_buf_init(&b, 16 + l->len * 8);
  MxVal v;
  memset(&v, 0, sizeof v);
  v.tag = MX_LIST;
  v.l = l;
  mx_json_val_into(&b, v, 0);
  return mx_buf_finish_json(&b);
}

/* Any tagged value as JSON text: the C backend's expressions are `MxVal`, so
   this is the entry point for a value whose type the backend was not told. */
static MxStr *mx_of_json_val(MxVal v) {
  MxBuf b;
  mx_buf_init(&b, 32);
  mx_json_val_into(&b, v, 0);
  return mx_buf_finish_json(&b);
}

static MxStr *mx_of_json_map(MxMap *m) {
  MxBuf b;
  mx_buf_init(&b, 16 + m->len * 16);
  MxVal v;
  memset(&v, 0, sizeof v);
  v.tag = MX_MAP;
  v.m = m;
  mx_json_val_into(&b, v, 0);
  return mx_buf_finish_json(&b);
}

static MxStr *mx_of_long(long v) {
  char buf[32];
  int n = mx_fmt_long(buf, v);
  return mx_str_new(buf, n);
}

static MxStr *mx_of_double(double v) {
  char buf[400];
  int n = mx_fmt_f64_into(v, buf);
  return mx_str_new(buf, n);
}

/* `float.fixed(x, n)`: exactly n decimals, the one format control in the
   language. `%.*f` rounds the way Rust's `{:.*}` does, ties included, and the
   two special values are spelled the way the interpreter spells them, so the
   interpreter and this backend print one string rather than two. */
static MxStr *mx_of_fixed(double v, long digits) {
  char buf[400];
  int n;
  if (v != v) return mx_str_new("NaN", 3);
  if (v - v != 0) return v > 0 ? mx_str_new("inf", 3) : mx_str_new("-inf", 4);
  if (digits < 0) digits = 0;
  if (digits > 20) digits = 20;
  n = snprintf(buf, sizeof buf, "%.*f", (int)digits, v);
  if (n < 0) return mx_str_new("", 0);
  if ((size_t)n >= sizeof buf) n = (int)(sizeof buf) - 1;
  return mx_str_new(buf, n);
}

/* Byte order, shorter first on a shared prefix: what the interpreter does. */
static int mx_strcmp(MxStr *a, MxStr *b) {
  long n = a->len < b->len ? a->len : b->len;
  int c = memcmp(a->p, b->p, (size_t)n);
  if (c != 0) return c < 0 ? -1 : 1;
  return a->len < b->len ? -1 : (a->len > b->len ? 1 : 0);
}

static int mx_streq(MxStr *a, MxStr *b) {
  return a->len == b->len && memcmp(a->p, b->p, (size_t)a->len) == 0;
}

static int mx_try_parse_long(MxStr *s, long *out);
static long mx_parse_long(MxStr *s);
static double mx_parse_double(MxStr *s);
static long mx_double_to_long(double d);

static MxVal mx_some(MxVal payload) {
  MxVal v;
  memset(&v, 0, sizeof v);
  v.tag = MX_SOME;
  v.inner = (MxBox *)mx_alloc_raw(sizeof(MxBox));
  v.inner->rc = 1;
  v.inner->v = mx_rv(payload);
  MX_MADE();
  mx_pool_push(v.inner, MXK_BOX);
  return v;
}

/* Strict numeric parsing: the whole string must be a number, with surrounding
   spaces allowed, exactly like the interpreter's trim + parse. A partial match
   ("7x") is not a number, and out-of-range is not a number either.
   Both parsers respect MxStr.len: a piece of a split document is not
   NUL-terminated (the character after it is the separator), so parsing it with
   strtol read past the piece and refused a perfectly good number. */
static int mx_is_space(char c) { return c == ' ' || c == '\t' || c == '\n' || c == '\r'; }

static int mx_try_parse_long(MxStr *s, long *out) {
  const char *p = s->p, *end = s->p + s->len;
  const char *digits;
  int neg = 0;
  long v = 0;
  while (p < end && mx_is_space(*p)) p++;
  if (p < end && (*p == '+' || *p == '-')) {
    neg = (*p == '-');
    p++;
  }
  digits = p;
  while (p < end && *p >= '0' && *p <= '9') {
    int d = *p - '0';
    if (v > (LONG_MAX - d) / 10) return 0;
    v = v * 10 + d;
    p++;
  }
  if (p == digits) return 0;
  while (p < end && mx_is_space(*p)) p++;
  if (p != end) return 0;
  *out = neg ? -v : v;
  return 1;
}

static int mx_try_parse_double(MxStr *s, double *out) {
  char buf[64];
  char *end = NULL;
  double v;
  if (s->len <= 0 || s->len >= (long)sizeof(buf)) return 0;
  memcpy(buf, s->p, (size_t)s->len);
  buf[s->len] = '\0';
  errno = 0;
  v = strtod(buf, &end);
  if (end == buf) return 0;
  while (*end && mx_is_space(*end)) end++;
  if (*end != '\0') return 0;
  if (errno == ERANGE) return 0;
  *out = v;
  return 1;
}

static long mx_parse_long(MxStr *s) {
  long v;
  if (!mx_try_parse_long(s, &v)) mx_trap("`int`: not an integer");
  return v;
}

static double mx_parse_double(MxStr *s) {
  double v;
  if (!mx_try_parse_double(s, &v)) mx_trap("`float`: not a number");
  return v;
}

/* A float too large for i64 used to saturate silently. Refuse it instead, so a
   bad number cannot become a plausible-looking id or amount. */
static long mx_double_to_long(double d) {
  if (!(d == d) || d - d != 0) mx_trap("`int`: cannot convert to int");
  if (d >= 9223372036854775808.0 || d < -9223372036854775808.0)
    mx_trap("`int`: out of range");
  return (long)d;
}

/* `abs`, `min` and `max` keep the type they were given. The int form of `abs`
   refuses the one value with no positive counterpart, the way `-` refuses
   overflow. `min`/`max` compare with `<` and `>` so a NaN loses the comparison
   here exactly as it does in the interpreter's `if x < y`. */
static long mx_abs_long(long v) {
  if (v == LONG_MIN) mx_trap("integer overflow");
  return v < 0 ? -v : v;
}

static double mx_abs_double(double v) { return v < 0 ? -v : v; }

static long mx_min_long(long a, long b) { return a < b ? a : b; }
static long mx_max_long(long a, long b) { return a > b ? a : b; }
static double mx_min_double(double a, double b) { return a < b ? a : b; }
static double mx_max_double(double a, double b) { return a > b ? a : b; }

/* `round`, `floor` and `ceil` answer a whole number. A value that cannot be one
   (not finite, or outside the i64 range) is refused with the words `int` uses,
   rather than wrapped into a plausible-looking id or amount. */
static long mx_whole(double d, const char *name) {
  if (!(d == d) || d - d != 0) {
    char buf[64];
    snprintf(buf, sizeof buf, "%s: cannot convert to int", name);
    mx_trap(buf);
  }
  if (d >= 9223372036854775808.0 || d < -9223372036854775808.0) {
    char buf[64];
    snprintf(buf, sizeof buf, "%s: out of range", name);
    mx_trap(buf);
  }
  return (long)d;
}

/* Truncation, then the one step it takes to reach the floor or the ceiling, and
   half away from zero for `round`, which is what Rust's `f64::round` does. The
   cast is safe: `mx_whole` has already refused every value outside the range. */
static long mx_floor_long(double d) {
  long t = mx_whole(d, "`floor`");
  return (double)t > d ? t - 1 : t;
}

static long mx_ceil_long(double d) {
  long t = mx_whole(d, "`ceil`");
  return (double)t < d ? t + 1 : t;
}

static long mx_round_long(double d) {
  long t = mx_whole(d, "`round`");
  double frac = d - (double)t;
  if (frac >= 0.5) return t + 1;
  if (frac <= -0.5) return t - 1;
  return t;
}

static MxVal mx_some_of(MxVal v) { return mx_some(v); }

static MxVal mx_parse_long_opt(MxStr *s) {
  long v;
  MxVal out;
  if (!mx_try_parse_long(s, &v)) return mx_none();
  memset(&out, 0, sizeof out);
  out.tag = MX_INT;
  out.i = v;
  return mx_some(out);
}

static MxVal mx_parse_double_opt(MxStr *s) {
  double v;
  MxVal out;
  if (!mx_try_parse_double(s, &v)) return mx_none();
  memset(&out, 0, sizeof out);
  out.tag = MX_FLOAT;
  out.f = v;
  return mx_some(out);
}

static long mx_parse_long_or(MxStr *s, long fallback) {
  long v;
  return mx_try_parse_long(s, &v) ? v : fallback;
}

static double mx_parse_double_or(MxStr *s, double fallback) {
  double v;
  return mx_try_parse_double(s, &v) ? v : fallback;
}

static MxVal mx_some_payload(MxVal v) {
  return v.tag == MX_SOME && v.inner ? v.inner->v : v;
}

static MxVal mx_err(MxVal payload) {
  MxVal v;
  memset(&v, 0, sizeof v);
  v.tag = MX_ERR;
  v.inner = (MxBox *)mx_alloc_raw(sizeof(MxBox));
  v.inner->rc = 1;
  v.inner->v = mx_rv(payload);
  MX_MADE();
  mx_pool_push(v.inner, MXK_BOX);
  return v;
}

static MxVal mx_err_payload(MxVal v) {
  return v.tag == MX_ERR && v.inner ? v.inner->v : mx_none();
}

static MxVal mx_none(void) { MxVal v; memset(&v, 0, sizeof v); v.tag = MX_NONE; return v; }
/* The SQL null a `db.query` row carries, and the one `is_null` asks about.
   It is not `MX_NONE`: an empty option prints `None` and reports `option`,
   while this prints `null` and reports `null`, exactly as the interpreter's
   `Value::Null` does. */
static MxVal mx_null(void) { MxVal v; memset(&v, 0, sizeof v); v.tag = MX_NULL; return v; }
static int mx_is_null(MxVal v) { return v.tag == MX_NULL; }
static MxVal mx_str(MxStr *s) { MxVal v; memset(&v, 0, sizeof v); v.tag = MX_STR; v.s = s; return v; }
/* hex.decode(s): Some(text) when the bytes are valid UTF-8, None when they are
   not hex or not text. A byte string has no string to be, so this refuses
   instead of replacing bytes. */
static int mx_hex_digit(unsigned char c) {
  if (c >= '0' && c <= '9') return (int)(c - '0');
  if (c >= 'a' && c <= 'f') return (int)(c - 'a' + 10);
  if (c >= 'A' && c <= 'F') return (int)(c - 'A' + 10);
  return -1;
}

static int mx_utf8_valid(const char *p, long n) {
  long i = 0;
  while (i < n) {
    unsigned char c = (unsigned char)p[i];
    long need;
    unsigned int cp;
    if (c < 0x80) { i++; continue; }
    if ((c & 0xE0) == 0xC0) { need = 1; cp = (unsigned int)(c & 0x1F); }
    else if ((c & 0xF0) == 0xE0) { need = 2; cp = (unsigned int)(c & 0x0F); }
    else if ((c & 0xF8) == 0xF0) { need = 3; cp = (unsigned int)(c & 0x07); }
    else return 0;
    if (i + need >= n) return 0;
    for (long k = 1; k <= need; k++) {
      unsigned char b = (unsigned char)p[i + k];
      if ((b & 0xC0) != 0x80) return 0;
      cp = (cp << 6) | (unsigned int)(b & 0x3F);
    }
    if (need == 1 && cp < 0x80) return 0;
    if (need == 2 && cp < 0x800) return 0;
    if (need == 3 && (cp < 0x10000 || cp > 0x10FFFF)) return 0;
    if (cp >= 0xD800 && cp <= 0xDFFF) return 0;
    i += need + 1;
  }
  return 1;
}

static MxVal mx_hex_decode(MxStr *s) {
  if (s->len % 2 != 0) return mx_none();
  long n = s->len / 2;
  char *buf = (char *)mx_alloc_raw((size_t)(n ? n : 1));
  for (long i = 0; i < n; i++) {
    int hi = mx_hex_digit((unsigned char)s->p[i * 2]);
    int lo = mx_hex_digit((unsigned char)s->p[i * 2 + 1]);
    if (hi < 0 || lo < 0) { mx_free(buf); return mx_none(); }
    buf[i] = (char)((hi << 4) | lo);
  }
  if (!mx_utf8_valid(buf, n)) { mx_free(buf); return mx_none(); }
  MxStr *out = mx_str_new(buf, n);
  mx_free(buf);
  return mx_some(mx_str(out));
}

static MxVal mx_int(long i) { MxVal v; memset(&v, 0, sizeof v); v.tag = MX_INT; v.i = i; return v; }
static MxVal mx_float(double f) { MxVal v; memset(&v, 0, sizeof v); v.tag = MX_FLOAT; v.f = f; return v; }
static MxVal mx_bool(long b) { MxVal v; memset(&v, 0, sizeof v); v.tag = MX_BOOL; v.i = b; return v; }


/* read_file(path): Some(contents), or None when the file cannot be read. The
   permission check happens before the call is emitted, not here. */
/* The paths a native build was granted, baked into the program by the codegen.
   A native grant binds a path, and the run-time check here keeps it binding the
   same file the interpreter's check binds: the literal path, with no symlink
   standing in it. Without this a granted path that someone else can replace
   reads or writes anything the process can reach. */
#ifndef MX_GRANTS_DEFINED
static const char *const mx_grant_read[] = {0};
static const size_t mx_grant_read_n = 0;
static const char *const mx_grant_write[] = {0};
static const size_t mx_grant_write_n = 0;
#endif

/* The directory the `.md` came from, baked into the program by the codegen.
   A relative grant and a relative path both mean a path in that directory,
   which is the rule the interpreter applies (`check::anchored`), so a compiled
   program opens the same files as the interpreted one wherever the process was
   started. Empty means the working directory. */
#ifndef MX_PROGRAM_DIR_DEFINED
static const char *mx_program_dir = "";
#endif

/* `path` as the program means it: an absolute path stands as written, a
   relative one joins the program's directory. Returns `buf` when it joined, or
   `path` itself when there was nothing to join or the result does not fit. */
static const char *mx_anchor(const char *path, char *buf, size_t n) {
  if (path[0] == '/' || mx_program_dir[0] == '\0') return path;
  int written = snprintf(buf, n, "%s/%s", mx_program_dir, path);
  if (written < 0 || (size_t)written >= n) return path;
  return buf;
}

#include <sys/stat.h>
#include <unistd.h>

/* The most grants a program may carry, and the locations they resolved to when
   the program started. Resolved once, here, and never again: a link swapped
   after startup changes where a path resolves, so it stops matching this table
   and the call is denied. Re-resolving per call would follow the swap. */
#define MX_GRANTS_MAX 64
static char *mx_grant_read_slots[MX_GRANTS_MAX];
static size_t mx_grant_read_slots_n = 0;
static char *mx_grant_write_slots[MX_GRANTS_MAX];
static size_t mx_grant_write_slots_n = 0;
/* The grants that name a directory (`data/` or `data/**`): the text as the
   program wrote it, anchored, and the directory it resolved to when the table
   was registered. A target whose parent resolves inside one of these is inside
   the grant. The rule is `midad_core::check::fs_ok_runtime_inner`'s, written
   again for the C runtime. */
static char *mx_grant_read_dirs[MX_GRANTS_MAX];
static char *mx_grant_read_dir_slots[MX_GRANTS_MAX];
static size_t mx_grant_read_dirs_n = 0;
static char *mx_grant_write_dirs[MX_GRANTS_MAX];
static char *mx_grant_write_dir_slots[MX_GRANTS_MAX];
static size_t mx_grant_write_dirs_n = 0;
static int mx_grants_resolved = 0;

/* Where `path` points: the directory resolved with realpath(3), the last
   component kept as written, so a symlink standing at the name itself is not
   followed. NULL when there is nothing there to resolve. */
static char *mx_slot_of(const char *path) {
  const char *slash = strrchr(path, '/');
  if (!slash || slash == path) return NULL;
  size_t dirlen = (size_t)(slash - path);
  char dir[4096];
  if (dirlen == 0 || dirlen >= sizeof dir) return NULL;
  memcpy(dir, path, dirlen);
  dir[dirlen] = '\0';
  char *real = realpath(dir, NULL);
  if (!real) return NULL;
  const char *name = slash + 1;
  size_t rl = strlen(real), nl = strlen(name);
  char *out = (char *)malloc(rl + nl + 2);
  if (!out) { free(real); return NULL; }
  memcpy(out, real, rl);
  out[rl] = '/';
  memcpy(out + rl + 1, name, nl + 1);
  free(real);
  return out;
}

/* A grant that names a directory: `data/` or `data/**`. */
static int mx_is_dir_grant(const char *g) {
  size_t n = strlen(g);
  if (n && g[n - 1] == '/') return 1;
  return n >= 3 && strcmp(g + n - 3, "/**") == 0;
}

/* The granted directory without its trailing `/` or `/**`. */
static char *mx_dir_of_grant(const char *g) {
  size_t n = strlen(g);
  if (n >= 3 && strcmp(g + n - 3, "/**") == 0) n -= 3;
  if (n && g[n - 1] == '/') n -= 1;
  if (n == 0) return strdup("/");
  char *out = (char *)malloc(n + 1);
  if (!out) return NULL;
  memcpy(out, g, n);
  out[n] = '\0';
  return out;
}

/* Collect the directory grants of one table, anchored, with the directory each
   resolved to. A directory that is not there resolves to NULL and covers
   nothing, the way a failed `canonicalize` does in the interpreter. */
static void mx_resolve_dirs(const char *const *grants, size_t n, char **texts, char **slots,
                            size_t *count) {
  *count = 0;
  if (n > MX_GRANTS_MAX) return;
  for (size_t i = 0; i < n; i++) {
    if (!grants[i]) continue;
    char gbuf[4200];
    const char *g = mx_anchor(grants[i], gbuf, sizeof gbuf);
    if (!mx_is_dir_grant(g)) continue;
    char *dir = mx_dir_of_grant(g);
    if (!dir) continue;
    if (*count < MX_GRANTS_MAX) {
      texts[*count] = strdup(g);
      slots[*count] = realpath(dir, NULL);
      (*count)++;
    }
    free(dir);
  }
}

/* Resolve the granted paths once, at startup. More grants than the table holds
   leaves it empty, so every read is denied: fail closed. */
static void mx_resolve_grants(void) {
  if (mx_grants_resolved) return;
  mx_grants_resolved = 1;
  if (mx_grant_read_n <= MX_GRANTS_MAX) {
    mx_grant_read_slots_n = mx_grant_read_n;
    for (size_t i = 0; i < mx_grant_read_n; i++) {
      char gbuf[4200];
      mx_grant_read_slots[i] =
          mx_grant_read[i] ? mx_slot_of(mx_anchor(mx_grant_read[i], gbuf, sizeof gbuf)) : NULL;
    }
  }
  if (mx_grant_write_n <= MX_GRANTS_MAX) {
    mx_grant_write_slots_n = mx_grant_write_n;
    for (size_t i = 0; i < mx_grant_write_n; i++) {
      char gbuf[4200];
      mx_grant_write_slots[i] =
          mx_grant_write[i] ? mx_slot_of(mx_anchor(mx_grant_write[i], gbuf, sizeof gbuf)) : NULL;
    }
  }
  mx_resolve_dirs(mx_grant_read, mx_grant_read_n, mx_grant_read_dirs, mx_grant_read_dir_slots,
                  &mx_grant_read_dirs_n);
  mx_resolve_dirs(mx_grant_write, mx_grant_write_n, mx_grant_write_dirs, mx_grant_write_dir_slots,
                  &mx_grant_write_dirs_n);
}

/* Run it when the program is loaded, not when main starts: a handler compiled
   into a shared object has no main, and the table has to be fixed before the
   first read either way. The lazy call in mx_granted covers a compiler without
   the attribute; both are guarded, so it happens once. */
#if defined(__GNUC__) || defined(__clang__)
__attribute__((constructor))
static void mx_resolve_grants_at_load(void) { mx_resolve_grants(); }
#endif

/* A symlink standing at the path itself is refused before anything is compared:
   the grant names a file, not whatever a link at that name points at now. */
static int mx_last_is_symlink(const char *path) {
  struct stat st;
  return lstat(path, &st) == 0 && S_ISLNK(st.st_mode);
}

/* The grant decision for one call: the target must resolve to a slot a grant
   resolved to, or, where nothing resolves at all, be the granted name itself (a
   write that creates the file). The decision is made before the target is
   touched: only the parent directory is resolved, which is the comparison the
   table is made of. Nothing here looks at the target, so a refusal can never
   say whether the file is there. */
static int mx_granted_in(const char *path_raw, const char *const *grants, size_t grants_n,
                         char **slots, size_t slots_n, char **dirs, char **dir_slots,
                         size_t dirs_n) {
  char buf[4200];
  const char *path = mx_anchor(path_raw, buf, sizeof buf);
  mx_resolve_grants();
  char *slot = mx_slot_of(path);
  if (!slot) {
    /* Nothing resolves, so there is no file there to open: the text is all
       there is, and the name has to be one the program was granted. */
    for (size_t i = 0; i < grants_n; i++) {
      char gbuf[4200];
      const char *g = grants[i] ? mx_anchor(grants[i], gbuf, sizeof gbuf) : NULL;
      if (g && strcmp(g, path) == 0) return 1;
    }
    return 0;
  }
  int ok = 0;
  for (size_t i = 0; i < slots_n; i++) {
    if (slots[i] && strcmp(slots[i], slot) == 0) { ok = 1; break; }
  }
  for (size_t i = 0; !ok && i < dirs_n; i++) {
    if (!dirs[i] || !dir_slots[i]) continue;
    /* A link standing at the granted directory, or at the target's own name,
       is refused: a grant names a slot, not whatever a link points at. */
    char dbuf[4200];
    char *dir = mx_dir_of_grant(dirs[i]);
    if (!dir) continue;
    snprintf(dbuf, sizeof dbuf, "%s", dir);
    free(dir);
    if (mx_last_is_symlink(dbuf) || mx_last_is_symlink(path)) continue;
    size_t rl = strlen(dir_slots[i]);
    if (strncmp(slot, dir_slots[i], rl) == 0 && slot[rl] == '/' &&
        strcmp(slot, dir_slots[i]) != 0) {
      ok = 1;
    }
  }
  free(slot);
  return ok;
}

static int mx_granted(const char *path_raw) {
  return mx_granted_in(path_raw, mx_grant_read, mx_grant_read_n, mx_grant_read_slots,
                       mx_grant_read_slots_n, mx_grant_read_dirs, mx_grant_read_dir_slots,
                       mx_grant_read_dirs_n);
}

static int mx_granted_write(const char *path_raw) {
  return mx_granted_in(path_raw, mx_grant_write, mx_grant_write_n, mx_grant_write_slots,
                       mx_grant_write_slots_n, mx_grant_write_dirs, mx_grant_write_dir_slots,
                       mx_grant_write_dirs_n);
}

/* Whether `p` carries a `..` component. A path that climbs is never matched by
   text: the runtime decides with resolved locations instead. */
static int mx_has_dotdot(const char *p) {
  const char *c = p;
  while (*c) {
    while (*c == '/') c++;
    const char *start = c;
    while (*c && *c != '/') c++;
    if (c - start == 2 && start[0] == '.' && start[1] == '.') return 1;
  }
  return 0;
}

/* Whether a grant covers the target by text, the way the checker does it: the
   exact path, or a directory grant whose components prefix the target's. */
static int mx_text_covers(const char *grant, const char *target) {
  if (strcmp(grant, target) == 0) return 1;
  if (!mx_is_dir_grant(grant)) return 0;
  if (mx_has_dotdot(target)) return 0;
  char *dir = mx_dir_of_grant(grant);
  if (!dir) return 0;
  size_t dl = strlen(dir);
  int ok = 0;
  if (strncmp(target, dir, dl) == 0 && target[dl] == '/' && target[dl + 1] != '\0') ok = 1;
  free(dir);
  return ok;
}

/* The directory a refused path names that is not there, as the program wrote
   it, or NULL. Only a target the grant covers by text can be a missing
   directory, so this sentence can never say whether a path outside the grant
   has a directory. This is `midad_core::check::missing_parent`. */
static char *mx_missing_parent(const char *written, const char *at, int write_side) {
  const char *slash = strrchr(written, '/');
  if (!slash || slash == written) return NULL;
  int covered = 0;
  if (write_side) {
    for (size_t i = 0; i < mx_grant_write_n && !covered; i++) {
      char gbuf[4200];
      const char *g = mx_grant_write[i] ? mx_anchor(mx_grant_write[i], gbuf, sizeof gbuf) : NULL;
      if (g && mx_text_covers(g, at)) covered = 1;
    }
  } else {
    for (size_t i = 0; i < mx_grant_read_n && !covered; i++) {
      char gbuf[4200];
      const char *g = mx_grant_read[i] ? mx_anchor(mx_grant_read[i], gbuf, sizeof gbuf) : NULL;
      if (g && mx_text_covers(g, at)) covered = 1;
    }
  }
  if (!covered) return NULL;
  char pbuf[4200];
  snprintf(pbuf, sizeof pbuf, "%s", at);
  char *sl2 = strrchr(pbuf, '/');
  if (!sl2 || sl2 == pbuf) return NULL;
  *sl2 = '\0';
  struct stat st;
  if (stat(pbuf, &st) == 0) return NULL;
  size_t n = (size_t)(slash - written);
  char *out = (char *)malloc(n + 1);
  if (!out) return NULL;
  memcpy(out, written, n);
  out[n] = '\0';
  return out;
}

static void mx_deny(const char *what, const char *path, const char *perm) {
  char msg[4400];
  snprintf(msg, sizeof msg, "`%s` on \"%s\" denied: missing `%s` permission", what, path, perm);
  mx_trap(msg);
}

static MxVal mx_read_file(MxStr *p) {
  char abuf[4200];
  const char *at = mx_anchor(p->p, abuf, sizeof abuf);
  if (!mx_granted(p->p) || mx_last_is_symlink(at)) {
    char *d = mx_missing_parent(p->p, at, 0);
    if (d) {
      char msg[4400];
      snprintf(msg, sizeof msg, "`read_file` refused \"%s\": the directory \"%s\" does not exist",
               p->p, d);
      free(d);
      mx_trap(msg);
    }
    mx_deny("read_file", p->p, "fs_read");
  }
  FILE *f = fopen(at, "rb");
  if (!f) return mx_none();
  if (fseek(f, 0, SEEK_END) != 0) { fclose(f); return mx_none(); }
  long n = ftell(f);
  if (n < 0) { fclose(f); return mx_none(); }
  if ((unsigned long)n > 16777216UL) {
    fclose(f);
    mx_trap("`read_file` refused: the file is over the 16 MiB (16777216 byte) limit");
  }
  rewind(f);
  char *buf = (char *)mx_alloc_raw((size_t)n + 1);
  size_t got = fread(buf, 1, (size_t)n, f);
  fclose(f);
  buf[got] = '\0';
  MxStr *out = mx_str_new(buf, (long)got);
  mx_free(buf);
  return mx_some(mx_str(out));
}

/* Write a string to a granted path: the byte count on success, the OS message
   on failure, the way the interpreter answers. The grant decision comes first,
   so a refusal names the permission and never the file's existence. */
static MxVal mx_write_file(MxStr *p, MxStr *c) {
  char abuf[4200];
  const char *at = mx_anchor(p->p, abuf, sizeof abuf);
  if (!mx_granted_write(p->p) || mx_last_is_symlink(at)) {
    char *d = mx_missing_parent(p->p, at, 1);
    if (d) {
      char msg[4400];
      snprintf(msg, sizeof msg, "`write_file` refused \"%s\": the directory \"%s\" does not exist",
               p->p, d);
      free(d);
      mx_trap(msg);
    }
    mx_deny("write_file", p->p, "fs_write");
  }
  FILE *f = fopen(at, "wb");
  if (!f) {
    int e = errno;
    char msg[4400];
    snprintf(msg, sizeof msg, "%s (os error %d): %s", strerror(e), e, p->p);
    return mx_err(mx_str(mx_str_new(msg, (long)strlen(msg))));
  }
  size_t want = (size_t)c->len;
  size_t wrote = want ? fwrite(c->p, 1, want, f) : 0;
  int bad = ferror(f) || wrote != want;
  int e = errno;
  if (fclose(f) != 0 && !bad) { bad = 1; e = errno; }
  if (bad) {
    char msg[4400];
    snprintf(msg, sizeof msg, "%s (os error %d): %s", strerror(e), e, p->p);
    return mx_err(mx_str(mx_str_new(msg, (long)strlen(msg))));
  }
  return mx_int((long)want);
}

static MxVal mx_list_val(MxList *l) { MxVal v; memset(&v, 0, sizeof v); v.tag = MX_LIST; v.l = l; return v; }
static MxVal mx_map_val(MxMap *m) { MxVal v; memset(&v, 0, sizeof v); v.tag = MX_MAP; v.m = m; return v; }

static MxList *mx_as_list(MxVal v) {
  return v.tag == MX_LIST ? v.l : mx_list_new();
}

static MxMap *mx_as_map(MxVal v) {
  return v.tag == MX_MAP ? v.m : mx_map_new();
}

static long mx_as_long(MxVal v) {
  if (v.tag == MX_SOME) v = mx_some_payload(v);
  switch (v.tag) {
    case MX_INT: case MX_BOOL: return v.i;
    case MX_FLOAT: return mx_double_to_long(v.f);
    case MX_STR: return mx_parse_long(v.s);
    default: return 0;
  }
}

static double mx_as_double(MxVal v) {
  if (v.tag == MX_SOME) v = mx_some_payload(v);
  switch (v.tag) {
    case MX_INT: case MX_BOOL: return (double)v.i;
    case MX_FLOAT: return v.f;
    case MX_STR: return mx_parse_double(v.s);
    default: return 0;
  }
}

static MxStr *mx_to_str(MxVal v) {
  switch (v.tag) {
    case MX_SOME: return mx_to_str(mx_some_payload(v));
    case MX_STR: return v.s;
    case MX_FLOAT: return mx_of_double(v.f);
    case MX_BOOL: return mx_of_bool(v.i);
    case MX_INT: return mx_of_long(v.i);
    case MX_NONE: return mx_str_new("None", 4);
    case MX_NULL: return mx_str_new("null", 4);
    default: return mx_str_new("[value]", 7);
  }
}

/* `a + str(v)` in one allocation: the value is formatted into the room the
   result has after `a`, so the intermediate `str(v)` string is never built.
   The text is exactly what `mx_concat(a, mx_to_str(v))` produced. */
static MxStr *mx_concat_of(MxStr *a, MxVal v) {
  char tmp[400];
  long tn;
  switch (v.tag) {
    case MX_STR: return mx_concat(a, v.s);
    case MX_INT: tn = (long)mx_fmt_long(tmp, v.i); break;
    case MX_BOOL: tn = v.i ? 4 : 5; memcpy(tmp, v.i ? "true" : "false", (size_t)tn); break;
    case MX_FLOAT: tn = (long)mx_fmt_f64_into(v.f, tmp); break;
    default: return mx_concat(a, mx_to_str(v));
  }
  long n = a->len + tn;
  mx_check_str(n);
  long cap = n + n / 2 + 16;
  MxStr *s = mx_str_alloc(cap);
  s->len = n;
  if (a->len > 0) memcpy(s->p, a->p, (size_t)a->len);
  if (tn > 0) memcpy(s->p + a->len, tmp, (size_t)tn);
  s->p[n] = 0;
  return s;
}

/* The header and the items share one allocation, the way a string and its
   characters do: a list cost two allocations and two frees, which is what a
   map or list literal spends most of its time on. `inblk` already means "the
   items are not a block of their own" (split sets it): the free path leaves
   them alone and `mx_push` copies them out before it grows. */
static MxList *mx_list_new(void) {
  MxList *l = (MxList *)mx_alloc_raw(sizeof(MxList) + sizeof(MxVal) * 4);
  l->len = 0;
  l->cap = 4;
  l->items = (MxVal *)(l + 1);
  l->inblk = 1;
  l->rc = 1;
  MX_MADE();
  mx_pool_push(l, MXK_LIST);
  return l;
}

static MxList *mx_list_lit(long n, MxVal *items) {
  long cap = n > 4 ? n : 4;
  MxList *l = (MxList *)mx_alloc_raw(sizeof(MxList) + sizeof(MxVal) * (size_t)cap);
  l->len = n;
  l->cap = cap;
  l->items = (MxVal *)(l + 1);
  l->inblk = 1;
  for (long i = 0; i < n; i++) l->items[i] = mx_rv(items[i]);
  l->rc = 1;
  MX_MADE();
  mx_pool_push(l, MXK_LIST);
  return l;
}

static MxList *mx_push(MxList *l, MxVal v) {
  if (l->len >= MX_MAX_LIST) mx_trap("list would exceed the 4194304 element limit");
  if (l->len == l->cap) {
    long cap = l->cap * 2;
    if (cap < 4) cap = 4;
    if (l->inblk) {
      /* the items of a split live inside the pieces' block: move them out
         before growing, and leave the block to the pieces that still use it */
      MxVal *fresh = (MxVal *)mx_alloc_raw(sizeof(MxVal) * (size_t)cap);
      if (l->len > 0) memcpy(fresh, l->items, sizeof(MxVal) * (size_t)l->len);
      l->items = fresh;
      l->inblk = 0;
    } else {
      l->items = (MxVal *)mx_realloc(l->items, sizeof(MxVal) * (size_t)cap);
    }
    l->cap = cap;
  }
  l->items[l->len++] = mx_rv(v);
  return l;
}

/* A command's `args`: the words after the command name, one string each. */
static MxList *mx_args_from(int argc, char **argv, int from) {
  MxList *l = mx_list_new();
  for (int i = from; i < argc; i++) mx_push(l, mx_str(mx_str_new(argv[i], (long)strlen(argv[i]))));
  return l;
}


static MxVal mx_at(MxList *l, long i) {
  if (i < 0 || i >= l->len) return mx_none();
  return mx_hold(l->items[i]);
}

/* `at_or(l, i, d)`: the element at `i`, or `d` when the index is outside the
   list. `at` answers none there, which is why this one exists; the default is
   handed straight through, so a program that reaches for a missing index does
   not pay for an option it never looks at. */
static MxVal mx_at_or(MxList *l, long i, MxVal d) {
  if (i < 0 || i >= l->len) return d;
  return mx_hold(l->items[i]);
}

/* `set_at(l, i, v)` and `remove_at(l, i)`: the list half of the builtins the
   interpreter covers. An index outside the list is the same error there, so it
   traps here rather than writing somewhere else in memory. `set_at` changes the
   list the caller holds, the way `push` does; `remove_at` builds a shorter one. */
static MxList *mx_set_at(MxList *l, long i, MxVal v) {
  if (i < 0 || i >= l->len) mx_trap("index out of range");
  MxVal old = l->items[i];
  l->items[i] = mx_rv(v);
  mx_rel_v(old);
  return l;
}

static MxVal mx_remove_at(MxList *l, long i) {
  if (i < 0 || i >= l->len) mx_trap("index out of range");
  /* In place, like `push`: the list loses the slot and the caller gets the
     value that was in it, so the reference the list held moves to the caller
     and nothing is released here. */
  MxVal gone = l->items[i];
  for (long j = i; j + 1 < l->len; j++) l->items[j] = l->items[j + 1];
  l->len--;
  return gone;
}

/* The three arrays one map needs come from one allocation: a server makes and
   frees a request map per request, and three `malloc`s and three `free`s for one
   map is most of what building a request costs. `keys` is the block. */
static void mx_map_arrays(MxMap *m, long cap) {
  size_t n = (size_t)cap;
  char *block = (char *)mx_alloc_raw(sizeof(MxStr *) * n + sizeof(MxVal) * n + n);
  m->cap = cap;
  m->keys = (MxStr **)block;
  m->vals = (MxVal *)(block + sizeof(MxStr *) * n);
  m->state = (unsigned char *)(block + sizeof(MxStr *) * n + sizeof(MxVal) * n);
  /* only the occupancy bitmap has to start zeroed */
  memset(m->state, 0, n);
}

static MxMap *mx_map_new(void) {
  MxMap *m = (MxMap *)mx_alloc(sizeof(MxMap));
  mx_map_arrays(m, 16);
  m->len = 0;
  m->rc = 1;
  MX_MADE();
  mx_pool_push(m, MXK_MAP);
  return m;
}

/* FNV-1a. `map_slots` in `c_backend/expr.rs` repeats this function to lay a
   literal map's slots out at compile time: change one and you must change
   the other, or the template's keys stop being findable. */
static unsigned long mx_hash(const char *s, long len) {
  unsigned long h = 1469598103934665603UL;
  for (long i = 0; i < len; i++) {
    h ^= (unsigned char)s[i];
    h *= 1099511628211UL;
  }
  return h;
}

static void mx_map_grow(MxMap *m) {
  long old_cap = m->cap;
  MxStr **old_keys = m->keys;
  MxVal *old_vals = m->vals;
  unsigned char *old_state = m->state;
  mx_map_arrays(m, old_cap * 4);
  m->len = 0;
  for (long i = 0; i < old_cap; i++) {
    if (!old_state[i]) continue;
    unsigned long mask = (unsigned long)m->cap - 1;
    unsigned long j = mx_hash(old_keys[i]->p, old_keys[i]->len) & mask;
    while (m->state[j]) j = (j + 1) & mask;
    m->state[j] = 1;
    m->keys[j] = old_keys[i];
    m->vals[j] = old_vals[i];
    m->len++;
  }
  mx_free(old_keys);
}

static MxMap *mx_put(MxMap *m, MxStr *k, MxVal v) {
  if ((m->len + 1) * 4 >= m->cap * 3) mx_map_grow(m);
  unsigned long mask = (unsigned long)m->cap - 1;
  unsigned long i = mx_hash(k->p, k->len) & mask;
  while (m->state[i]) {
    if (mx_streq(m->keys[i], k)) {
      MxVal old = m->vals[i];
      m->vals[i] = mx_rv(v);
      mx_rel_v(old);
      return m;
    }
    i = (i + 1) & mask;
  }
  m->state[i] = 1;
  m->keys[i] = mx_rs(k);
  m->vals[i] = mx_rv(v);
  m->len++;
  return m;
}

/* A copy of `m` with slots of its own. A map value is copied on put and on
   del, so the compiled path copies first and changes the copy, leaving the map
   the program passed as it was. */
static MxMap *mx_map_copy(MxMap *m) {
  MxMap *c = mx_map_new();
  if (!m) return c;
  for (long i = 0; i < m->cap; i++) {
    if (!m->state[i]) continue;
    mx_put(c, m->keys[i], m->vals[i]);
  }
  return c;
}

static MxVal mx_get(MxMap *m, MxStr *k) {
  if (!m || m->cap == 0) return mx_none();
  unsigned long mask = (unsigned long)m->cap - 1;
  unsigned long i = mx_hash(k->p, k->len) & mask;
  while (m->state[i]) {
    if (mx_streq(m->keys[i], k)) return mx_hold(m->vals[i]);
    i = (i + 1) & mask;
  }
  return mx_none();
}

static MxMap *mx_map_lit(long n, MxStr **keys, MxVal *vals) {
  MxMap *m = mx_map_new();
  for (long i = 0; i < n; i++) mx_put(m, keys[i], vals[i]);
  return m;
}

/* A map literal whose layout was worked out at compile time. Its keys are
   static strings with distinct slots, so nothing is hashed or probed here: the
   i-th entry goes straight to `slots[i]`. The caller only uses this when the
   map would have stayed at the 16 slots `mx_map_new` gives it (at most 11
   entries, the point where `mx_put` would have grown it) and when no key
   repeats, so the result is the layout the put loop would have built. */
static MxMap *mx_map_tmpl(long n, const long *slots, MxStr **keys, MxVal *vals, long cap) {
  MxMap *m = (MxMap *)mx_alloc(sizeof(MxMap));
  mx_map_arrays(m, cap);
  for (long i = 0; i < n; i++) {
    long j = slots[i];
    m->state[j] = 1;
    m->keys[j] = mx_rs(keys[i]);
    m->vals[j] = mx_rv(vals[i]);
  }
  m->len = n;
  m->rc = 1;
  MX_MADE();
  mx_pool_push(m, MXK_MAP);
  return m;
}

static long mx_has(MxMap *m, MxStr *k) {
  if (!m || m->cap == 0) return 0;
  unsigned long mask = (unsigned long)m->cap - 1;
  unsigned long i = mx_hash(k->p, k->len) & mask;
  while (m->state[i]) {
    if (mx_streq(m->keys[i], k)) return 1;
    i = (i + 1) & mask;
  }
  return 0;
}

/* `del(m, k)`: the map without that key. The table has no tombstones, so a
   delete that has to happen rebuilds the map around the missing key instead of
   teaching every probe loop a third slot state. Keys keep the order `keys`
   reports, because the rebuild inserts them in table order. */
static MxMap *mx_del(MxMap *m, MxStr *k) {
  if (!m || m->cap == 0) return m;
  unsigned long mask = (unsigned long)m->cap - 1;
  unsigned long i = mx_hash(k->p, k->len) & mask;
  while (m->state[i]) {
    if (mx_streq(m->keys[i], k)) break;
    i = (i + 1) & mask;
  }
  if (!m->state[i]) return m;
  mx_rel_s(m->keys[i]);
  mx_rel_v(m->vals[i]);
  m->state[i] = 0;
  m->len--;
  /* Backward-shift deletion: every entry in the cluster after the hole is
     pulled back into it when its own home slot is not on the way, so the probe
     loops in `mx_get`, `mx_put` and `mx_has` never meet a tombstone. */
  unsigned long hole = i;
  for (unsigned long scan = (hole + 1) & mask; m->state[scan]; scan = (scan + 1) & mask) {
    unsigned long h = mx_hash(m->keys[scan]->p, m->keys[scan]->len) & mask;
    /* `scan` keeps its slot when its home is on the way from the hole to it;
       otherwise it moves back into the hole, which becomes the new hole. The
       scan position advances either way, so a cluster always ends. */
    int stays = (hole <= scan) ? (h > hole && h <= scan) : (h > hole || h <= scan);
    if (stays) continue;
    m->state[hole] = 1;
    m->keys[hole] = m->keys[scan];
    m->vals[hole] = m->vals[scan];
    m->state[scan] = 0;
    hole = scan;
  }
  return m;
}

/* Byte order, shorter first on a common prefix: the same comparison as the
   interpreter's BTreeMap keys and the Rust runtime's block_bytes(a).cmp(b).
   Without this the C backend returned keys in hash order, so the same program
   printed different key order here and in the other two paths. */
static int mx_key_cmp(const void *a, const void *b) {
  MxStr *x = ((const MxVal *)a)->s;
  MxStr *y = ((const MxVal *)b)->s;
  long n = x->len < y->len ? x->len : y->len;
  int c = n > 0 ? memcmp(x->p, y->p, (size_t)n) : 0;
  if (c != 0) return c;
  if (x->len == y->len) return 0;
  return x->len < y->len ? -1 : 1;
}

static MxList *mx_keys(MxMap *m) {
  MxList *l = mx_list_new();
  for (long i = 0; i < m->cap; i++) {
    if (m->state[i]) mx_push(l, mx_str(m->keys[i]));
  }
  if (l->len > 1) qsort(l->items, (size_t)l->len, sizeof(MxVal), mx_key_cmp);
  return l;
}

/* One string per Unicode character, like the interpreter's `chars`. The text is
   UTF-8, so a character is a lead byte plus its continuation bytes. */
static MxList *mx_chars(MxStr *s) {
  MxList *l = mx_list_new();
  long i = 0;
  while (i < s->len) {
    long n = 1;
    while (i + n < s->len && ((unsigned char)s->p[i + n] & 0xC0) == 0x80) n++;
    mx_push(l, mx_str(mx_str_new(s->p + i, n)));
    i += n;
  }
  return l;
}

static MxList *mx_split(MxStr *s, MxStr *sep) {
  if (sep->len == 0) {
    MxList *l = mx_list_new();
    for (long i = 0; i < s->len; i++) mx_push(l, mx_str(mx_str_new(s->p + i, 1)));
    return l;
  }
  char *start = s->p;
  char *end = s->p + s->len;
  /* Count the pieces first, so the piece headers and the item array are one
     allocation each instead of one per piece. A one-character separator (by far
     the common case) is found with memchr, which is vectorised, instead of a
     memcmp call per character. */
  long n = 1;
  if (sep->len == 1) {
    char c = sep->p[0];
    for (char *p = start; (p = memchr(p, c, (size_t)(end - p))) != NULL; p++) n++;
  } else {
    for (char *p = start; p + sep->len <= end;) {
      if (memcmp(p, sep->p, (size_t)sep->len) == 0) { n++; p += sep->len; } else p++;
    }
  }
  /* One allocation holds the block header, the n piece headers and the n list
     slots. The pieces are views into `s`, which the block keeps alive; each
     list slot holds one reference to the block, so the block (and `s`) go when
     the last piece does, wherever the pieces ended up. */
  MxList *l = (MxList *)mx_alloc(sizeof(MxList));
  l->cap = n;
  l->rc = 1;
  l->inblk = 1;
  MX_MADE();
  mx_pool_push(l, MXK_LIST);
  MxBlk *blk = (MxBlk *)mx_alloc_raw(sizeof(MxBlk) + sizeof(MxStr) * (size_t)n + sizeof(MxVal) * (size_t)n);
  MX_MADE();
  blk->rc = (unsigned)n;
  blk->src = mx_rs(s);
  MxStr *block = (MxStr *)(blk + 1);
  l->items = (MxVal *)(block + n);
  long at = 0;
  char one_char = sep->len == 1 ? sep->p[0] : 0;
  while (1) {
    char *hit = NULL;
    if (sep->len == 1) {
      hit = memchr(start, one_char, (size_t)(end - start));
    } else {
      for (char *p = start; p + sep->len <= end; p++) {
        if (memcmp(p, sep->p, (size_t)sep->len) == 0) { hit = p; break; }
      }
    }
    /* a view into the source, not a copy: splitting is O(n) scanning only */
    MxStr *piece = &block[at];
    piece->len = (long)((hit ? hit : end) - start);
    piece->cap = piece->len;
    piece->heap = 0;
    piece->rc = 0;
    piece->blk = blk;
    piece->p = start;
    l->items[at] = mx_str(piece);
    at++;
    if (!hit) break;
    start = hit + sep->len;
  }
  l->len = at;
  return l;
}

static MxStr *mx_join(MxList *l, MxStr *sep) {
  long total = 0;
  for (long i = 0; i < l->len; i++) {
    total += mx_to_str(l->items[i])->len;
    if (i + 1 < l->len) total += sep->len;
  }
  MxStr *out = mx_str_alloc(total);
  char *buf = out->p;
  long at = 0;
  for (long i = 0; i < l->len; i++) {
    MxStr *piece = mx_to_str(l->items[i]);
    memcpy(buf + at, piece->p, (size_t)piece->len);
    at += piece->len;
    if (i + 1 < l->len) {
      memcpy(buf + at, sep->p, (size_t)sep->len);
      at += sep->len;
    }
  }
  buf[total] = 0;
  out->len = total;
  return out;
}

/* `ends_with(s, p)`: a byte suffix test, the other half of `starts_with`. */
static long mx_ends_with(MxStr *s, MxStr *p) {
  if (p->len > s->len) return 0;
  return memcmp(s->p + s->len - p->len, p->p, (size_t)p->len) == 0;
}

/* `lines(s)`: one element per line, the `\r` of a CRLF file taken off, and no
   empty last line for text that ends in a newline. An empty string has no
   lines. The interpreter asks `str::lines`, which does exactly this. */
static MxList *mx_lines(MxStr *s) {
  MxList *l = mx_list_new();
  long start = 0;
  while (start < s->len) {
    long end = start;
    while (end < s->len && s->p[end] != '\n') end++;
    long stop = end;
    if (stop > start && s->p[stop - 1] == '\r') stop--;
    mx_push(l, mx_str(mx_str_new(s->p + start, stop - start)));
    start = end + 1;
  }
  return l;
}
/* `url_encode(s)`: the unreserved set (A-Z a-z 0-9 - _ . ~) passes through and
   every other byte of the UTF-8 form becomes %XX, uppercase, which is what a
   query string or a path segment expects. */
static MxStr *mx_url_encode(MxStr *s) {
  static const char *hex = "0123456789ABCDEF";
  char *out = mx_alloc((size_t)s->len * 3 + 1);
  long n = 0;
  for (long i = 0; i < s->len; i++) {
    unsigned char c = (unsigned char)s->p[i];
    if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') ||
        c == '-' || c == '_' || c == '.' || c == '~') {
      out[n++] = (char)c;
    } else {
      out[n++] = '%';
      out[n++] = hex[c >> 4];
      out[n++] = hex[c & 15];
    }
  }
  MxStr *r = mx_str_new(out, n);
  mx_free(out);
  return r;
}
/* One hex digit, or -1. */
static int mx_hexval(int c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  return -1;
}
/* `url_decode(s)`: the inverse of mx_url_encode, and `+` reads as a space
   because that is what a query string means by it. A `%` without two hex digits
   and a run of escapes that is not valid UTF-8 both stop the program, which is
   what the interpreter does with the same input. */
static MxStr *mx_url_decode(MxStr *s) {
  char *out = mx_alloc((size_t)s->len + 1);
  long n = 0;
  for (long i = 0; i < s->len; i++) {
    unsigned char c = (unsigned char)s->p[i];
    if (c == '%') {
      int hi = i + 2 < s->len ? mx_hexval((unsigned char)s->p[i + 1]) : -1;
      int lo = i + 2 < s->len ? mx_hexval((unsigned char)s->p[i + 2]) : -1;
      if (hi < 0 || lo < 0) {
        mx_free(out);
        mx_trap("`url_decode`: a `%` needs two hex digits");
      }
      out[n++] = (char)((hi << 4) | lo);
      i += 2;
    } else if (c == '+') {
      out[n++] = ' ';
    } else {
      out[n++] = (char)c;
    }
  }
  if (!mx_utf8_valid(out, n)) {
    mx_free(out);
    mx_trap("`url_decode`: the escapes are not valid UTF-8");
  }
  MxStr *r = mx_str_new(out, n);
  mx_free(out);
  return r;
}

/* Unicode White_Space: the set Rust's str::trim strips, which is what the
   interpreter trims. */
static int mx_space_cp(unsigned long c) {
  return (c >= 0x09 && c <= 0x0D) || c == 0x20 || c == 0x85 || c == 0xA0 ||
         c == 0x1680 || (c >= 0x2000 && c <= 0x200A) || c == 0x2028 ||
         c == 0x2029 || c == 0x202F || c == 0x205F || c == 0x3000;
}
/* Decode the UTF-8 character at `p`, at most `n` bytes. Sets *cp and returns the
   bytes it took; a byte that cannot start a character counts as itself, so a
   walk over the text always advances. */
static long mx_utf8_at(const char *p, long n, unsigned long *cp) {
  unsigned char c = (unsigned char)p[0];
  long len = c < 0x80 ? 1 : (c & 0xE0) == 0xC0 ? 2 : (c & 0xF0) == 0xE0 ? 3 : (c & 0xF8) == 0xF0 ? 4 : 1;
  if (len > n) len = 1;
  unsigned long v = len == 1 ? (unsigned long)c : (unsigned long)(c & (0x7Fu >> len));
  for (long i = 1; i < len; i++) v = (v << 6) | ((unsigned long)(unsigned char)p[i] & 0x3F);
  *cp = v;
  return len;
}
/* `substr(s, start, count)`: characters, not bytes, and clamped the way the
   interpreter clamps it (`chars().skip(start).take(count)`), so a program that
   slices past the end gets the shorter string instead of an error. */
static MxStr *mx_substr(MxStr *s, long start, long count) {
  long i = 0, seen = 0;
  while (i < s->len && seen < start) {
    unsigned long cp = 0;
    i += mx_utf8_at(s->p + i, s->len - i, &cp);
    seen++;
  }
  long a = i, taken = 0;
  while (i < s->len && taken < count) {
    unsigned long cp = 0;
    i += mx_utf8_at(s->p + i, s->len - i, &cp);
    taken++;
  }
  return mx_str_new(s->p + a, i - a);
}

/* `trim(s)`: strip the whitespace at both ends, a character at a time. */
static MxStr *mx_trim(MxStr *s) {
  long a = 0, b = s->len;
  while (a < b) {
    unsigned long cp = 0;
    long n = mx_utf8_at(s->p + a, b - a, &cp);
    if (!mx_space_cp(cp)) break;
    a += n;
  }
  while (b > a) {
    long st = b - 1;
    while (st > a && ((unsigned char)s->p[st] & 0xC0) == 0x80) st--;
    unsigned long cp = 0;
    if (mx_utf8_at(s->p + st, b - st, &cp) != b - st || !mx_space_cp(cp)) break;
    b = st;
  }
  return mx_str_new(s->p + a, b - a);
}
/* `respond(status, body)`: the map a route answers with, the shape the
   interpreter builds. */
static MxMap *mx_respond(long status, MxVal body) {
  if (status < 100 || status > 599) mx_trap("respond() needs a status between 100 and 599");
  MxMap *m = mx_map_new();
  mx_put(m, mx_str_new("status", 6), mx_int(status));
  mx_put(m, mx_str_new("body", 4), body);
  return m;
}

/* `respond(status, body, headers)`: the same map plus the headers, whose
   values must all be strings, as in the interpreter. */
static MxMap *mx_respond3(long status, MxVal body, MxMap *headers) {
  for (long i = 0; i < headers->cap; i++) {
    if (headers->state[i] && headers->vals[i].tag != MX_STR) mx_trap("response header values must be strings");
  }
  MxMap *m = mx_respond(status, body);
  mx_put(m, mx_str_new("headers", 7), mx_map_val(headers));
  return m;
}

static MxMap *mx_respond_html(long status, MxStr *body) {
  if (status < 100 || status > 599) mx_trap("respond_html() needs a status between 100 and 599");
  MxMap *m = mx_map_new();
  mx_put(m, mx_str_new("status", 6), mx_int(status));
  mx_put(m, mx_str_new("body", 4), mx_str(body));
  mx_put(m, mx_str_new("content_type", 12), mx_str(mx_str_new("text/html; charset=utf-8", 24)));
  return m;
}

/* `contains(s, x)`: is `x` a byte substring of `s`? UTF-8 cannot put a
   substring match across a character boundary, so bytes are exact here. */
static long mx_starts_with(MxStr *s, MxStr *x) {
  if (x->len == 0) return 1;
  if (x->len > s->len) return 0;
  return memcmp(s->p, x->p, (size_t)x->len) == 0;
}

static long mx_contains(MxStr *s, MxStr *x) {
  if (x->len == 0) return 1;
  if (x->len > s->len) return 0;
  const char *p = s->p;
  const char *end = s->p + s->len - x->len + 1;
  while (p < end) {
    const char *hit = (const char *)memchr(p, x->p[0], (size_t)(end - p));
    if (!hit) return 0;
    if (memcmp(hit, x->p, (size_t)x->len) == 0) return 1;
    p = hit + 1;
  }
  return 0;
}
/* `replace(s, from, to)`: every non-overlapping `from` becomes `to`. */
static MxStr *mx_replace(MxStr *s, MxStr *from, MxStr *to) {
  if (from->len == 0) mx_trap("expected (string, non-empty string, string)");
  long hits = 0;
  for (long i = 0; i + from->len <= s->len;) {
    if (memcmp(s->p + i, from->p, (size_t)from->len) == 0) { hits++; i += from->len; } else i++;
  }
  long n = s->len + hits * (to->len - from->len);
  if (to->len > from->len && hits > (MX_MAX_STR + 1) / (to->len - from->len)) mx_trap("string would exceed the 64 MiB limit");
  mx_check_str(n);
  MxStr *out = mx_str_alloc(n);
  long at = 0;
  for (long i = 0; i < s->len;) {
    if (i + from->len <= s->len && memcmp(s->p + i, from->p, (size_t)from->len) == 0) {
      if (to->len > 0) memcpy(out->p + at, to->p, (size_t)to->len);
      at += to->len;
      i += from->len;
    } else {
      out->p[at++] = s->p[i++];
    }
  }
  out->p[at] = 0;
  out->len = at;
  return out;
}

static MxStr *mx_unwrap_str(MxVal v, MxStr *fallback) {
  if (v.tag == MX_NONE || v.tag == MX_ERR) return fallback;
  return mx_to_str(v.tag == MX_SOME ? mx_some_payload(v) : v);
}

static long mx_unwrap_long(MxVal v, long fallback) {
  if (v.tag == MX_NONE || v.tag == MX_ERR) return fallback;
  return mx_as_long(v.tag == MX_SOME ? mx_some_payload(v) : v);
}

static double mx_unwrap_double(MxVal v, double fallback) {
  if (v.tag == MX_NONE || v.tag == MX_ERR) return fallback;
  return mx_as_double(v.tag == MX_SOME ? mx_some_payload(v) : v);
}

static long mx_len_val(MxVal v) {
  switch (v.tag) {
    case MX_STR: return v.s->len;
    case MX_LIST: return v.l->len;
    case MX_MAP: return v.m->len;
    default: return 0;
  }
}

/* Minimal JSON object lookup: finds "key" and returns its value as a string
   (string contents without quotes, or the number text). Returns None when the
   key is absent or the document is not an object we can scan. */
/* JSON path lookup: "a.b.0.c" walks objects by key and arrays by index.
   Objects and arrays come back as their raw text, strings as their contents,
   numbers and literals as written - the same answers the interpreter gives. */
static const char *mx_json_ws(const char *p, const char *end) {
  while (p < end && (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r')) p++;
  return p;
}

/* One past the end of the value that starts at p. */
static const char *mx_json_skip_value(const char *p, const char *end) {
  p = mx_json_ws(p, end);
  if (p >= end) return p;
  if (*p == '"') {
    p++;
    while (p < end && *p != '"') {
      if (*p == '\\' && p + 1 < end) p++;
      p++;
    }
    return p < end ? p + 1 : end;
  }
  if (*p == '{' || *p == '[') {
    int depth = 0;
    while (p < end) {
      if (*p == '"') {
        p++;
        while (p < end && *p != '"') {
          if (*p == '\\' && p + 1 < end) p++;
          p++;
        }
        if (p < end) p++;
        continue;
      }
      if (*p == '{' || *p == '[') depth++;
      else if (*p == '}' || *p == ']') {
        depth--;
        if (depth == 0) return p + 1;
      }
      p++;
    }
    return end;
  }
  while (p < end && *p != ',' && *p != '}' && *p != ']' && *p != ' ' && *p != '\n' && *p != '\r' &&
         *p != '\t')
    p++;
  return p;
}

static MxVal mx_json_get(MxStr *doc, MxStr *key) {
  const char *p = mx_json_ws(doc->p, doc->p + doc->len);
  const char *end = doc->p + doc->len;
  const char *kp = key->p;
  long klen = key->len;
  if (klen == 0) return mx_none();
  while (klen > 0) {
    long seglen = 0;
    while (seglen < klen && kp[seglen] != '.') seglen++;
    if (seglen == 0 || p >= end) return mx_none();
    if (*p == '{') {
      int found = 0;
      p = mx_json_ws(p + 1, end);
      while (p < end && *p != '}') {
        if (*p != '"') return mx_none();
        const char *ks = ++p;
        while (p < end && *p != '"') {
          if (*p == '\\' && p + 1 < end) p++;
          p++;
        }
        const char *ke = p;
        if (p < end) p++;
        p = mx_json_ws(p, end);
        if (p >= end || *p != ':') return mx_none();
        p = mx_json_ws(p + 1, end);
        if ((ke - ks) == seglen && memcmp(ks, kp, (size_t)seglen) == 0) {
          found = 1;
          break;
        }
        p = mx_json_ws(mx_json_skip_value(p, end), end);
        if (p < end && *p == ',') p = mx_json_ws(p + 1, end);
        else break;
      }
      if (!found) return mx_none();
    } else if (*p == '[') {
      long want = 0;
      for (long i = 0; i < seglen; i++) {
        if (kp[i] < '0' || kp[i] > '9') return mx_none();
        want = want * 10 + (kp[i] - '0');
      }
      int found = 0;
      long idx = 0;
      p = mx_json_ws(p + 1, end);
      while (p < end && *p != ']') {
        if (idx == want) {
          found = 1;
          break;
        }
        p = mx_json_ws(mx_json_skip_value(p, end), end);
        if (p < end && *p == ',') p = mx_json_ws(p + 1, end);
        else break;
        idx++;
      }
      if (!found) return mx_none();
    } else {
      return mx_none();
    }
    kp += seglen;
    klen -= seglen;
    if (klen > 0) {
      if (*kp != '.') return mx_none();
      kp++;
      klen--;
    }
  }
  p = mx_json_ws(p, end);
  if (p >= end) return mx_none();
  if (*p == '"') {
    const char *vs = ++p;
    while (p < end && *p != '"') {
      if (*p == '\\' && p + 1 < end) p++;
      p++;
    }
    return mx_some(mx_str(mx_str_new(vs, (long)(p - vs))));
  }
  const char *ve = mx_json_skip_value(p, end);
  while (ve > p && (ve[-1] == ' ' || ve[-1] == '\n' || ve[-1] == '\r' || ve[-1] == '\t')) ve--;
  return mx_some(mx_str(mx_str_new(p, (long)(ve - p))));
}

static MxStr *mx_type_of(MxVal v) {
  const char *name = "null";
  switch (v.tag) {
    case MX_INT: name = "int"; break;
    case MX_FLOAT: name = "float"; break;
    case MX_BOOL: name = "boolean"; break;
    case MX_STR: name = "string"; break;
    case MX_LIST: name = "list"; break;
    case MX_MAP: name = "map"; break;
    case MX_SOME: name = "option"; break;
    case MX_ERR: name = "result"; break;
    case MX_NONE: name = "option"; break;
    case MX_NULL: name = "null"; break;
  }
  return mx_str_new(name, (long)strlen(name));
}

static void mx_print_str(MxStr *s) {
  printf("%.*s", (int)s->len, s->p);
}

static void mx_print_val(MxVal v) {
  switch (v.tag) {
    case MX_INT: printf("%ld", v.i); break;
    case MX_BOOL: mx_print_str(mx_of_bool(v.i)); break;
    case MX_FLOAT: printf("%s", mx_fmt_f64(v.f)); break;
    case MX_STR: mx_print_str(v.s); break;
    case MX_NONE: printf("None"); break;
    case MX_NULL: printf("null"); break;
    case MX_SOME:
      printf("Some(");
      mx_print_val(mx_some_payload(v));
      printf(")");
      break;
    case MX_ERR:
      printf("Err(");
      mx_print_val(mx_err_payload(v));
      printf(")");
      break;
    case MX_LIST:
      printf("[");
      for (long i = 0; i < v.l->len; i++) {
        if (i) printf(", ");
        mx_print_val(v.l->items[i]);
      }
      printf("]");
      break;
    case MX_MAP: {
      printf("{");
      int first = 1;
      for (long i = 0; i < v.m->cap; i++) {
        if (!v.m->state[i]) continue;
        if (!first) printf(", ");
        first = 0;
        printf("\"%s\": ", v.m->keys[i]->p);
        mx_print_val(v.m->vals[i]);
      }
      printf("}");
      break;
    }
  }
}

/* ---- JSON text into values ----
   The server has parsed the body once already to route the request, so a
   compiled handler used to be handed that same tree rebuilt through the FFI:
   one map put and one list push per element, a string per key. This reads the
   text instead, in one pass, into the values the interpreter would hold: an
   object is a map, an array is a list, a number with no fraction and no
   exponent is an int and anything else is a float, `null` is none. `ok` is 0
   for text this does not accept and the caller takes the old path. */
/* A body repeats the same few keys in every object, and each one used to be
   decoded into its own string. The parser keeps the keys it has already built
   for the current body, so a repeated key is a compare and a pointer. The
   cached string holds one reference for the whole parse; maps that use it take
   their own, and everything goes back when the pool drains. */
typedef struct MxJKey { unsigned long h; MxStr *s; } MxJKey;
#define MX_JKEY_SLOTS 64
typedef struct MxJ { const char *p; long n, i; int ok; int kcn; MxJKey kc[MX_JKEY_SLOTS]; } MxJ;

static int mx_j_hex4(const char *p, unsigned *out) {
  unsigned v = 0;
  for (int k = 0; k < 4; k++) {
    char c = p[k];
    unsigned d;
    if (c >= '0' && c <= '9') d = (unsigned)(c - '0');
    else if (c >= 'a' && c <= 'f') d = (unsigned)(c - 'a' + 10);
    else if (c >= 'A' && c <= 'F') d = (unsigned)(c - 'A' + 10);
    else return 0;
    v = v * 16u + d;
  }
  *out = v;
  return 1;
}

static void mx_j_utf8(char *o, long *k, unsigned cp) {
  if (cp < 0x80) {
    o[(*k)++] = (char)cp;
  } else if (cp < 0x800) {
    o[(*k)++] = (char)(0xC0 | (cp >> 6));
    o[(*k)++] = (char)(0x80 | (cp & 0x3F));
  } else if (cp < 0x10000) {
    o[(*k)++] = (char)(0xE0 | (cp >> 12));
    o[(*k)++] = (char)(0x80 | ((cp >> 6) & 0x3F));
    o[(*k)++] = (char)(0x80 | (cp & 0x3F));
  } else {
    o[(*k)++] = (char)(0xF0 | (cp >> 18));
    o[(*k)++] = (char)(0x80 | ((cp >> 12) & 0x3F));
    o[(*k)++] = (char)(0x80 | ((cp >> 6) & 0x3F));
    o[(*k)++] = (char)(0x80 | (cp & 0x3F));
  }
}

static void mx_j_ws(MxJ *j) {
  while (j->i < j->n) {
    char c = j->p[j->i];
    if (c == ' ' || c == '\t' || c == '\n' || c == '\r') j->i++;
    else break;
  }
}

/* One allocation of the encoded size: decoding a string never grows it. */
static MxStr *mx_j_str(MxJ *j) {
  if (j->i >= j->n || j->p[j->i] != '"') { j->ok = 0; return NULL; }
  long start = ++j->i, e = start;
  /* One pass that remembers whether anything needs decoding. A string with no
     backslash and no control byte is the common case in a request body, and it
     is a memcpy: the second loop used to walk it a byte at a time even then. */
  int plain = 1;
  while (e < j->n) {
    unsigned char c = (unsigned char)j->p[e];
    if (c == '\\') { plain = 0; e += 2; continue; }
    if (c == '"') break;
    if (c < 0x20) { j->ok = 0; return NULL; }
    e++;
  }
  if (e >= j->n) { j->ok = 0; return NULL; }
  if (plain && e - start >= 0) {
    MxStr *fast = mx_str_new(j->p + start, e - start);
    j->i = e + 1;
    return fast;
  }
  MxStr *s = mx_str_alloc(e - start);
  long k = 0;
  while (j->i < e) {
    char c = j->p[j->i];
    if (c != '\\') {
      if ((unsigned char)c < 0x20) { j->ok = 0; return NULL; }
      s->p[k++] = c;
      j->i++;
      continue;
    }
    char x = j->p[j->i + 1];
    j->i += 2;
    switch (x) {
      case '"': s->p[k++] = '"'; break;
      case '\\': s->p[k++] = '\\'; break;
      case '/': s->p[k++] = '/'; break;
      case 'b': s->p[k++] = '\b'; break;
      case 'f': s->p[k++] = '\f'; break;
      case 'n': s->p[k++] = '\n'; break;
      case 'r': s->p[k++] = '\r'; break;
      case 't': s->p[k++] = '\t'; break;
      case 'u': {
        unsigned cp;
        if (j->i + 4 > j->n || !mx_j_hex4(j->p + j->i, &cp)) { j->ok = 0; return NULL; }
        j->i += 4;
        /* a surrogate pair is one code point, as serde reads it */
        if (cp >= 0xD800 && cp <= 0xDBFF && j->i + 6 <= j->n && j->p[j->i] == '\\' && j->p[j->i + 1] == 'u') {
          unsigned lo;
          if (mx_j_hex4(j->p + j->i + 2, &lo) && lo >= 0xDC00 && lo <= 0xDFFF) {
            cp = 0x10000u + ((cp - 0xD800u) << 10) + (lo - 0xDC00u);
            j->i += 6;
          }
        }
        mx_j_utf8(s->p, &k, cp);
        break;
      }
      default: j->ok = 0; return NULL;
    }
  }
  j->i = e + 1;
  s->len = k;
  s->p[k] = 0;
  return s;
}

/* The object-key path: same scan as mx_j_str, but a key already seen in this
   body is returned from the parse's own table instead of being decoded again.
   Anything with an escape, or a table with no free slot, falls back to the
   general string path. */
static MxStr *mx_j_key(MxJ *j) {
  if (j->i >= j->n || j->p[j->i] != '"') { j->ok = 0; return NULL; }
  long start = ++j->i, e = start;
  unsigned long h = 1469598103934665603UL;
  while (e < j->n) {
    unsigned char c = (unsigned char)j->p[e];
    if (c == '\\' || c == '"') break;
    if (c < 0x20) { j->ok = 0; return NULL; }
    h ^= c;
    h *= 1099511628211UL;
    e++;
  }
  if (e < j->n && j->p[e] == '"' && j->kcn < MX_JKEY_SLOTS) {
    unsigned long mask = MX_JKEY_SLOTS - 1;
    for (int k = 0; k < MX_JKEY_SLOTS; k++) {
      MxJKey *slot = &j->kc[(h + (unsigned long)k) & mask];
      if (!slot->s) {
        MxStr *ns = mx_str_new(j->p + start, e - start);
        slot->h = h;
        slot->s = ns;
        j->kcn++;
        j->i = e + 1;
        return ns;
      }
      if (slot->h == h && slot->s->len == e - start && memcmp(slot->s->p, j->p + start, (size_t)(e - start)) == 0) {
        j->i = e + 1;
        return slot->s;
      }
    }
  }
  j->i = start - 1;
  return mx_j_str(j);
}

static MxVal mx_j_num(MxJ *j) {
  long st = j->i;
  int frac = 0;
  while (j->i < j->n) {
    char c = j->p[j->i];
    if (c >= '0' && c <= '9') j->i++;
    else if (c == '.' || c == 'e' || c == 'E' || c == '+' || c == '-') { frac = 1; j->i++; }
    else break;
  }
  long len = j->i - st;
  if (len <= 0 || len >= 64) { j->ok = 0; return mx_none(); }
  /* A whole number is the common case, and it needs neither a copy nor
     strtoll: the digits are already in memory and the accumulation is one
     multiply-add per digit. Anything with a fraction or an exponent still goes
     to strtod, which is where the hard rounding lives. */
  if (!frac) {
    long k = st;
    int neg = 0;
    if (j->p[k] == '-') { neg = 1; k++; }
    if (k < j->i && j->i - k <= 18) {
      unsigned long long acc = 0;
      long d = k;
      while (d < j->i && j->p[d] >= '0' && j->p[d] <= '9') {
        acc = acc * 10ull + (unsigned long long)(j->p[d] - '0');
        d++;
      }
      if (d == j->i) {
        long long v = (long long)acc;
        return mx_int(neg ? -v : v);
      }
    }
  }
  char buf[64];
  memcpy(buf, j->p + st, (size_t)len);
  buf[len] = 0;
  char *end = NULL;
  double d = strtod(buf, &end);
  if (!end || *end != 0) { j->ok = 0; return mx_none(); }
  return mx_float(d);
}

static MxVal mx_j_val(MxJ *j, int depth) {
  if (depth > 64) { j->ok = 0; return mx_none(); }
  mx_j_ws(j);
  if (j->i >= j->n) { j->ok = 0; return mx_none(); }
  char c = j->p[j->i];
  if (c == '{') {
    MxMap *m = mx_map_new();
    j->i++;
    mx_j_ws(j);
    if (j->i < j->n && j->p[j->i] == '}') { j->i++; return mx_map_val(m); }
    for (;;) {
      mx_j_ws(j);
      MxStr *k = mx_j_key(j);
      if (!j->ok) return mx_none();
      mx_j_ws(j);
      if (j->i >= j->n || j->p[j->i] != ':') { j->ok = 0; return mx_none(); }
      j->i++;
      MxVal v = mx_j_val(j, depth + 1);
      if (!j->ok) return mx_none();
      mx_put(m, k, v);
      mx_j_ws(j);
      if (j->i < j->n && j->p[j->i] == ',') { j->i++; continue; }
      if (j->i < j->n && j->p[j->i] == '}') { j->i++; return mx_map_val(m); }
      j->ok = 0;
      return mx_none();
    }
  }
  if (c == '[') {
    MxList *l = mx_list_new();
    j->i++;
    mx_j_ws(j);
    if (j->i < j->n && j->p[j->i] == ']') { j->i++; return mx_list_val(l); }
    for (;;) {
      MxVal v = mx_j_val(j, depth + 1);
      if (!j->ok) return mx_none();
      mx_push(l, v);
      mx_j_ws(j);
      if (j->i < j->n && j->p[j->i] == ',') { j->i++; continue; }
      if (j->i < j->n && j->p[j->i] == ']') { j->i++; return mx_list_val(l); }
      j->ok = 0;
      return mx_none();
    }
  }
  if (c == '"') {
    MxStr *s = mx_j_str(j);
    if (!j->ok) return mx_none();
    return mx_str(s);
  }
  if (c == 't' && j->i + 4 <= j->n && memcmp(j->p + j->i, "true", 4) == 0) { j->i += 4; return mx_bool(1); }
  if (c == 'f' && j->i + 5 <= j->n && memcmp(j->p + j->i, "false", 5) == 0) { j->i += 5; return mx_bool(0); }
  if (c == 'n' && j->i + 4 <= j->n && memcmp(j->p + j->i, "null", 4) == 0) { j->i += 4; return mx_none(); }
  return mx_j_num(j);
}

static MxVal mx_json_parse(const char *p, long n, int *ok) {
  MxJ j;
  j.p = p;
  j.n = n;
  j.i = 0;
  j.ok = 1;
  j.kcn = 0;
  memset(j.kc, 0, sizeof j.kc);
  MxVal v = mx_j_val(&j, 0);
  mx_j_ws(&j);
  if (j.ok && j.i == j.n) { *ok = 1; return v; }
  /* What was built so far is the pool's: it goes back at the end of the
     statement, and nothing here frees it early. */
  *ok = 0;
  return mx_none();
}


/* ---- db.*: SQLite loaded at run time ----
   The interpreter binds the same fifteen `sqlite3_*` functions through
   `libloading` (crates/midad-core/src/db.rs); a compiled program has no Rust
   crate behind it, so this loads the system's SQLite with dlopen and calls the
   published C API. A program that never opens a database therefore carries no
   database dependency, and a machine without the library gets a refusal that
   names it instead of a link error.

   Values are only ever bound, never interpolated, so a value cannot become SQL.
   A connection is a number in a table this runtime owns, exactly as in the
   interpreter, and a handle that was never opened (or was closed) is an error
   naming it rather than a crash. The table is not locked: the generated program
   is single-threaded, and a `par` body must not call `db.*`. */
#define MX_DB_ROW_CAP 10000

typedef struct MxDb {
  void *lib;
  int (*open_v2)(const char *name, void **db, int flags, const char *vfs);
  int (*close)(void *db);
  int (*prepare)(void *db, const char *sql, int n, void **stmt, const char **tail);
  int (*step)(void *stmt);
  int (*finalize)(void *stmt);
  int (*bind_text)(void *stmt, int i, const char *p, int n, void (*del)(void *));
  int (*bind_int)(void *stmt, int i, long long v);
  int (*bind_double)(void *stmt, int i, double v);
  int (*bind_null)(void *stmt, int i);
  int (*col_count)(void *stmt);
  const char *(*col_name)(void *stmt, int c);
  int (*col_type)(void *stmt, int c);
  long long (*col_int)(void *stmt, int c);
  double (*col_double)(void *stmt, int c);
  const unsigned char *(*col_text)(void *stmt, int c);
  int (*col_bytes)(void *stmt, int c);
  const char *(*errmsg)(void *db);
  int (*changes)(void *db);
} MxDb;

static MxDb mx_db_state;
static int mx_db_ready; /* 0 untried, 1 loaded, -1 unavailable */
static char mx_db_load_err[512];

#define MX_DB_SYM(field, sym) (*(void **)(&db->field) = dlsym(lib, sym))

/* Every symbol this layer uses, or none of them: a library that answers only
   part of the API is treated as absent rather than called half-blind. */
static int mx_db_resolve(void *lib, MxDb *db) {
  memset(db, 0, sizeof *db);
  db->lib = lib;
  MX_DB_SYM(open_v2, "sqlite3_open_v2");
  MX_DB_SYM(close, "sqlite3_close");
  MX_DB_SYM(prepare, "sqlite3_prepare_v2");
  MX_DB_SYM(step, "sqlite3_step");
  MX_DB_SYM(finalize, "sqlite3_finalize");
  MX_DB_SYM(bind_text, "sqlite3_bind_text");
  MX_DB_SYM(bind_int, "sqlite3_bind_int64");
  MX_DB_SYM(bind_double, "sqlite3_bind_double");
  MX_DB_SYM(bind_null, "sqlite3_bind_null");
  MX_DB_SYM(col_count, "sqlite3_column_count");
  MX_DB_SYM(col_name, "sqlite3_column_name");
  MX_DB_SYM(col_type, "sqlite3_column_type");
  MX_DB_SYM(col_int, "sqlite3_column_int64");
  MX_DB_SYM(col_double, "sqlite3_column_double");
  MX_DB_SYM(col_text, "sqlite3_column_text");
  MX_DB_SYM(col_bytes, "sqlite3_column_bytes");
  MX_DB_SYM(errmsg, "sqlite3_errmsg");
  MX_DB_SYM(changes, "sqlite3_changes");
  return db->open_v2 && db->close && db->prepare && db->step && db->finalize && db->bind_text &&
         db->bind_int && db->bind_double && db->bind_null && db->col_count && db->col_name &&
         db->col_type && db->col_int && db->col_double && db->col_text && db->col_bytes &&
         db->errmsg && db->changes;
}

static MxDb *mx_db_lib(void) {
  static const char *names[] = {"libsqlite3.so.0", "libsqlite3.so", "libsqlite3.dylib", "sqlite3.dll"};
  if (mx_db_ready > 0) return &mx_db_state;
  if (mx_db_ready < 0) mx_trap(mx_db_load_err);
  for (int i = 0; i < 4; i++) {
    void *lib = dlopen(names[i], RTLD_NOW | RTLD_LOCAL);
    if (!lib) continue;
    if (mx_db_resolve(lib, &mx_db_state)) {
      mx_db_ready = 1;
      return &mx_db_state;
    }
    dlclose(lib);
  }
  snprintf(mx_db_load_err, sizeof mx_db_load_err,
           "`db.open` cannot load SQLite: tried libsqlite3.so.0, libsqlite3.so, libsqlite3.dylib and "
           "sqlite3.dll. Install the SQLite library or run this program where it is present");
  mx_db_ready = -1;
  mx_trap(mx_db_load_err);
  return NULL;
}

static void **mx_db_conns;
static long mx_db_conns_len, mx_db_conns_cap;

static void mx_db_slot_set(long i, void *conn) {
  if (i >= mx_db_conns_cap) {
    long cap = mx_db_conns_cap ? mx_db_conns_cap : 8;
    while (cap <= i) cap *= 2;
    void **next = (void **)mx_alloc_raw(sizeof(void *) * (size_t)cap);
    memset(next, 0, sizeof(void *) * (size_t)cap);
    if (mx_db_conns) {
      memcpy(next, mx_db_conns, sizeof(void *) * (size_t)mx_db_conns_len);
      mx_free(mx_db_conns);
    }
    mx_db_conns = next;
    mx_db_conns_cap = cap;
  }
  mx_db_conns[i] = conn;
  if (i >= mx_db_conns_len) mx_db_conns_len = i + 1;
}

/* A handle the table has a live connection for, or a runtime error naming what
   went wrong with it. */
static void *mx_db_conn(long handle, const char *what) {
  char msg[128];
  if (handle < 1 || handle > mx_db_conns_len) {
    snprintf(msg, sizeof msg, "`db`: %ld is not a connection handle", handle);
    mx_trap(msg);
  }
  void *conn = mx_db_conns[handle - 1];
  if (!conn) {
    snprintf(msg, sizeof msg, "`%s`: connection %ld is not open", what, handle);
    mx_trap(msg);
  }
  return conn;
}

static void *mx_db_prepare(MxDb *l, void *conn, MxStr *sql, const char *what) {
  char msg[512];
  if (memchr(sql->p, 0, (size_t)sql->len)) {
    snprintf(msg, sizeof msg, "`%s`: the SQL text contains a NUL byte", what);
    mx_trap(msg);
  }
  void *stmt = NULL;
  if (l->prepare(conn, sql->p, -1, &stmt, NULL) != 0) {
    snprintf(msg, sizeof msg, "`%s`: %s", what, l->errmsg(conn));
    mx_trap(msg);
  }
  return stmt;
}

static void mx_db_bind_all(MxDb *l, void *stmt, MxList *params) {
  char msg[256];
  for (long i = 0; i < params->len; i++) {
    MxVal v = params->items[i];
    int n = (int)(i + 1);
    int rc;
    switch (v.tag) {
      case MX_STR:
        if (memchr(v.s->p, 0, (size_t)v.s->len)) {
          snprintf(msg, sizeof msg, "`db`: parameter %d contains a NUL byte", n);
          mx_trap(msg);
        }
        if (v.s->len > 2147483647L) {
          snprintf(msg, sizeof msg, "`db`: parameter %d is too long", n);
          mx_trap(msg);
        }
        /* SQLITE_TRANSIENT: SQLite copies the text, so the string may go back
           to the pool with the statement that made it. */
        rc = l->bind_text(stmt, n, v.s->p, (int)v.s->len, (void (*)(void *))-1);
        break;
      case MX_INT: rc = l->bind_int(stmt, n, (long long)v.i); break;
      case MX_FLOAT: rc = l->bind_double(stmt, n, v.f); break;
      case MX_BOOL: rc = l->bind_int(stmt, n, v.i ? 1 : 0); break;
      /* both nothings bind as SQL null: the empty option and the null value */
      case MX_NONE:
      case MX_NULL: rc = l->bind_null(stmt, n); break;
      default:
        snprintf(msg, sizeof msg,
                 "`db`: parameter %d is a %s; a parameter can be a string, a number, a float, a "
                 "boolean or null",
                 n, mx_type_of(v)->p);
        mx_trap(msg);
    }
    if (rc != 0) {
      snprintf(msg, sizeof msg, "`db`: parameter %d could not be bound (code %d)", n, rc);
      mx_trap(msg);
    }
  }
}

/* db.open(path): the handle, or a runtime error. SQLITE_OPEN_READWRITE |
   SQLITE_OPEN_CREATE, as the interpreter opens it. */
static long mx_db_open(MxStr *path) {
  MxDb *l = mx_db_lib();
  char msg[512];
  if (memchr(path->p, 0, (size_t)path->len)) mx_trap("`db.open`: the path contains a NUL byte");
  void *conn = NULL;
  if (l->open_v2(path->p, &conn, 0x2 | 0x4, NULL) != 0) {
    if (conn) {
      snprintf(msg, sizeof msg, "`db.open` failed: %s", l->errmsg(conn));
      l->close(conn);
      mx_trap(msg);
    }
    mx_trap("`db.open` failed and SQLite returned no connection");
  }
  long slot = -1;
  for (long i = 0; i < mx_db_conns_len; i++) {
    if (!mx_db_conns[i]) {
      slot = i;
      break;
    }
  }
  if (slot < 0) slot = mx_db_conns_len;
  mx_db_slot_set(slot, conn);
  return slot + 1;
}

static MxVal mx_db_close(long handle) {
  MxDb *l = mx_db_lib();
  char msg[256];
  if (handle < 1) {
    snprintf(msg, sizeof msg, "`db`: %ld is not a connection handle", handle);
    mx_trap(msg);
  }
  if (handle > mx_db_conns_len) {
    snprintf(msg, sizeof msg, "`db.close`: no open connection has handle %ld", handle);
    mx_trap(msg);
  }
  void *conn = mx_db_conns[handle - 1];
  if (!conn) {
    snprintf(msg, sizeof msg, "`db.close`: connection %ld is already closed", handle);
    mx_trap(msg);
  }
  mx_db_conns[handle - 1] = NULL;
  int rc = l->close(conn);
  if (rc != 0) {
    snprintf(msg, sizeof msg, "`db.close` failed for connection %ld (code %d)", handle, rc);
    mx_trap(msg);
  }
  return mx_null();
}

/* db.query(conn, sql, params): a list of maps, one per row, keyed by column
   name. Text that is not valid UTF-8 and a blob both refuse: this language has
   no byte string for them to become. */
static MxList *mx_db_query(long handle, MxStr *sql, MxList *params) {
  MxDb *l = mx_db_lib();
  char msg[512];
  void *conn = mx_db_conn(handle, "db.query");
  void *stmt = mx_db_prepare(l, conn, sql, "db.query");
  mx_db_bind_all(l, stmt, params);
  MxList *rows = mx_list_new();
  for (;;) {
    int step = l->step(stmt);
    if (step == 101) break;
    if (step != 100) {
      snprintf(msg, sizeof msg, "`db.query`: %s", l->errmsg(conn));
      l->finalize(stmt);
      mx_trap(msg);
    }
    if (rows->len == MX_DB_ROW_CAP) {
      l->finalize(stmt);
      mx_trap("`db.query` answered more than 10000 rows; add a `limit` to the query or aggregate in SQL");
    }
    int cols = l->col_count(stmt);
    MxMap *row = mx_map_new();
    for (int c = 0; c < cols; c++) {
      const char *name = l->col_name(stmt, c);
      if (!name) {
        l->finalize(stmt);
        mx_trap("`db.query`: a column has no name");
      }
      MxVal val;
      switch (l->col_type(stmt, c)) {
        case 1: val = mx_int((long)l->col_int(stmt, c)); break;
        case 2: val = mx_float(l->col_double(stmt, c)); break;
        case 3: {
          const unsigned char *p = l->col_text(stmt, c);
          int len = l->col_bytes(stmt, c);
          if (!p) {
            val = mx_null();
            break;
          }
          if (len < 0) len = 0;
          if (!mx_utf8_valid((const char *)p, (long)len)) {
            snprintf(msg, sizeof msg,
                     "`db.query`: column `%s` is text that is not valid UTF-8; a byte string has no "
                     "string to be",
                     name);
            l->finalize(stmt);
            mx_trap(msg);
          }
          val = mx_str(mx_str_new((const char *)p, (long)len));
          break;
        }
        case 4:
          snprintf(msg, sizeof msg,
                   "`db.query`: column `%s` is a blob; this layer has no byte-string value yet", name);
          l->finalize(stmt);
          mx_trap(msg);
        default: val = mx_null();
      }
      mx_put(row, mx_str_new(name, (long)strlen(name)), val);
    }
    mx_push(rows, mx_map_val(row));
  }
  l->finalize(stmt);
  return rows;
}

/* db.exec(conn, sql, params): how many rows the statement changed. A statement
   written as `exec` that answers rows is stepped to the end and its rows are
   dropped, which is what `exec` means. */
static long mx_db_exec(long handle, MxStr *sql, MxList *params) {
  MxDb *l = mx_db_lib();
  char msg[512];
  void *conn = mx_db_conn(handle, "db.exec");
  void *stmt = mx_db_prepare(l, conn, sql, "db.exec");
  mx_db_bind_all(l, stmt, params);
  for (;;) {
    int step = l->step(stmt);
    if (step == 101) {
      long changed = (long)l->changes(conn);
      l->finalize(stmt);
      return changed;
    }
    if (step != 100) {
      snprintf(msg, sizeof msg, "`db.exec`: %s", l->errmsg(conn));
      l->finalize(stmt);
      mx_trap(msg);
    }
  }
}

/* db.begin / db.commit / db.rollback: the three statements SQLite documents,
   under the connection's own name in the error, as the interpreter reports
   them. */
static MxVal mx_db_txn(long handle, const char *sql, const char *what) {
  MxDb *l = mx_db_lib();
  char msg[512];
  void *conn = mx_db_conn(handle, what);
  void *stmt = NULL;
  if (l->prepare(conn, sql, -1, &stmt, NULL) != 0) {
    snprintf(msg, sizeof msg, "`%s`: %s", what, l->errmsg(conn));
    mx_trap(msg);
  }
  for (;;) {
    int step = l->step(stmt);
    if (step == 101) {
      l->finalize(stmt);
      return mx_null();
    }
    if (step != 100) {
      snprintf(msg, sizeof msg, "`%s`: %s", what, l->errmsg(conn));
      l->finalize(stmt);
      mx_trap(msg);
    }
  }
}

static MxVal mx_db_begin(long handle) { return mx_db_txn(handle, "begin immediate", "db.begin"); }
static MxVal mx_db_commit(long handle) { return mx_db_txn(handle, "commit", "db.commit"); }
static MxVal mx_db_rollback(long handle) { return mx_db_txn(handle, "rollback", "db.rollback"); }
