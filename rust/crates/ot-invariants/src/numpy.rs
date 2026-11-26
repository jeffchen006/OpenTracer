//! Bit-exact ports of `np.mean` / `np.std` on a 1-D float64 array.
//!
//! numpy reduces `np.add` with pairwise summation
//! (`numpy/_core/src/umath/loops_utils.h.src::pairwise_sum_DOUBLE`):
//! below 8 elements a plain loop, up to 128 elements 8 unrolled
//! accumulators, above that a recursive split at a multiple of 8.

const PW_BLOCKSIZE: usize = 128;

/// numpy `pairwise_sum_DOUBLE`.
pub fn pairwise_sum(a: &[f64]) -> f64 {
    let n = a.len();
    if n < 8 {
        let mut res = 0.0;
        for &x in a {
            res += x;
        }
        res
    } else if n <= PW_BLOCKSIZE {
        let mut r = [0.0f64; 8];
        r.copy_from_slice(&a[..8]);
        let mut i = 8;
        while i < n - (n % 8) {
            for j in 0..8 {
                r[j] += a[i + j];
            }
            i += 8;
        }
        let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        while i < n {
            res += a[i];
            i += 1;
        }
        res
    } else {
        let mut n2 = n / 2;
        n2 -= n2 % 8;
        pairwise_sum(&a[..n2]) + pairwise_sum(&a[n2..])
    }
}

/// `np.sum(a)` (`np.add.reduce`).
pub fn sum(a: &[f64]) -> f64 { pairwise_sum(a) }

/// `np.mean(a)` (NaN for an empty array, where numpy also warns).
pub fn mean(a: &[f64]) -> f64 { pairwise_sum(a) / a.len() as f64 }

/// `np.var(a)` with `ddof=0`.
pub fn var(a: &[f64]) -> f64 {
    let m = mean(a);
    let sq: Vec<f64> = a
        .iter()
        .map(|&x| {
            let d = x - m;
            d * d
        })
        .collect();
    pairwise_sum(&sq) / a.len() as f64
}

/// `np.std(a)` with `ddof=0`: `sqrt(mean(abs(x - x.mean())**2))`.
pub fn std(a: &[f64]) -> f64 { var(a).sqrt() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_values() {
        assert_eq!(mean(&[0.1, 0.2, 0.3]), 0.20000000000000004);
        assert_eq!(std(&[1.0, 2.0, 3.0, 4.0]), 1.118033988749895);
        assert!(mean(&[]).is_nan());
    }

    #[test]
    fn pairwise_differs_from_naive() {
        // 1000 x 0.1: numpy sum is 100.00000000000001 (pairwise),
        // a naive loop gives 99.9999999999986.
        let v = vec![0.1; 1000];
        let naive: f64 = v.iter().sum();
        assert_eq!(naive, 99.9999999999986);
        assert_eq!(pairwise_sum(&v), 100.00000000000001);
        assert_eq!(mean(&v), 0.10000000000000002);
    }
}
