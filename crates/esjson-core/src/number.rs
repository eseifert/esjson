//! Number formatting and parsing.
//!
//! Floats are written exactly like CPython's `float.__repr__` (shortest
//! round-trip digits, `repr` style exponent rules), which is what `json.dumps`
//! emits.

/// Appends the decimal representation of `v`.
#[inline]
pub fn write_i64(out: &mut Vec<u8>, v: i64) {
    if v < 0 {
        out.push(b'-');
    }
    write_u64(out, v.unsigned_abs());
}

const DIGIT_PAIRS: &[u8; 200] = b"\
0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

/// Appends the decimal representation of `v` (two digits per division).
#[inline]
pub fn write_u64(out: &mut Vec<u8>, mut v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    while v >= 100 {
        let r = (v % 100) as usize * 2;
        v /= 100;
        i -= 2;
        buf[i..i + 2].copy_from_slice(&DIGIT_PAIRS[r..r + 2]);
    }
    if v >= 10 {
        let r = v as usize * 2;
        i -= 2;
        buf[i..i + 2].copy_from_slice(&DIGIT_PAIRS[r..r + 2]);
    } else {
        i -= 1;
        buf[i] = b'0' + v as u8;
    }
    out.extend_from_slice(&buf[i..]);
}

/// Appends `v` formatted like Python's `repr(float)`. Non-finite values are
/// written as `NaN`, `Infinity`, `-Infinity` (the tokens `json.dumps` uses
/// with `allow_nan=True`).
///
/// The digits come from Ryu: the shortest string that round-trips and,
/// among those, the one closest to the exact binary value — the same digits
/// as David Gay's `dtoa` mode 0 used by CPython.
pub fn write_f64_repr(out: &mut Vec<u8>, v: f64) {
    if !v.is_finite() {
        out.extend_from_slice(non_finite_token(v));
        return;
    }
    let mut buf = ryu::Buffer::new();
    let s = buf.format_finite(v).as_bytes();
    // Fast path: Ryu's fixed notation equals Python's for decimal point
    // positions -3..=16; it differs only for 0.0000ddd (Python switches to
    // exponent notation one step earlier) and in the exponent format.
    let unsigned = s.strip_prefix(b"-").unwrap_or(s);
    if !unsigned.starts_with(b"0.0000") && !s.contains(&b'e') {
        out.extend_from_slice(s);
        return;
    }
    let (neg, s) = match s.first() {
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    // Ryu prints either "ddd.ddd" or "d.ddde[-]x"; normalise to a digit
    // string and the position of the decimal point (`decpt`).
    let e_at = s.iter().position(|&c| c == b'e').unwrap_or(s.len());
    let (mant, exp_part) = (&s[..e_at], s.get(e_at + 1..).unwrap_or(&[]));
    let mut exp: i32 = 0;
    let (eneg, edigits) = match exp_part.first() {
        Some(b'-') => (true, &exp_part[1..]),
        _ => (false, exp_part),
    };
    for &c in edigits {
        exp = exp.saturating_mul(10).saturating_add(i32::from(c.wrapping_sub(b'0')));
    }
    if eneg {
        exp = -exp;
    }
    let dot = mant.iter().position(|&c| c == b'.').unwrap_or(mant.len());
    let mut digits = [0u8; 32];
    let mut nd = 0usize;
    for &c in mant {
        if c.is_ascii_digit() && nd < digits.len() {
            digits[nd] = c;
            nd += 1;
        }
    }
    let mut decpt = dot as i32 + exp;
    // Strip leading zeros (e.g. "0.0001") and trailing zeros (e.g. "100.0").
    let mut start = 0usize;
    while start + 1 < nd && digits[start] == b'0' {
        start += 1;
        decpt -= 1;
    }
    let mut end = nd;
    while end > start + 1 && digits[end - 1] == b'0' {
        end -= 1;
    }
    let digits = &digits[start..end.max(start + 1)];
    if digits == b"0" {
        decpt = 1;
    }
    if neg {
        out.push(b'-');
    }
    if decpt <= -4 || decpt > 16 {
        out.push(digits[0]);
        if digits.len() > 1 {
            out.push(b'.');
            out.extend_from_slice(&digits[1..]);
        }
        out.push(b'e');
        let e = decpt - 1;
        out.push(if e < 0 { b'-' } else { b'+' });
        let ea = e.unsigned_abs();
        if ea < 10 {
            out.push(b'0');
        }
        write_u64(out, u64::from(ea));
    } else if decpt <= 0 {
        out.extend_from_slice(b"0.");
        for _ in 0..(-decpt) {
            out.push(b'0');
        }
        out.extend_from_slice(digits);
    } else {
        let d = decpt as usize;
        if d >= digits.len() {
            out.extend_from_slice(digits);
            for _ in digits.len()..d {
                out.push(b'0');
            }
            out.extend_from_slice(b".0");
        } else {
            out.extend_from_slice(&digits[..d]);
            out.push(b'.');
            out.extend_from_slice(&digits[d..]);
        }
    }
}

/// The JSON(5)/JavaScript token for a non-finite float.
pub fn non_finite_token(v: f64) -> &'static [u8] {
    if v.is_nan() {
        b"NaN"
    } else if v > 0.0 {
        b"Infinity"
    } else {
        b"-Infinity"
    }
}

/// A float literal as found by the parser: the decimal significand (when
/// it has at most 19 significant digits) and the power of ten, plus the raw
/// text for exact fallbacks and user hooks.
#[derive(Clone, Copy, Debug)]
pub struct FloatLit<'a> {
    /// The literal text, e.g. `-1.25e3`.
    pub raw: &'a [u8],
    /// Significand digits as an integer (valid if `exact`).
    pub mantissa: u64,
    /// Decimal exponent: value = mantissa * 10^exp10.
    pub exp10: i64,
    /// Leading minus sign.
    pub negative: bool,
    /// `mantissa` holds all significant digits (at most 19).
    pub exact: bool,
}

impl FloatLit<'_> {
    /// The correctly rounded `f64` value (ties to even), like Python's
    /// `float()`: Clinger's fast path, then Eisel–Lemire, then the standard
    /// library's arbitrary-precision algorithm for the rare hard cases.
    #[inline]
    pub fn value(&self) -> f64 {
        if self.exact {
            if let Some(v) = fast_f64(self.mantissa, self.exp10) {
                return if self.negative { -v } else { v };
            }
        }
        parse_f64(self.raw)
    }
}

const POW10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20,
    1e21, 1e22,
];

/// Positive value of `w * 10^q`, or None when a slower exact algorithm is
/// needed.
#[inline]
fn fast_f64(w: u64, q: i64) -> Option<f64> {
    // Clinger: both operands exactly representable, one rounding.
    if w <= (1u64 << 53) && (-22..=22).contains(&q) {
        let m = w as f64;
        return Some(if q < 0 { m / POW10[(-q) as usize] } else { m * POW10[q as usize] });
    }
    eisel_lemire(w, q)
}

/// Eisel–Lemire ("Number Parsing at a Gigabyte per Second", Lemire 2021),
/// following the structure of fast_float / Rust core's `dec2flt::lemire`.
/// Returns None when the result cannot be decided with 128-bit precision.
fn eisel_lemire(mut w: u64, q: i64) -> Option<f64> {
    use crate::pow5::{LARGEST_POWER_OF_FIVE, POWER_OF_FIVE_128, SMALLEST_POWER_OF_FIVE};
    const MANTISSA_BITS: i32 = 52;
    const MIN_EXPONENT: i32 = -1023;
    const INFINITE_POWER: i32 = 0x7FF;
    if w == 0 || q < SMALLEST_POWER_OF_FIVE {
        return Some(0.0);
    }
    if q > LARGEST_POWER_OF_FIVE {
        return Some(f64::INFINITY);
    }
    let lz = w.leading_zeros() as i32;
    w <<= lz;
    // 128-bit approximation of w * 5^q.
    let (hi5, lo5) = POWER_OF_FIVE_128[(q - SMALLEST_POWER_OF_FIVE) as usize];
    let precision = MANTISSA_BITS + 3;
    let mask = u64::MAX >> precision;
    let full = (w as u128) * (hi5 as u128);
    let (mut lo, mut hi) = (full as u64, (full >> 64) as u64);
    if hi & mask == mask {
        let second_hi = (((w as u128) * (lo5 as u128)) >> 64) as u64;
        lo = lo.wrapping_add(second_hi);
        if second_hi > lo {
            hi = hi.wrapping_add(1);
        }
    }
    if lo == u64::MAX && !(-27..=55).contains(&q) {
        return None;
    }
    let upperbit = (hi >> 63) as i32;
    let shift = upperbit + 64 - MANTISSA_BITS - 3;
    let mut mantissa = hi >> shift;
    let power = (((q as i32).wrapping_mul(152_170 + 65536)) >> 16) + 63;
    let mut power2 = power + upperbit - lz - MIN_EXPONENT;
    if power2 <= 0 {
        // Subnormal.
        if -power2 + 1 >= 64 {
            return Some(0.0);
        }
        mantissa >>= -power2 + 1;
        mantissa += mantissa & 1;
        mantissa >>= 1;
        power2 = i32::from(mantissa >= (1u64 << MANTISSA_BITS));
        return Some(f64::from_bits(mantissa | ((power2 as u64) << MANTISSA_BITS)));
    }
    // Exactly halfway between two floats: round to even.
    if lo <= 1 && (-4..=23).contains(&q) && mantissa & 3 == 1 && (mantissa << shift) == hi {
        mantissa &= !1u64;
    }
    mantissa += mantissa & 1;
    mantissa >>= 1;
    if mantissa >= (2u64 << MANTISSA_BITS) {
        mantissa = 1u64 << MANTISSA_BITS;
        power2 += 1;
    }
    mantissa &= !(1u64 << MANTISSA_BITS);
    if power2 >= INFINITE_POWER {
        return Some(f64::INFINITY);
    }
    Some(f64::from_bits(mantissa | ((power2 as u64) << MANTISSA_BITS)))
}

/// Parses a float literal that the JSON grammar already accepted. Correctly
/// rounded (Rust's std). Overflow yields +/-infinity, like Python's
/// `float()`.
pub fn parse_f64(raw: &[u8]) -> f64 {
    match core::str::from_utf8(raw) {
        Ok(s) => s.parse::<f64>().unwrap_or(f64::NAN),
        Err(_) => f64::NAN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repr(v: f64) -> String {
        let mut o = Vec::new();
        write_f64_repr(&mut o, v);
        String::from_utf8(o).unwrap()
    }

    #[test]
    fn python_repr_rules() {
        let cases: &[(f64, &str)] = &[
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (1.5, "1.5"),
            (100.0, "100.0"),
            (0.1, "0.1"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1.2345678901234567e16, "1.2345678901234568e+16"),
            (123456789012345678.0, "1.2345678901234568e+17"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (2.5e-5, "2.5e-05"),
            (1e100, "1e+100"),
            (-1.5e-10, "-1.5e-10"),
            (9999999999999998.0, "9999999999999998.0"),
            (0.3, "0.3"),
            (1152921504606846976.0, "1.152921504606847e+18"), // 2**60 (exact; powi is not)
            (670352580196876.2, "670352580196876.2"),
            (161834668665500.12, "161834668665500.12"),
        ];
        for &(v, want) in cases {
            assert_eq!(repr(v), want, "{v:?}");
        }
        assert_eq!(repr(f64::NAN), "NaN");
        assert_eq!(repr(f64::INFINITY), "Infinity");
        assert_eq!(repr(f64::NEG_INFINITY), "-Infinity");
    }

    #[test]
    fn fast_float_matches_std() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let iterations = if cfg!(miri) { 200 } else { 2_000_000u64 };
        for i in 0..iterations {
            let r = next();
            let digits = 1 + (r % 19) as u32;
            let mantissa = next() % 10u64.pow(digits);
            let exp10 = (next() % 700) as i64 - 360;
            let text = format!("{mantissa}e{exp10}");
            let want: f64 = text.parse().unwrap();
            let got = FloatLit { raw: text.as_bytes(), mantissa, exp10, negative: false, exact: true }.value();
            assert_eq!(got.to_bits(), want.to_bits(), "{text} (iteration {i})");
        }
        // Halfway cases and boundaries.
        for text in [
            "9007199254740993",
            "9007199254740993e0",
            "2.2250738585072011e-308",
            "4.9406564584124654e-324",
            "1.7976931348623157e308",
            "1.7976931348623159e308",
            "8.98846567431158e307",
            "2.2250738585072014e-308",
            "5e-324",
            "2.4703282292062327e-324",
            "2.4703282292062328e-324",
            "1e23",
            "8.589973e9",
            "3.0e-44",
        ] {
            let want: f64 = text.parse().unwrap();
            let (m, e) = text.split_once('e').unwrap_or((text, "0"));
            let (ip, fp) = m.split_once('.').unwrap_or((m, ""));
            let digits = format!("{ip}{fp}");
            if digits.trim_start_matches('0').len() > 19 {
                continue;
            }
            let mantissa: u64 = digits.parse().unwrap();
            let exp10 = e.parse::<i64>().unwrap() - fp.len() as i64;
            let got = FloatLit { raw: text.as_bytes(), mantissa, exp10, negative: false, exact: true }.value();
            assert_eq!(got.to_bits(), want.to_bits(), "{text}");
        }
    }

    #[test]
    fn ints() {
        for v in [0i64, 1, -1, 9, 10, 99, 100, i64::MAX, i64::MIN, 1234567890123] {
            let mut o = Vec::new();
            write_i64(&mut o, v);
            assert_eq!(String::from_utf8(o).unwrap(), v.to_string());
        }
    }
}
