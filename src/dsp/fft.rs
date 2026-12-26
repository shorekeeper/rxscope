//! Complex forward transform.
//! Iterative radix two decimation in time with a precomputed bit reversal table and one contiguous run of twiddle factors per stage. Size is fixed at construction, which is what the spectrum path needs: the table cost is paid once and the inner loop touches nothing but float arrays.
//! Layout of a stage: A stage is walked block by block, and inside a block the lower half, the upper half and the factors are straight runs of equal length with no index arithmetic between them. That is the form the compiler turns into vector instructions without being asked: every butterfly of a block is the same six operations on neighbouring elements. Each lane performs the operations of one butterfly in their written order, so the result does not depend on how wide the lanes are.
//! The two shortest stages have blocks of two and four elements, too short for a run, and are written out so they cost a butterfly rather than a loop setup.
//! A real input transform would halve the work of a one sided spectrum. The quadrature case, which is where the transform is large, has no such shortcut, so one formulation serves both.

pub struct Fft {
    n: usize,
    /// Destination index of every input position after bit reversal.
    rev: Vec<u32>,
    /// Twiddle factors, stage after stage: the stage whose blocks have a half length of h occupies entries h - 1 to 2h - 2, n - 1 entries in all.
    tw_re: Vec<f32>,
    tw_im: Vec<f32>,
}

/// One radix two butterfly on a lower and an upper element.
#[inline(always)]
fn butterfly(lo_re: &mut f32, lo_im: &mut f32, hi_re: &mut f32, hi_im: &mut f32, wr: f32, wi: f32) {
    let tr = *hi_re * wr - *hi_im * wi;
    let ti = *hi_re * wi + *hi_im * wr;
    *hi_re = *lo_re - tr;
    *hi_im = *lo_im - ti;
    *lo_re += tr;
    *lo_im += ti;
}

impl Fft {
    /// Size must be a power of two and at least two.
    pub fn new(n: usize) -> Fft {
        let n = n.max(2).next_power_of_two();
        let levels = n.trailing_zeros();

        let mut rev = vec![0u32; n];
        for (i, slot) in rev.iter_mut().enumerate() {
            *slot = (i as u32).reverse_bits() >> (32 - levels);
        }

        let mut tw_re = Vec::with_capacity(n - 1);
        let mut tw_im = Vec::with_capacity(n - 1);
        let mut half = 1usize;
        while half < n {
            // The angle is stated against the whole transform rather than against the stage, so a factor shared by two stages is the same number in both.
            let stride = n / (half * 2);
            for k in 0..half {
                // Negative sign gives the forward transform.
                let a = -2.0 * std::f64::consts::PI * (k * stride) as f64 / n as f64;
                tw_re.push(a.cos() as f32);
                tw_im.push(a.sin() as f32);
            }
            half *= 2;
        }

        Fft { n, rev, tw_re, tw_im }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// In place transform. Both arrays must hold exactly len samples.
    pub fn forward(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.n;
        assert!(re.len() == n && im.len() == n, "transform buffers must hold exactly len samples");

        // Permute into bit reversed order. Swapping only when the destination is above the source visits every pair exactly once.
        for (i, &j) in self.rev.iter().enumerate() {
            let j = j as usize;
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }

        let (wr, wi) = (self.tw_re[0], self.tw_im[0]);
        for (r, i) in re.chunks_exact_mut(2).zip(im.chunks_exact_mut(2)) {
            if let ([r0, r1], [i0, i1]) = (r, i) {
                butterfly(r0, i0, r1, i1, wr, wi);
            }
        }
        if n >= 4 {
            let (wr, wi) = (&self.tw_re[1..3], &self.tw_im[1..3]);
            for (r, i) in re.chunks_exact_mut(4).zip(im.chunks_exact_mut(4)) {
                if let ([r0, r1, r2, r3], [i0, i1, i2, i3]) = (r, i) {
                    butterfly(r0, i0, r2, i2, wr[0], wi[0]);
                    butterfly(r1, i1, r3, i3, wr[1], wi[1]);
                }
            }
        }

        let mut half = 4usize;
        while half < n {
            let size = half * 2;
            let stage_re = &self.tw_re[half - 1..size - 1];
            let stage_im = &self.tw_im[half - 1..size - 1];
            for (re_block, im_block) in re.chunks_exact_mut(size).zip(im.chunks_exact_mut(size)) {
                let (re_lo, re_hi) = re_block.split_at_mut(half);
                let (im_lo, im_hi) = im_block.split_at_mut(half);
                let lower = re_lo.iter_mut().zip(im_lo.iter_mut());
                let upper = re_hi.iter_mut().zip(im_hi.iter_mut());
                let factors = stage_re.iter().zip(stage_im.iter());
                for (((lo_re, lo_im), (hi_re, hi_im)), (&wr, &wi)) in lower.zip(upper).zip(factors) {
                    butterfly(lo_re, lo_im, hi_re, hi_im, wr, wi);
                }
            }
            half = size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strided form: one factor table indexed through a stride, one butterfly at a time. The arithmetic of each butterfly is the same as above, so the two have to agree in every bit and not merely within a tolerance.
    fn reference(re: &mut [f32], im: &mut [f32]) {
        let n = re.len();
        let levels = n.trailing_zeros();
        for i in 0..n {
            let j = ((i as u32).reverse_bits() >> (32 - levels)) as usize;
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut size = 2usize;
        while size <= n {
            let (half, stride) = (size / 2, n / size);
            for base in (0..n).step_by(size) {
                for k in 0..half {
                    let a = -2.0 * std::f64::consts::PI * (k * stride) as f64 / n as f64;
                    let (wr, wi) = (a.cos() as f32, a.sin() as f32);
                    let (j, l) = (base + k, base + k + half);
                    let tr = re[l] * wr - im[l] * wi;
                    let ti = re[l] * wi + im[l] * wr;
                    re[l] = re[j] - tr;
                    im[l] = im[j] - ti;
                    re[j] += tr;
                    im[j] += ti;
                }
            }
            size <<= 1;
        }
    }

    fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut state = seed | 1;
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 40) as f32 / (1u64 << 23) as f32 - 1.0
            })
            .collect()
    }

    #[test]
    fn the_result_matches_the_strided_form_in_every_bit() {
        for n in [2usize, 4, 8, 16, 64, 1024, 4096] {
            let fft = Fft::new(n);
            let (mut re, mut im) = (noise(n, 0x9E37_79B9), noise(n, 0x2545_F491));
            let (mut ref_re, mut ref_im) = (re.clone(), im.clone());
            fft.forward(&mut re, &mut im);
            reference(&mut ref_re, &mut ref_im);
            for k in 0..n {
                assert_eq!(re[k].to_bits(), ref_re[k].to_bits(), "re {} of {}", k, n);
                assert_eq!(im[k].to_bits(), ref_im[k].to_bits(), "im {} of {}", k, n);
            }
        }
    }

    #[test]
    fn a_complex_tone_lands_in_its_own_bin() {
        let n = 256usize;
        let fft = Fft::new(n);
        let (mut re, mut im) = (vec![0.0f32; n], vec![0.0f32; n]);
        for i in 0..n {
            let a = std::f32::consts::TAU * 19.0 * i as f32 / n as f32;
            re[i] = a.cos();
            im[i] = a.sin();
        }
        fft.forward(&mut re, &mut im);
        for k in 0..n {
            let magnitude = (re[k] * re[k] + im[k] * im[k]).sqrt();
            let expected = if k == 19 { n as f32 } else { 0.0 };
            assert!((magnitude - expected).abs() < 1e-2, "bin {} reads {}", k, magnitude);
        }
    }
}