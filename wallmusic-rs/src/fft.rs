//! In-place radix-2 FFT (no dependency), magnitude spectrum of a Hann-windowed block.
pub struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Fft {
    pub fn new(n: usize) -> Fft {
        let cos = (0..n / 2).map(|k| (2.0 * std::f32::consts::PI * k as f32 / n as f32).cos()).collect();
        let sin = (0..n / 2).map(|k| -(2.0 * std::f32::consts::PI * k as f32 / n as f32).sin()).collect();
        let window = (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos()).collect();
        Fft { n, cos, sin, window, re: vec![0.0; n], im: vec![0.0; n] }
    }

    /// Fills `out` (n/2+1 bins) with |X[k]|.
    pub fn magnitudes(&mut self, input: &[f32], out: &mut [f32]) {
        let n = self.n;
        let bits = n.trailing_zeros();
        for i in 0..n {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            self.re[j] = input[i] * self.window[i];
            self.im[j] = 0.0;
        }
        let mut size = 2;
        while size <= n {
            let half = size / 2;
            let step = n / size;
            for start in (0..n).step_by(size) {
                for k in 0..half {
                    let (c, s) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let tr = self.re[b] * c - self.im[b] * s;
                    let ti = self.re[b] * s + self.im[b] * c;
                    self.re[b] = self.re[a] - tr;
                    self.im[b] = self.im[a] - ti;
                    self.re[a] += tr;
                    self.im[a] += ti;
                }
            }
            size *= 2;
        }
        for k in 0..=n / 2 {
            out[k] = (self.re[k] * self.re[k] + self.im[k] * self.im[k]).sqrt();
        }
    }
}
