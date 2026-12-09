//! The float writer of `src/yjson.mojo`: Zmij shortest round-trip digits, then
//! a layout built in vector registers and written with plain stores.
//!
//! The vector code needs x86-64 with AVX2. Other targets format floats with
//! the `zmij` crate, which gives the same text.

/// Python json's tokens: NaN, Infinity, -Infinity.
#[cold]
#[inline(never)]
unsafe fn nonfinite_at(dst: *mut u8, bits: u64) -> usize {
    if bits & 0x000F_FFFF_FFFF_FFFF != 0 {
        (dst as *mut u64).write_unaligned(0x4E614E); // "NaN"
        return 3;
    }
    if bits >> 63 != 0 {
        (dst as *mut u64).write_unaligned(0x7469_6E69_666E_492D); // "-Infinit"
        *dst.add(8) = b'y';
        return 9;
    }
    (dst as *mut u64).write_unaligned(0x7974_696E_6966_6E49); // "Infinity"
    8
}

use crate::float_tables::{ZMIN, Z_TBL};
use crate::layout::FLOAT_VALUE;
use crate::ser::cold;

/// A batch writer returns this when it did not write the group.
pub const NO_BATCH: usize = usize::MAX;

static POW10: [u64; 20] = {
    let mut table = [1u64; 20];
    let mut i = 1;
    while i < 20 {
        table[i] = table[i - 1] * 10;
        i += 1;
    }
    table
};

#[inline(always)]
pub(crate) fn ndigits(v: u64) -> usize {
    let bits = 64 - (v | 1).leading_zeros() as usize;
    let t = (bits * 1233) >> 12;
    t + 1 - usize::from((v | 1) < POW10[t])
}

#[inline(always)]
fn hi64_add(x: u64, y: u64, c: u64) -> u64 {
    ((x as u128 * y as u128 + c as u128) >> 64) as u64
}

#[inline(always)]
unsafe fn store8(p: *mut u8, pos: isize, v: u64) {
    (p.offset(pos) as *mut u64).write_unaligned(v);
}

#[inline(always)]
unsafe fn object_bits(o: usize) -> u64 {
    *((o + FLOAT_VALUE) as *const u64)
}

/// Not NaN, an infinity or a zero.
#[cfg_attr(not(target_feature = "avx2"), allow(dead_code))]
#[inline(always)]
fn is_regular(bits: u64) -> bool {
    (bits >> 52) & 0x7FF != 0x7FF && bits << 1 != 0
}

/// The product of the significand and the power of ten of `dec_exp`: the
/// integral part, the fraction and the high word of the power.
#[inline(always)]
unsafe fn scaled(sig: u64, bin_exp: i64, dec_exp: i64) -> (u64, u64, u64, i64) {
    let shift = bin_exp + ((-(dec_exp + 1) * 217707) >> 16) + 1 + 9;
    let idx = (2 * (-dec_exp - 1 - ZMIN)) as usize;
    let hi = *Z_TBL.get_unchecked(idx);
    let lo = *Z_TBL.get_unchecked(idx + 1);
    let y = sig << shift;
    let p = hi as u128 * y as u128;
    let plo = (p as u64) as u128 + ((lo as u128 * y as u128) >> 64);
    let ph = ((p >> 64) as u64).wrapping_add((plo >> 64) as u64);
    let pl = plo as u64;
    (ph >> 9, (ph << 55) | (pl >> 9), hi, shift)
}

/// An exact power of two: the interval below it is half as wide.
#[inline(never)]
unsafe fn to_decimal_irregular(sig: u64, bin_exp: i64) -> (u64, i64, u64) {
    let dec_exp = (bin_exp * 315653 - 131072) >> 20;
    let (mut integral, frac, hi, shift) = scaled(sig, bin_exp, dec_exp);
    let half = hi >> (10 - shift);
    let ru = half > !frac;
    let rd = (half >> 1) > frac;
    integral += u64::from(ru);
    let mut digit = hi64_add(frac, 10, (1u64 << 63) - 1);
    let lo2 = hi64_add(frac.wrapping_sub(half >> 1), 10, !0u64);
    if digit < lo2 {
        digit = lo2;
    }
    (integral, dec_exp, if ru || rd { 0 } else { digit })
}

/// Zmij (Zverovich; Schubfach with ideas of yy and xjb): one 64x128
/// multiply for each double. Returns the digits but the last, the decimal
/// exponent and the last digit.
#[cfg_attr(not(target_feature = "avx2"), allow(dead_code))]
#[inline(always)]
unsafe fn to_decimal2(bits: u64) -> (u64, i64, u64) {
    let m = bits & ((1u64 << 52) - 1);
    let mut raw = (bits >> 52) as i64;
    let mut sig = m | (1u64 << 52);
    if raw == 0 {
        cold();
        sig = m;
        raw = 1;
    } else if m == 0 {
        cold();
        return to_decimal_irregular(sig, raw - 1075);
    }
    let bin_exp = raw - 1075;
    let dec_exp = (bin_exp * 315653) >> 20;
    let (mut integral, frac, hi, shift) = scaled(sig, bin_exp, dec_exp);
    let half = (hi >> (10 - shift)) + (1 - (sig & 1));
    let ru = frac.wrapping_add(half) < frac;
    let rd = half > frac;
    integral += u64::from(ru);
    let mut digit = hi64_add(frac, 10, (1u64 << 63) + 6);
    if frac == 1u64 << 62 {
        cold();
        digit = 2;
    }
    (integral, dec_exp, if ru || rd { 0 } else { digit })
}

// ---------------- binary32: Zmij's single-precision variant ----------------

/// The 8 decimal digits of `x` (below 10**8) as 8 ASCII bytes in one word,
/// first digit in the low byte. SWAR: no table and no division.
#[inline(always)]
pub(crate) fn eight_digits(x: u64) -> u64 {
    let hi = (x * 109951163) >> 40;
    let lo = x - hi * 10000;
    let mut v = hi | (lo << 32);
    let mut q = ((v * 10486) >> 20) & 0x0000_007F_0000_007F;
    v = q | ((v - q * 100) << 16);
    q = ((v * 103) >> 10) & 0x000F_000F_000F_000F;
    v = q | ((v - q * 10) << 8);
    v + 0x3030_3030_3030_3030
}

/// A regular value needs only the high word of the 10**k table: one 64x64
/// multiply with 34 fractional bits. A subnormal uses the same path with the
/// minimum exponent, as in Zmij.
#[inline(always)]
unsafe fn to_decimal_f32(sig: u64, bin_exp: i64) -> (u64, i64, u64) {
    let dec_exp = (bin_exp * 315653) >> 20;
    let shift = bin_exp + ((-(dec_exp + 1) * 217707) >> 16) + 1 + 34;
    let hi = *Z_TBL.get_unchecked((2 * (-dec_exp - 1 - ZMIN)) as usize);
    let p = ((hi.wrapping_add(1) as u128 * (sig << shift) as u128) >> 64) as u64;
    let mut integral = p >> 34;
    let frac = p & ((1u64 << 34) - 1);
    let half = (hi >> (65 - shift)) + (1 - (sig & 1));
    let ru = (frac + half) >> 34 != 0;
    let rd = half > frac;
    integral += u64::from(ru);
    let mut digit = (frac * 10 + (1u64 << 33)) >> 34;
    if frac == 1u64 << 32 {
        cold();
        digit = 2;
    }
    (integral, dec_exp, if ru || rd { 0 } else { digit })
}

/// The layout of binary32 digits (1 <= d < 10**9, value d * 10**k): fixed
/// notation when the decimal point is in (-6, 13], as orjson writes
/// `numpy.float32`. The digits come as one 8-digit word and an optional
/// leading digit. One count of leading zeros on that word gives the trailing
/// zeros.
#[inline(always)]
unsafe fn float32_layout(dst: *mut u8, n: usize, d: u64, k: i64) -> usize {
    let nd = ndigits(d) as i64;
    let decpt = nd + k;
    let lead = d / 100_000_000;
    let w = eight_digits(d - lead * 100_000_000);
    // The last digit is in the high byte: a trailing `0` digit is a leading `0` byte.
    let tz = ((w ^ 0x3030_3030_3030_3030).leading_zeros() >> 3) as i64;
    let ns = nd - tz;
    let nine = nd == 9;
    let block = if nine { w } else { w >> ((8 - nd) * 8) };
    let at0 = n as isize;
    if decpt > -6 && decpt <= 13 {
        if decpt <= 0 {
            // 0.000ddd
            store8(dst, at0, 0x3030_3030_3030_2E30);
            let at = at0 + 2 - decpt as isize;
            if nine {
                *dst.offset(at) = b'0' + lead as u8;
                store8(dst, at + 1, w);
            } else {
                store8(dst, at, block);
            }
            return (at + ns as isize) as usize;
        }
        if nine {
            *dst.offset(at0) = b'0' + lead as u8;
            store8(dst, at0 + 1, w);
        } else {
            store8(dst, at0, block);
        }
        let point = at0 + decpt as isize;
        if ns <= decpt {
            // An integer value: ddd000.0
            store8(dst, at0 + nd as isize, 0x3030_3030_3030_3030);
            store8(dst, at0 + nd as isize + 8, 0x3030_3030_3030_3030);
            *dst.offset(point) = b'.';
            *dst.offset(point + 1) = b'0';
            return (point + 2) as usize;
        }
        // ddd.ddd: open a gap for the point.
        let tail = (dst.offset(point) as *const u64).read_unaligned();
        store8(dst, point + 1, tail);
        *dst.offset(point) = b'.';
        return (at0 + ns as isize + 1) as usize;
    }
    // d.ddde[+-]x
    if nine {
        *dst.offset(at0) = b'0' + lead as u8;
        store8(dst, at0 + 2, w);
    } else {
        *dst.offset(at0) = block as u8;
        store8(dst, at0 + 2, block >> 8);
    }
    *dst.offset(at0 + 1) = b'.';
    let end = if ns > 1 { at0 + 1 + ns as isize } else { at0 + 1 };
    *dst.offset(end) = b'e';
    let mut x = decpt - 1;
    *dst.offset(end + 1) = if x < 0 { b'-' } else { b'+' };
    if x < 0 {
        x = -x;
    }
    if x >= 10 {
        *dst.offset(end + 2) = b'0' + (x / 10) as u8;
        *dst.offset(end + 3) = b'0' + (x % 10) as u8;
        return (end + 4) as usize;
    }
    *dst.offset(end + 2) = b'0' + x as u8;
    (end + 3) as usize
}

/// Writes the shortest round-trip text of the binary32 value `bits` at `dst`
/// and returns its length.
#[inline(always)]
pub unsafe fn float32_bits_at(dst: *mut u8, bits: u32) -> usize {
    let raw = ((bits >> 23) & 0xFF) as i64;
    let m = (bits & 0x7F_FFFF) as u64;
    if raw == 0xFF {
        cold();
        return nonfinite_at(dst, ((bits >> 31) as u64) << 63 | 0x7FF0_0000_0000_0000 | (m << 29));
    }
    *dst = b'-';
    let n = (bits >> 31) as usize;
    if bits << 1 == 0 {
        *dst.add(n) = b'0';
        *dst.add(n + 1) = b'.';
        *dst.add(n + 2) = b'0';
        return n + 3;
    }
    let (integ, k, last) = if raw == 0 {
        cold();
        to_decimal_f32(m, 1 - 150)
    } else if m == 0 {
        cold();
        to_decimal_irregular(m | (1u64 << 23), raw - 150)
    } else {
        to_decimal_f32(m | (1u64 << 23), raw - 150)
    };
    float32_layout(dst, n, integ * 10 + last, k)
}

/// The binary32 bits of a binary16 value. The conversion is exact.
#[inline(always)]
fn half_to_single(bits: u16) -> u32 {
    let sign = (bits as u32 & 0x8000) << 16;
    let exponent = (bits as u32 >> 10) & 0x1F;
    let mantissa = bits as u32 & 0x3FF;
    if exponent == 0x1F {
        return sign | 0x7F80_0000 | (mantissa << 13);
    }
    if exponent != 0 {
        return sign | ((exponent + 112) << 23) | (mantissa << 13);
    }
    if mantissa == 0 {
        return sign;
    }
    // A subnormal: mantissa * 2**-24. Its top bit becomes the implicit bit.
    let top = 31 - mantissa.leading_zeros();
    sign | ((top + 103) << 23) | ((mantissa << (23 - top)) & 0x7F_FFFF)
}

#[inline(always)]
pub unsafe fn float16_bits_at(dst: *mut u8, bits: u16) -> usize {
    float32_bits_at(dst, half_to_single(bits))
}

#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
mod imp {
    use super::*;
    use crate::float_tables::{EXP_MIN, EXP_TBL};
    use crate::ser::{ob_type, put_u64};
    use core::arch::x86_64::*;

    /// Zmij's 16-digit BCD conversion. `hi` and `lo` are below 10**8. Returns
    /// the 16 ASCII digits in order and the count of trailing `0` digits.
    #[inline(always)]
    unsafe fn to_digits16(hi: u64, lo: u64) -> (__m128i, usize) {
        let x = _mm_set_epi64x(lo as i64, hi as i64);
        let q = _mm_srli_epi64(_mm_mul_epu32(x, _mm_set1_epi64x(109951163)), 40);
        let y = _mm_add_epi64(x, _mm_mul_epu32(q, _mm_set1_epi64x(4294957296)));
        let h = _mm_mulhi_epu16(y, _mm_set1_epi32(5243));
        let z = _mm_add_epi32(y, _mm_mullo_epi32(_mm_srli_epi32(h, 3), _mm_set1_epi32(65436)));
        let q10 = _mm_mulhi_epu16(z, _mm_set1_epi16(6554));
        let b = _mm_add_epi16(z, _mm_mullo_epi16(q10, _mm_set1_epi16(246)));
        let swap = _mm_set_epi8(8, 9, 10, 11, 12, 13, 14, 15, 0, 1, 2, 3, 4, 5, 6, 7);
        let digs = _mm_shuffle_epi8(b, swap);
        let zero = _mm_movemask_epi8(_mm_cmpeq_epi8(digs, _mm_setzero_si128())) as u32;
        let mask = !zero & 0xFFFF;
        let tz = if mask != 0 { (mask << 16).leading_zeros() as usize } else { 16 };
        (_mm_or_si128(digs, _mm_set1_epi8(48)), tz)
    }

    /// One shuffle opens a hole for `.` after `point` digits. Byte 16 and the
    /// 17th character go in one word.
    #[inline(always)]
    unsafe fn store_point_v(wp: *mut u8, point: i64, digits: __m128i, c: u64) {
        let lanes = _mm_set_epi8(15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0);
        let pp = _mm_set1_epi8(point as i8);
        // A lane after the point reads the digit one lane below it.
        let m = _mm_add_epi8(lanes, _mm_cmpgt_epi8(lanes, pp));
        let at = _mm_cmpeq_epi8(lanes, pp);
        let m = _mm_blendv_epi8(m, _mm_set1_epi8(-128), at);
        let r = _mm_shuffle_epi8(digits, m);
        _mm_storeu_si128(wp.cast(), _mm_or_si128(r, _mm_and_si128(at, _mm_set1_epi8(46))));
        let sixteenth = if point == 16 { 46 } else { _mm_extract_epi8(digits, 15) as u64 & 0xFF };
        store8(wp, 16, sixteenth | (c << 8));
    }

    /// The value is `digits` (and `c` when `nd` is 17) times 10**k. `tz_digits`
    /// is the count of trailing `0` characters of `digits`.
    #[inline(always)]
    unsafe fn float_layout3(
        dst: *mut u8,
        start: usize,
        k: i64,
        nd: i64,
        digits: __m128i,
        tz_digits: usize,
        c: u64,
    ) -> usize {
        let tz17 = if c != 48 { 0 } else { 1 + tz_digits as i64 };
        let tz = if nd == 17 { tz17 } else { tz_digits as i64 };
        let sd = nd - tz;
        let decpt = nd + k;
        let wp = dst.add(start);
        if decpt > -5 && decpt <= 16 {
            if decpt <= 0 {
                store8(wp, 0, 0x3030_3030_3030_2E30);
                let z = (2 - decpt) as isize;
                _mm_storeu_si128(wp.offset(z).cast(), digits);
                store8(wp, z + 16, c);
                return start + (z as i64 + sd) as usize;
            }
            store_point_v(wp, decpt, digits, if nd == 17 { c } else { 48 });
            return start + (if sd <= decpt { decpt + 2 } else { sd + 1 }) as usize;
        }
        store_point_v(wp, 1, digits, c);
        let e = if sd == 1 { 1 } else { sd + 1 };
        let x = *EXP_TBL.get_unchecked((decpt - 1 - EXP_MIN) as usize);
        store8(wp, e as isize, x);
        start + (e as u64 + (x >> 56)) as usize
    }

    /// Writes d * 10**k (d has at most 17 digits, trailing zeros allowed) at
    /// `dst + n0`: fixed notation when the decimal point is in (-5, 16], else
    /// d.ddde[+-]x. These are Zmij's ranges for binary64.
    #[inline(always)]
    unsafe fn digits_layout(dst: *mut u8, n0: usize, d: u64, k: i64) -> usize {
        let mut n = n0;
        let nd = ndigits(d) as i64;
        let decpt = nd + k;
        let zeros = _mm256_set1_epi8(48);
        if decpt > -5 && decpt <= 16 {
            if decpt <= 0 {
                _mm256_storeu_si256(dst.add(n).cast(), zeros);
                *dst.add(n + 1) = b'.';
                n = put_u64(dst, n + (2 - decpt) as usize, d);
                while *dst.add(n - 1) == b'0' {
                    n -= 1;
                }
            } else if decpt >= nd {
                n = put_u64(dst, n, d);
                _mm256_storeu_si256(dst.add(n).cast(), zeros);
                n += (decpt - nd) as usize;
                *dst.add(n) = b'.';
                *dst.add(n + 1) = b'0';
                n += 2;
            } else {
                put_u64(dst, n, d);
                let point = n + decpt as usize;
                let block = _mm256_loadu_si256(dst.add(point).cast());
                _mm256_storeu_si256(dst.add(point + 1).cast(), block);
                *dst.add(point) = b'.';
                let mut end = n + nd as usize + 1;
                while *dst.add(end - 1) == b'0' {
                    end -= 1;
                }
                if *dst.add(end - 1) == b'.' {
                    end += 1;
                }
                n = end;
            }
        } else {
            put_u64(dst, n + 1, d);
            *dst.add(n) = *dst.add(n + 1);
            *dst.add(n + 1) = b'.';
            let mut end = n + nd as usize + 1;
            while *dst.add(end - 1) == b'0' {
                end -= 1;
            }
            if *dst.add(end - 1) == b'.' {
                end -= 1;
            }
            n = end;
            *dst.add(n) = b'e';
            let mut x = decpt - 1;
            if x < 0 {
                *dst.add(n + 1) = b'-';
                x = -x;
            } else {
                *dst.add(n + 1) = b'+';
            }
            n = put_u64(dst, n + 2, x as u64);
        }
        n
    }

    /// Writes the shortest round-trip text of the double `bits` at `dst` and
    /// returns its length. It may write up to 64 bytes: the caller reserves 96.
    #[inline(always)]
    pub unsafe fn float_bits_at(dst: *mut u8, bits: u64) -> usize {
        if (bits >> 52) & 0x7FF == 0x7FF {
            cold();
            return nonfinite_at(dst, bits);
        }
        *dst = b'-';
        let n = (bits >> 63) as usize;
        if bits << 1 == 0 {
            *dst.add(n) = b'0';
            *dst.add(n + 1) = b'.';
            *dst.add(n + 2) = b'0';
            return n + 3;
        }
        let (integ, k, last) = to_decimal2(bits & 0x7FFF_FFFF_FFFF_FFFF);
        if (100_000_000_000_000..10_000_000_000_000_000).contains(&integ) {
            let (x, nd, c) =
                if integ >= 1_000_000_000_000_000 { (integ, 17, 48 + last) } else { (integ * 10 + last, 16, 48) };
            let hi = x / 100_000_000;
            let (digits, tz_digits) = to_digits16(hi, x - hi * 100_000_000);
            return float_layout3(dst, n, k, nd, digits, tz_digits, c);
        }
        digits_layout(dst, n, integ * 10 + last, k)
    }

    /// `M` floats (1 to 4) of a short leaf list as one group: first the
    /// shortest-digit conversions (independent work that the CPU overlaps),
    /// then the layouts. A lane outside the 16-17 digit case uses the generic
    /// layout. NaN, Infinity and zero use the scalar writer. A comma goes
    /// before each lane whose index (`j0 + j`) is not 0.
    #[inline(always)]
    unsafe fn float_lanes_at<const M: usize>(p: *mut u8, len0: usize, inner: usize, j0: usize) -> usize {
        let mut len = len0;
        let mut bits = [0u64; M];
        let mut regular = true;
        for j in 0..M {
            bits[j] = object_bits(*(inner as *const usize).add(j0 + j));
            regular &= is_regular(bits[j]);
        }
        if !regular {
            cold();
            for j in 0..M {
                if j0 + j > 0 {
                    *p.add(len) = b',';
                    len += 1;
                }
                len += float_bits_at(p.add(len), bits[j]);
            }
            return len;
        }
        let mut decimal = [(0u64, 0i64, 0u64); M];
        for j in 0..M {
            decimal[j] = to_decimal2(bits[j] & 0x7FFF_FFFF_FFFF_FFFF);
        }
        for j in 0..M {
            if j0 + j > 0 {
                *p.add(len) = b',';
                len += 1;
            }
            *p.add(len) = b'-';
            let sign = (bits[j] >> 63) as usize;
            let (integ, k, last) = decimal[j];
            if (100_000_000_000_000..10_000_000_000_000_000).contains(&integ) {
                let seventeen = integ >= 1_000_000_000_000_000;
                let x = if seventeen { integ } else { integ * 10 + last };
                let hi = x / 100_000_000;
                let (digits, tz_digits) = to_digits16(hi, x - hi * 100_000_000);
                let c = if seventeen { 48 + last } else { 48 };
                len += float_layout3(p.add(len), sign, k, 16 + i64::from(seventeen), digits, tz_digits, c);
            } else {
                cold();
                len += float_bits_at(p.add(len), bits[j]);
            }
        }
        len
    }

    /// Two floats (a coordinate pair): the two-lane group, out of line.
    #[inline(never)]
    pub unsafe fn float_pair_at(p: *mut u8, len0: usize, inner: usize) -> usize {
        float_lanes_at::<2>(p, len0, inner, 0)
    }

    /// The floats of a short leaf list (1 to 16, all floats), in groups of at
    /// most four lanes. Out of line, so the list loop that calls it stays small.
    #[inline(never)]
    pub unsafe fn leaf_floats_at(p: *mut u8, len0: usize, inner: usize, count: usize) -> usize {
        let mut len = len0;
        let mut j = 0;
        while count - j >= 4 {
            len = float_lanes_at::<4>(p, len, inner, j);
            j += 4;
        }
        match count - j {
            3 => float_lanes_at::<3>(p, len, inner, j),
            2 => float_lanes_at::<2>(p, len, inner, j),
            1 => float_lanes_at::<1>(p, len, inner, j),
            _ => len,
        }
    }

    /// Four doubles as one group. Returns the new length, or `NO_BATCH` when
    /// one of them is not a regular value with 16 or 17 digits. A comma goes
    /// before each value but the first of the array.
    #[inline(always)]
    pub unsafe fn bits_batch4(p: *mut u8, len0: usize, bits: &[u64; 4], first: bool) -> usize {
        let mut len = len0;
        let mut good = true;
        for &lane in bits {
            good &= is_regular(lane);
        }
        if !good {
            return NO_BATCH;
        }
        let mut x = [0u64; 4];
        let mut k = [0i64; 4];
        let mut c = [0u64; 4];
        let mut nd = [0i64; 4];
        let mut fine = true;
        for j in 0..4 {
            let (integ, exponent, last) = to_decimal2(bits[j] & 0x7FFF_FFFF_FFFF_FFFF);
            fine &= (100_000_000_000_000..10_000_000_000_000_000).contains(&integ);
            k[j] = exponent;
            let seventeen = integ >= 1_000_000_000_000_000;
            x[j] = if seventeen { integ } else { integ.wrapping_mul(10).wrapping_add(last) };
            nd[j] = 16 + i64::from(seventeen);
            c[j] = if seventeen { 48 + last } else { 48 };
        }
        if !fine {
            return NO_BATCH;
        }
        for j in 0..4 {
            if !first || j > 0 {
                *p.add(len) = b',';
                len += 1;
            }
            *p.add(len) = b'-';
            let sign = (bits[j] >> 63) as usize;
            let hi = x[j] / 100_000_000;
            let (digits, tz_digits) = to_digits16(hi, x[j] - hi * 100_000_000);
            len += float_layout3(p.add(len), sign, k[j], nd[j], digits, tz_digits, c[j]);
        }
        len
    }

    /// Four float objects of a list as one group, or `NO_BATCH`.
    #[inline(never)]
    pub unsafe fn float_batch(p: *mut u8, len0: usize, items: usize, i: usize, t_float: usize) -> usize {
        let mut bits = [0u64; 4];
        let mut all_floats = true;
        let mut objs = [0usize; 4];
        for j in 0..4 {
            objs[j] = *(items as *const usize).add(i + j);
            all_floats &= ob_type(objs[j]) == t_float;
        }
        if !all_floats {
            return NO_BATCH;
        }
        for j in 0..4 {
            bits[j] = object_bits(objs[j]);
        }
        bits_batch4(p, len0, &bits, i == 0)
    }
}

#[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
mod imp {
    use super::*;

    /// Writes the shortest round-trip text of the double `bits` at `dst` and
    /// returns its length.
    #[inline(always)]
    pub unsafe fn float_bits_at(dst: *mut u8, bits: u64) -> usize {
        if (bits >> 52) & 0x7FF == 0x7FF {
            return nonfinite_at(dst, bits);
        }
        let mut buffer = zmij::Buffer::new();
        let text = buffer.format_finite(f64::from_bits(bits));
        core::ptr::copy_nonoverlapping(text.as_ptr(), dst, text.len());
        text.len()
    }

    #[inline(never)]
    pub unsafe fn float_pair_at(p: *mut u8, len0: usize, inner: usize) -> usize {
        leaf_floats_at(p, len0, inner, 2)
    }

    #[inline(never)]
    pub unsafe fn leaf_floats_at(p: *mut u8, len0: usize, inner: usize, count: usize) -> usize {
        let mut len = len0;
        for j in 0..count {
            if j > 0 {
                *p.add(len) = b',';
                len += 1;
            }
            len += float_bits_at(p.add(len), object_bits(*(inner as *const usize).add(j)));
        }
        len
    }

    /// This target has no batch: the caller writes one value at a time.
    #[inline(always)]
    pub unsafe fn bits_batch4(_p: *mut u8, _len0: usize, _bits: &[u64; 4], _first: bool) -> usize {
        NO_BATCH
    }

    #[inline(always)]
    pub unsafe fn float_batch(_p: *mut u8, _len0: usize, _items: usize, _i: usize, _t_float: usize) -> usize {
        NO_BATCH
    }
}

pub use imp::{bits_batch4, float_batch, float_bits_at, float_pair_at, leaf_floats_at};
