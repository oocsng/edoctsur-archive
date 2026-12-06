//! Frame-interval statistics for the autoscroll run.

pub struct FrameStats {
    pub samples: Vec<f64>, // ms between renders
}

impl FrameStats {
    pub fn record(&mut self, ms: f64) {
        self.samples.push(ms);
    }

    /// Nearest-rank percentile, `p` in 0..=1. Empty input gives 0.
    pub fn percentile(&self, p: f64) -> f64 {
        if self.samples.is_empty() {
            return 0.0;
        }
        let mut v = self.samples.clone();
        v.sort_by(f64::total_cmp);
        let rank = (p * v.len() as f64).ceil() as usize;
        v[rank.clamp(1, v.len()) - 1]
    }

    pub fn max(&self) -> f64 {
        self.samples.iter().copied().fold(0.0, f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_of_known_samples() {
        let mut s = FrameStats { samples: vec![] };
        for ms in [10.0, 12.0, 14.0, 16.0, 40.0] {
            s.record(ms);
        }
        assert_eq!(s.percentile(0.5), 14.0);
        assert_eq!(s.max(), 40.0);
    }
}
