//! What floats or stands in the fluid ([`pulsar_liquids::Solid`]), by the
//! columns of the fluid world it covers.

use fluids_sim::{Cell, Hull, HullColumn};
use pulsar_liquids::Solid;

use crate::globes::Globes;

/// `solid` over the columns of the ground it is on. Its volume stays what it
/// is: a column that a box covers in part has that share of it, spread from
/// the lowest to the highest there.
pub fn hull(solid: &Solid, cell: f64, globes: &Globes) -> Hull {
    // What of a box is in a column: from where to where, and its volume.
    let mut parts: Vec<(Cell, [f64; 2], f64)> = Vec::new();
    for part in solid {
        let (spot, reach) = globes.box_at(part.centre, part.half);
        let [low, high] = [-1.0, 1.0].map(|end| [0, 1, 2].map(|axis| spot.at[axis] + end * reach[axis]));
        let ball = spot.land.on_ball().and_then(|(ball, _)| globes.get(ball));
        // The columns along an axis, and how much of the box is in each.
        let along = |axis: usize| {
            let (low, high) = (low[axis], high[axis]);
            let index = |metres: f64| (metres / cell).floor() as i32;
            (index(low)..=index(high)).map(move |i| {
                let start = f64::from(i) * cell;
                (i, (high.min(start + cell) - low.max(start)) / (high - low))
            })
        };
        for (y, of_y) in along(1) {
            for (x, of_x) in along(0) {
                let volume = part.volume * of_x * of_y;
                if volume > 0.0 {
                    let cell = Cell { land: spot.land, x, y };
                    let cell = ball.map_or(cell, |globe| globe.ball.nearest_column(cell));
                    parts.push((cell, [low[2], high[2]], volume));
                }
            }
        }
    }
    parts.sort_unstable_by_key(|(cell, ..)| (cell.land, cell.y, cell.x));
    let columns = parts.chunk_by(|a, b| a.0 == b.0).map(|parts| {
        let bottom = parts.iter().fold(f64::MAX, |low, (_, ends, _)| low.min(ends[0]));
        let top = parts.iter().fold(f64::MIN, |high, (_, ends, _)| high.max(ends[1]));
        let volume: f64 = parts.iter().map(|(.., volume)| volume).sum();
        HullColumn {
            cell: parts[0].0,
            bottom,
            top,
            share: (volume / (cell * cell * (top - bottom))) as f32,
        }
    });
    Hull {
        columns: columns.collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::DVec3;
    use pulsar_liquids::SolidPart;

    #[test]
    fn a_hull_has_the_solids_volume_wherever_it_is() {
        let part = |x: f64, y: f64| SolidPart {
            centre: DVec3::new(x, y, -3.3),
            half: DVec3::new(0.5, 0.25, 0.4),
            volume: 0.3,
        };
        let solid = vec![part(0.1, 1.0), part(0.1, 1.5), part(1.17, 1.0)];
        for cell in [0.25, 0.5, 2.0] {
            let hull = hull(&solid, cell, &Globes::default());
            let volume: f64 = hull
                .columns
                .iter()
                .map(|column| f64::from(column.share) * (column.top - column.bottom) * cell * cell)
                .sum();
            assert!((volume - 0.9).abs() < 1.0e-5, "{cell}: {volume}");
            assert!(hull.columns.iter().all(|column| column.share <= 1.0));
            assert!(hull.columns.iter().all(|c| c.bottom >= 0.75 && c.top <= 1.75));
        }
        assert!(hull(&Vec::new(), 0.5, &Globes::default()).columns.is_empty());
    }
}
