//! Distances for the plotted coordinates and the original sparse, L2-normalized
//! input. Model vectors have norm one. Arithmetic centroids usually do not.
use crate::features::spherical::Row;
use crate::tuning::EvaluationDistance as Metric;
use foldhash::HashMap;

#[derive(Clone, Copy)]
pub(super) enum Point<'a> {
    Plane(f64, f64),
    Vector(&'a [(usize, f64)], f64),
}

fn angular(dot: f64, a: f64, b: f64) -> f64 {
    if a == 0. || b == 0. {
        // A point at the projection origin has no preferred direction.
        if a == b { 0. } else { 1. }
    } else {
        1. - (dot / (a * b)).clamp(-1., 1.)
    }
}

impl Point<'_> {
    pub fn distance(self, other: Self, metric: Metric) -> f64 {
        match (self, other) {
            (Self::Plane(ax, ay), Self::Plane(bx, by)) => {
                let (dx, dy) = (ax - bx, ay - by);
                match metric {
                    Metric::Euclidean => (dx * dx + dy * dy).sqrt(),
                    Metric::Manhattan => dx.abs() + dy.abs(),
                    Metric::Cosine => angular(ax * bx + ay * by, ax.hypot(ay), bx.hypot(by)),
                }
            }
            (Self::Vector(a, u), Self::Vector(b, v)) => {
                // A merge of sorted column indices, never an allocation per pair.
                let (mut i, mut j, mut total) = (0, 0, 0.);
                if metric == Metric::Cosine {
                    while let (Some(&(x, p)), Some(&(y, q))) = (a.get(i), b.get(j)) {
                        if x == y {
                            total += p * q;
                        }
                        i += usize::from(x <= y);
                        j += usize::from(y <= x);
                    }
                    return angular(total, u, v);
                }
                while i < a.len() || j < b.len() {
                    let d = match (a.get(i), b.get(j)) {
                        (Some(&(x, p)), Some(&(y, q))) if x == y => {
                            i += 1;
                            j += 1;
                            p - q
                        }
                        (Some(&(x, p)), Some(&(y, _))) if x < y => {
                            i += 1;
                            p
                        }
                        (Some(&(_, p)), None) => {
                            i += 1;
                            p
                        }
                        (_, Some(&(_, q))) => {
                            j += 1;
                            q
                        }
                        (None, None) => break,
                    };
                    total += if metric == Metric::Manhattan {
                        d.abs()
                    } else {
                        d * d
                    };
                }
                if metric == Metric::Manhattan {
                    total
                } else {
                    total.sqrt()
                }
            }
            _ => unreachable!("one evaluation never mixes spaces"),
        }
    }
}

#[derive(Default)]
pub(super) struct Sum {
    count: usize,
    x: f64,
    y: f64,
    values: HashMap<usize, f64>,
}

impl Sum {
    pub fn add(&mut self, p: Point<'_>) {
        self.count += 1;
        match p {
            Point::Plane(x, y) => {
                self.x += x;
                self.y += y;
            }
            Point::Vector(row, _) => {
                for &(i, w) in row {
                    *self.values.entry(i).or_default() += w;
                }
            }
        }
    }

    pub fn finish(self) -> Mean {
        let n = self.count as f64;
        let mut row = self
            .values
            .into_iter()
            .map(|(i, v)| (i, v / n))
            .collect::<Row>();
        row.sort_unstable_by_key(|&(i, _)| i);
        let norm = row.iter().map(|&(_, v)| v * v).sum::<f64>().sqrt();
        Mean {
            count: self.count,
            xy: (self.x / n, self.y / n),
            row,
            norm,
        }
    }
}

pub(super) struct Mean {
    pub count: usize,
    xy: (f64, f64),
    row: Row,
    norm: f64,
}
impl Mean {
    pub fn point(&self) -> Point<'_> {
        if self.row.is_empty() {
            Point::Plane(self.xy.0, self.xy.1)
        } else {
            Point::Vector(&self.row, self.norm)
        }
    }
    pub fn row(&self) -> &[(usize, f64)] {
        &self.row
    }
    pub fn norm(&self) -> f64 {
        self.norm
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_merge_matches_dense_distance_and_uses_centroid_norm() {
        let a = Point::Vector(&[(1, 0.6), (3, 0.8)], 1.);
        let b = Point::Vector(&[(1, 0.6), (2, 0.8)], 1.);
        assert!((a.distance(b, Metric::Cosine) - 0.64).abs() < 1e-12);
        assert!((a.distance(b, Metric::Euclidean) - 1.28f64.sqrt()).abs() < 1e-12);
        assert!((b.distance(a, Metric::Manhattan) - 1.6).abs() < 1e-12);
        let mut sum = Sum::default();
        sum.add(a);
        sum.add(b);
        let mean = sum.finish();
        assert!((mean.point().distance(a, Metric::Cosine) - (1. - 0.68f64.sqrt())).abs() < 1e-12);
        assert_eq!(a.distance(a, Metric::Manhattan), 0.);
        assert_eq!(
            Point::Plane(0., 0.).distance(Point::Plane(0., 0.), Metric::Cosine),
            0.
        );
    }
}
