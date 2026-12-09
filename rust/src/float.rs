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

#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
mod imp {
    use super::nonfinite_at;
    use crate::float_tables::{EXP_MIN, EXP_TBL, ZMIN, Z_TBL};
    use crate::ser::{cold, put_u64};
    use core::arch::x86_64::*;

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
    fn ndigits(v: u64) -> usize {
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
    unsafe fn float_layout3(dst: *mut u8, start: usize, k: i64, nd: i64, digits: __m128i, tz_digits: usize, c: u64) -> usize {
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
            let (x, nd, c) = if integ >= 1_000_000_000_000_000 {
                (integ, 17, 48 + last)
            } else {
                (integ * 10 + last, 16, 48)
            };
            let hi = x / 100_000_000;
            let (digits, tz_digits) = to_digits16(hi, x - hi * 100_000_000);
            return float_layout3(dst, n, k, nd, digits, tz_digits, c);
        }
        digits_layout(dst, n, integ * 10 + last, k)
    }
}

#[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
mod imp {
    use super::nonfinite_at;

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
}

pub use imp::float_bits_at;
