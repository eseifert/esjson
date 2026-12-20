//! Number formatting and parsing.
//!
//! Floats are written exactly like CPython's `float.__repr__` (shortest
//! round-trip digits, `repr` style exponent rules), which is what `json.dumps`
//! emits.

use crate::Buf;
use crate::pow10::{POW10_128, POW10_MAX, POW10_MIN};

const _: () = assert!(POW10_128.len() as i32 == POW10_MAX - POW10_MIN + 1);

/// The most bytes [`write_i64`], [`write_u64`] and [`write_f64_repr`]
/// append, including the fixed-size windows they write before truncating
/// (`write_f64_repr`: a sign and a 40-byte window).
pub const MAX_NUMBER_LEN: usize = 41;

/// Appends the decimal representation of `v`.
#[inline]
pub fn write_i64<B: Buf + ?Sized>(out: &mut B, v: i64) {
    if v < 0 {
        out.push(b'-');
    }
    write_u64(out, v.unsigned_abs());
}

/// A window for the `format_*` functions: they write a number at its start
/// (possibly with fixed-size writes reaching further) and return its
/// length. For callers that keep their own output position.
pub type NumberWindow = [u8; MAX_NUMBER_LEN];

/// [`write_i64`] into a window.
#[inline(always)]
pub fn format_i64(w: &mut NumberWindow, v: i64) -> usize {
    w[0] = b'-';
    let sign = usize::from(v < 0);
    let Some(d) = w[sign..].first_chunk_mut::<40>() else { unreachable!() };
    sign + put_u64(d, v.unsigned_abs())
}

/// [`write_f64_repr`] into a window.
#[inline]
pub fn format_f64_repr(w: &mut NumberWindow, v: f64) -> usize {
    if !v.is_finite() {
        let t = non_finite_token(v);
        w[..t.len()].copy_from_slice(t);
        return t.len();
    }
    let bits = v.to_bits();
    w[0] = b'-';
    let sign = (bits >> 63) as usize;
    let Some(o) = w[sign..].first_chunk_mut::<40>() else { unreachable!() };
    let bits = bits & !(1 << 63);
    if bits == 0 {
        o[..3].copy_from_slice(b"0.0");
        return sign + 3;
    }
    sign + layout_f64(o, bits)
}

/// [`write_u64`] into `w`; returns the length (at most 20; the writes end
/// at byte 20).
#[inline(always)]
fn put_u64(w: &mut [u8; 40], v: u64) -> usize {
    if v < 100 {
        let p = 2 * v as usize;
        let one = usize::from(v < 10);
        w[0] = DIGIT_PAIRS[p + one];
        w[1] = DIGIT_PAIRS[p + 1];
        return 2 - one;
    }
    if v < 10_000 {
        let (hi, lo) = (2 * (v / 100) as usize, 2 * (v % 100) as usize);
        let digits = u32::from_le_bytes([DIGIT_PAIRS[hi], DIGIT_PAIRS[hi + 1], DIGIT_PAIRS[lo], DIGIT_PAIRS[lo + 1]]);
        let three = u32::from(v < 1_000);
        w[..4].copy_from_slice(&(digits >> (8 * three)).to_le_bytes());
        return 4 - three as usize;
    }
    put_u64_long(w, v)
}

/// [`put_u64`] for `v >= 10_000`.
#[inline(never)]
fn put_u64_long(w: &mut [u8; 40], v: u64) -> usize {
    let up_to_eight = |w: &mut [u8], v: u32| {
        let digits = eight_digits(v);
        let zeros = (digits.trailing_zeros() / 8).min(7);
        let ascii = (digits | 0x3030_3030_3030_3030) >> (8 * zeros);
        w[..8].copy_from_slice(&ascii.to_le_bytes());
        8 - zeros as usize
    };
    if v < 100_000_000 {
        return up_to_eight(w, v as u32);
    }
    let (hi, lo) = (v / 100_000_000, (v % 100_000_000) as u32);
    let p = if hi < 10 {
        w[0] = b'0' + hi as u8;
        1
    } else if hi < 100_000_000 {
        up_to_eight(w, hi as u32)
    } else {
        let p = up_to_eight(w, (hi / 100_000_000) as u32);
        w[p..p + 8].copy_from_slice(&eight_digits_ascii((hi % 100_000_000) as u32));
        p + 8
    };
    w[p..p + 8].copy_from_slice(&eight_digits_ascii(lo));
    p + 8
}

const DIGIT_PAIRS: &[u8; 200] = b"\
0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

/// Appends the decimal representation of `v`: up to four digits from the
/// table of digit pairs, longer numbers up to eight digits at a time (SWAR),
/// through fixed-size writes.
#[inline]
pub fn write_u64<B: Buf + ?Sized>(out: &mut B, v: u64) {
    // Short numbers (counts, small IDs, flags) are common, and the eight-
    // digit conversion is a chain of dependent multiplications: they take
    // one or two table lookups and a fixed-size write instead. The length
    // is not a branch (it varies from value to value).
    let base = out.len();
    if v < 100 {
        let p = 2 * v as usize;
        let pair = u16::from_le_bytes([DIGIT_PAIRS[p], DIGIT_PAIRS[p + 1]]);
        // "0d" for one digit: drop the '0' (the first byte).
        let one = u32::from(v < 10);
        out.extend_from_slice(&(pair >> (8 * one)).to_le_bytes());
        out.truncate(base + 2 - one as usize);
        return;
    }
    if v < 10_000 {
        let (hi, lo) = (2 * (v / 100) as usize, 2 * (v % 100) as usize);
        let digits = u32::from_le_bytes([DIGIT_PAIRS[hi], DIGIT_PAIRS[hi + 1], DIGIT_PAIRS[lo], DIGIT_PAIRS[lo + 1]]);
        let three = u32::from(v < 1_000);
        out.extend_from_slice(&(digits >> (8 * three)).to_le_bytes());
        out.truncate(base + 4 - three as usize);
        return;
    }
    write_u64_long(out, v);
}

/// [`write_u64`] for `v >= 10_000`.
#[inline(never)]
fn write_u64_long<B: Buf + ?Sized>(out: &mut B, v: u64) {
    if v < 100_000_000 {
        write_up_to_eight(out, v as u32);
        return;
    }
    let (hi, lo) = (v / 100_000_000, (v % 100_000_000) as u32);
    if hi < 10 {
        // Nine digits (e.g. many IDs): a single leading digit.
        out.push(b'0' + hi as u8);
    } else if hi < 100_000_000 {
        write_up_to_eight(out, hi as u32);
    } else {
        // hi < 2^64 / 10^8 < 10^12: at most four leading digits.
        write_up_to_eight(out, (hi / 100_000_000) as u32);
        out.extend_from_slice(&eight_digits_ascii((hi % 100_000_000) as u32));
    }
    out.extend_from_slice(&eight_digits_ascii(lo));
}

/// Appends `v < 10^8` without leading zeros ("0" for 0): one 8-byte write
/// of the digits moved to the front, then a truncation.
#[inline(always)]
fn write_up_to_eight<B: Buf + ?Sized>(out: &mut B, v: u32) {
    let digits = eight_digits(v);
    // Leading zero digits are the low zero bytes (memory order); keep at
    // least one digit.
    let zeros = (digits.trailing_zeros() / 8).min(7);
    // Digit values are below 0x10, so `| 0x30` adds the ASCII offset.
    let ascii = (digits | 0x3030_3030_3030_3030) >> (8 * zeros);
    let end = out.len() + 8 - zeros as usize;
    out.extend_from_slice(&ascii.to_le_bytes());
    out.truncate(end);
}

/// Appends `v` formatted like Python's `repr(float)`. Non-finite values are
/// written as `NaN`, `Infinity`, `-Infinity` (the tokens `json.dumps` uses
/// with `allow_nan=True`).
///
/// The digits are the shortest that round-trip and, among those, the ones
/// closest to the exact binary value (ties: even last digit) — the same
/// digits as David Gay's `dtoa` mode 0 used by CPython; see
/// [`shortest_decimal`]. They are written in `repr`'s layout directly.
pub fn write_f64_repr<B: Buf + ?Sized>(out: &mut B, v: f64) {
    if !v.is_finite() {
        out.extend_from_slice(non_finite_token(v));
        return;
    }
    let bits = v.to_bits();
    if bits >> 63 != 0 {
        out.push(b'-');
    }
    let bits = bits & !(1 << 63);
    if bits == 0 {
        out.extend_from_slice(b"0.0");
        return;
    }
    let base = out.len();
    out.extend_from_slice(&[0u8; 40]);
    let Some(o) = out.as_mut_slice()[base..].first_chunk_mut() else { unreachable!() };
    let len = layout_f64(o, bits);
    out.truncate(base + len);
}

/// Writes the positive, finite, non-zero double with bit pattern `bits` in
/// `repr`'s layout at the start of `o`; returns the length.
///
/// Fixed notation (nearly all values) is written from registers: the digits
/// are padded to 16 or 17 (a multiple of a power of ten, so the extra digits
/// are trailing zeros), which is the first digit and one 16-byte word of
/// digits; the decimal point goes into the word with a mask and a shift, and
/// the two parts are stored at fixed offsets. Unlike a buffer of digits read
/// back at a position that depends on the value (store-to-load forwarding
/// fails for such reads), nothing written is read again.
#[inline(always)]
fn layout_f64(o: &mut [u8; 40], bits: u64) -> usize {
    let (mut d, mut e) = shortest_decimal(bits);
    if d < 1_000_000_000_000_000 {
        // Integers and subnormals (Żmij gives 16 or 17 digits otherwise):
        // padded with zeros.
        let pad = 16 - decimal_len(d);
        d *= POW10_U64[pad];
        e -= pad as i32;
    }
    // The digits start with `top` if there are 17, else with `x` below.
    let off = usize::from(d >= 10_000_000_000_000_000);
    let nd = 16 + off;
    // Position of the decimal point relative to the first digit.
    let decpt = nd as i32 + e;
    if !(-4 < decpt && decpt <= 16) {
        return layout_f64_buffer(o, d, e);
    }
    // Both halves straight from `d` (one step shorter than through the
    // remainder below the first digit).
    let top = d / 10_000_000_000_000_000;
    let hi = ((d / 100_000_000) % 100_000_000) as u32;
    let lo = (d % 100_000_000) as u32;
    // The 16 digits after the first, in memory order.
    let x = u128::from(u64::from_le_bytes(eight_digits_ascii(hi)))
        | (u128::from(u64::from_le_bytes(eight_digits_ascii(lo))) << 64);
    // Trailing zeros are the top '0' bytes of `x` (at most 16: the first
    // digit or one in `x` is not zero). Values with all digits (no zero at
    // the end) skip the count: the output's length, which the next value's
    // position depends on, is then known before the digits are converted.
    let tz =
        if d % 10 != 0 { 0 } else { ((x ^ 0x3030_3030_3030_3030_3030_3030_3030_3030).leading_zeros() / 8) as usize };
    let sig = nd - tz; // significant digits
    let top = b'0' + top as u8;
    if decpt <= 0 {
        // 0.000ddd
        let at = 2 + (-decpt) as usize;
        o[..5].copy_from_slice(b"0.000");
        o[at] = top;
        o[at + off..at + off + 16].copy_from_slice(&x.to_le_bytes());
        return at + sig;
    }
    let p = decpt as usize;
    o[0] = top;
    if p >= sig {
        // ddd000.0 (the digits up to the point are the padding's zeros)
        o[off..off + 16].copy_from_slice(&x.to_le_bytes());
        o[p..p + 2].copy_from_slice(b".0");
        return p + 2;
    }
    // ddd.ddd: the point at byte `q` of `x`, the bytes from there on move up
    // by one (the last one out of the word).
    let q = p - off; // 0..=15
    let (below, dot) = POINT_MASKS[q];
    let y = (x & below) | ((x & !below) << 8) | dot;
    o[off..off + 16].copy_from_slice(&y.to_le_bytes());
    o[off + 16] = (x >> 120) as u8;
    sig + 1
}

/// For a decimal point at byte `q` of a word of digits: the mask of the
/// bytes below it and the point in its place.
const POINT_MASKS: [(u128, u128); 16] = {
    let mut t = [(0, 0); 16];
    let mut q = 0;
    while q < 16 {
        t[q] = ((1u128 << (8 * q)) - 1, (b'.' as u128) << (8 * q));
        q += 1;
    }
    t
};

/// [`layout_f64`] for the shortest digits `d * 10^e` (`d` may end in zeros)
/// through a buffer of digits; used for exponent notation.
#[inline(never)]
fn layout_f64_buffer(o: &mut [u8; 40], d: u64, e: i32) -> usize {
    // The digits (at most 17) as three chunks (1 + 8 + 8, with leading
    // zeros) ending at buf[24]; `dig` starts at the first significant digit
    // and continues with zeros, which the layouts below use as padding.
    let (top, rest) = (d / 100_000_000, d % 100_000_000);
    let (mid, low) = (eight_digits_ascii((top % 100_000_000) as u32), eight_digits_ascii(rest as u32));
    let mut buf = [b'0'; 48];
    buf[7] = b'0' + (top / 100_000_000) as u8;
    buf[8..16].copy_from_slice(&mid);
    buf[16..24].copy_from_slice(&low);
    let nd = decimal_len(d);
    let dig = &buf[24 - nd..];
    // Position of the decimal point relative to the first digit.
    let decpt = nd as i32 + e;
    // `d` ends in zeros whenever the value has fewer digits than the
    // precision Schubfach works at (e.g. 957.020589 -> 95702058900000000),
    // and for integers. They are counted in the digit chunks: the last
    // digits are the high bytes (memory order), so it is `leading_zeros / 8`
    // of the low chunk with its '0' bytes made zero, plus that of the middle
    // chunk if the low one is all zeros (then the top digit is not zero, as
    // `d` is not). Unlike dividing by 10 until a digit is left, this takes
    // no multiplication and no loop whose length varies with the value.
    // Values with all digits (no zero at the end) skip the count: the length
    // of the output, which the next value's position depends on, is then
    // known before the digits are converted.
    let tz = if d % 10 != 0 {
        0
    } else {
        let zeros = |chunk: [u8; 8]| (u64::from_le_bytes(chunk) ^ 0x3030_3030_3030_3030).leading_zeros() / 8;
        zeros(low) + u32::from(zeros(low) == 8) * zeros(mid)
    };
    // The significant digits; the zeros after them are padding.
    let nd = nd - tz as usize;
    // Every layout fits in 24 bytes. Writing through a 40-byte window with
    // fixed-size copies (instead of appending variable-length pieces) avoids
    // memcpy calls; the longest copy ends at byte 35.
    if !(-4 < decpt && decpt <= 16) {
        // d[.ddd]e[+-]XX (at least two exponent digits)
        o[0] = dig[0];
        let mut n = 1;
        if nd > 1 {
            o[1] = b'.';
            o[2..18].copy_from_slice(&dig[1..17]);
            n = nd + 1;
        }
        let x = decpt - 1;
        o[n..n + 2].copy_from_slice(if x < 0 { b"e-" } else { b"e+" });
        let x = x.unsigned_abs() as usize;
        if x < 100 {
            o[n + 2..n + 4].copy_from_slice(&DIGIT_PAIRS[2 * x..2 * x + 2]);
            n + 4
        } else {
            o[n + 2] = b'0' + (x / 100) as u8;
            let r = x % 100;
            o[n + 3..n + 5].copy_from_slice(&DIGIT_PAIRS[2 * r..2 * r + 2]);
            n + 5
        }
    } else if decpt <= 0 {
        // 0.000ddd
        let z = (-decpt) as usize;
        o[..5].copy_from_slice(b"0.000");
        o[2 + z..2 + z + 17].copy_from_slice(&dig[..17]);
        2 + z + nd
    } else if decpt as usize >= nd {
        // ddd000.0
        let p = decpt as usize;
        o[..17].copy_from_slice(&dig[..17]);
        o[p..p + 2].copy_from_slice(b".0");
        p + 2
    } else {
        // ddd.ddd
        let p = decpt as usize;
        o[..17].copy_from_slice(&dig[..17]);
        o[p] = b'.';
        o[p + 1..p + 18].copy_from_slice(&dig[p..p + 17]);
        nd + 1
    }
}

const POW10_U64: [u64; 20] = {
    let mut t = [1u64; 20];
    let mut i = 1;
    while i < 20 {
        t[i] = t[i - 1] * 10;
        i += 1;
    }
    t
};

/// Number of decimal digits of `v` (at least 1).
#[inline(always)]
fn decimal_len(v: u64) -> usize {
    // floor(log10(2^bits)) estimate, corrected by one comparison.
    let bits = 64 - (v | 1).leading_zeros() as usize;
    let n = (bits * 1233) >> 12;
    n + usize::from(v >= POW10_U64[n])
}

/// The eight decimal digits of `v < 10^8` (with leading zeros) as ASCII.
#[inline(always)]
fn eight_digits_ascii(v: u32) -> [u8; 8] {
    eight_digits(v).wrapping_add(0x3030_3030_3030_3030).to_le_bytes()
}

/// The eight decimal digits of `v < 10^8` (with leading zeros), one digit
/// value (0-9) per byte, most significant first in memory order (the low
/// byte): all digits at once with a few multiplications on a 64-bit word
/// (SWAR) instead of a chain of divisions.
#[inline(always)]
fn eight_digits(v: u32) -> u64 {
    // abcdefgh -> lanes (abcd, efgh) of 32 bits.
    // Lane arithmetic: no lane overflows into the next (checked for every
    // input by a test), so the operations are written as wrapping ones.
    let x = u64::from(v / 10_000) | (u64::from(v % 10_000) << 32);
    // Per lane: n / 100 = (n * 10486) >> 20 for n < 10^4 -> (ab, ef).
    let y = (x.wrapping_mul(10_486) >> 20) & 0x0000_007F_0000_007F;
    // (ab | cd << 16, ef | gh << 16): 16-bit lanes ab, cd, ef, gh.
    let pairs = y | (x.wrapping_sub(y.wrapping_mul(100)) << 16);
    // Per 16-bit lane: n / 10 = (n * 103) >> 10 for n < 100 -> tens.
    let tens = (pairs.wrapping_mul(103) >> 10) & 0x000F_000F_000F_000F;
    let ones = pairs.wrapping_sub(tens.wrapping_mul(10));
    // Tens in the low byte of each lane: memory order a b c d e f g h.
    tens | (ones << 8)
}

/// `floor(10^e / 2^r)` as `(high, low)` words, `2^127 <= .. < 2^128` (the
/// table holds that plus one, as Schubfach needs).
#[inline(always)]
fn pow10_floor(e: i32) -> (u64, u64) {
    debug_assert!((POW10_MIN..=POW10_MAX).contains(&e));
    let (hi, lo) = POW10_128[(e - POW10_MIN) as usize];
    (hi - u64::from(lo == 0), lo.wrapping_sub(1))
}

/// Offsets that round the digit after a fraction's top four bits (Żmij's
/// `digit_offsets`): `(fractional + DIGIT_OFFSETS[fractional >> 60]) >> 60`
/// is `fractional * 10 / 2^64` rounded to the nearest digit, ties to even.
const DIGIT_OFFSETS: [u64; 16] = [
    0x0333333333333333,
    0,
    0xf99999999999999a,
    0xf000000000000000,
    0xefffffffffffffff,
    0xe666666666666667,
    0xe000000000000000,
    0xdccccccccccccccd,
    0xd333333333333333,
    0xd000000000000000,
    0xc99999999999999a,
    0xc000000000000000,
    0xc000000000000000,
    0xb666666666666667,
    0xb000000000000000,
    0xaccccccccccccccd,
];

/// The shortest decimal `d * 10^e` that rounds to the positive finite double
/// with bit pattern `bits` (non-zero); among several, the closest to it,
/// and on a tie the one with an even `d`. The same digits as Ryu and
/// as CPython's `repr`; `d` may end in zeros.
///
/// This is Żmij (V. Zverovich, 2025; a Schubfach variant with Xiang JunBo's scaling by `10^(-k-1)`): one 64×128
/// bit product gives the shorter candidate and, from the fraction, the
/// rounded extra digit, instead of Schubfach's three products and division.
/// Ported from the reference implementation `zmij.cc`
/// (<https://github.com/vitaut/zmij>; see the notice below); the integer
/// approximations are checked for every exponent by
/// scripts/gen_pow10_table.py.
//
// The port of Żmij's double-to-decimal conversion (this function,
// `zmij_power_of_two` and `DIGIT_OFFSETS`) is based on code that is
// Copyright (c) 2025 - present, Victor Zverovich, and used under the MIT
// license:
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
pub fn shortest_decimal(bits: u64) -> (u64, i32) {
    const MANTISSA_BITS: u32 = 52;
    const Q_BIAS: i32 = 1075;
    /// Bits of the product below the integral part, beyond the fraction's
    /// 64 (Żmij's `extra_shift`).
    const EXTRA: u32 = 9;
    let t = bits & ((1 << MANTISSA_BITS) - 1);
    let be = (bits >> MANTISSA_BITS) as i32;
    let (c, q) = if be != 0 { (t | (1 << MANTISSA_BITS), be - Q_BIAS) } else { (t, 1 - Q_BIAS) };
    // Integers below 2^53 are their own shortest representation.
    if be != 0 && (-(MANTISSA_BITS as i32)..=0).contains(&q) && c.trailing_zeros() >= q.unsigned_abs() {
        return (c >> q.unsigned_abs(), 0);
    }
    if t == 0 && be != 0 {
        return zmij_power_of_two(q);
    }
    // floor(log10(2^q)) and the shift that puts the decimal point of
    // c * 2^q / 10^(k+1) at a fixed bit position.
    let k = (q * 315_653) >> 20;
    let shift = (q + ((-(k + 1) * 217_707) >> 16) + 1 + EXTRA as i32) as u32; // 0..=10
    let (ph, pl) = pow10_floor(-k - 1);
    let y = c << shift;
    // The top 128 bits of (ph, pl) * y.
    let p1 = u128::from(ph) * u128::from(y);
    let (lo, carry) = (p1 as u64).overflowing_add(((u128::from(pl) * u128::from(y)) >> 64) as u64);
    let hi = (p1 >> 64) as u64 + u64::from(carry);
    // c * 2^q / 10^(k+1) = integral.fractional: the shorter candidate.
    let integral = hi >> EXTRA;
    let fractional = (hi << (64 - EXTRA)) | (lo >> EXTRA);
    // Half the gap to the neighbouring doubles, in units of the fraction;
    // with an even significand the interval's ends belong to it.
    let half_ulp = (ph >> (EXTRA + 1 - shift)) + (1 - (c & 1));
    let (_, round_up) = fractional.overflowing_add(half_ulp);
    let round_down = half_ulp > fractional;
    // The extra digit (computed alongside the rounding checks).
    let digit = fractional.wrapping_add(DIGIT_OFFSETS[(hi >> (EXTRA - 4)) as usize & 15]) >> 60;
    let shorter = round_up | round_down;
    let d = (integral + u64::from(round_up)) * 10 + (digit & u64::from(!shorter).wrapping_neg());
    (d, k)
}

/// [`shortest_decimal`] for a power of two `2^52 * 2^q` (the gap to the
/// predecessor is half the usual one).
#[cold]
#[inline(never)]
fn zmij_power_of_two(q: i32) -> (u64, i32) {
    let k = (q * 315_653 - 131_072) >> 20;
    let exp_shift = q + ((-(k + 1) * 217_707) >> 16) + 1; // -2..=1
    let (ph, pl) = pow10_floor(-k - 1);
    // The significand is just the implicit bit: the product is a shift.
    let frac_shift = (exp_shift + 52) as u32;
    let fractional = (ph << frac_shift) | (pl >> (64 - frac_shift));
    let half_ulp = ph >> (1 - exp_shift) as u32;
    let integral = half_ulp >> (63 - 52);
    let round_up = half_ulp > !0u64 - fractional;
    let round_down = (half_ulp >> 1) > fractional;
    let mut digit = ((u128::from(fractional) * 10 + ((1u128 << 63) - 1)) >> 64) as u64;
    // ceil((fractional - half_ulp / 2) * 10 / 2^64): the lowest digit inside.
    let low = ((u128::from(fractional.wrapping_sub(half_ulp >> 1)) * 10) >> 64) as u64 + 1;
    if digit < low {
        digit = low;
    }
    let d = (integral + u64::from(round_up)) * 10 + if round_up || round_down { 0 } else { digit };
    (d, k)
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
    /// `floor(e * log10(2))` for the exponents of finite doubles (checked
    /// exactly by scripts/gen_pow10_table.py).
    #[inline(always)]
    fn floor_log10_pow2(e: i32) -> i32 {
        (e * 315_653) >> 20
    }

    /// `floor(log10(3/4 * 2^e))`, likewise.
    #[inline(always)]
    fn floor_log10_three_quarters_pow2(e: i32) -> i32 {
        (e * 315_653 - 131_237) >> 20
    }

    /// `floor(e * log2(10))` for |e| <= 400, likewise.
    #[inline(always)]
    fn floor_log2_pow10(e: i32) -> i32 {
        (e * 1_741_647) >> 19
    }

    /// The top 64 bits of `g * cp / 2^64` (g a 128-bit table entry), rounded to
    /// odd: the lowest bit is set if the discarded part is not (almost) zero.
    #[inline(always)]
    fn round_to_odd(g: (u64, u64), cp: u64) -> u64 {
        let x = u128::from(g.1) * u128::from(cp);
        let y = u128::from(g.0) * u128::from(cp);
        let (z, carry) = (y as u64).overflowing_add((x >> 64) as u64);
        let vbp = (y >> 64) as u64 + u64::from(carry);
        vbp | u64::from(z > 1)
    }

    /// Reference for [`shortest_decimal`] (which was this until Żmij replaced
    /// it): the shortest decimal `d * 10^e` that rounds to the positive finite double
    /// with bit pattern `bits` (non-zero); among several, the closest to it,
    /// and on a tie the one with an even `d`. This is Schubfach (R. Giulietti,
    /// "The Schubfach way to render doubles", 2020; as in Java 19+'s
    /// `Double.toString`), which yields the same digits as Ryu and as CPython's
    /// `repr`. `d` may end in zeros.
    fn schubfach_decimal(bits: u64) -> (u64, i32) {
        const MANTISSA_BITS: u32 = 52;
        // Exponent bias plus mantissa bits: value = c * 2^q.
        const Q_BIAS: i32 = 1075;
        let t = bits & ((1 << MANTISSA_BITS) - 1);
        let be = (bits >> MANTISSA_BITS) as i32;
        let (c, q) = if be != 0 { (t | (1 << MANTISSA_BITS), be - Q_BIAS) } else { (t, 1 - Q_BIAS) };
        // Integers below 2^53 are their own shortest representation.
        if be != 0 && (-(MANTISSA_BITS as i32)..=0).contains(&q) && c.trailing_zeros() >= q.unsigned_abs() {
            return (c >> q.unsigned_abs(), 0);
        }
        let even = c & 1 == 0;
        // At a power of two the gap to the predecessor is half the usual one.
        let lower_closer = t == 0 && be > 1;
        let cbl = 4 * c - 2 + u64::from(lower_closer);
        let cb = 4 * c;
        let cbr = 4 * c + 2;
        let k = if lower_closer { floor_log10_three_quarters_pow2(q) } else { floor_log10_pow2(q) };
        let h = q + floor_log2_pow10(-k) + 1; // 1..=4 (checked by the generator)
        debug_assert!((POW10_MIN..=POW10_MAX).contains(&-k));
        let g = POW10_128[(-k - POW10_MIN) as usize];
        let vbl = round_to_odd(g, cbl << h);
        let vb = round_to_odd(g, cb << h);
        let vbr = round_to_odd(g, cbr << h);
        // The rounding interval in units of 10^k / 4; its ends belong to it if
        // the significand is even (round-half-even reading).
        let lower = vbl + u64::from(!even);
        let upper = vbr - u64::from(!even);
        let s = vb / 4;
        // One digit less: a multiple of 10^(k+1) inside the interval?
        let sp = s / 10;
        let up_inside = lower <= 40 * sp;
        let wp_inside = 40 * sp + 40 <= upper;
        let shorter = s >= 10 && up_inside != wp_inside;
        // Otherwise: s or s + 1, whichever is inside; if both (or, impossible,
        // neither) are, the closer one; ties to even.
        let u_inside = lower <= 4 * s;
        let w_inside = 4 * s + 4 <= upper;
        let mid = 4 * s + 2;
        let closer_up = vb > mid || (vb == mid && s & 1 != 0);
        let up = if u_inside != w_inside { w_inside } else { closer_up };
        // Whether the shorter result exists depends on the digits (about every
        // other value of typical data), so the choice is made without a branch,
        // which would be mispredicted that often.
        let d = select(shorter, sp + u64::from(wp_inside), s + u64::from(up));
        (d, k + i32::from(shorter))
    }

    /// `if c { a } else { b }`, computed with a mask instead of a branch.
    #[inline(always)]
    fn select(c: bool, a: u64, b: u64) -> u64 {
        let mask = u64::from(c).wrapping_neg();
        (a & mask) | (b & !mask)
    }

    /// Schubfach and Żmij agree, after their trailing zeros are dropped
    /// (scripts/gen_pow10_table.py checks the approximations both use).
    fn check_against_schubfach(bits: u64) {
        let norm = |(mut d, mut e): (u64, i32)| {
            while d % 10 == 0 {
                d /= 10;
                e += 1;
            }
            (d, e)
        };
        let (d, _) = shortest_decimal(bits);
        assert!(d < 100_000_000_000_000_000, "{bits:#x}"); // at most 17 digits
        assert_eq!(norm(shortest_decimal(bits)), norm(schubfach_decimal(bits)), "{bits:#x}");
    }

    #[test]
    fn shortest_decimal_matches_schubfach() {
        let step = if cfg!(miri) { 97 } else { 1 };
        for be in (0..2047u64).step_by(step) {
            for t in [0, 1, 2, 3, 0x5_5555_5555_5555, 0x8_0000_0000_0000, 0xF_FFFF_FFFF_FFFE, 0xF_FFFF_FFFF_FFFF] {
                if be << 52 | t != 0 {
                    check_against_schubfach(be << 52 | t);
                }
            }
        }
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let n = if cfg!(miri) { 200 } else { 4_000_000 };
        for _ in 0..n {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let bits = state & !(1 << 63);
            if bits != 0 && bits >> 52 != 2047 {
                check_against_schubfach(bits);
            }
        }
    }

    /// `cargo test --release -p esjson-core -- --ignored`: ten billion random
    /// values (a few minutes on four cores).
    #[test]
    #[ignore]
    fn shortest_decimal_matches_schubfach_long() {
        let threads: Vec<_> = (0..4u64)
            .map(|t| {
                std::thread::spawn(move || {
                    let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ (t + 1).wrapping_mul(0xD1B5_4A32_D192_ED03);
                    for _ in 0..2_500_000_000u64 {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        let bits = state & !(1 << 63);
                        if bits != 0 && bits >> 52 != 2047 {
                            check_against_schubfach(bits);
                        }
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
    }

    fn repr(v: f64) -> String {
        let mut o = Vec::new();
        write_f64_repr(&mut o, v);
        String::from_utf8(o).unwrap()
    }

    /// The previous implementation (Ryu's string, reformatted to `repr`'s
    /// layout), kept as the reference for [`write_f64_repr`].
    fn repr_via_ryu(out: &mut Vec<u8>, v: f64) {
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

    fn check_against_ryu(v: f64) {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        write_f64_repr(&mut a, v);
        repr_via_ryu(&mut b, v);
        let mut w = [b'?'; MAX_NUMBER_LEN];
        let n = format_f64_repr(&mut w, v);
        assert_eq!(&w[..n], &a[..], "{:#x}", v.to_bits());
        assert_eq!(String::from_utf8(a).unwrap(), String::from_utf8(b).unwrap(), "{:#x}", v.to_bits());
    }

    #[test]
    fn numbers_stay_within_their_bound() {
        let check = |write: &dyn Fn(&mut Vec<u8>)| {
            let mut out = Vec::with_capacity(3 + MAX_NUMBER_LEN);
            out.extend_from_slice(b"[1,");
            let cap = out.capacity();
            write(&mut out);
            assert_eq!(out.capacity(), cap);
        };
        for v in [0, 1, -1, 99, 123_456_789, i64::MAX, i64::MIN, -(10i64.pow(18))] {
            check(&|o| write_i64(o, v));
        }
        check(&|o| write_u64(o, u64::MAX));
        for v in [-1.7976931348623157e308, -5e-324, -0.1, -1234567890123456.7, -1e-7, f64::NAN, f64::NEG_INFINITY] {
            check(&|o| write_f64_repr(o, v));
        }
    }

    #[test]
    fn fixed_notation_matches_ryu() {
        // Every digit count (1 to 17) and decimal point position around the
        // fixed-notation range (after digit 1 to 16), from decimal literals.
        let mut state = 0x0DDB_A11C_AFE5_EED5u64;
        let rounds = if cfg!(miri) { 2 } else { 400 };
        for nd in 1..=17u32 {
            for decpt in -2..=18i32 {
                for _ in 0..rounds {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    let lo = 10u64.pow(nd - 1);
                    let m = lo + state % (9 * lo);
                    let text = format!("{m}e{}", decpt - nd as i32);
                    let v: f64 = text.parse().unwrap();
                    check_against_ryu(v);
                    check_against_ryu(-v);
                }
            }
        }
        for v in [1234567890123456.0, 999999999999999.9, 1e15, 9007199254740993.0, 0.1, 1.5, 100.0, 123.456] {
            check_against_ryu(v);
        }
    }

    #[test]
    fn exponent_notation_matches_ryu() {
        // Every digit count (1 to 17; fewer digits leave more zeros at the
        // end of Schubfach's result) with exponents across the whole range.
        let mut state = 0x05EE_D0FF_10A7_u64;
        let rounds = if cfg!(miri) { 1 } else { 20 };
        for nd in 1..=17u32 {
            for decpt in [-322, -307, -100, -21, -5, -4, 17, 18, 22, 100, 300, 309] {
                for _ in 0..rounds {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    let lo = 10u64.pow(nd - 1);
                    let m = lo + state % (9 * lo);
                    let v: f64 = format!("{m}e{}", decpt - nd as i32).parse().unwrap();
                    check_against_ryu(v);
                    check_against_ryu(-v);
                }
            }
        }
    }

    #[test]
    fn shortest_decimal_matches_ryu() {
        // Every binade: its first value (a power of two, where the gap below
        // is halved), neighbours and the last value; all subnormal widths.
        let step = if cfg!(miri) { 97 } else { 1 };
        for be in (0..2047u64).step_by(step) {
            for t in [0, 1, 2, 3, 0x8_0000_0000_0000, 0xF_FFFF_FFFF_FFFE, 0xF_FFFF_FFFF_FFFF] {
                for sign in [0, 1u64 << 63] {
                    check_against_ryu(f64::from_bits(sign | be << 52 | t));
                }
            }
        }
        for i in 0..64 {
            check_against_ryu(f64::from_bits(1u64 << i));
            check_against_ryu(f64::from_bits((1u64 << i) - 1));
        }
        // Integers, powers of ten and their neighbours.
        let mut p = 1.0f64;
        for _ in (0..308).step_by(step) {
            for v in [p, f64::from_bits(p.to_bits() + 1), f64::from_bits(p.to_bits() - 1)] {
                check_against_ryu(v);
                check_against_ryu(1.0 / v);
            }
            p *= 10.0;
        }
        for i in (0..2000u64).step_by(step) {
            check_against_ryu(i as f64);
            check_against_ryu((i as f64) * 0.1);
            check_against_ryu(((1u64 << 53) - i) as f64);
        }
        // Random bit patterns (every exponent is hit many times).
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let n = if cfg!(miri) { 200 } else { 2_000_000 };
        for _ in 0..n {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let v = f64::from_bits(state);
            if v.is_finite() {
                check_against_ryu(v);
            }
        }
    }

    /// `cargo test --release -p esjson-core -- --ignored`: many more random
    /// values than the default test (about a minute).
    #[test]
    #[ignore]
    fn shortest_decimal_matches_ryu_long() {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut a = Vec::with_capacity(32);
        for _ in 0..300_000_000u64 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let v = f64::from_bits(state);
            if !v.is_finite() || v == 0.0 {
                continue;
            }
            let mut buf = ryu::Buffer::new();
            let r = buf.format_finite(v);
            a.clear();
            write_f64_repr(&mut a, v);
            // Same value and digits: parse both and compare the digit strings
            // without exponent layout.
            let digits = |s: &str| -> String {
                let m = s.split(['e', 'E']).next().unwrap_or(s);
                m.chars().filter(char::is_ascii_digit).collect::<String>().trim_matches('0').to_string()
            };
            let ours = std::str::from_utf8(&a).unwrap();
            assert_eq!(digits(ours), digits(r), "{:#x}", state);
            assert_eq!(ours.parse::<f64>().unwrap().to_bits(), v.to_bits(), "{:#x}", state);
        }
    }

    #[test]
    fn eight_digits_ascii_matches_format() {
        // Exhaustive in release builds; a sample in debug builds and Miri.
        let step = if cfg!(miri) {
            9_999_991
        } else if cfg!(debug_assertions) {
            997
        } else {
            1
        };
        let mut v = 0u32;
        while v < 100_000_000 {
            assert_eq!(&eight_digits_ascii(v), format!("{v:08}").as_bytes(), "{v}");
            v += step;
        }
        assert_eq!(&eight_digits_ascii(99_999_999), b"99999999");
    }

    #[test]
    fn integers_match_format() {
        let mut vals: Vec<u64> = vec![0, 1, 9, 10, 99, 100, 101, 999, 1000, u64::MAX, u64::MAX - 1, 1 << 63];
        let mut p = 1u64;
        for _ in 0..19 {
            p *= 10;
            vals.extend([p - 1, p, p + 1]);
        }
        let mut state = 0x0123_4567_89AB_CDEFu64;
        for _ in 0..if cfg!(miri) { 100 } else { 100_000 } {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            vals.extend([state, state >> (state % 64)]);
        }
        // Every value of the short paths and the first of the long one.
        vals.extend(0..=if cfg!(miri) { 120 } else { 20_000 });
        for v in vals {
            let mut o = vec![b'x'];
            write_u64(&mut o, v);
            assert_eq!(&o[1..], v.to_string().as_bytes());
            for s in [v as i64, (v as i64).wrapping_neg()] {
                let mut w = [b'?'; MAX_NUMBER_LEN];
                let n = format_i64(&mut w, s);
                assert_eq!(&w[..n], s.to_string().as_bytes());
            }
            let s = v as i64;
            let mut o = Vec::new();
            write_i64(&mut o, s);
            assert_eq!(o, s.to_string().as_bytes());
        }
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
