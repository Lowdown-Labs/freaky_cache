pub(crate) fn xorshift(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    x.wrapping_mul(0x2545F4914F6CDD1D)
}

pub(crate) fn unit(state: &mut u64) -> f64 {
    (xorshift(state) >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_in_range() {
        let mut a = 0x1234_5678u64 | 1;
        let mut b = 0x1234_5678u64 | 1;
        for _ in 0..1000 {
            let x = unit(&mut a);
            assert!((0.0..1.0).contains(&x));
            assert_eq!(x, unit(&mut b), "same seed -> same sequence");
        }
    }
}
