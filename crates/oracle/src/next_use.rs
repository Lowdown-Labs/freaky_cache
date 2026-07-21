pub fn next_use(seq: &[u32]) -> Vec<u64> {
    let n = seq.len();
    let mut nxt = vec![u64::MAX; n];
    let mut last: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
    for i in (0..n).rev() {
        let v = seq[i];
        if let Some(&j) = last.get(&v) {
            nxt[i] = j as u64;
        }
        last.insert(v, i);
    }
    nxt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_next_occurrence_index() {
        let nxt = next_use(&[1, 2, 1, 3, 1]);
        assert_eq!(nxt, vec![2, u64::MAX, 4, u64::MAX, u64::MAX]);
    }

    #[test]
    fn empty_and_singleton() {
        assert_eq!(next_use(&[]), Vec::<u64>::new());
        assert_eq!(next_use(&[7]), vec![u64::MAX]);
    }
}
