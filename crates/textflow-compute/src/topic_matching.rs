//! Shared assignment for topic stability and comparisons between archived runs.

const LIMIT: usize = 32;

/// Maximize total similarity, returning the assigned column for each row.
/// Missing, nonpositive and nonfinite entries do not indicate an association.
/// Ties are resolved deterministically in input order. Matrices exceeding the
/// model limit (32 topics on either side) are rejected as entirely unmatched.
pub fn match_topics(scores: &[Vec<f64>]) -> Vec<Option<usize>> {
    let mut result = vec![None; scores.len()];
    if scores.len() > LIMIT || scores.iter().any(|row| row.len() > LIMIT) {
        return result;
    }
    let size = scores
        .len()
        .max(scores.iter().map(Vec::len).max().unwrap_or(0));
    let score = |i: usize, j: usize| {
        scores
            .get(i - 1)
            .and_then(|row| row.get(j - 1))
            .copied()
            .filter(|x| x.is_finite() && *x > 0.)
            .unwrap_or(0.)
    };
    // Zero padding extends any partial assignment to a perfect matching of
    // equal weight. Run the Hungarian algorithm on negated similarities. The
    // extra row/column at index zero is a sentinel for the augmenting path.
    let scale = if scores
        .iter()
        .flatten()
        .any(|&s| s.is_finite() && s > f64::MAX / 128.)
    {
        128.
    } else {
        1.
    };
    let mut u = [0.; LIMIT + 1];
    let mut v = [0.; LIMIT + 1];
    let mut owner = [0; LIMIT + 1];
    let mut path = [0; LIMIT + 1];
    for i in 1..=size {
        owner[0] = i;
        let mut used = [false; LIMIT + 1];
        let mut slack = [f64::INFINITY; LIMIT + 1];
        let mut col = 0;
        loop {
            used[col] = true;
            let row = owner[col];
            let mut delta = f64::INFINITY;
            let mut next = 0;
            for j in 1..=size {
                if used[j] {
                    continue;
                }
                let cost = -score(row, j) / scale - u[row] - v[j];
                if cost < slack[j] {
                    slack[j] = cost;
                    path[j] = col;
                }
                if slack[j] < delta {
                    delta = slack[j];
                    next = j;
                }
            }
            for j in 0..=size {
                if used[j] {
                    u[owner[j]] += delta;
                    v[j] -= delta;
                } else {
                    slack[j] -= delta;
                }
            }
            col = next;
            if owner[col] == 0 {
                break;
            }
        }
        while col != 0 {
            let prev = path[col];
            owner[col] = owner[prev];
            col = prev;
        }
    }
    for (j, &i) in owner.iter().enumerate().take(size + 1).skip(1) {
        if score(i, j) > 0. {
            result[i - 1] = Some(j - 1);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximizes_total_instead_of_greedy_and_respects_permutations() {
        assert_eq!(
            match_topics(&[vec![0.9, 0.8], vec![0.7, 0.1]]),
            [Some(1), Some(0)]
        );
        assert_eq!(
            match_topics(&[vec![0., 0., 1.], vec![1., 0., 0.], vec![0., 1., 0.]]),
            [Some(2), Some(0), Some(1)]
        );
        assert_eq!(
            match_topics(&[vec![1.; 2], vec![1.; 2]]),
            [Some(0), Some(1)]
        );
    }

    #[test]
    fn allows_unmatched_rows_and_columns_but_never_forces_an_invalid_link() {
        assert!(match_topics(&[]).is_empty());
        assert_eq!(match_topics(&[vec![], vec![]]), [None, None]);
        assert_eq!(
            match_topics(&[vec![0.2], vec![], vec![0.4]]),
            [None, None, Some(0)]
        );
        assert_eq!(
            match_topics(&[vec![0., -0.3, f64::INFINITY], vec![f64::NAN, 0., 0.5]]),
            [None, Some(2)]
        );
        assert_eq!(
            match_topics(&[vec![f64::MAX, 1.], vec![f64::MAX, 4.]]),
            [Some(0), Some(1)]
        );
        assert_eq!(match_topics(&[vec![1.; LIMIT + 1]]), [None]);
        assert_eq!(
            match_topics(&vec![vec![1.]; LIMIT + 1]),
            vec![None; LIMIT + 1]
        );
        assert_eq!(
            match_topics(&vec![vec![1.; LIMIT]; LIMIT]),
            (0..LIMIT).map(Some).collect::<Vec<_>>()
        );
    }

    #[test]
    fn agrees_with_all_permutations_on_small_integer_matrices() {
        let orders = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        for mut mask in 0..3u32.pow(9) {
            let mut matrix = vec![vec![0.; 3]; 3];
            for s in matrix.iter_mut().flatten() {
                *s = f64::from(mask % 3);
                mask /= 3;
            }
            let assigned = match_topics(&matrix);
            let score: f64 = assigned
                .iter()
                .enumerate()
                .map(|(i, j)| j.map_or(0., |j| matrix[i][j]))
                .sum();
            for columns in orders {
                assert!(
                    score >= matrix[0][columns[0]] + matrix[1][columns[1]] + matrix[2][columns[2]]
                );
            }
            for (i, j) in assigned.iter().enumerate() {
                if let Some(j) = j {
                    assert!(matrix[i][*j] > 0.);
                    assert!(!assigned[..i].contains(&Some(*j)));
                }
            }
        }
    }
}
