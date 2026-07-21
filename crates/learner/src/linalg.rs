pub fn solve_spd(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    let mut m: Vec<Vec<f64>> = a.to_vec();
    let mut y = b.to_vec();
    for col in 0..n {
        let mut piv = col;
        let mut best = m[col][col].abs();
        for (r, row) in m.iter().enumerate().skip(col + 1) {
            if row[col].abs() > best {
                best = row[col].abs();
                piv = r;
            }
        }
        if best < 1e-12 {
            return None;
        }
        m.swap(col, piv);
        y.swap(col, piv);

        for r in (col + 1)..n {
            let f = m[r][col] / m[col][col];
            let (top, bottom) = m.split_at_mut(r);
            let pivot_row = &top[col];
            let target_row = &mut bottom[0];
            for (tc, pc) in target_row.iter_mut().zip(pivot_row.iter()).skip(col) {
                *tc -= f * pc;
            }
            y[r] -= f * y[col];
        }
    }

    let mut x = vec![0.0; n];
    for col in (0..n).rev() {
        let mut s = y[col];
        for c in (col + 1)..n {
            s -= m[col][c] * x[c];
        }
        x[col] = s / m[col][col];
    }
    Some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solves_2x2() {
        let a = vec![vec![2.0, 1.0], vec![1.0, 3.0]];
        let x = solve_spd(&a, &[3.0, 5.0]).unwrap();
        assert!((x[0] - 0.8).abs() < 1e-9, "x0={}", x[0]);
        assert!((x[1] - 1.4).abs() < 1e-9, "x1={}", x[1]);
    }

    #[test]
    fn identity_returns_b() {
        let a = vec![
            vec![1.0, 0.0, 0.0],
            vec![0.0, 1.0, 0.0],
            vec![0.0, 0.0, 1.0],
        ];
        let x = solve_spd(&a, &[7.0, -2.0, 3.5]).unwrap();
        assert_eq!(x, vec![7.0, -2.0, 3.5]);
    }

    #[test]
    fn singular_is_none() {
        let a = vec![vec![1.0, 2.0], vec![2.0, 4.0]];
        assert!(solve_spd(&a, &[1.0, 2.0]).is_none());
    }
}
