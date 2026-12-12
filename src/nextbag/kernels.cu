// GPU kernels of `nextbag` (see src/nextbag.rs and src/nextbag/gpu.rs).
//
// The same source is compiled by NVRTC for the GPU and, with the `gpu-emu` feature, as C++ for
// the CPU (one loop over the thread indices), so the kernels can be tested without a GPU.
//
// Fields are 60-bit grids (bit y * 10 + x, rows 0..5); the movement search works on columns
// (`u32` per column, bit y) exactly like `Movement` in src/reach.rs. A state key is
// grid | hold << 60 | 1 << 63 (0 marks an empty hash slot); there is one hash table per set of
// undrawn pieces.

#ifdef __CUDACC__
typedef unsigned long long u64;
typedef unsigned int u32;
#define DEV __device__
#define POPC64(x) __popcll(x)
#define POPC32(x) __popc(x)
#define CLZ32(x) __clz(x)
#define CTZ32(x) (__ffs(x) - 1)
__device__ u64 cas64(u64 *p, u64 cmp, u64 v) { return atomicCAS(p, cmp, v); }
__device__ u64 add64(u64 *p, u64 v) { return atomicAdd(p, v); }
#else
typedef unsigned long long u64;
typedef unsigned int u32;
#define DEV static inline
#define POPC64(x) __builtin_popcountll(x)
#define POPC32(x) __builtin_popcount(x)
#define CLZ32(x) ((x) ? __builtin_clz(x) : 32)
#define CTZ32(x) __builtin_ctz(x)
static inline u64 cas64(u64 *p, u64 cmp, u64 v) { u64 old = *p; if (old == cmp) *p = v; return old; }
static inline u64 add64(u64 *p, u64 v) { u64 old = *p; *p += v; return old; }
#endif

// Layout of the parameter table (`int`s), filled by gpu.rs.
#define P_HEIGHT 0
#define P_CLEARS 1
#define P_LINES 2
#define P_MINI 3
#define P_NDIRS 4
#define P_MAXKY 5
#define OFF_SHAPE 16                       // [piece][rot][cell][2]
#define OFF_BOUNDS (OFF_SHAPE + 7 * 4 * 8) // [piece][rot][min_x, max_x, min_y]
#define OFF_KCNT (OFF_BOUNDS + 7 * 4 * 3)  // [piece][rot][dir]
#define OFF_KICK (OFF_KCNT + 7 * 4 * 3)    // [piece][rot][dir][8][2]
#define TAB_LEN (OFF_KICK + 7 * 4 * 3 * 16)

// Layout of the context (`u64`s).
#define C_TAB 0
#define C_KEYS 1
#define C_CAPS (C_KEYS + 128)
#define C_RES (C_CAPS + 128)
#define C_CNT (C_RES + 128)
#define C_OVF (C_CNT + 1)
#define C_ERR (C_OVF + 1)
#define CTX_LEN (C_ERR + 1)

#define NO_HOLD 7
#define GRID_MASK ((1ULL << 60) - 1)
#define MARK (1ULL << 63)
#define MAX_KIDS 256

DEV u32 fill_down(u32 start, u32 freem) {
    u32 g = start, p = freem;
    g |= p & (g >> 1);
    p &= p >> 1;
    g |= p & (g >> 2);
    p &= p >> 2;
    g |= p & (g >> 4);
    p &= p >> 4;
    g |= p & (g >> 8);
    p &= p >> 8;
    g |= p & (g >> 16);
    return g;
}

DEV void free_map(const int *tab, const u32 *cols, int piece, int rot, u32 *fr) {
    const int *b = tab + OFF_BOUNDS + (piece * 4 + rot) * 3;
    const int *s = tab + OFF_SHAPE + (piece * 4 + rot) * 8;
    for (int x = 0; x < 10; x++) fr[x] = 0;
    for (int x = -b[0]; x < 10 - b[1]; x++) {
        u32 m = 0xffffffffu;
        for (int i = 0; i < 4; i++) {
            int dx = s[2 * i], dy = s[2 * i + 1];
            u32 empty = ~cols[x + dx];
            m &= dy >= 0 ? empty >> dy : empty << -dy;
        }
        fr[x] = m;
    }
}

DEV int rot_apply(int dir, int r) { return dir == 0 ? (r + 1) & 3 : dir == 1 ? (r + 3) & 3 : (r + 2) & 3; }

DEV const int *kicks_of(const int *tab, int piece, int rot, int dir, int *count) {
    int i = (piece * 4 + rot) * 3 + dir;
    *count = tab[OFF_KCNT + i];
    return tab + OFF_KICK + i * 16;
}

DEV int stack_height(const u32 *cols) {
    int h = 0;
    for (int x = 0; x < 10; x++) {
        int c = 32 - CLZ32(cols[x]);
        if (c > h) h = c;
    }
    return h;
}

// Movement::reach_map (soft drop, CW / CCW and optionally 180). `fr` gets the band-limited free
// maps.
DEV void reach_map(const int *tab, const u32 *cols, int piece, int height, u32 pos[4][10], u32 fr[4][10]) {
    int band_top = height + 2 + tab[P_MAXKY];
    u32 band = band_top + 1 >= 32 ? 0xffffffffu : (1u << (band_top + 1)) - 1;
    for (int r = 0; r < 4; r++) {
        free_map(tab, cols, piece, r, fr[r]);
        int lowest = height - tab[OFF_BOUNDS + (piece * 4 + r) * 3 + 2];
        u32 seed = lowest >= 32 ? 0 : lowest <= 0 ? band : band & ~((1u << lowest) - 1);
        for (int x = 0; x < 10; x++) {
            fr[r][x] &= band;
            pos[r][x] = fr[r][x] & seed;
        }
    }
    int dirty[4] = {1, 1, 1, 1};
    int ndirs = tab[P_NDIRS];
    for (;;) {
        int r = 0;
        while (r < 4 && !dirty[r]) r++;
        if (r == 4) break;
        dirty[r] = 0;
        u32 *p = pos[r];
        const u32 *f = fr[r];
        for (;;) {
            int changed = 0;
            for (int x = 0; x < 10; x++) {
                u32 v = fill_down(p[x], f[x]);
                if (v != p[x]) { p[x] = v; changed = 1; }
            }
            for (int x = 1; x < 10; x++) {
                u32 v = p[x] | (p[x - 1] & f[x]);
                if (v != p[x]) { p[x] = v; changed = 1; }
            }
            for (int x = 8; x >= 0; x--) {
                u32 v = p[x] | (p[x + 1] & f[x]);
                if (v != p[x]) { p[x] = v; changed = 1; }
            }
            if (!changed) break;
        }
        for (int d = 0; d < ndirs; d++) {
            int t = rot_apply(d, r);
            int nk;
            const int *k = kicks_of(tab, piece, r, d, &nk);
            int grew = 0;
            for (int x = 0; x < 10; x++) {
                u32 rest = pos[r][x];
                for (int i = 0; i < nk; i++) {
                    if (rest == 0) break;
                    int kx = k[2 * i], ky = k[2 * i + 1];
                    int tx = x + kx;
                    if (tx < 0 || tx >= 10) continue;
                    u32 target = fr[t][tx];
                    u32 ok = rest & (ky >= 0 ? target >> ky : target << -ky);
                    if (ok == 0) continue;
                    rest &= ~ok;
                    u32 moved = (ky >= 0 ? ok << ky : ok >> -ky) & band;
                    if (moved & ~pos[t][tx]) {
                        pos[t][tx] |= moved;
                        grew = 1;
                    }
                }
            }
            if (grew) dirty[t] = 1;
        }
    }
}

DEV int filled(const u32 *cols, int x, int y) {
    if (x < 0 || x >= 10 || y < 0) return 1;
    return y < 32 && ((cols[x] >> y) & 1);
}

// Movement::tspin: 0 none, 1 mini, 2 regular.
DEV int tspin_kind(const int *tab, const u32 *cols, u32 pos[4][10], int r, int x, int y) {
    const int cx[4] = {-1, 1, 1, -1}, cy[4] = {1, 1, -1, -1};
    int corners = 0;
    for (int i = 0; i < 4; i++) corners += filled(cols, x + cx[i], y + cy[i]);
    if (corners < 3) return 0;
    // Front corners per rotation (Spawn, Right, Reverse, Left).
    const int fx[4][2] = {{-1, 1}, {1, 1}, {-1, 1}, {-1, -1}};
    const int fy[4][2] = {{1, 1}, {1, -1}, {-1, -1}, {1, -1}};
    int front = filled(cols, x + fx[r][0], y + fy[r][0]) && filled(cols, x + fx[r][1], y + fy[r][1]);
    u32 target[10];
    free_map(tab, cols, 0, r, target);
    int best = 0;
    int ndirs = tab[P_NDIRS];
    for (int d = 0; d < ndirs; d++) {
        int from = d == 0 ? (r + 3) & 3 : d == 1 ? (r + 1) & 3 : (r + 2) & 3;
        int nk;
        const int *k = kicks_of(tab, 0, from, d, &nk);
        for (int i = 0; i < nk; i++) {
            int kx = k[2 * i], ky = k[2 * i + 1];
            int sx = x - kx, sy = y - ky;
            if (sx < 0 || sx >= 10 || sy < 0 || sy >= 32 || !((pos[from][sx] >> sy) & 1)) continue;
            int earlier = 0;
            for (int e = 0; e < i; e++) {
                int px = sx + k[2 * e], py = sy + k[2 * e + 1];
                if (px >= 0 && px < 10 && py >= 0 && py < 32 && ((target[px] >> py) & 1)) { earlier = 1; break; }
            }
            if (earlier) continue;
            int big = (kx == 1 || kx == -1) && (ky == 2 || ky == -2);
            int kind = front || big ? 2 : 1;
            if (kind > best) best = kind;
        }
    }
    return best;
}

// Can the T make the goal's T-spin on this field now?
DEV int tspin_now(const int *tab, const u32 *cols) {
    u32 pos[4][10], fr[4][10];
    int top = stack_height(cols);
    reach_map(tab, cols, 0, top, pos, fr);
    const int *s = tab + OFF_SHAPE;
    for (int r = 0; r < 4; r++) {
        for (int x = 0; x < 10; x++) {
            u32 bits = pos[r][x] & ~(fr[r][x] << 1);
            while (bits) {
                int y = CTZ32(bits);
                bits &= bits - 1;
                u32 after[10];
                for (int i = 0; i < 10; i++) after[i] = cols[i];
                for (int i = 0; i < 4; i++) after[x + s[r * 8 + 2 * i]] |= 1u << (y + s[r * 8 + 2 * i + 1]);
                u32 full = 0xffffffffu;
                for (int i = 0; i < 10; i++) full &= after[i];
                if (POPC32(full) != tab[P_LINES]) continue;
                int kind = tspin_kind(tab, cols, pos, r, x, y);
                if (kind == 2 || (kind == 1 && tab[P_MINI])) return 1;
            }
        }
    }
    return 0;
}

DEV void to_cols(u64 grid, u32 *cols) {
    for (int x = 0; x < 10; x++) cols[x] = 0;
    for (int y = 0; y < 6; y++)
        for (int x = 0; x < 10; x++)
            if ((grid >> (y * 10 + x)) & 1) cols[x] |= 1u << y;
}

// Fields after placing a non-T piece (all blocks below the height limit); returns the count.
DEV int kids(const int *tab, u64 grid, const u32 *cols, int piece, u64 *out) {
    u32 pos[4][10], fr[4][10];
    int top = stack_height(cols);
    reach_map(tab, cols, piece, top, pos, fr);
    const int *s = tab + OFF_SHAPE + piece * 32;
    int h = tab[P_HEIGHT];
    int n = 0;
    for (int r = 0; r < 4; r++) {
        for (int x = 0; x < 10; x++) {
            u32 bits = pos[r][x] & ~(fr[r][x] << 1);
            while (bits) {
                int y = CTZ32(bits);
                bits &= bits - 1;
                u64 g = grid;
                int ok = 1;
                for (int i = 0; i < 4; i++) {
                    int px = x + s[r * 8 + 2 * i], py = y + s[r * 8 + 2 * i + 1];
                    if (py >= h) { ok = 0; break; }
                    g |= 1ULL << (py * 10 + px);
                }
                if (!ok) continue;
                u64 out_g = 0;
                int oy = 0, cleared = 0;
                for (int yy = 0; yy < h; yy++) {
                    u64 row = (g >> (yy * 10)) & 0x3ff;
                    if (row == 0x3ff) { cleared = 1; continue; }
                    out_g |= row << (oy * 10);
                    oy++;
                }
                if (cleared && !tab[P_CLEARS]) continue;
                int dup = 0;
                for (int i = 0; i < n; i++) if (out[i] == out_g) { dup = 1; break; }
                if (!dup && n < MAX_KIDS) out[n++] = out_g;
            }
        }
    }
    return n;
}

// nextbag::feasible
DEV int feasible(const int *tab, u64 grid, int hold, int undrawn) {
    int rest = POPC32((u32)undrawn & ~1u) + (hold != NO_HOLD && hold != 0);
    int lines = tab[P_LINES] < 1 ? 1 : tab[P_LINES];
    if (10 * lines <= 4 * rest + 4) return 1;
    int top = 0;
    for (int y = 0; y < 6; y++) if ((grid >> (y * 10)) & 0x3ff) top = y + 1;
    int lim = top > 1 ? top : 1;
    for (int y = 0; y < lim; y++) {
        int e = 0;
        for (int i = 0; i < lines; i++) {
            int yy = y + i;
            e += yy < 6 ? 10 - POPC64((grid >> (yy * 10)) & 0x3ff) : 10;
        }
        if (e <= 4 * rest + 4) return 1;
    }
    return 0;
}

DEV u64 mix(u64 k) {
    k ^= k >> 30;
    k *= 0xbf58476d1ce4e5b9ULL;
    k ^= k >> 27;
    k *= 0x94d049bb133111ebULL;
    k ^= k >> 31;
    return k;
}

// Once a table has overflowed its level is run again with a larger table, so further
// inserts into it are skipped: probing a nearly full table would cost O(cap) each.
DEV int overflowed(const u64 *ctx, int table) {
    return ((volatile const u64 *)ctx[C_OVF])[table] != 0;
}

DEV void insert(const u64 *ctx, int table, u64 key) {
    if (overflowed(ctx, table)) return;
    u64 *keys = (u64 *)ctx[C_KEYS + table];
    u64 cap = ctx[C_CAPS + table];
    u64 mask = cap - 1;
    u64 i = mix(key) & mask;
    for (u64 probe = 0; probe < cap; probe++) {
        if ((probe & 63) == 63 && overflowed(ctx, table)) return;
        u64 k = keys[i];
        if (k == key) return;
        if (k == 0) {
            u64 old = cas64(&keys[i], 0, key);
            if (old == 0) {
                u64 n = add64((u64 *)ctx[C_CNT] + table, 1) + 1;
                if (n * 4 > cap * 3) ((u64 *)ctx[C_OVF])[table] = 1;
                return;
            }
            if (old == key) return;
        }
        i = (i + 1) & mask;
    }
    ((u64 *)ctx[C_OVF])[table] = 1;
}

DEV long long lookup(const u64 *ctx, int table, u64 key) {
    const u64 *keys = (const u64 *)ctx[C_KEYS + table];
    u64 cap = ctx[C_CAPS + table];
    u64 mask = cap - 1;
    u64 i = mix(key) & mask;
    for (u64 probe = 0; probe < cap; probe++) {
        u64 k = keys[i];
        if (k == key) return (long long)i;
        if (k == 0) return -1;
        i = (i + 1) & mask;
    }
    return -1;
}

DEV u64 make_key(u64 grid, int hold) { return grid | ((u64)hold << 60) | MARK; }

// Expand every state of table `u` into the tables of `u` minus one piece.
DEV void expand_one(u64 tid, const u64 *ctx, int u) {
    const u64 *keys = (const u64 *)ctx[C_KEYS + u];
    u64 key = keys[tid];
    if (key == 0) return;
    const int *tab = (const int *)ctx[C_TAB];
    u64 grid = key & GRID_MASK;
    int hold = (int)((key >> 60) & 7);
    u32 cols[10];
    to_cols(grid, cols);
    u64 hk[MAX_KIDS];
    int nh = 0;
    if (hold != NO_HOLD && hold != 0) nh = kids(tab, grid, cols, hold, hk);
    u64 ck[MAX_KIDS];
    for (int c = 0; c < 7; c++) {
        if (!((u >> c) & 1)) continue;
        int rest = u & ~(1 << c);
        if (c != 0) {
            int nc = kids(tab, grid, cols, c, ck);
            for (int i = 0; i < nc; i++)
                if (feasible(tab, ck[i], hold, rest)) insert(ctx, rest, make_key(ck[i], hold));
        }
        if (hold == NO_HOLD) {
            if (feasible(tab, grid, c, rest)) insert(ctx, rest, make_key(grid, c));
        } else if (hold != 0) {
            for (int i = 0; i < nh; i++)
                if (feasible(tab, hk[i], c, rest)) insert(ctx, rest, make_key(hk[i], c));
        }
    }
}

DEV int words_of(int n) {
    const int w[8] = {1, 1, 1, 1, 1, 2, 12, 79};
    return w[n];
}

DEV void or_bits(u64 *acc, const u64 *src, int nbits, int at) {
    int nw = (nbits + 63) / 64;
    for (int i = 0; i < nw; i++) {
        u64 w = src[i];
        int left = nbits - 64 * i;
        if (left < 64) w &= (1ULL << left) - 1;
        if (!w) continue;
        int b = at + 64 * i;
        int q = b >> 6, s = b & 63;
        acc[q] |= w << s;
        if (s && (w >> (64 - s))) acc[q + 1] |= w >> (64 - s);
    }
}

DEV void set_bits(u64 *acc, int nbits, int at) {
    for (int i = at; i < at + nbits; i++) acc[i >> 6] |= 1ULL << (i & 63);
}

DEV int all_set(const u64 *acc, int nbits, int at) {
    for (int i = at; i < at + nbits; i++)
        if (!((acc[i >> 6] >> (i & 63)) & 1)) return 0;
    return 1;
}

// Bitset over the orders of the undrawn pieces for every state of table `u`, from the
// bitsets of its children (computed for the smaller tables first).
DEV void backward_one(u64 tid, const u64 *ctx, int u) {
    const u64 *keys = (const u64 *)ctx[C_KEYS + u];
    u64 key = keys[tid];
    if (key == 0) return;
    const int *tab = (const int *)ctx[C_TAB];
    u64 grid = key & GRID_MASK;
    int hold = (int)((key >> 60) & 7);
    u32 cols[10];
    to_cols(grid, cols);
    int n = POPC32((u32)u);
    const int fact[8] = {1, 1, 2, 6, 24, 120, 720, 5040};
    u64 acc[79];
    int w = words_of(n);
    for (int i = 0; i < w; i++) acc[i] = 0;
    int spin = -1;
    if (n == 0) {
        if (hold == 0 && tspin_now(tab, cols)) acc[0] = 1;
    } else {
        int sub = fact[n - 1];
        int wsub = words_of(n - 1);
        u64 hk[MAX_KIDS];
        int nh = -1;
        u64 ck[MAX_KIDS];
        int j = 0;
        for (int c = 0; c < 7; c++) {
            if (!((u >> c) & 1)) continue;
            int at = j * sub;
            j++;
            int rest = u & ~(1 << c);
            const u64 *res = (const u64 *)ctx[C_RES + rest];
            if (c == 0) {
                if (spin < 0) spin = tspin_now(tab, cols);
                if (spin) { set_bits(acc, sub, at); continue; }
            } else {
                int nc = kids(tab, grid, cols, c, ck);
                int closed = 0;
                for (int i = 0; i < nc && !closed; i++) {
                    if (!feasible(tab, ck[i], hold, rest)) continue;
                    long long idx = lookup(ctx, rest, make_key(ck[i], hold));
                    if (idx < 0) { add64((u64 *)ctx[C_ERR], 1); continue; }
                    or_bits(acc, res + idx * wsub, sub, at);
                    closed = all_set(acc, sub, at);
                }
                if (closed) continue;
            }
            if (hold == NO_HOLD) {
                if (feasible(tab, grid, c, rest)) {
                    long long idx = lookup(ctx, rest, make_key(grid, c));
                    if (idx < 0) add64((u64 *)ctx[C_ERR], 1);
                    else or_bits(acc, res + idx * wsub, sub, at);
                }
            } else if (hold == 0) {
                if (spin < 0) spin = tspin_now(tab, cols);
                if (spin) set_bits(acc, sub, at);
            } else {
                if (nh < 0) nh = kids(tab, grid, cols, hold, hk);
                for (int i = 0; i < nh; i++) {
                    if (!feasible(tab, hk[i], c, rest)) continue;
                    long long idx = lookup(ctx, rest, make_key(hk[i], c));
                    if (idx < 0) { add64((u64 *)ctx[C_ERR], 1); continue; }
                    or_bits(acc, res + idx * wsub, sub, at);
                    if (all_set(acc, sub, at)) break;
                }
            }
        }
    }
    u64 *out = (u64 *)ctx[C_RES + u] + tid * (u64)w;
    for (int i = 0; i < w; i++) out[i] = acc[i];
}

#ifdef __CUDACC__
extern "C" __global__ void expand(u64 n, const u64 *ctx, u64 u) {
    u64 tid = blockIdx.x * (u64)blockDim.x + threadIdx.x;
    if (tid < n) expand_one(tid, ctx, (int)u);
}
extern "C" __global__ void backward(u64 n, const u64 *ctx, u64 u) {
    u64 tid = blockIdx.x * (u64)blockDim.x + threadIdx.x;
    if (tid < n) backward_one(tid, ctx, (int)u);
}
#else
extern "C" void nextbag_emu_expand(u64 n, const u64 *ctx, u64 u) {
    for (u64 t = 0; t < n; t++) expand_one(t, ctx, (int)u);
}
extern "C" void nextbag_emu_backward(u64 n, const u64 *ctx, u64 u) {
    for (u64 t = 0; t < n; t++) backward_one(t, ctx, (int)u);
}
#endif
