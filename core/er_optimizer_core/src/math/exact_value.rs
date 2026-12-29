use std::cmp::Ordering;
use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Sub, SubAssign};

use num_bigint::{BigInt, BigUint};
use num_integer::Integer;
use num_rational::{BigRational, Ratio};
use num_traits::{CheckedAdd, CheckedDiv, CheckedMul, CheckedSub, One, Signed, ToPrimitive, Zero};

type SmallRatio = Ratio<i128>;

/// An exact rational that keeps ordinary values inline and promotes on overflow.
///
/// Small values always have a positive, nonzero denominator and never use
/// `i128::MIN` as a numerator. The latter keeps the fixed-width ratio's edge
/// cases out of projection and normalization helpers. Small values are not kept
/// in lowest terms (same-denominator sums and raw products skip the gcd), so
/// compare, project or reduce them; never hash or inspect `numer`/`denom` as a
/// canonical form.
#[derive(Clone)]
pub(crate) enum ExactRational {
    Small(SmallRatio),
    Big(Box<BigRational>),
}

impl ExactRational {
    #[cfg(test)]
    pub(crate) fn new(numer: BigInt, denom: BigInt) -> Self {
        Self::from_big(BigRational::new(numer, denom))
    }

    #[cfg(test)]
    pub(crate) fn new_raw(numer: BigInt, denom: BigInt) -> Self {
        assert!(!denom.is_zero(), "zero rational denominator");
        if denom.is_positive() {
            if numer.is_zero() {
                return Self::zero();
            }
            if let (Some(numer), Some(denom)) = (numer.to_i128(), denom.to_i128())
                && small_parts_are_safe(numer, denom)
            {
                return Self::Small(Ratio::new_raw(numer, denom));
            }
            return Self::Big(Box::new(BigRational::new_raw(numer, denom)));
        }

        Self::from_big(BigRational::new(numer, denom))
    }

    pub(crate) fn from_integer(value: BigInt) -> Self {
        if let Some(value) = value.to_i128()
            && value != i128::MIN
        {
            return Self::Small(Ratio::from_integer(value));
        }
        Self::Big(Box::new(BigRational::from_integer(value)))
    }

    pub(crate) fn from_scaled_i128(value: i128, exponent: i16) -> Self {
        if value == 0 {
            return Self::zero();
        }

        if value != i128::MIN {
            let trailing_zeros = value.wrapping_abs().trailing_zeros();
            let value = value >> trailing_zeros;
            let exponent = i32::from(exponent) + i32::try_from(trailing_zeros).expect("u32 to i32");

            if exponent >= 0 {
                let shift = u32::try_from(exponent).expect("nonnegative i32 exponent");
                if shift < 127
                    && value.unsigned_abs() <= (i128::MAX as u128 >> shift)
                    && let Some(scale) = 1_i128.checked_shl(shift)
                    && let Some(scaled) = value.checked_mul(scale)
                {
                    return Self::Small(Ratio::from_integer(scaled));
                }

                let numerator = BigInt::from(value) << usize::try_from(shift).expect("i32 shift");
                return Self::from_big(BigRational::from_integer(numerator));
            }

            let shift = usize::try_from(-exponent).expect("negative i32 exponent");
            if shift < 127
                && let Some(denominator) = 1_i128.checked_shl(shift as u32)
            {
                return Self::Small(Ratio::new_raw(value, denominator));
            }

            let denominator = BigInt::one() << shift;
            return Self::from_big(BigRational::new_raw(BigInt::from(value), denominator));
        }

        if exponent >= 0 {
            let shift = exponent as u32;
            let numerator = BigInt::from(value) << usize::try_from(shift).expect("i16 shift");
            return Self::from_big(BigRational::from_integer(numerator));
        }

        let shift = usize::from(exponent.unsigned_abs());
        let denominator = BigInt::one() << shift;
        Self::from_big(BigRational::new_raw(BigInt::from(value), denominator))
    }

    pub(crate) fn small(&self) -> Option<&Ratio<i128>> {
        match self {
            Self::Small(value) => Some(value),
            Self::Big(_) => None,
        }
    }

    pub(crate) fn to_big(&self) -> BigRational {
        match self {
            Self::Small(value) => big_from_small(value),
            Self::Big(value) => value.as_ref().clone(),
        }
    }

    pub(crate) fn floor(&self) -> Self {
        match self {
            Self::Small(value) => {
                let numer = *value.numer();
                let denom = *value.denom();
                let quotient = numer / denom;
                let remainder = numer % denom;
                let quotient = if numer < 0 && remainder != 0 {
                    quotient
                        .checked_sub(1)
                        .expect("small rational floor is representable")
                } else {
                    quotient
                };
                Self::Small(Ratio::from_integer(quotient))
            }
            Self::Big(value) => Self::from_big(value.floor()),
        }
    }

    fn from_big(value: BigRational) -> Self {
        let Some(numer) = value.numer().to_i128() else {
            return Self::Big(Box::new(value));
        };
        let Some(denom) = value.denom().to_i128() else {
            return Self::Big(Box::new(value));
        };
        if small_parts_are_safe(numer, denom) {
            Self::Small(Ratio::new_raw(numer, denom))
        } else {
            Self::Big(Box::new(value))
        }
    }
}

fn small_parts_are_safe(numer: i128, denom: i128) -> bool {
    numer != i128::MIN && denom > 0
}

fn big_from_small(value: &SmallRatio) -> BigRational {
    BigRational::new(BigInt::from(*value.numer()), BigInt::from(*value.denom()))
}

fn small_float_is_safe(value: &SmallRatio) -> bool {
    // num-rational shifts the numerator to denominator_bits + 55 bits,
    // or shifts the denominator when the quotient already needs 55 bits.
    fn bits(value: i128) -> u32 {
        128 - value.wrapping_abs().leading_zeros()
    }

    let numerator_bits = bits(*value.numer());
    let denominator_bits = bits(*value.denom());
    denominator_bits <= 72 || numerator_bits >= denominator_bits + 55
}

fn checked_shl_i128(value: i128, shift: u32) -> Option<i128> {
    if shift == 0 {
        return Some(value);
    }
    if shift >= 127 || value == i128::MIN {
        return None;
    }
    if value.unsigned_abs() <= (i128::MAX as u128) >> shift {
        Some(value << shift)
    } else {
        None
    }
}

fn reduce_powers_of_two(numer: i128, denom: i128) -> (i128, i128) {
    if numer == 0 {
        return (0, 1);
    }
    let tz = numer
        .unsigned_abs()
        .trailing_zeros()
        .min(denom.trailing_zeros());
    (numer >> tz, denom >> tz)
}

fn dyadic_add_sub(ln: i128, ld: i128, rn: i128, rd: i128, subtract: bool) -> Option<ExactRational> {
    let (ln, ld) = reduce_powers_of_two(ln, ld);
    let (rn, rd) = reduce_powers_of_two(rn, rd);
    let ltz = ld.trailing_zeros();
    let rtz = rd.trailing_zeros();
    let (a, b, denom) = if ltz >= rtz {
        let b = checked_shl_i128(rn, ltz - rtz)?;
        (ln, b, ld)
    } else {
        let a = checked_shl_i128(ln, rtz - ltz)?;
        (a, rn, rd)
    };
    let numer = if subtract {
        a.checked_sub(b)?
    } else {
        a.checked_add(b)?
    };
    if numer == 0 {
        return Some(ExactRational::zero());
    }
    let (numer, denom) = reduce_powers_of_two(numer, denom);
    small_parts_are_safe(numer, denom).then(|| ExactRational::Small(Ratio::new_raw(numer, denom)))
}

#[inline]
fn cmp_small_dyadic(ln: i128, ld: i128, rn: i128, rd: i128) -> Ordering {
    if ln == 0 {
        return 0.cmp(&rn);
    }
    if rn == 0 {
        return ln.cmp(&0);
    }
    let left_neg = ln < 0;
    let right_neg = rn < 0;
    if left_neg != right_neg {
        return if left_neg {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    if ld == rd {
        return ln.cmp(&rn);
    }
    let (ln, ld) = reduce_powers_of_two(ln, ld);
    let (rn, rd) = reduce_powers_of_two(rn, rd);
    let ltz = ld.trailing_zeros();
    let rtz = rd.trailing_zeros();
    if ltz >= rtz {
        return match checked_shl_i128(rn, ltz - rtz) {
            Some(b) => ln.cmp(&b),
            None => {
                if left_neg {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            }
        };
    }
    match checked_shl_i128(ln, rtz - ltz) {
        Some(a) => a.cmp(&rn),
        None => {
            if left_neg {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
    }
}

#[inline]
fn cmp_small(left: &SmallRatio, right: &SmallRatio) -> Ordering {
    let (ln, ld) = (*left.numer(), *left.denom());
    let (rn, rd) = (*right.numer(), *right.denom());
    if ln == 0 {
        return 0.cmp(&rn);
    }
    if rn == 0 {
        return ln.cmp(&0);
    }
    let left_neg = ln < 0;
    let right_neg = rn < 0;
    if left_neg != right_neg {
        return if left_neg {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    if ld == rd {
        return ln.cmp(&rn);
    }
    if (ld as u128).is_power_of_two() && (rd as u128).is_power_of_two() {
        return cmp_small_dyadic(ln, ld, rn, rd);
    }
    left.cmp(right)
}

fn add_values(left: &ExactRational, right: &ExactRational) -> ExactRational {
    if left.is_zero() {
        return right.clone();
    }
    if right.is_zero() {
        return left.clone();
    }
    if let (ExactRational::Small(left), ExactRational::Small(right)) = (left, right) {
        let (ln, ld) = (*left.numer(), *left.denom());
        let (rn, rd) = (*right.numer(), *right.denom());
        if ld == rd
            && let Some(numer) = ln.checked_add(rn)
            && small_parts_are_safe(numer, ld)
        {
            let (numer, denom) = reduce_powers_of_two(numer, ld);
            return ExactRational::Small(Ratio::new_raw(numer, denom));
        }
        if (ld as u128).is_power_of_two()
            && (rd as u128).is_power_of_two()
            && let Some(value) = dyadic_add_sub(ln, ld, rn, rd, false)
        {
            return value;
        }
        if let Some(value) = left.checked_add(right)
            && small_parts_are_safe(*value.numer(), *value.denom())
        {
            return ExactRational::Small(value);
        }
    }
    ExactRational::from_big(left.to_big() + right.to_big())
}

fn sub_values(left: &ExactRational, right: &ExactRational) -> ExactRational {
    if right.is_zero() {
        return left.clone();
    }
    if left.is_zero()
        && let ExactRational::Small(right) = right
        && let Some(numer) = right.numer().checked_neg()
        && small_parts_are_safe(numer, *right.denom())
    {
        return ExactRational::Small(Ratio::new_raw(numer, *right.denom()));
    }
    if let (ExactRational::Small(left), ExactRational::Small(right)) = (left, right) {
        let (ln, ld) = (*left.numer(), *left.denom());
        let (rn, rd) = (*right.numer(), *right.denom());
        if ld == rd
            && let Some(numer) = ln.checked_sub(rn)
            && small_parts_are_safe(numer, ld)
        {
            let (numer, denom) = reduce_powers_of_two(numer, ld);
            return ExactRational::Small(Ratio::new_raw(numer, denom));
        }
        if (ld as u128).is_power_of_two()
            && (rd as u128).is_power_of_two()
            && let Some(value) = dyadic_add_sub(ln, ld, rn, rd, true)
        {
            return value;
        }
        if let Some(value) = left.checked_sub(right)
            && small_parts_are_safe(*value.numer(), *value.denom())
        {
            return ExactRational::Small(value);
        }
    }
    ExactRational::from_big(left.to_big() - right.to_big())
}

#[inline]
fn small_mul_fast_path(
    mut ln: i128,
    mut ld: i128,
    mut rn: i128,
    mut rd: i128,
) -> Option<(i128, i128)> {
    if ln == 0 || rn == 0 {
        return Some((0, 1));
    }
    let z1 = ln.unsigned_abs().trailing_zeros().min(ld.trailing_zeros());
    ln >>= z1;
    ld >>= z1;
    let z2 = rn.unsigned_abs().trailing_zeros().min(rd.trailing_zeros());
    rn >>= z2;
    rd >>= z2;
    let z3 = ln.unsigned_abs().trailing_zeros().min(rd.trailing_zeros());
    ln >>= z3;
    rd >>= z3;
    let z4 = rn.unsigned_abs().trailing_zeros().min(ld.trailing_zeros());
    rn >>= z4;
    ld >>= z4;
    let numer = ln.checked_mul(rn)?;
    let denom = ld.checked_mul(rd)?;
    small_parts_are_safe(numer, denom).then_some((numer, denom))
}

fn mul_values(left: &ExactRational, right: &ExactRational) -> ExactRational {
    if left.is_zero() || right.is_zero() {
        return ExactRational::zero();
    }
    if left.is_one() {
        return right.clone();
    }
    if right.is_one() {
        return left.clone();
    }
    if let (ExactRational::Small(left), ExactRational::Small(right)) = (left, right) {
        if let Some((numer, denom)) =
            small_mul_fast_path(*left.numer(), *left.denom(), *right.numer(), *right.denom())
        {
            return ExactRational::Small(Ratio::new_raw(numer, denom));
        }
        if let Some(value) = left.checked_mul(right)
            && small_parts_are_safe(*value.numer(), *value.denom())
        {
            return ExactRational::Small(value);
        }
    }
    ExactRational::from_big(left.to_big() * right.to_big())
}

/// Panics on a zero divisor, like `BigRational`; callers check divisors first.
fn div_values(left: &ExactRational, right: &ExactRational) -> ExactRational {
    if right.is_zero() {
        return ExactRational::from_big(left.to_big() / right.to_big());
    }
    if left.is_zero() {
        return ExactRational::zero();
    }
    if right.is_one() {
        return left.clone();
    }
    if let (ExactRational::Small(left), ExactRational::Small(right)) = (left, right)
        && let Some(value) = left.checked_div(right)
        && small_parts_are_safe(*value.numer(), *value.denom())
    {
        return ExactRational::Small(value);
    }
    ExactRational::from_big(left.to_big() / right.to_big())
}

macro_rules! impl_binary_op {
    ($trait:ident, $method:ident, $helper:ident) => {
        impl $trait for ExactRational {
            type Output = Self;

            fn $method(self, rhs: Self) -> Self::Output {
                $helper(&self, &rhs)
            }
        }

        impl $trait<&ExactRational> for ExactRational {
            type Output = Self;

            fn $method(self, rhs: &ExactRational) -> Self::Output {
                $helper(&self, rhs)
            }
        }

        impl $trait<ExactRational> for &ExactRational {
            type Output = ExactRational;

            fn $method(self, rhs: ExactRational) -> Self::Output {
                $helper(self, &rhs)
            }
        }

        impl $trait<&ExactRational> for &ExactRational {
            type Output = ExactRational;

            fn $method(self, rhs: &ExactRational) -> Self::Output {
                $helper(self, rhs)
            }
        }
    };
}

impl_binary_op!(Add, add, add_values);
impl_binary_op!(Sub, sub, sub_values);
impl_binary_op!(Mul, mul, mul_values);
impl_binary_op!(Div, div, div_values);

macro_rules! impl_assign_op {
    ($trait:ident, $method:ident, $helper:ident) => {
        impl $trait for ExactRational {
            fn $method(&mut self, rhs: Self) {
                *self = $helper(self, &rhs);
            }
        }

        impl $trait<&ExactRational> for ExactRational {
            fn $method(&mut self, rhs: &ExactRational) {
                *self = $helper(self, rhs);
            }
        }
    };
}

impl_assign_op!(AddAssign, add_assign, add_values);
impl_assign_op!(SubAssign, sub_assign, sub_values);
impl_assign_op!(MulAssign, mul_assign, mul_values);
impl_assign_op!(DivAssign, div_assign, div_values);

impl Zero for ExactRational {
    fn zero() -> Self {
        Self::Small(Ratio::zero())
    }

    fn is_zero(&self) -> bool {
        match self {
            Self::Small(value) => value.is_zero(),
            Self::Big(value) => value.is_zero(),
        }
    }
}

impl One for ExactRational {
    fn one() -> Self {
        Self::Small(Ratio::one())
    }

    fn is_one(&self) -> bool {
        match self {
            Self::Small(value) => value.is_one(),
            Self::Big(value) => value.is_one(),
        }
    }
}

impl Default for ExactRational {
    fn default() -> Self {
        Self::zero()
    }
}

impl From<BigRational> for ExactRational {
    fn from(value: BigRational) -> Self {
        Self::from_big(value)
    }
}

impl PartialEq for ExactRational {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for ExactRational {}

impl PartialOrd for ExactRational {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ExactRational {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Small(left), Self::Small(right)) => cmp_small(left, right),
            (Self::Big(left), Self::Big(right)) => left.cmp(right),
            (Self::Small(left), Self::Big(right)) => big_from_small(left).cmp(right.as_ref()),
            (Self::Big(left), Self::Small(right)) => left.as_ref().cmp(&big_from_small(right)),
        }
    }
}

impl ToPrimitive for ExactRational {
    fn to_i64(&self) -> Option<i64> {
        match self {
            Self::Small(value) => value.to_i64(),
            Self::Big(value) => value.to_i64(),
        }
    }

    fn to_i128(&self) -> Option<i128> {
        match self {
            Self::Small(value) => value.to_i128(),
            Self::Big(value) => value.to_i128(),
        }
    }

    fn to_u64(&self) -> Option<u64> {
        match self {
            Self::Small(value) => value.to_u64(),
            Self::Big(value) => value.to_u64(),
        }
    }

    fn to_u128(&self) -> Option<u128> {
        match self {
            Self::Small(value) => value.to_u128(),
            Self::Big(value) => value.to_u128(),
        }
    }

    fn to_f64(&self) -> Option<f64> {
        match self {
            // Scaling a rounded i128 by a power of two is exact within f64's
            // normal range, which contains every Small ratio.
            Self::Small(value) if (*value.denom() as u128).is_power_of_two() => {
                Some(*value.numer() as f64 / *value.denom() as f64)
            }
            Self::Small(value) if small_float_is_safe(value) => value.to_f64(),
            Self::Small(value) => big_from_small(value).to_f64(),
            Self::Big(value) => value.to_f64(),
        }
    }

    /// Rounds once to the nearest f32 (ties to even). The num-traits default goes
    /// through f64 and can round twice for values with more than 53 significant bits.
    fn to_f32(&self) -> Option<f32> {
        match self {
            Self::Small(value) => {
                let (numer, denom) = (*value.numer(), *value.denom());
                if (denom as u128).is_power_of_two() {
                    // i128 -> f32 rounds once; the power-of-two scaling is exact unless subnormal.
                    let result = f64::from(numer as f32) / denom as f64;
                    if result == 0.0 || result.abs() >= f64::from(f32::MIN_POSITIVE) {
                        return Some(result as f32);
                    }
                }
                small_to_f32(numer, denom)
            }
            Self::Big(value) => {
                if value.is_zero() {
                    Some(0.0)
                } else {
                    big_to_f32_parts(
                        value.numer().magnitude(),
                        value.denom().magnitude(),
                        value.is_negative(),
                    )
                }
            }
        }
    }
}

/// Zero-allocation, GCD-free single-rounded IEEE-754 f32 conversion for `ExactRational::Small`.
fn small_to_f32(numer: i128, denom: i128) -> Option<f32> {
    if numer == 0 {
        return Some(0.0);
    }
    let negative = numer < 0;
    let n = numer.unsigned_abs();
    let d = denom.unsigned_abs();
    let n_bits = 128 - n.leading_zeros() as i64;
    let d_bits = 128 - d.leading_zeros() as i64;
    let estimate = n_bits - d_bits;
    let reaches = if estimate >= 0 {
        n >= d << (estimate as u32)
    } else {
        (n << ((-estimate) as u32)) >= d
    };
    let exponent = if reaches { estimate } else { estimate - 1 };
    let shift = (23 - exponent).min(149) + 1;
    let steps = (exponent + shift) as u32;
    let (mut r, denom_cmp) = if exponent >= 0 {
        let d_shifted = d << (exponent as u32);
        (n - d_shifted, d_shifted)
    } else {
        let n_shifted = n << ((-exponent) as u32);
        (n_shifted - d, d)
    };
    let mut quotient = 1_u64;
    for _ in 0..steps {
        quotient <<= 1;
        if r >= denom_cmp - r {
            r -= denom_cmp - r;
            quotient |= 1;
        } else {
            r <<= 1;
        }
    }
    let mut mantissa = quotient >> 1;
    if (quotient & 1) != 0 && (r != 0 || (mantissa & 1) != 0) {
        mantissa += 1;
    }
    let exp = 1_i64 - shift;
    let scale = f64::from_bits(((1023_i64 + exp) as u64) << 52);
    let magnitude = (mantissa as f64 * scale) as f32;
    Some(if negative { -magnitude } else { magnitude })
}

#[cfg(test)]
fn big_to_f32(value: &BigRational) -> Option<f32> {
    if value.is_zero() {
        return Some(0.0);
    }
    big_to_f32_parts(
        value.numer().magnitude(),
        value.denom().magnitude(),
        value.is_negative(),
    )
}

fn big_to_f32_parts(numer: &BigUint, denom: &BigUint, negative: bool) -> Option<f32> {
    // exponent = floor(log2(|value|)), from the operand bit lengths.
    let estimate = numer.bits() as i64 - denom.bits() as i64;
    let reaches = |exponent: i64| {
        if exponent >= 0 {
            *numer >= denom << exponent as usize
        } else {
            numer << (-exponent) as usize >= *denom
        }
    };
    let exponent = if reaches(estimate) {
        estimate
    } else {
        estimate - 1
    };
    // 24 significant bits (fewer below the normal range) plus one guard bit.
    let shift = (23 - exponent).min(149) + 1;
    let (quotient, remainder) = if shift >= 0 {
        (numer << shift as usize).div_rem(denom)
    } else {
        numer.div_rem(&(denom << (-shift) as usize))
    };
    let mut mantissa = &quotient >> 1u8;
    if quotient.bit(0) && (!remainder.is_zero() || mantissa.bit(0)) {
        mantissa += 1u8;
    }
    // The mantissa fits 25 bits, so this product and the f32 conversion are exact.
    let magnitude = (mantissa.to_f64()? * 2f64.powi(1 - shift as i32)) as f32;
    Some(if negative { -magnitude } else { magnitude })
}

impl Sum for ExactRational {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::zero(), |total, value| total + value)
    }
}

impl<'a> Sum<&'a ExactRational> for ExactRational {
    fn sum<I: Iterator<Item = &'a ExactRational>>(iter: I) -> Self {
        iter.fold(Self::zero(), |total, value| total + value)
    }
}

impl fmt::Debug for ExactRational {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.to_big().reduced(), formatter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_arithmetic_and_projection_match_big_rationals() {
        let mut seed = 123456789u128;
        for index in 0..512 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let numerator = (seed >> 1) as i128 * if index % 2 == 0 { 1 } else { -1 };
            let denominator = 1i128 << (index % 127);
            let left = ExactRational::new_raw(numerator.into(), denominator.into());
            let right = ExactRational::new_raw((index + 1).into(), (index % 31 + 1).into());
            let a = left.to_big();
            let b = right.to_big();
            assert_eq!((&left + &right).to_big(), &a + &b);
            assert_eq!((&left - &right).to_big(), &a - &b);
            assert_eq!((&left * &right).to_big(), &a * &b);
            assert_eq!((&left / &right).to_big(), &a / &b);
            for value in [&left, &(&left / &right)] {
                assert_eq!(value.to_f64(), value.to_big().to_f64());
                assert_eq!(value.to_f32(), big_to_f32(&value.to_big()));
            }
        }
    }

    fn big(numer: i128, denom: i128) -> BigRational {
        BigRational::new(BigInt::from(numer), BigInt::from(denom))
    }

    #[test]
    fn small_and_big_projection_agree_at_and_around_a_float_midpoint() {
        let denominator: BigInt = BigInt::one() << 50;
        let midpoint: BigInt = (BigInt::one() << 50) + (BigInt::one() << 26);
        let below = ExactRational::new_raw(&midpoint - BigInt::one(), denominator.clone());
        let tie = ExactRational::new_raw(midpoint.clone(), denominator.clone());
        let above = ExactRational::new_raw(midpoint + BigInt::one(), denominator.clone());

        for value in [below, tie, above] {
            let expected = BigRational::new(
                value.to_big().numer().clone(),
                value.to_big().denom().clone(),
            )
            .to_f32();
            assert_eq!(value.to_f32(), expected);
        }
    }

    #[test]
    fn overflowing_small_arithmetic_promotes_exactly() {
        let maximum = ExactRational::from_integer(BigInt::from(i128::MAX));
        let result = &maximum + ExactRational::one();
        assert!(result.small().is_none());
        assert_eq!(
            result.to_big(),
            BigRational::from_integer(BigInt::from(i128::MAX) + BigInt::one())
        );

        let minimum = ExactRational::from_integer(BigInt::from(i128::MIN));
        assert!(minimum.small().is_none());
        assert_eq!(
            minimum.to_big(),
            BigRational::from_integer(BigInt::from(i128::MIN))
        );
    }

    #[test]
    fn overflowing_scaled_values_promote_exactly() {
        let cases = [
            (2_i128, 126_i16, BigInt::one() << 127),
            (i128::MAX, 1_i16, BigInt::from(i128::MAX) << 1),
            (i128::MIN, 0_i16, BigInt::from(i128::MIN)),
        ];

        for (value, exponent, expected) in cases {
            let actual = ExactRational::from_scaled_i128(value, exponent);
            assert!(actual.small().is_none());
            assert_eq!(actual.to_big(), BigRational::from_integer(expected));
        }
    }

    #[test]
    fn floor_avoids_fixed_width_negative_intermediate_overflow() {
        let value = ExactRational::new_raw(BigInt::from(i128::MIN + 1), BigInt::from(i128::MAX));
        assert_eq!(value.floor().to_big(), big(-1, 1));
    }

    #[test]
    fn large_small_operands_use_big_projection_without_changing_value() {
        let value = ExactRational::new_raw(BigInt::from(i128::MAX - 1), BigInt::from(i128::MAX));
        let expected =
            BigRational::new(BigInt::from(i128::MAX - 1), BigInt::from(i128::MAX)).to_f32();
        assert_eq!(value.to_f32(), expected);
    }

    #[test]
    fn mixed_small_and_big_comparisons_preserve_order() {
        let maximum = BigInt::from(i128::MAX);
        let below_one = ExactRational::new_raw(maximum.clone(), &maximum + BigInt::one());
        let above_one = ExactRational::new_raw(&maximum + BigInt::one(), maximum);
        let one = ExactRational::one();
        let forced_big_one_value = BigInt::from(i128::MAX) + BigInt::one();
        let forced_big_one =
            ExactRational::new_raw(forced_big_one_value.clone(), forced_big_one_value);

        assert!(below_one < one);
        assert!(one < above_one);
        assert_eq!(forced_big_one, one);
    }

    #[test]
    fn f32_projection_rounds_once_near_a_midpoint() {
        // 1 + 2^-24 lies halfway between 1 and the next f32; a 2^-80 nudge decides the
        // direction but is lost in f64, where ties-to-even would then give 1.
        let scale: BigInt = BigInt::one() << 80;
        let midpoint: BigInt = &scale + (BigInt::one() << 56);
        let next_up = 1.0 + f32::EPSILON;
        for (numer, denom, expected) in [
            (&midpoint + 1u8, scale.clone(), next_up),
            (&midpoint - 1u8, scale.clone(), 1.0),
            (midpoint.clone(), scale.clone(), 1.0),
            (&midpoint * 3u8 + 1u8, &scale * 3u8, next_up),
            (-(&midpoint * 3u8 + 1u8), &scale * 3u8, -next_up),
        ] {
            let value = ExactRational::new(numer, denom);
            assert_eq!(value.to_f32(), Some(expected), "{value:?}");
        }
        let tiny = ExactRational::new(BigInt::from(3), BigInt::one() << 150);
        assert_eq!(tiny.to_f32(), Some(f32::from_bits(2)));
        let huge = ExactRational::from_integer(BigInt::one() << 200);
        assert_eq!(huge.to_f32(), Some(f32::INFINITY));
    }

    #[test]
    fn dyadic_fast_paths_handle_shifts_reduction_and_comparisons() {
        // Shift >= 127 promotes without wrapping mod 128 or flipping sign.
        let one_tiny = ExactRational::new_raw(BigInt::from(1), BigInt::from(1_i128 << 126));
        let large_int = ExactRational::new_raw(BigInt::from(3), BigInt::from(1));
        assert_eq!(
            (&one_tiny + &large_int).to_big(),
            one_tiny.to_big() + large_int.to_big()
        );
        assert_eq!(
            (&one_tiny - &large_int).to_big(),
            one_tiny.to_big() - large_int.to_big()
        );
        assert_eq!(one_tiny.cmp(&large_int), Ordering::Less);
        assert_eq!((-BigInt::from(1)).cmp(&BigInt::from(0)), Ordering::Less);
        let neg_tiny = ExactRational::new_raw(BigInt::from(-1), BigInt::from(1_i128 << 126));
        let neg_large = ExactRational::new_raw(BigInt::from(-3), BigInt::from(1));
        assert_eq!(neg_tiny.cmp(&neg_large), Ordering::Greater);
        assert_eq!(neg_large.cmp(&neg_tiny), Ordering::Less);

        // Repeated dyadic sums reduce trailing zeros and stay Small.
        let mut acc = ExactRational::new_raw(BigInt::from(1), BigInt::from(1_i128 << 120));
        let step = ExactRational::new_raw(BigInt::from(1), BigInt::from(1_i128 << 120));
        for _ in 0..8 {
            acc = &acc + &step;
            assert!(acc.small().is_some());
        }
        assert_eq!(acc.to_big(), big(9, 1_i128 << 120));

        // Cross-cancellation of powers of 2 avoids i128 overflow in mul_values.
        let a = ExactRational::new_raw(BigInt::from(1_i128 << 100), BigInt::from(3));
        let b = ExactRational::new_raw(BigInt::from(5), BigInt::from(1_i128 << 100));
        let product = &a * &b;
        assert!(product.small().is_some());
        assert_eq!(product.to_big(), big(5, 3));

        // Guard checked_shl_i128 at boundaries.
        assert_eq!(checked_shl_i128(1, 127), None);
        assert_eq!(checked_shl_i128(1, 126), Some(1_i128 << 126));
        assert_eq!(checked_shl_i128(i128::MIN, 1), None);
        assert_eq!(checked_shl_i128(i128::MIN + 1, 0), Some(i128::MIN + 1));
        assert_eq!(checked_shl_i128(-1, 126), Some(-(1_i128 << 126)));
        assert_eq!(checked_shl_i128(-2, 126), None);
    }

    #[test]
    fn small_to_f32_matches_big_to_f32_across_extremes() {
        let cases = [
            (0_i128, 1_i128),
            (1, i128::MAX),
            (-1, i128::MAX),
            (1, (1_i128 << 126) + 1),
            (1, 1_i128 << 126),
            (-1, 1_i128 << 126),
            (3, 1_i128 << 126),
            (i128::MAX, 1),
            (i128::MIN + 1, 1),
            (i128::MAX, i128::MAX),
            (i128::MAX - 1, i128::MAX),
            (i128::MIN + 1, i128::MAX),
            (i128::MAX, 3),
            (i128::MIN + 1, 3),
            // Exact halfway ties-to-even near 1.0 with non-power-of-two denominators.
            ((1_i128 << 24) + 1, 1_i128 << 24),
            (((1_i128 << 24) + 1) * 3, (1_i128 << 24) * 3),
            (((1_i128 << 24) + 3) * 3, (1_i128 << 24) * 3),
            (-(((1_i128 << 24) + 1) * 3), (1_i128 << 24) * 3),
            // Subnormal boundaries.
            (1, 1_i128 << 125),
            (1025, 3),
            (
                123_456_789_012_345_678_901_234_567_890_i128,
                98_765_432_109_876_543_210_987_654_321_i128,
            ),
        ];
        for (numer, denom) in cases {
            let value = ExactRational::new_raw(BigInt::from(numer), BigInt::from(denom));
            let expected = big_to_f32(&value.to_big());
            assert_eq!(value.to_f32(), expected, "numer={numer} denom={denom}");
            assert_eq!(
                small_to_f32(numer, denom),
                expected,
                "small numer={numer} denom={denom}"
            );
        }
        // Pseudo-random 120-127 bit pairs with non-dyadic denominators.
        let mut seed = 0xDEAD_BEEF_CAFE_BABE_1234_5678_9ABC_DEF0_u128;
        for i in 0..512 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let n_raw = (seed >> 1) as i128;
            let n = if i % 2 == 0 { n_raw } else { -n_raw };
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let d = ((seed >> (1 + (i % 100))) | 1) as i128;
            if n == i128::MIN || d <= 0 {
                continue;
            }
            let value = ExactRational::new_raw(BigInt::from(n), BigInt::from(d));
            let expected = big_to_f32(&value.to_big());
            assert_eq!(value.to_f32(), expected, "i={i} n={n} d={d}");
            assert_eq!(small_to_f32(n, d), expected, "small i={i} n={n} d={d}");
        }
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    fn shl_u128_to_u256(val: u128, shift: u32) -> (u128, u128) {
        if shift == 0 {
            (0, val)
        } else {
            (val >> (128 - shift), val << shift)
        }
    }

    fn cmp_exact_dyadic(ln: i128, lshift: u32, rn: i128, rshift: u32) -> Ordering {
        if ln == 0 {
            return 0.cmp(&rn);
        }
        if rn == 0 {
            return ln.cmp(&0);
        }
        let left_neg = ln < 0;
        let right_neg = rn < 0;
        if left_neg != right_neg {
            return if left_neg {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let lhs = shl_u128_to_u256(ln.unsigned_abs(), rshift);
        let rhs = shl_u128_to_u256(rn.unsigned_abs(), lshift);
        let ord = lhs.cmp(&rhs);
        if left_neg { ord.reverse() } else { ord }
    }

    #[kani::proof]
    fn proof_small_parts_are_safe() {
        let numer: i128 = kani::any();
        let denom: i128 = kani::any();
        let safe = small_parts_are_safe(numer, denom);
        assert_eq!(safe, numer != i128::MIN && denom > 0);
        if safe {
            assert!(numer.checked_neg().is_some());
            assert!(numer.checked_abs().is_some());
            assert!(denom.checked_neg().is_some());
            assert!((denom as u128) >= 1);
            assert!(numer.unsigned_abs() <= i128::MAX as u128);
        }
    }

    #[kani::proof]
    fn proof_checked_shl_i128() {
        let value: i128 = kani::any();
        let shift: u32 = kani::any();
        let result = checked_shl_i128(value, shift);
        if shift == 0 {
            assert_eq!(result, Some(value));
        } else if shift >= 127 || value == i128::MIN {
            assert_eq!(result, None);
        } else if let Some(shifted) = result {
            assert_eq!(shifted >> shift, value);
            assert_ne!(shifted, i128::MIN);
        } else {
            assert!(value.unsigned_abs() > (i128::MAX as u128) >> shift);
        }
    }

    #[kani::proof]
    fn proof_reduce_powers_of_two() {
        let numer: i128 = kani::any();
        let denom: i128 = kani::any();
        kani::assume(small_parts_are_safe(numer, denom));
        let (rn, rd) = reduce_powers_of_two(numer, denom);
        assert!(small_parts_are_safe(rn, rd));
        if numer == 0 {
            assert_eq!((rn, rd), (0, 1));
        } else {
            assert_ne!(rn, 0);
            assert_eq!(rn < 0, numer < 0);
            assert!((rn & 1) != 0 || (rd & 1) != 0);
            let tz = denom.trailing_zeros() - rd.trailing_zeros();
            assert_eq!(rn << tz, numer);
            assert_eq!(rd << tz, denom);
        }
    }

    #[kani::proof]
    fn proof_dyadic_add_sub() {
        let extreme: bool = kani::any();
        let subtract: bool = kani::any();
        let (ln, lshift, rn, rshift) = if extreme {
            const SHIFTS: [u32; 4] = [0, 63, 125, 126];
            let ls_idx: u8 = kani::any();
            let rs_idx: u8 = kani::any();
            kani::assume(ls_idx < 4 && rs_idx < 4);
            let scale_l: bool = kani::any();
            let scale_r: bool = kani::any();
            let ln_raw: i8 = kani::any();
            let rn_raw: i8 = kani::any();
            kani::assume(ln_raw != i8::MIN && rn_raw != i8::MIN);
            let ln = if scale_l {
                i128::from(ln_raw) << 119
            } else {
                i128::from(ln_raw)
            };
            let rn = if scale_r {
                i128::from(rn_raw) << 119
            } else {
                i128::from(rn_raw)
            };
            (
                ln,
                SHIFTS[usize::from(ls_idx)],
                rn,
                SHIFTS[usize::from(rs_idx)],
            )
        } else {
            let ln_raw: i32 = kani::any();
            let rn_raw: i32 = kani::any();
            let lshift: u32 = kani::any();
            let rshift: u32 = kani::any();
            kani::assume(lshift < 16 && rshift < 16);
            (i128::from(ln_raw), lshift, i128::from(rn_raw), rshift)
        };
        let ld = 1_i128 << lshift;
        let rd = 1_i128 << rshift;
        kani::assume(small_parts_are_safe(ln, ld) && small_parts_are_safe(rn, rd));

        match dyadic_add_sub(ln, ld, rn, rd, subtract) {
            None => {}
            Some(ExactRational::Small(res)) => {
                assert!(small_parts_are_safe(*res.numer(), *res.denom()));
                assert!((*res.denom() as u128).is_power_of_two());
                let (ln_r, ld_r) = reduce_powers_of_two(ln, ld);
                let (rn_r, rd_r) = reduce_powers_of_two(rn, rd);
                let ltz = ld_r.trailing_zeros();
                let rtz = rd_r.trailing_zeros();
                let max_tz = ltz.max(rtz);
                let res_tz = res.denom().trailing_zeros();
                assert!(res_tz <= max_tz);
                let a = checked_shl_i128(ln_r, max_tz - ltz).expect("dyadic_add_sub succeeded");
                let b = checked_shl_i128(rn_r, max_tz - rtz).expect("dyadic_add_sub succeeded");
                let expected = if subtract {
                    a.checked_sub(b).expect("dyadic_add_sub succeeded")
                } else {
                    a.checked_add(b).expect("dyadic_add_sub succeeded")
                };
                assert_eq!(*res.numer() << (max_tz - res_tz), expected);
            }
            Some(ExactRational::Big(_)) => unreachable!("dyadic_add_sub never returns Big"),
        }

        // Explicit i128::MIN / overflow rejection boundary checks.
        assert!(dyadic_add_sub(1_i128 << 126, 1, 1_i128 << 126, 1, false).is_none());
        assert!(dyadic_add_sub(-(1_i128 << 126), 1, -(1_i128 << 126), 1, false).is_none());
    }

    #[kani::proof]
    fn proof_cmp_small_dyadic() {
        let extreme: bool = kani::any();
        let (ln, lshift, rn, rshift) = if extreme {
            const SHIFTS: [u32; 4] = [0, 63, 125, 126];
            let ls_idx: u8 = kani::any();
            let rs_idx: u8 = kani::any();
            kani::assume(ls_idx < 4 && rs_idx < 4);
            let scale_l: bool = kani::any();
            let scale_r: bool = kani::any();
            let ln_raw: i8 = kani::any();
            let rn_raw: i8 = kani::any();
            kani::assume(ln_raw != i8::MIN && rn_raw != i8::MIN);
            let ln = if scale_l {
                i128::from(ln_raw) << 119
            } else {
                i128::from(ln_raw)
            };
            let rn = if scale_r {
                i128::from(rn_raw) << 119
            } else {
                i128::from(rn_raw)
            };
            (
                ln,
                SHIFTS[usize::from(ls_idx)],
                rn,
                SHIFTS[usize::from(rs_idx)],
            )
        } else {
            let ln_raw: i32 = kani::any();
            let rn_raw: i32 = kani::any();
            let lshift: u32 = kani::any();
            let rshift: u32 = kani::any();
            kani::assume(lshift < 16 && rshift < 16);
            (i128::from(ln_raw), lshift, i128::from(rn_raw), rshift)
        };
        let ld = 1_i128 << lshift;
        let rd = 1_i128 << rshift;
        kani::assume(small_parts_are_safe(ln, ld) && small_parts_are_safe(rn, rd));

        let lr = cmp_small_dyadic(ln, ld, rn, rd);
        assert_eq!(cmp_small_dyadic(ln, ld, ln, ld), Ordering::Equal);
        assert_eq!(lr, cmp_exact_dyadic(ln, lshift, rn, rshift));

        if ln < 0 && rn >= 0 {
            assert_eq!(lr, Ordering::Less);
        }
        if ln > 0 && rn <= 0 {
            assert_eq!(lr, Ordering::Greater);
        }
        if ln == 0 && rn == 0 {
            assert_eq!(lr, Ordering::Equal);
        }
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn proof_cmp_small_general_bounded() {
        // Max Ratio::cmp recursion depth over [-7..=7] / [1..=7] is 4 (e.g. -3/7 vs -2/5).
        let an_raw: i8 = kani::any();
        let ad_raw: u8 = kani::any();
        let bn_raw: i8 = kani::any();
        let bd_raw: u8 = kani::any();
        kani::assume((-7..=7).contains(&an_raw) && (1..=7).contains(&ad_raw));
        kani::assume((-7..=7).contains(&bn_raw) && (1..=7).contains(&bd_raw));

        let a = Ratio::new_raw(i128::from(an_raw), i128::from(ad_raw));
        let b = Ratio::new_raw(i128::from(bn_raw), i128::from(bd_raw));

        assert_eq!(cmp_small(&a, &a), Ordering::Equal);
        let ab = cmp_small(&a, &b);
        assert_eq!(
            ab,
            (i16::from(an_raw) * i16::from(bd_raw)).cmp(&(i16::from(bn_raw) * i16::from(ad_raw)))
        );
    }

    #[kani::proof]
    fn proof_small_mul_fast_path() {
        let ln_raw: i8 = kani::any();
        let ld_raw: u8 = kani::any();
        let rn_raw: i8 = kani::any();
        let rd_raw: u8 = kani::any();
        kani::assume((-15..=15).contains(&ln_raw) && (1..=15).contains(&ld_raw));
        kani::assume((-15..=15).contains(&rn_raw) && (1..=15).contains(&rd_raw));

        let ln = i128::from(ln_raw);
        let ld = i128::from(ld_raw);
        let rn = i128::from(rn_raw);
        let rd = i128::from(rd_raw);

        let (n, d) = small_mul_fast_path(ln, ld, rn, rd).expect("bounded products fit in i128");
        assert!(small_parts_are_safe(n, d));
        if ln_raw == 0 || rn_raw == 0 {
            assert_eq!((n, d), (0, 1));
        } else {
            let expected_n = i128::from(i16::from(ln_raw) * i16::from(rn_raw));
            let expected_d = i128::from(u16::from(ld_raw) * u16::from(rd_raw));
            let cancelled = ld.trailing_zeros() + rd.trailing_zeros() - d.trailing_zeros();
            assert_eq!(d << cancelled, expected_d);
            assert_eq!(n << cancelled, expected_n);
        }

        // Verify full 128-bit power-of-two cross-cancellation avoids intermediate overflow.
        const SHIFTS: [u32; 4] = [0, 1, 60, 120];
        let s_idx: u8 = kani::any();
        let a_raw: i8 = kani::any();
        let b_raw: i8 = kani::any();
        kani::assume(s_idx < 4);
        kani::assume((-7..=7).contains(&a_raw) && a_raw != 0);
        kani::assume((-7..=7).contains(&b_raw) && b_raw != 0);
        let shift = SHIFTS[usize::from(s_idx)];
        let (cn, cd) = small_mul_fast_path(
            i128::from(a_raw) << shift,
            3,
            i128::from(b_raw),
            1_i128 << shift,
        )
        .expect("cross-cancelled power-of-two product fits in i128");
        assert!(small_parts_are_safe(cn, cd));
        assert_eq!(cd, 3);
        assert_eq!(cn, i128::from(i16::from(a_raw) * i16::from(b_raw)));

        // Concrete overflow check returns None cleanly.
        assert_eq!(small_mul_fast_path(i128::MAX, 1, 3, 1), None);
    }

    #[kani::proof]
    #[kani::unwind(26)]
    fn proof_small_to_f32_safety() {
        let test_subnormal: bool = kani::any();
        let (numer, denom) = if test_subnormal {
            let neg: bool = kani::any();
            let shift: u32 = kani::any();
            kani::assume((120..=126).contains(&shift));
            (if neg { -1_i128 } else { 1_i128 }, 1_i128 << shift)
        } else {
            let numer_raw: i16 = kani::any();
            let denom_raw: u16 = kani::any();
            kani::assume(numer_raw != i16::MIN && denom_raw >= 1);
            (i128::from(numer_raw), i128::from(denom_raw))
        };

        let value = small_to_f32(numer, denom).expect("small_to_f32 always returns Some");
        assert!(value.is_finite());
        if numer == 0 {
            assert_eq!(value, 0.0);
            assert!(value.is_sign_positive());
        } else if numer > 0 {
            assert!(value > 0.0);
        } else {
            assert!(value < 0.0);
        }
    }
}
