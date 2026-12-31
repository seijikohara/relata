//! Finds a position for each node of a graph.
//!
//! The nodes repel each other, and a relationship pulls its two nodes together. The
//! function has no random numbers, so the same graph always gets the same picture.

/// A position in the picture without the zoom.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
}

/// The parts of a graph that change the positions.
#[derive(Clone, Debug, Default)]
pub struct Shape {
    /// The known positions. The function moves only the nodes without one.
    pub spots: Vec<Option<Spot>>,
    /// The positions of the two nodes of each relationship.
    pub links: Vec<(usize, usize)>,
}

/// The typical distance of two connected nodes in points. Nodes with many neighbors have
/// longer lines.
pub const LINK_LENGTH: f32 = 170.;
/// The smallest distance of two nodes in points. It is larger than a node.
pub const MIN_DISTANCE: f32 = 84.;
/// The number of steps for a small graph. More steps change the picture only a little.
const STEPS: usize = 300;
/// The number of steps for a large graph. The time grows with the square of the nodes.
const FEW_STEPS: usize = 120;
/// The number of nodes from which a graph is large.
const MANY_NODES: usize = 200;
/// The longest move in the first step, in points.
const FIRST_MOVE: f32 = 240.;
/// The pull to the center. The parts of a graph without connections stay close with it. The
/// vertical pull is stronger, because the area on the screen is wide.
const GRAVITY: Spot = Spot { x: 0.1, y: 0.8 };
/// How much two nodes repel each other. A larger number makes the picture larger, and the
/// texts smaller. Two nodes alone still have space for the name of their relationship.
const REPULSION: f32 = 0.5;
/// The number of passes that separate nodes which are too close.
const SEPARATION_PASSES: usize = 40;
/// The angle between two nodes of the first spiral, in radians. The golden angle gives
/// each node its own direction.
const GOLDEN_ANGLE: f32 = 2.399_963;

impl Spot {
    fn minus(self, other: Self) -> Self {
        Self {
            x: self.x - other.x,
            y: self.y - other.y,
        }
    }

    fn plus(self, other: Self, factor: f32) -> Self {
        Self {
            x: self.x + other.x * factor,
            y: self.y + other.y * factor,
        }
    }

    pub fn length(self) -> f32 {
        self.x.hypot(self.y)
    }
}

/// Returns a position for each node.
pub fn arrange(shape: &Shape) -> Vec<Spot> {
    let mut spots = start(shape);
    let count = spots.len();
    let is_free: Vec<bool> = shape.spots.iter().map(Option::is_none).collect();
    let steps = if count < MANY_NODES { STEPS } else { FEW_STEPS };
    let mut moves = vec![Spot::default(); count];
    for step in 0..steps {
        moves.fill(Spot::default());
        repel(&spots, &mut moves);
        for (start, end) in &shape.links {
            let delta = spots[*end].minus(spots[*start]);
            let pull = delta.length() / LINK_LENGTH;
            moves[*start] = moves[*start].plus(delta, pull);
            moves[*end] = moves[*end].plus(delta, -pull);
        }
        // Later steps move the nodes less, so the picture comes to rest.
        let limit = FIRST_MOVE * (1. - step as f32 / steps as f32);
        for ((spot, change), is_free) in spots.iter_mut().zip(&moves).zip(&is_free) {
            let change = Spot {
                x: change.x - spot.x * GRAVITY.x,
                y: change.y - spot.y * GRAVITY.y,
            };
            let length = change.length();
            if *is_free && length > 0. {
                *spot = spot.plus(change, length.min(limit) / length);
            }
        }
    }
    separate(&mut spots, &is_free);
    spots
}

/// Places the new nodes on a spiral. A new node starts near a neighbor with a position.
fn start(shape: &Shape) -> Vec<Spot> {
    let spots = shape.spots.iter().enumerate();
    let spots = spots.map(|(index, spot)| {
        spot.unwrap_or_else(|| {
            let neighbor = shape.links.iter().find_map(|(start, end)| {
                let other = match index {
                    index if index == *start => *end,
                    index if index == *end => *start,
                    _ => return None,
                };
                shape.spots[other]
            });
            let angle = index as f32 * GOLDEN_ANGLE;
            let radius = match neighbor {
                Some(_) => LINK_LENGTH,
                None => MIN_DISTANCE * (index as f32 + 0.5).sqrt(),
            };
            let direction = Spot {
                x: angle.cos(),
                y: angle.sin(),
            };
            neighbor.unwrap_or_default().plus(direction, radius)
        })
    });
    spots.collect()
}

/// Adds the force between every two nodes.
fn repel(spots: &[Spot], moves: &mut [Spot]) {
    const STRENGTH: f32 = REPULSION * LINK_LENGTH * LINK_LENGTH;
    for first in 0..spots.len() {
        let spot = spots[first];
        let mut sum = Spot::default();
        for (other, change) in spots[first + 1..].iter().zip(&mut moves[first + 1..]) {
            let (x, y) = (spot.x - other.x, spot.y - other.y);
            // Two nodes at the same place would have an infinite force.
            let force = STRENGTH / (x * x + y * y).max(1.);
            sum.x += x * force;
            sum.y += y * force;
            change.x -= x * force;
            change.y -= y * force;
        }
        moves[first] = moves[first].plus(sum, 1.);
    }
}

/// Moves nodes apart that cover each other.
fn separate(spots: &mut [Spot], is_free: &[bool]) {
    for _ in 0..SEPARATION_PASSES {
        let mut has_moved = false;
        for first in 0..spots.len() {
            for second in first + 1..spots.len() {
                let mut delta = spots[second].minus(spots[first]);
                let mut distance = delta.length();
                if distance >= MIN_DISTANCE || !(is_free[first] || is_free[second]) {
                    continue;
                }
                if distance < 1. {
                    delta = Spot { x: 1., y: 0. };
                    distance = 1.;
                }
                has_moved = true;
                let gap = (MIN_DISTANCE - distance) / distance;
                let share = if is_free[first] && is_free[second] {
                    0.5
                } else {
                    1.
                };
                if is_free[first] {
                    spots[first] = spots[first].plus(delta, -gap * share);
                }
                if is_free[second] {
                    spots[second] = spots[second].plus(delta, gap * share);
                }
            }
        }
        if !has_moved {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn shape(nodes: usize, links: impl IntoIterator<Item = (usize, usize)>) -> Shape {
        Shape {
            spots: vec![None; nodes],
            links: links.into_iter().collect(),
        }
    }

    fn smallest_distance(spots: &[Spot]) -> f32 {
        let mut smallest = f32::MAX;
        for (index, spot) in spots.iter().enumerate() {
            for other in &spots[index + 1..] {
                smallest = smallest.min(spot.minus(*other).length());
            }
        }
        smallest
    }

    #[test]
    fn the_same_graph_has_the_same_positions() {
        let shape = shape(30, (1..30).map(|node| (node / 2, node)));
        assert_eq!(arrange(&shape), arrange(&shape));
    }

    #[test]
    fn a_large_graph_is_fast_and_has_no_covered_nodes() {
        let links = (0..1_000).map(|link| (link * 7 % 500, link * 13 % 499));
        let shape = shape(500, links);
        let start = Instant::now();
        let spots = arrange(&shape);
        let elapsed = start.elapsed();
        assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
        assert!(
            spots
                .iter()
                .all(|spot| spot.x.is_finite() && spot.y.is_finite())
        );
        // The passes end before every distance is perfect. A node has 64 points.
        assert!(
            smallest_distance(&spots) > 64.,
            "{}",
            smallest_distance(&spots)
        );
    }

    #[test]
    fn connected_nodes_are_closer_than_the_others() {
        // Two triangles without a connection.
        let links = [(0, 1), (1, 2), (2, 0), (3, 4), (4, 5), (5, 3)];
        let spots = arrange(&shape(6, links));
        let distance = |first: usize, second: usize| spots[first].minus(spots[second]).length();
        assert!(distance(0, 1) < distance(0, 3));
        assert!(distance(0, 3) < 10. * LINK_LENGTH);
    }

    #[test]
    fn a_picture_is_wider_than_high() {
        // One node with 8 neighbors, and each neighbor has one more.
        let links = (1..9).flat_map(|node| [(0, node), (node, node + 8)]);
        let spots = arrange(&shape(17, links));
        let size = |axis: fn(&Spot) -> f32| {
            let values = || spots.iter().map(axis);
            values().fold(f32::MIN, f32::max) - values().fold(f32::MAX, f32::min)
        };
        let (width, height) = (size(|spot| spot.x), size(|spot| spot.y));
        assert!(width > 1.2 * height, "{width} x {height}");
    }

    #[test]
    fn known_positions_do_not_change() {
        let known = Spot { x: 50., y: -20. };
        let mut shape = shape(4, [(0, 1), (0, 2), (0, 3)]);
        shape.spots[0] = Some(known);
        shape.spots[1] = Some(Spot { x: 50., y: 180. });
        let spots = arrange(&shape);
        assert_eq!((spots[0], Some(spots[1])), (known, shape.spots[1]));
        assert!(spots[2].minus(known).length() < 3. * LINK_LENGTH);
        assert!(smallest_distance(&spots) > 64.);
    }

    #[test]
    fn a_graph_can_be_empty_or_have_one_node() {
        assert!(arrange(&Shape::default()).is_empty());
        let spots = arrange(&shape(1, [(0, 0)]));
        assert!(spots[0].length() < LINK_LENGTH);
    }
}
