//! Finite-data analysis for DXIL bitcode values (`VICTORY_LEGACY_MUL=data`).
//!
//! Whether a float is finite where the program's inputs, constants and the
//! data it loads are (leaving aside overflow): only reciprocals, roots,
//! logarithms, exponentials and divisions make infinities or NaNs of finite
//! numbers. The lowering keeps floats in registers as their bits (an `i32`
//! bitcast of the float, then selected by guards and merged by PHIs), so the
//! walk follows those bits back through the integer values that carry them.

use std::collections::HashMap;

use super::{Bin, Cast, Module, Op, TypeDef, V};

/// Instructions a query looks at, at most (shared DAGs inside a loop are not
/// remembered while the loop's PHI is assumed finite).
const BUDGET: u32 = 4096;

/// The state of one [`Module::finite_data`] query.
struct Walk {
    memo: HashMap<u32, bool>,
    /// The instructions being looked at (a PHI met again is a loop).
    open: Vec<u32>,
    /// How many times an open PHI was assumed finite.
    assumed: u32,
    budget: u32,
}

impl Module {
    /// Whether `v`, read as a 32-bit float, is finite whenever program
    /// inputs, constants and loaded data are finite.
    pub(crate) fn finite_data(&self, v: V) -> bool {
        let mut w = Walk {
            memo: HashMap::new(),
            open: Vec::new(),
            assumed: 0,
            budget: BUDGET,
        };
        self.finite_in(v, 64, &mut w)
    }

    fn finite_in(&self, v: V, depth: u32, w: &mut Walk) -> bool {
        if let Some(k) = self.float_k(v) {
            return k.is_finite();
        }
        // The bits of a float, held as an integer constant.
        if let Some((32, x)) = self.int_k(v) {
            return f32::from_bits(x as u32).is_finite();
        }
        let V::Inst(i) = v else {
            return false;
        };
        if let Some(&f) = w.memo.get(&i) {
            return f;
        }
        // A loop PHI is finite if all values entering the loop are finite.
        if w.open.contains(&i) {
            w.assumed += 1;
            return true;
        }
        let Some(depth) = depth.checked_sub(1) else {
            return false;
        };
        let Some(budget) = w.budget.checked_sub(1) else {
            return false;
        };
        w.budget = budget;
        let before = w.assumed;
        w.open.push(i);
        let all = |xs: &[V], w: &mut Walk| xs.iter().all(|&x| self.finite_in(x, depth, w));
        let float = self.types[self.insts[i as usize].ty.0 as usize] == TypeDef::Float;
        let f = match &self.insts[i as usize].op {
            // Loaded data (memory, a structure's field of a resource read).
            Op::Extract(..) | Op::Load(_) => true,
            // The same bits, as a float or as an integer.
            Op::Cast(Cast::Bitcast, x) => all(&[*x], w),
            Op::Select(_, a, b) => all(&[*a, *b], w),
            Op::Phi(ins) => {
                let ins: Vec<V> = ins.iter().map(|(x, _)| *x).collect();
                all(&ins, w)
            }
            Op::Call(_, args) => match args.first().and_then(|&op| self.int_k(op)).map(|(_, c)| c) {
                // LoadInput (4), LegacyF16ToF32 (131).
                Some(4 | 131) => true,
                // WaveReadLaneAt (117: value, then an integer lane), WaveReadLaneFirst (118).
                Some(117 | 118) => args.get(1..2).is_some_and(|x| all(x, w)),
                // FAbs (6), Cos (12), Sin (13), Frc (22), Round* (26..=29), FMax (35),
                // FMin (36), FMa (46), FMad (47): of finite floats.
                Some(6 | 12 | 13 | 22 | 26..=29 | 35 | 36 | 46 | 47) if float => all(&args[1..], w),
                // Saturate (7): a number in [0, 1], whatever it is given.
                Some(7) if float => true,
                _ => false,
            },
            Op::Cast(Cast::UiToFp | Cast::SiToFp, _) if float => true,
            Op::Bin(Bin::Add | Bin::Sub | Bin::Mul, a, b) if float => all(&[*a, *b], w),
            // Bits of a float, worked on as an integer: an AND keeps no
            // exponent bit both do not have; an OR or XOR with a constant
            // of no exponent bits (a sign or mantissa) keeps the exponent.
            Op::Bin(Bin::And, a, b) if !float => all(&[*a], w) || all(&[*b], w),
            Op::Bin(Bin::Or | Bin::Xor, a, b) if !float => {
                let keeps = |x: V| self.int_k(x).is_some_and(|(bits, k)| bits == 32 && k & 0x7F80_0000 == 0);
                (keeps(*a) && all(&[*b], w)) || (keeps(*b) && all(&[*a], w))
            }
            _ => false,
        };
        w.open.pop();
        if !f || w.assumed == before {
            w.memo.insert(i, f);
        }
        f
    }
}

#[cfg(test)]
mod tests {
    use super::super::Attr;
    use super::*;

    #[test]
    fn finite_data_recognizes_safe_ops_loops_and_rejects_singularities() {
        let mut m = Module::default();
        let i32t = m.int(32);
        let f32t = m.float();
        let void = m.void();
        let g = m.global("mem", f32t, 0);

        let unary_ty = m.func_ty(f32t, vec![i32t, f32t]);
        m.ptr(unary_ty);
        let unary = m.function("dx.op.unary.f32", unary_ty, Some(Attr::ReadNone), false);
        let fma_ty = m.func_ty(f32t, vec![i32t, f32t, f32t, f32t]);
        m.ptr(fma_ty);
        let fma = m.function("dx.op.tertiary.f32", fma_ty, Some(Attr::ReadNone), false);
        let lane_ty = m.func_ty(f32t, vec![i32t, f32t, i32t]);
        m.ptr(lane_ty);
        let lane_at = m.function("dx.op.waveReadLaneAt.f32", lane_ty, None, false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);

        let b0 = m.new_block();
        let b1 = m.new_block();

        let one = m.f32(1.0f32.to_bits());
        let inf = m.f32(f32::INFINITY.to_bits());
        let nan = m.f32(f32::NAN.to_bits());
        assert!(m.finite_data(one));
        assert!(!m.finite_data(inf));
        assert!(!m.finite_data(nan));

        let loaded = m.load(b0, g);
        let k42 = m.i32(42);
        let kbits = m.i32(0x3f80_0000);
        let kinf = m.i32(0x7f80_0000);
        let from_int = m.cast(b0, Cast::SiToFp, k42, f32t);
        let bitcast_from_i32 = m.cast(b0, Cast::Bitcast, kbits, f32t);
        let bitcast_inf = m.cast(b0, Cast::Bitcast, kinf, f32t);
        let same_ty_inf = m.cast(b0, Cast::Bitcast, inf, f32t);
        assert!(m.finite_data(loaded));
        assert!(m.finite_data(from_int));
        assert!(m.finite_data(bitcast_from_i32));
        assert!(!m.finite_data(bitcast_inf));
        assert!(!m.finite_data(same_ty_inf));

        let sum = m.bin(b0, Bin::Add, loaded, one);
        let prod = m.bin(b0, Bin::Mul, sum, from_int);
        let bad_add = m.bin(b0, Bin::Add, loaded, inf);
        let bad_div = m.bin(b0, Bin::SDiv, one, loaded);
        assert!(m.finite_data(sum));
        assert!(m.finite_data(prod));
        assert!(!m.finite_data(bad_add));
        assert!(!m.finite_data(bad_div));

        let fabs_op = m.i32(6);
        let sat_op = m.i32(7);
        let sqrt_op = m.i32(24);
        let rsq_op = m.i32(25);
        let log_op = m.i32(23);
        let exp_op = m.i32(21);
        let fma_op = m.i32(46);
        let abs_v = m.call(b0, unary, vec![fabs_op, prod]);
        let sat_v = m.call(b0, unary, vec![sat_op, bad_div]);
        let fma_v = m.call(b0, fma, vec![fma_op, abs_v, one, loaded]);
        let sqrt_v = m.call(b0, unary, vec![sqrt_op, loaded]);
        assert!(m.finite_data(abs_v));
        assert!(m.finite_data(sat_v));
        assert!(m.finite_data(fma_v));
        assert!(!m.finite_data(sqrt_v));
        for op in [rsq_op, log_op, exp_op] {
            let x = m.call(b0, unary, vec![op, loaded]);
            assert!(!m.finite_data(x));
        }

        // WaveReadLaneAt: only the value counts, not the integer lane.
        let lane_op = m.i32(117);
        let lane = m.i32(3);
        let read = m.call(b0, lane_at, vec![lane_op, prod, lane]);
        let read_bad = m.call(b0, lane_at, vec![lane_op, sqrt_v, lane]);
        assert!(m.finite_data(read));
        assert!(!m.finite_data(read_bad));

        // Loop PHIs: finite when fed only by finite values; non-finite when fed by sqrt/div.
        let good_phi = m.phi(b1, f32t);
        let good_step = m.bin(b1, Bin::Add, good_phi, one);
        m.set_phi(good_phi, vec![(loaded, b0), (good_step, b1)]);
        assert!(m.finite_data(good_phi));

        let bad_phi = m.phi(b1, f32t);
        let bad_step = m.bin(b1, Bin::Add, bad_phi, sqrt_v);
        m.set_phi(bad_phi, vec![(loaded, b0), (bad_step, b1)]);
        assert!(!m.finite_data(bad_phi));
    }

    /// A float kept as its bits (a guard's select, a join's PHI) is no more
    /// finite than the float the bits are of.
    #[test]
    fn finite_data_follows_float_bits_through_integer_selects_and_phis() {
        let mut m = Module::default();
        let i32t = m.int(32);
        let f32t = m.float();
        let void = m.void();
        let words = m.global("words", i32t, 0);
        let unary_ty = m.func_ty(f32t, vec![i32t, f32t]);
        m.ptr(unary_ty);
        let unary = m.function("dx.op.unary.f32", unary_ty, Some(Attr::ReadNone), false);
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b0 = m.new_block();
        let b1 = m.new_block();

        let one = m.f32(1.0f32.to_bits());
        let word = m.load(b0, words);
        let old = m.load(b0, words);
        let lane = m.cast(b0, Cast::Bitcast, word, f32t);
        let cond = m.cmp(b0, super::super::pred::EQ, word, old);

        // Data, as integers: finite once read as floats.
        assert!(m.finite_data(lane));
        let kept = m.select(b0, cond, word, old);
        let kept_f = m.cast(b0, Cast::Bitcast, kept, f32t);
        assert!(m.finite_data(kept_f));

        // A reciprocal (a division) or a root, written under a guard.
        let rcp = m.bin(b0, Bin::SDiv, one, lane);
        let sqrt_op = m.i32(24);
        let sqrt = m.call(b0, unary, vec![sqrt_op, lane]);
        for singular in [rcp, sqrt] {
            let bits = m.cast(b0, Cast::Bitcast, singular, i32t);
            let guarded = m.select(b0, cond, bits, old);
            let read = m.cast(b0, Cast::Bitcast, guarded, f32t);
            assert!(!m.finite_data(read), "a guarded singularity is not finite data");

            let joined = m.phi(b1, i32t);
            m.set_phi(joined, vec![(old, b0), (bits, b0)]);
            let read = m.cast(b1, Cast::Bitcast, joined, f32t);
            assert!(!m.finite_data(read), "a joined singularity is not finite data");

            // Its sign flipped or cleared as an integer: still not finite.
            let sign = m.i32(0x8000_0000);
            let flipped = m.bin(b0, Bin::Xor, bits, sign);
            let read = m.cast(b0, Cast::Bitcast, flipped, f32t);
            assert!(!m.finite_data(read));
        }

        // The same integer operations on data stay finite; ones that may
        // set the exponent do not.
        let sign = m.i32(0x8000_0000);
        let magnitude = m.i32(0x7FFF_FFFF);
        let exponent = m.i32(0x7F80_0000);
        let flipped = m.bin(b0, Bin::Xor, word, sign);
        let cleared = m.bin(b0, Bin::And, word, magnitude);
        let set = m.bin(b0, Bin::Or, word, exponent);
        let k23 = m.i32(23);
        let shifted = m.bin(b0, Bin::Shl, word, k23);
        for (x, finite) in [(flipped, true), (cleared, true), (set, false), (shifted, false)] {
            let read = m.cast(b0, Cast::Bitcast, x, f32t);
            assert_eq!(m.finite_data(read), finite);
        }
    }
}
