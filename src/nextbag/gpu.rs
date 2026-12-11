//! Level-by-level version of [`crate::nextbag::orders`] for the GPU (`kernels.cu`).
//!
//! Every state (field, hold) is kept in one hash table per set of undrawn pieces. Forward, the
//! states of each table are expanded into the tables with one piece less (largest sets first);
//! backward, each state's bitset over the orders of its undrawn pieces is built from its
//! children's (smallest sets first), so the start state ends with the bag's 5040 orders. Unlike
//! the CPU search every reachable state is visited, so the result is the same but the work is
//! larger and spread over many threads. Tables that fill up are enlarged and the level is run
//! again (inserting is idempotent).
//!
//! Limits: fields of at most 6 rows (a field is one `u64`), soft drop (with or without 180).
//!
//! [`Device`] hides where the kernels run: [`cuda::Cuda`] (feature `gpu`, NVIDIA GPUs through
//! the CUDA driver, kernels compiled at run time by NVRTC) or [`emu::Emu`] (feature `gpu-emu`,
//! the same kernel source compiled as C++ and run on one CPU thread, for tests).

use super::{Goal, ORDERS, WORDS};
use crate::field::Columns;
use crate::kicks::Direction;
use crate::piece::{Piece, Rotation, shape};
use crate::reach::{DropType, Movement};

/// The kernel source.
pub const SOURCE: &str = include_str!("kernels.cu");

// Must match kernels.cu.
const P_HEIGHT: usize = 0;
const P_CLEARS: usize = 1;
const P_LINES: usize = 2;
const P_MINI: usize = 3;
const P_NDIRS: usize = 4;
const P_MAXKY: usize = 5;
const OFF_SHAPE: usize = 16;
const OFF_BOUNDS: usize = OFF_SHAPE + 7 * 4 * 8;
const OFF_KCNT: usize = OFF_BOUNDS + 7 * 4 * 3;
const OFF_KICK: usize = OFF_KCNT + 7 * 4 * 3;
const TAB_LEN: usize = OFF_KICK + 7 * 4 * 3 * 16;
const C_TAB: usize = 0;
const C_KEYS: usize = 1;
const C_CAPS: usize = C_KEYS + 128;
const C_RES: usize = C_CAPS + 128;
const C_CNT: usize = C_RES + 128;
const C_OVF: usize = C_CNT + 1;
const C_ERR: usize = C_OVF + 1;
const CTX_LEN: usize = C_ERR + 1;
const NO_HOLD: u64 = 7;
const MARK: u64 = 1 << 63;
const WORDS_OF: [usize; 8] = [1, 1, 1, 1, 1, 2, 12, 79];
/// Rows a field may have.
pub const MAX_HEIGHT: usize = 6;

/// The kernels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    Expand,
    Backward,
}

/// Where the kernels run. Buffers hold `u64`s; kernels get their addresses.
pub trait Device {
    type Buf;
    /// A zeroed buffer.
    fn alloc(&mut self, len: usize) -> Result<Self::Buf, String>;
    fn zero(&mut self, buf: &mut Self::Buf) -> Result<(), String>;
    fn upload(&mut self, buf: &mut Self::Buf, data: &[u64]) -> Result<(), String>;
    fn download(&mut self, buf: &Self::Buf) -> Result<Vec<u64>, String>;
    fn addr(&mut self, buf: &Self::Buf) -> u64;
    /// Run `kernel` on threads `0..threads` with the context buffer and a table index; waits.
    fn launch(
        &mut self,
        kernel: Kernel,
        threads: u64,
        ctx: &Self::Buf,
        table: u64,
    ) -> Result<(), String>;
}

/// The parameter table of the kernels (`int`s packed two per `u64`).
pub fn param_table(movement: &Movement, goal: &Goal) -> Result<Vec<u64>, String> {
    if goal.height > MAX_HEIGHT || goal.height == 0 {
        return Err(format!("GPU nextbag supports heights 1..={MAX_HEIGHT}"));
    }
    let ndirs = match movement.drop_type() {
        DropType::Softdrop => 2,
        DropType::Softdrop180 => 3,
        other => {
            return Err(format!(
                "GPU nextbag supports softdrop and softdrop180 (not {})",
                other.name()
            ));
        }
    };
    let system = movement.rotation_system();
    let mut tab = vec![0i32; TAB_LEN];
    tab[P_HEIGHT] = goal.height as i32;
    tab[P_CLEARS] = goal.clears_before as i32;
    tab[P_LINES] = goal.lines as i32;
    tab[P_MINI] = goal.mini as i32;
    tab[P_NDIRS] = ndirs;
    tab[P_MAXKY] = system.max_abs_kick_y() as i32;
    for piece in Piece::ALL {
        for rotation in Rotation::ALL {
            let pr = piece.index() * 4 + rotation.index();
            let s = shape(piece, rotation);
            for (i, &(dx, dy)) in s.cells.iter().enumerate() {
                tab[OFF_SHAPE + pr * 8 + 2 * i] = dx as i32;
                tab[OFF_SHAPE + pr * 8 + 2 * i + 1] = dy as i32;
            }
            tab[OFF_BOUNDS + pr * 3] = s.min_x as i32;
            tab[OFF_BOUNDS + pr * 3 + 1] = s.max_x as i32;
            tab[OFF_BOUNDS + pr * 3 + 2] = s.min_y as i32;
            for direction in Direction::ALL {
                let i = pr * 3 + direction as usize;
                let kicks = system.kicks(piece, rotation, direction);
                tab[OFF_KCNT + i] = kicks.len() as i32;
                for (k, &(kx, ky)) in kicks.iter().enumerate() {
                    tab[OFF_KICK + i * 16 + 2 * k] = kx as i32;
                    tab[OFF_KICK + i * 16 + 2 * k + 1] = ky as i32;
                }
            }
        }
    }
    Ok(tab
        .chunks(2)
        .map(|c| c[0] as u32 as u64 | (c.get(1).copied().unwrap_or(0) as u32 as u64) << 32)
        .collect())
}

/// The kernels' hash (splitmix64 finalizer).
fn mix(mut k: u64) -> u64 {
    k ^= k >> 30;
    k = k.wrapping_mul(0xbf58476d1ce4e5b9);
    k ^= k >> 27;
    k = k.wrapping_mul(0x94d049bb133111eb);
    k ^ (k >> 31)
}

/// A field as the kernels' 60-bit grid.
pub fn grid(field: &Columns) -> Result<u64, String> {
    if field.height() > MAX_HEIGHT {
        return Err(format!(
            "GPU nextbag supports fields of at most {MAX_HEIGHT} rows"
        ));
    }
    let mut g = 0u64;
    for x in 0..10 {
        for y in 0..MAX_HEIGHT {
            if field.0[x] >> y & 1 != 0 {
                g |= 1 << (y * 10 + x);
            }
        }
    }
    Ok(g)
}

/// Runs [`crate::nextbag::orders`] on a [`Device`], reusing its buffers across fields.
pub struct Runner<D: Device> {
    dev: D,
    tab: D::Buf,
    ctx: D::Buf,
    cnt: D::Buf,
    ovf: D::Buf,
    err: D::Buf,
    keys: Vec<Option<(D::Buf, usize)>>,
    res: Vec<Option<(D::Buf, usize)>>,
    caps: [usize; 128],
    /// States in each table after the last run.
    pub counts: [u64; 128],
}

impl<D: Device> Runner<D> {
    pub fn new(mut dev: D, movement: &Movement, goal: &Goal) -> Result<Self, String> {
        let t = param_table(movement, goal)?;
        let mut tab = dev.alloc(t.len())?;
        dev.upload(&mut tab, &t)?;
        let ctx = dev.alloc(CTX_LEN)?;
        let cnt = dev.alloc(128)?;
        let ovf = dev.alloc(128)?;
        let err = dev.alloc(1)?;
        Ok(Runner {
            dev,
            tab,
            ctx,
            cnt,
            ovf,
            err,
            keys: (0..128).map(|_| None).collect(),
            res: (0..128).map(|_| None).collect(),
            caps: [1 << 10; 128],
            counts: [0; 128],
        })
    }

    fn sync_ctx(&mut self) -> Result<(), String> {
        let mut c = vec![0u64; CTX_LEN];
        c[C_TAB] = self.dev.addr(&self.tab);
        for u in 0..128 {
            if let Some((b, cap)) = &self.keys[u] {
                c[C_KEYS + u] = self.dev.addr(b);
                c[C_CAPS + u] = *cap as u64;
            }
            if let Some((b, _)) = &self.res[u] {
                c[C_RES + u] = self.dev.addr(b);
            }
        }
        c[C_CNT] = self.dev.addr(&self.cnt);
        c[C_OVF] = self.dev.addr(&self.ovf);
        c[C_ERR] = self.dev.addr(&self.err);
        self.dev.upload(&mut self.ctx, &c)
    }

    /// An empty key table of `cap` slots for `u`.
    fn fresh_keys(&mut self, u: usize, cap: usize) -> Result<(), String> {
        match &mut self.keys[u] {
            Some((b, have)) if *have >= cap => {
                self.dev.zero(b)?;
                *have = (*have).max(cap);
            }
            slot => *slot = Some((self.dev.alloc(cap)?, cap)),
        }
        Ok(())
    }

    /// Bag orders (bitset over [`ORDERS`]) that reach the goal from `field`.
    pub fn orders(&mut self, field: &Columns) -> Result<Vec<u64>, String> {
        let root = grid(field)? | NO_HOLD << 60 | MARK;
        let levels: Vec<Vec<usize>> = (0..=7)
            .map(|n| (0..128).filter(|u: &usize| u.count_ones() == n).collect())
            .collect();
        self.counts = [0; 128];
        // The start state.
        self.fresh_keys(127, 16)?;
        let mut init = vec![0u64; self.keys[127].as_ref().unwrap().1];
        let cap = init.len();
        init[(mix(root) & (cap as u64 - 1)) as usize] = root;
        self.dev
            .upload(&mut self.keys[127].as_mut().unwrap().0, &init)?;
        self.counts[127] = 1;
        // Forward.
        for n in (1..=7).rev() {
            loop {
                for &u in &levels[n - 1] {
                    self.fresh_keys(u, self.caps[u])?;
                }
                self.dev.zero(&mut self.cnt)?;
                self.dev.zero(&mut self.ovf)?;
                self.sync_ctx()?;
                for &u in &levels[n] {
                    if self.counts[u] > 0 {
                        let cap = self.keys[u].as_ref().unwrap().1 as u64;
                        self.dev.launch(Kernel::Expand, cap, &self.ctx, u as u64)?;
                    }
                }
                let ovf = self.dev.download(&self.ovf)?;
                if levels[n - 1].iter().all(|&u| ovf[u] == 0) {
                    break;
                }
                for &u in &levels[n - 1] {
                    if ovf[u] != 0 {
                        self.caps[u] = self.keys[u].as_ref().unwrap().1 * 8;
                    }
                }
            }
            let cnt = self.dev.download(&self.cnt)?;
            for &u in &levels[n - 1] {
                self.counts[u] = cnt[u];
            }
        }
        // Backward.
        self.dev.zero(&mut self.err)?;
        for n in 0..=7 {
            for &u in &levels[n] {
                if self.counts[u] == 0 {
                    continue;
                }
                let need = self.keys[u].as_ref().unwrap().1 * WORDS_OF[n];
                if self.res[u].as_ref().is_none_or(|(_, have)| *have < need) {
                    self.res[u] = Some((self.dev.alloc(need)?, need));
                }
            }
            self.sync_ctx()?;
            for &u in &levels[n] {
                if self.counts[u] > 0 {
                    let cap = self.keys[u].as_ref().unwrap().1 as u64;
                    self.dev
                        .launch(Kernel::Backward, cap, &self.ctx, u as u64)?;
                }
            }
        }
        let err = self.dev.download(&self.err)?;
        if err[0] != 0 {
            return Err(format!("nextbag kernels: {} child states missing", err[0]));
        }
        let keys = self.dev.download(&self.keys[127].as_ref().unwrap().0)?;
        let slot = keys
            .iter()
            .position(|&k| k == root)
            .ok_or("nextbag: start state lost")?;
        let res = self.dev.download(&self.res[127].as_ref().unwrap().0)?;
        let mut bits = res[slot * WORDS..slot * WORDS + WORDS].to_vec();
        bits[WORDS - 1] &= (1u64 << (ORDERS % 64)) - 1;
        Ok(bits)
    }
}

#[cfg(feature = "gpu")]
pub mod cuda {
    //! NVIDIA GPUs through the CUDA driver (loaded at run time, as is NVRTC).
    use super::{Device, Kernel, SOURCE};
    use cudarc::driver::{
        CudaContext, CudaFunction, CudaSlice, CudaStream, DevicePtr, LaunchConfig, PushKernelArg,
    };
    use std::sync::Arc;

    pub struct Cuda {
        stream: Arc<CudaStream>,
        expand: CudaFunction,
        backward: CudaFunction,
        /// Threads per block.
        pub block: u32,
    }

    impl Cuda {
        /// Device `ordinal`; compiles the kernels.
        pub fn new(ordinal: usize) -> Result<Cuda, String> {
            let ctx = CudaContext::new(ordinal).map_err(|e| format!("CUDA: {e}"))?;
            let ptx = cudarc::nvrtc::compile_ptx(SOURCE).map_err(|e| format!("NVRTC: {e}"))?;
            let module = ctx.load_module(ptx).map_err(|e| format!("CUDA: {e}"))?;
            let expand = module
                .load_function("expand")
                .map_err(|e| format!("CUDA: {e}"))?;
            let backward = module
                .load_function("backward")
                .map_err(|e| format!("CUDA: {e}"))?;
            Ok(Cuda {
                stream: ctx.default_stream(),
                expand,
                backward,
                block: 128,
            })
        }

        /// Name of device `ordinal`.
        pub fn device_name(ordinal: usize) -> Result<String, String> {
            CudaContext::new(ordinal)
                .and_then(|c| c.name())
                .map_err(|e| format!("CUDA: {e}"))
        }
    }

    impl Device for Cuda {
        type Buf = CudaSlice<u64>;
        fn alloc(&mut self, len: usize) -> Result<Self::Buf, String> {
            self.stream
                .alloc_zeros::<u64>(len.max(1))
                .map_err(|e| format!("CUDA: {e}"))
        }
        fn zero(&mut self, buf: &mut Self::Buf) -> Result<(), String> {
            self.stream
                .memset_zeros(buf)
                .map_err(|e| format!("CUDA: {e}"))
        }
        fn upload(&mut self, buf: &mut Self::Buf, data: &[u64]) -> Result<(), String> {
            let mut view = buf.slice_mut(0..data.len());
            self.stream
                .memcpy_htod(data, &mut view)
                .map_err(|e| format!("CUDA: {e}"))
        }
        fn download(&mut self, buf: &Self::Buf) -> Result<Vec<u64>, String> {
            self.stream
                .clone_dtoh(buf)
                .map_err(|e| format!("CUDA: {e}"))
        }
        fn addr(&mut self, buf: &Self::Buf) -> u64 {
            let (ptr, _sync) = buf.device_ptr(&self.stream);
            ptr
        }
        fn launch(
            &mut self,
            kernel: Kernel,
            threads: u64,
            ctx: &Self::Buf,
            table: u64,
        ) -> Result<(), String> {
            let ctx_addr = self.addr(ctx);
            let f = match kernel {
                Kernel::Expand => &self.expand,
                Kernel::Backward => &self.backward,
            };
            let blocks = threads.div_ceil(self.block as u64) as u32;
            let cfg = LaunchConfig {
                grid_dim: (blocks, 1, 1),
                block_dim: (self.block, 1, 1),
                shared_mem_bytes: 0,
            };
            let mut b = self.stream.launch_builder(f);
            b.arg(&threads);
            b.arg(&ctx_addr);
            b.arg(&table);
            unsafe { b.launch(cfg) }.map_err(|e| format!("CUDA launch: {e}"))?;
            self.stream.synchronize().map_err(|e| format!("CUDA: {e}"))
        }
    }
}

#[cfg(feature = "gpu-emu")]
pub mod emu {
    //! The kernels compiled as C++ (build.rs) and run on one CPU thread.
    use super::{Device, Kernel};

    unsafe extern "C" {
        fn nextbag_emu_expand(n: u64, ctx: *const u64, u: u64);
        fn nextbag_emu_backward(n: u64, ctx: *const u64, u: u64);
    }

    #[derive(Default)]
    pub struct Emu;

    impl Device for Emu {
        type Buf = Vec<u64>;
        fn alloc(&mut self, len: usize) -> Result<Self::Buf, String> {
            Ok(vec![0; len.max(1)])
        }
        fn zero(&mut self, buf: &mut Self::Buf) -> Result<(), String> {
            buf.fill(0);
            Ok(())
        }
        fn upload(&mut self, buf: &mut Self::Buf, data: &[u64]) -> Result<(), String> {
            buf[..data.len()].copy_from_slice(data);
            Ok(())
        }
        fn download(&mut self, buf: &Self::Buf) -> Result<Vec<u64>, String> {
            Ok(buf.clone())
        }
        fn addr(&mut self, buf: &Self::Buf) -> u64 {
            buf.as_ptr() as u64
        }
        fn launch(
            &mut self,
            kernel: Kernel,
            threads: u64,
            ctx: &Self::Buf,
            table: u64,
        ) -> Result<(), String> {
            // SAFETY: the context holds addresses of live buffers of this device, sized as the
            // kernels expect (Runner keeps them in step).
            unsafe {
                match kernel {
                    Kernel::Expand => nextbag_emu_expand(threads, ctx.as_ptr(), table),
                    Kernel::Backward => nextbag_emu_backward(threads, ctx.as_ptr(), table),
                }
            }
            Ok(())
        }
    }
}

#[cfg(all(test, feature = "gpu-emu"))]
mod tests {
    use super::*;
    use crate::kicks::RotationSystem;

    fn rows(r: &[&str]) -> Columns {
        let mut c = Columns::default();
        for (i, row) in r.iter().rev().enumerate() {
            for (x, ch) in row.chars().enumerate() {
                if ch != '_' {
                    c.0[x] |= 1 << i;
                }
            }
        }
        c
    }

    /// The emulated kernels give the CPU search's answer.
    #[test]
    fn emu_matches_cpu() {
        let fields = [
            rows(&["XXXX__XXXX", "XXX__XXXXX", "XXXX_XXXXX"]),
            rows(&["XX___XXXXX", "X____XXXXX", "XX_XXXXXXX"]),
            rows(&["XXXXX__XXX", "X___XXXXXX", "XX_XXXXXXX", "XXXXXXXX_X"]),
            rows(&["XXXXX_XXXX", "XXXX_XXXXX", "XXXXX_XXXX"]),
            rows(&["X___XXXXXX", "____XXXXXX", "X_XXXXXXXX", "XXXXXXXXX_"]),
        ];
        for (system, drop) in [
            (RotationSystem::srs(), DropType::Softdrop),
            (RotationSystem::tetrio_srs(), DropType::Softdrop180),
        ] {
            let m = Movement::new(system, drop).unwrap();
            for (height, clears_before) in [(4, false), (4, true)] {
                let goal = Goal {
                    lines: 2,
                    mini: false,
                    height,
                    clears_before,
                };
                let mut runner = Runner::new(emu::Emu, &m, &goal).unwrap();
                // With clears the first two fields have ~10^6 states: too slow for a test.
                for f in fields.iter().skip(if clears_before { 2 } else { 0 }) {
                    let cpu = crate::nextbag::orders(&m, f, &goal);
                    let emu = runner.orders(f).unwrap();
                    assert_eq!(
                        cpu, emu,
                        "{f:?} height {height} clears {clears_before} {:?}",
                        drop
                    );
                }
            }
        }
    }
}
