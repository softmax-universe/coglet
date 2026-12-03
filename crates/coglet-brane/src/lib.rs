#![no_std]
//! Bounded, single-tick flattened ClosedJaxpr evaluator. See the crate README.
extern crate alloc;

use alloc::{vec, vec::Vec};
use serde::Deserialize;
mod math;
mod weights;

/// Hard limits apply before tensor allocation/execution, including dead equations.
pub const MAX_PROGRAM_BYTES: usize = 256 * 1024;
pub const MAX_WEIGHT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ELEMENTS: usize = 262_144;
pub const MAX_TOTAL_ELEMENTS: usize = 1_048_576;
pub const MAX_WORK: usize = 4_194_304;
pub const MAX_EQNS: usize = 1024;
pub const MAX_RANK: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Format,
    Limit,
    Shape,
    Reference,
    Input,
    Weights,
}
pub type Result<T> = core::result::Result<T, Error>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Program {
    version: u32,
    input_shape: Vec<usize>,
    carry_shape: Vec<usize>,
    const_shapes: Vec<Vec<usize>>,
    eqns: Vec<Equation>,
    logits: usize,
    next_carry: usize,
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Primitive {
    Add,
    Sub,
    Mul,
    Max,
    Tanh,
    Logistic,
    Exp,
    Select,
    #[serde(alias = "matmul")]
    DotGeneral,
    Concatenate,
    Reshape,
    BroadcastInDim,
    Slice,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Equation {
    primitive: Primitive,
    invars: Vec<usize>,
    shape: Vec<usize>,
    #[serde(default)]
    params: Params,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    #[serde(default)]
    axis: usize,
    #[serde(default)]
    dimensions: Vec<usize>,
    #[serde(default)]
    starts: Vec<usize>,
    #[serde(default)]
    limits: Vec<usize>,
    #[serde(default)]
    strides: Vec<usize>,
    #[serde(default)]
    lhs_contract: Vec<usize>,
    #[serde(default)]
    rhs_contract: Vec<usize>,
}

/// Immutable, validated policy; carries belong to the caller, not the policy.
pub struct BranePolicy {
    program: Program,
    weights: Vec<Vec<f32>>,
    shapes: Vec<Vec<usize>>,
}

fn numel(shape: &[usize]) -> Result<usize> {
    if shape.len() > MAX_RANK {
        return Err(Error::Limit);
    }
    let mut n = 1usize;
    for &d in shape {
        if d == 0 {
            return Err(Error::Shape);
        }
        n = n.checked_mul(d).ok_or(Error::Limit)?;
        if n > MAX_ELEMENTS {
            return Err(Error::Limit);
        }
    }
    Ok(n)
}

impl BranePolicy {
    /// Load format v1 (a normalized, flattened T=1 ClosedJaxpr, not Python's
    /// repr). Refuse unsupported primitives/params, bad SSA, shapes and budgets.
    pub fn load(program_bytes: &[u8], weights_bytes: &[u8]) -> Result<Self> {
        if program_bytes.len() > MAX_PROGRAM_BYTES || weights_bytes.len() > MAX_WEIGHT_BYTES {
            return Err(Error::Limit);
        }
        let program: Program = serde_json::from_slice(program_bytes).map_err(|_| Error::Format)?;
        if program.version != 1 {
            return Err(Error::Format);
        }
        if program.eqns.len() > MAX_EQNS || program.const_shapes.len() > MAX_EQNS {
            return Err(Error::Limit);
        }
        let mut shapes = vec![program.input_shape.clone(), program.carry_shape.clone()];
        shapes.extend(program.const_shapes.iter().cloned());
        let mut total = 0usize;
        for s in &shapes {
            total = total.checked_add(numel(s)?).ok_or(Error::Limit)?;
        }
        let mut work = 0usize;
        for eq in &program.eqns {
            let n = numel(&eq.shape)?;
            total = total.checked_add(n).ok_or(Error::Limit)?;
            work = work
                .checked_add(validate(eq, &shapes)?)
                .ok_or(Error::Limit)?;
            if total > MAX_TOTAL_ELEMENTS || work > MAX_WORK {
                return Err(Error::Limit);
            }
            shapes.push(eq.shape.clone());
        }
        // Also bound programs with no equations.
        if total > MAX_TOTAL_ELEMENTS {
            return Err(Error::Limit);
        }
        if program.logits >= shapes.len() || program.next_carry >= shapes.len() {
            return Err(Error::Reference);
        }
        if shapes[program.next_carry] != program.carry_shape {
            return Err(Error::Shape);
        }
        let weights = weights::load(weights_bytes, &program.const_shapes)?;
        Ok(Self {
            program,
            weights,
            shapes,
        })
    }

    /// Fixed row-major scalar evaluation. No hidden state, clocks, threads or RNG.
    pub fn step(&self, input: &[f32], carry: &[f32]) -> Result<(Vec<f32>, Vec<f32>)> {
        if input.len() != numel(&self.program.input_shape)?
            || carry.len() != numel(&self.program.carry_shape)?
        {
            return Err(Error::Input);
        }
        let mut slots = Vec::with_capacity(self.shapes.len());
        slots.push(input.iter().copied().map(math::canonical).collect());
        slots.push(carry.iter().copied().map(math::canonical).collect());
        slots.extend(self.weights.iter().cloned());
        for eq in &self.program.eqns {
            slots.push(evaluate(eq, &slots, &self.shapes));
        }
        Ok((
            slots[self.program.logits].clone(),
            slots[self.program.next_carry].clone(),
        ))
    }
}

/// Integer-only profile persistence. NaNs are always 0x7fc00000; preserve -0.
pub fn carry_to_bits(carry: &[f32]) -> Vec<u32> {
    carry
        .iter()
        .map(|&x| math::canonical(x).to_bits())
        .collect()
}
pub fn carry_from_bits(bits: &[u32]) -> Vec<f32> {
    bits.iter()
        .map(|&x| math::canonical(f32::from_bits(x)))
        .collect()
}

fn validate(eq: &Equation, shapes: &[Vec<usize>]) -> Result<usize> {
    use Primitive::*;
    let p = &eq.params;
    let args: Vec<&[usize]> = eq
        .invars
        .iter()
        .map(|&i| shapes.get(i).map(Vec::as_slice).ok_or(Error::Reference))
        .collect::<Result<_>>()?;
    let expected = match eq.primitive {
        Add | Sub | Mul | Max | DotGeneral => 2,
        Select => 3,
        Concatenate => eq.invars.len(),
        _ => 1,
    };
    if args.is_empty() || args.len() != expected {
        return Err(Error::Shape);
    }
    // Irrelevant non-default parameters are rejected rather than silently ignored.
    if (!matches!(eq.primitive, Concatenate) && p.axis != 0)
        || (!matches!(eq.primitive, BroadcastInDim) && !p.dimensions.is_empty())
        || (!matches!(eq.primitive, Slice)
            && (!p.starts.is_empty() || !p.limits.is_empty() || !p.strides.is_empty()))
        || (!matches!(eq.primitive, DotGeneral)
            && (!p.lhs_contract.is_empty() || !p.rhs_contract.is_empty()))
    {
        return Err(Error::Format);
    }
    let n = numel(&eq.shape)?;
    match eq.primitive {
        Add | Sub | Mul | Max | Select => {
            // Explicit scalar expansion only. General broadcasting uses broadcast_in_dim.
            if args.iter().any(|s| *s != eq.shape && !s.is_empty()) {
                return Err(Error::Shape);
            }
        }
        Exp | Tanh | Logistic => {
            if args[0] != eq.shape {
                return Err(Error::Shape);
            }
        }
        Reshape => {
            if numel(args[0])? != n {
                return Err(Error::Shape);
            }
        }
        DotGeneral => {
            let a = args[0];
            let b = args[1];
            if a.len() != 2
                || b.len() != 2
                || a[1] != b[0]
                || eq.shape != [a[0], b[1]]
                || p.lhs_contract != [1]
                || p.rhs_contract != [0]
            {
                return Err(Error::Shape);
            }
            return n.checked_mul(a[1]).ok_or(Error::Limit);
        }
        Concatenate => {
            let rank = eq.shape.len();
            if p.axis >= rank || args.iter().any(|s| s.len() != rank) {
                return Err(Error::Shape);
            }
            let mut sum = 0usize;
            for a in &args {
                for (d, &size) in a.iter().enumerate() {
                    if d != p.axis && size != eq.shape[d] {
                        return Err(Error::Shape);
                    }
                }
                sum = sum.checked_add(a[p.axis]).ok_or(Error::Limit)?;
            }
            if sum != eq.shape[p.axis] {
                return Err(Error::Shape);
            }
            // Each output may scan every input before locating its segment.
            // Charge that conservative bound, not merely the output count.
            return n.checked_mul(args.len()).ok_or(Error::Limit);
        }
        BroadcastInDim => {
            let a = args[0];
            if p.dimensions.len() != a.len() || p.dimensions.windows(2).any(|v| v[0] >= v[1]) {
                return Err(Error::Shape);
            }
            for (&d, &size) in p.dimensions.iter().zip(a) {
                if d >= eq.shape.len() || (size != 1 && size != eq.shape[d]) {
                    return Err(Error::Shape);
                }
            }
        }
        Slice => {
            let a = args[0];
            if eq.shape.len() != a.len()
                || p.starts.len() != a.len()
                || p.limits.len() != a.len()
                || p.strides.len() != a.len()
            {
                return Err(Error::Shape);
            }
            for (d, &size) in a.iter().enumerate() {
                let (start, limit, stride) = (p.starts[d], p.limits[d], p.strides[d]);
                if start >= limit
                    || limit > size
                    || stride == 0
                    || (limit - start).div_ceil(stride) != eq.shape[d]
                {
                    return Err(Error::Shape);
                }
            }
        }
    }
    Ok(n)
}

fn coords(mut i: usize, shape: &[usize]) -> [usize; MAX_RANK] {
    let mut c = [0; MAX_RANK];
    for d in (0..shape.len()).rev() {
        c[d] = i % shape[d];
        i /= shape[d];
    }
    c
}
fn index(c: &[usize], shape: &[usize]) -> usize {
    c.iter().zip(shape).fold(0, |i, (&c, &s)| i * s + c)
}
fn evaluate(eq: &Equation, slots: &[Vec<f32>], shapes: &[Vec<usize>]) -> Vec<f32> {
    use Primitive::*;
    let p = &eq.params;
    let a = &slots[eq.invars[0]];
    let a_shape = &shapes[eq.invars[0]];
    let n = numel(&eq.shape).expect("validated shape");
    let at = |arg: usize, i: usize| {
        let v = &slots[eq.invars[arg]];
        v[if v.len() == 1 { 0 } else { i }]
    };
    let mut out = vec![0.0; n];
    for (i, out) in out.iter_mut().enumerate() {
        *out = math::canonical(match eq.primitive {
            Add => math::add(at(0, i), at(1, i)),
            Sub => math::sub(at(0, i), at(1, i)),
            Mul => math::mul(at(0, i), at(1, i)),
            Max => {
                let x = at(0, i);
                let y = at(1, i);
                if x.is_nan() || y.is_nan() {
                    f32::from_bits(math::NAN_BITS)
                } else if x == 0.0 && y == 0.0 {
                    f32::from_bits(x.to_bits() & y.to_bits())
                } else if x > y {
                    x
                } else {
                    y
                }
            }
            Select => {
                if at(0, i) != 0.0 {
                    at(1, i)
                } else {
                    at(2, i)
                }
            }
            Exp => math::exp(a[i]),
            Tanh => math::tanh(a[i]),
            Logistic => math::logistic(a[i]),
            Reshape => a[i],
            DotGeneral => {
                let b = &slots[eq.invars[1]];
                let cols = eq.shape[1];
                let k = a_shape[1];
                let mut sum = 0.0;
                for j in 0..k {
                    sum = math::add(
                        sum,
                        math::mul(a[(i / cols) * k + j], b[j * cols + i % cols]),
                    );
                }
                sum
            }
            BroadcastInDim => {
                let c = coords(i, &eq.shape);
                let mut ac = [0; MAX_RANK];
                for (d, &mapped) in p.dimensions.iter().enumerate() {
                    ac[d] = if a_shape[d] == 1 { 0 } else { c[mapped] };
                }
                a[index(&ac, a_shape)]
            }
            Slice => {
                let mut c = coords(i, &eq.shape);
                for (d, c) in c.iter_mut().enumerate().take(a_shape.len()) {
                    *c = p.starts[d] + *c * p.strides[d];
                }
                a[index(&c, a_shape)]
            }
            Concatenate => {
                let mut c = coords(i, &eq.shape);
                let mut chosen = eq.invars[0];
                for &arg in &eq.invars {
                    chosen = arg;
                    if c[p.axis] < shapes[arg][p.axis] {
                        break;
                    }
                    c[p.axis] -= shapes[arg][p.axis];
                }
                slots[chosen][index(&c, &shapes[chosen])]
            }
        });
    }
    out
}
