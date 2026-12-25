//! What floats or stands in the fluid ([`pulsar_liquids::Solid`]), by the
//! columns of the fluid world it covers.

use fluids_sim::{Hull, HullColumn};
use pulsar_liquids::{Solid, SolidPart};

use crate::ground::to_sim;

/// `solid` over columns of `cell` metres. Its volume stays what it is: a column
/// that a box covers in part has that share of it, spread from the lowest to
/// the highest there.
pub fn hull(solid: &Solid, cell: f64) -> Hull {
    let boxes: Vec<_> = solid.iter().map(Bounds::of).collect();
    let index = |metres: f64| (metres / cell).floor() as i32;
    // The columns between the solid's ends, row by row.
    let [first, last] = [0, 1].map(|end| {
        [0, 1].map(|axis| {
            let ends = boxes.iter().map(|part| index(part.ends[end][axis]));
            if end == 0 { ends.min() } else { ends.max() }.unwrap_or(0)
        })
    });
    let [wide, long] = [0, 1].map(|axis| (last[axis] - first[axis]) as usize + 1);
    let mut columns = vec![(f64::MAX, f64::MIN, 0.0); wide * long];
    for Bounds {
        ends: [low, high],
        volume,
    } in boxes
    {
        // The columns along an axis, and how much of the box is in each.
        let along = |axis: usize| {
            let (low, high) = (low[axis], high[axis]);
            (index(low)..=index(high)).map(move |i| {
                let start = f64::from(i) * cell;
                let within = (high.min(start + cell) - low.max(start)) / (high - low);
                ((i - first[axis]) as usize, within)
            })
        };
        for (y, of_y) in along(1) {
            for (x, of_x) in along(0) {
                let part = volume * of_x * of_y;
                if part > 0.0 {
                    let (bottom, top, sum) = &mut columns[y * wide + x];
                    (*bottom, *top, *sum) = (bottom.min(low[2]), top.max(high[2]), *sum + part);
                }
            }
        }
    }
    let covered = columns
        .into_iter()
        .enumerate()
        .filter(|(_, (.., volume))| *volume > 0.0);
    let columns = covered.map(|(k, (bottom, top, volume))| HullColumn {
        cell: [first[0] + (k % wide) as i32, first[1] + (k / wide) as i32],
        bottom,
        top,
        share: (volume / (cell * cell * (top - bottom))) as f32,
    });
    Hull {
        columns: columns.collect(),
    }
}

/// A [`SolidPart`] as the fluid world has it, from its lowest corner to its
/// highest.
struct Bounds {
    ends: [[f64; 3]; 2],
    volume: f64,
}

impl Bounds {
    fn of(part: &SolidPart) -> Self {
        let [middle, half] = [part.centre, part.half].map(|v| to_sim(v.to_array()));
        Self {
            ends: [-1.0, 1.0].map(|end| [0, 1, 2].map(|axis| middle[axis] + end * half[axis])),
            volume: part.volume,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;

    #[test]
    fn a_hull_has_the_solids_volume_wherever_it_is() {
        let part = |x: f64, y: f64| SolidPart {
            centre: DVec3::new(x, y, -3.3),
            half: DVec3::new(0.5, 0.25, 0.4),
            volume: 0.3,
        };
        let solid = vec![part(0.1, 1.0), part(0.1, 1.5), part(1.17, 1.0)];
        for cell in [0.25, 0.5, 2.0] {
            let hull = hull(&solid, cell);
            let volume: f64 = hull
                .columns
                .iter()
                .map(|column| f64::from(column.share) * (column.top - column.bottom) * cell * cell)
                .sum();
            assert!((volume - 0.9).abs() < 1.0e-5, "{cell}: {volume}");
            assert!(hull.columns.iter().all(|column| column.share <= 1.0));
            assert!(hull.columns.iter().all(|c| c.bottom >= 0.75 && c.top <= 1.75));
        }
        assert!(hull(&Vec::new(), 0.5).columns.is_empty());
    }
}
