pub(crate) const STEP: u64 = 0x9e3779b97f4a7c15;

pub(crate) fn mix(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
    value ^ (value >> 31)
}

pub(crate) fn fraction(value: u64) -> f64 {
    (value >> 11) as f64 / (1_u64 << 53) as f64
}

pub struct SplitMix64(u64);

impl SplitMix64 {
    pub fn at(seed: u64, index: usize) -> Self {
        Self(seed.wrapping_add(STEP.wrapping_mul(index as u64)))
    }

    pub fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(STEP);
        fraction(mix(self.0))
    }

    pub fn range(&mut self, [low, high]: [f64; 2]) -> f64 {
        low + (high - low) * self.unit()
    }
}
