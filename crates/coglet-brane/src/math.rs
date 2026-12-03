//! Versioned scalar arithmetic: round each operation to f32, canonicalize NaNs.
//! Never use mul_add, platform libm, target intrinsics, or fast-math.
pub const NAN_BITS: u32 = 0x7fc0_0000;

pub fn canonical(x: f32) -> f32 {
    if x.is_nan() {
        f32::from_bits(NAN_BITS)
    } else {
        x
    }
}
pub fn add(a: f32, b: f32) -> f32 {
    canonical(a + b)
}
pub fn sub(a: f32, b: f32) -> f32 {
    canonical(a - b)
}
pub fn mul(a: f32, b: f32) -> f32 {
    canonical(a * b)
}
pub fn div(a: f32, b: f32) -> f32 {
    canonical(a / b)
}

/// Range reduction followed by a degree-seven Taylor polynomial on
/// [-ln(2)/2, ln(2)/2]. Coefficients and evaluation order are part of format v1.
pub fn exp(x: f32) -> f32 {
    if x.is_nan() {
        return canonical(x);
    }
    if x > 88.722_83 {
        return f32::INFINITY;
    }
    if x < -104.0 {
        return 0.0;
    }
    let z = mul(x, core::f32::consts::LOG2_E);
    let n = add(z, if z >= 0.0 { 0.5 } else { -0.5 }) as i32;
    // Split ln(2) avoids cancellation from the rounded large product.
    let r = sub(
        sub(x, mul(n as f32, 0.693_145_75)),
        mul(n as f32, 1.428_606_8e-6),
    );
    let mut p = 1.0 / 5040.0;
    for c in [
        1.0 / 720.0,
        1.0 / 120.0,
        1.0 / 24.0,
        1.0 / 6.0,
        0.5,
        1.0,
        1.0,
    ] {
        p = add(mul(p, r), c);
    }
    let e = n.clamp(-126, 127);
    let scale = f32::from_bits(((e + 127) as u32) << 23);
    let tail = f32::from_bits(((n - e + 127) as u32) << 23);
    mul(mul(p, scale), tail)
}

pub fn tanh(x: f32) -> f32 {
    if x.is_nan() {
        return canonical(x);
    }
    if x == 0.0 {
        return x;
    }
    let e = exp(mul(-2.0, x.abs()));
    let t = div(sub(1.0, e), add(1.0, e));
    if x < 0.0 { -t } else { t }
}
pub fn logistic(x: f32) -> f32 {
    if x >= 0.0 {
        div(1.0, add(1.0, exp(-x)))
    } else {
        let e = exp(x);
        div(e, add(1.0, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approximation_accuracy_and_special_values() {
        // Independent analytic anchors, not platform transcendental calls.
        for (x, e) in [
            (-2.0, 0.135_335_28),
            (-1.0, 0.367_879_45),
            (0.0, 1.0),
            (1.0, core::f32::consts::E),
            (2.0, 7.389_056),
        ] {
            assert!((exp(x) - e).abs() < 2e-6 * e);
        }
        assert_eq!(tanh(f32::INFINITY), 1.0);
        assert_eq!(tanh(f32::NEG_INFINITY), -1.0);
        assert_eq!(tanh(-0.0).to_bits(), 0x8000_0000);
        assert_eq!(logistic(f32::INFINITY), 1.0);
        assert_eq!(logistic(f32::NEG_INFINITY), 0.0);
        for f in [exp, tanh, logistic] {
            assert_eq!(f(f32::from_bits(0xff80_0001)).to_bits(), NAN_BITS);
        }
        assert_eq!(exp(-100.0).to_bits(), 27);
        assert_eq!(exp(100.0), f32::INFINITY);
        assert_eq!(exp(-200.0), 0.0);
    }
}
