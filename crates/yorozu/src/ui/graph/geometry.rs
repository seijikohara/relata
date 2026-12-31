//! The lines of the relationships, and the area that the picture shows.

use std::collections::HashMap;

use super::layout::Spot;

/// The radius of a node in points without the zoom.
pub const RADIUS: f32 = 32.;
/// The space between two lines of the same two nodes, in points.
const LINE_GAP: f32 = 30.;
/// The space between the circles of two relationships from a node to itself.
const LOOP_GAP: f32 = 16.;
/// The radius of the smallest circle of a relationship from a node to itself.
const LOOP_RADIUS: f32 = 22.;
/// How much of the radius is between the edge of a node and the center of the circle.
const LOOP_DISTANCE: f32 = 0.6;
/// The smallest and the largest scale of an arrowhead. An arrowhead is visible in a small
/// picture, and does not cover a small node.
const ARROW_SCALES: (f32, f32) = (0.6, 1.2);
/// The length of an arrowhead in points.
const ARROW_LENGTH: f32 = 10.;
/// Half of the width of an arrowhead in points.
const ARROW_HALF_WIDTH: f32 = 4.5;

/// The line of a relationship. The unit is a point without the zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    /// A curve with a control point. The points of a straight line are in one row.
    Curve { from: Spot, control: Spot, to: Spot },
    /// A circle from a node to itself.
    Loop { center: Spot, radius: f32 },
}

/// The edge of a node. The unit is a point on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub center: Spot,
    pub radius: f32,
}

/// How far the line of each relationship is from the straight line.
///
/// Several relationships of the same two nodes get different curves, so no line covers
/// another one.
pub fn bends(links: &[(usize, usize)]) -> Vec<f32> {
    let mut totals: HashMap<(usize, usize), usize> = HashMap::new();
    let pair = |(start, end): (usize, usize)| (start.min(end), start.max(end));
    for link in links {
        *totals.entry(pair(*link)).or_default() += 1;
    }
    let mut used: HashMap<(usize, usize), usize> = HashMap::new();
    let bends = links.iter().map(|link| {
        let (start, end) = *link;
        let position = used.entry(pair(*link)).or_default();
        let index = *position as f32;
        *position += 1;
        if start == end {
            return index;
        }
        let total = totals[&pair(*link)] as f32;
        let bend = (index - (total - 1.) / 2.) * LINE_GAP;
        // The left side of a line changes with its direction.
        if start < end { bend } else { -bend }
    });
    bends.collect()
}

/// Returns the line between the edges of two nodes.
pub fn line(start: Spot, end: Spot, is_loop: bool, bend: f32) -> Line {
    if is_loop {
        let radius = LOOP_RADIUS + bend * LOOP_GAP;
        return Line::Loop {
            center: Spot {
                x: start.x,
                y: start.y - RADIUS - radius * LOOP_DISTANCE,
            },
            radius,
        };
    }
    let (x, y) = (end.x - start.x, end.y - start.y);
    let length = x.hypot(y).max(1.);
    // The curve reaches half of the distance of its control point.
    let control = Spot {
        x: (start.x + end.x) / 2. - y / length * bend * 2.,
        y: (start.y + end.y) / 2. + x / length * bend * 2.,
    };
    Line::Curve {
        from: toward(start, control, RADIUS),
        control,
        to: toward(end, control, RADIUS),
    }
}

/// Returns the point at a distance from a point in the direction of another point.
fn toward(from: Spot, to: Spot, distance: f32) -> Spot {
    let (x, y) = (to.x - from.x, to.y - from.y);
    let length = x.hypot(y).max(1.);
    Spot {
        x: from.x + x / length * distance,
        y: from.y + y / length * distance,
    }
}

/// Returns the top of the name of a node, relative to the center of the node.
///
/// The name is below its node. It is above the node only if it covers another node below, and
/// covers no node above. `size` is the width and the height of the name, and `distance` is
/// the distance from the center of the node to the name.
pub fn name_top(node: usize, circles: &[Circle], size: (f32, f32), distance: f32) -> f32 {
    let covers = |top: f32| {
        let center = circles[node].center;
        let mut others = circles.iter().enumerate();
        others.any(|(index, circle)| {
            // The distance from the center of the circle to the rectangle of the name.
            let (x, y) = (circle.center.x - center.x, circle.center.y - center.y);
            let beside = (x.abs() - size.0 / 2.).max(0.);
            let over = (top - y).max(y - top - size.1).max(0.);
            index != node && beside.hypot(over) < circle.radius
        })
    };
    let above = -distance - size.1;
    if covers(distance) && !covers(above) {
        above
    } else {
        distance
    }
}

impl Line {
    /// Returns the position of the name.
    pub fn middle(&self) -> Spot {
        match self {
            Self::Curve { from, control, to } => Spot {
                x: (from.x + 2. * control.x + to.x) / 4.,
                y: (from.y + 2. * control.y + to.y) / 4.,
            },
            Self::Loop { center, radius } => Spot {
                x: center.x,
                y: center.y - radius,
            },
        }
    }

    /// Returns the tip and the two other corners of the arrowhead. `zoom` limits the size
    /// of the arrowhead on the screen.
    pub fn arrow(&self, zoom: f32) -> [Spot; 3] {
        let (tip, x, y) = match self {
            Self::Curve { control, to, .. } => (*to, to.x - control.x, to.y - control.y),
            Self::Loop { center, radius } => {
                // The tip is where the circle meets the right side of the node.
                let distance = RADIUS + radius * LOOP_DISTANCE;
                let above =
                    (distance * distance + RADIUS * RADIUS - radius * radius) / (2. * distance);
                let side = (RADIUS * RADIUS - above * above).max(0.).sqrt();
                let below = distance - above;
                let tip = Spot {
                    x: center.x + side,
                    y: center.y + below,
                };
                (tip, -below, side)
            }
        };
        let length = x.hypot(y).max(f32::EPSILON);
        let (x, y) = (x / length, y / length);
        let scale = zoom.clamp(ARROW_SCALES.0, ARROW_SCALES.1) / zoom;
        let (long, wide) = (ARROW_LENGTH * scale, ARROW_HALF_WIDTH * scale);
        let corner = |side: f32| Spot {
            x: tip.x - x * long - y * wide * side,
            y: tip.y - y * long + x * wide * side,
        };
        [tip, corner(1.), corner(-1.)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn distance(first: Spot, second: Spot) -> f32 {
        (first.x - second.x).hypot(first.y - second.y)
    }

    #[test]
    fn several_relationships_have_different_lines() {
        let links = [(0, 1), (1, 0), (0, 1), (2, 3), (4, 4), (4, 4)];
        let bends = bends(&links);
        assert_eq!(bends[3], 0.);
        let (a, b) = (Spot { x: 0., y: 0. }, Spot { x: 200., y: 0. });
        let middles = [
            line(a, b, false, bends[0]).middle(),
            line(b, a, false, bends[1]).middle(),
            line(a, b, false, bends[2]).middle(),
        ];
        assert!(distance(middles[0], middles[1]) > LINE_GAP / 2.);
        assert!(distance(middles[1], middles[2]) > LINE_GAP / 2.);
        assert!(distance(middles[0], middles[2]) > LINE_GAP);
        let loops = [line(a, a, true, bends[4]), line(a, a, true, bends[5])];
        assert_ne!(loops[0], loops[1]);
    }

    /// Returns the top of the name of a node with other nodes at some places around it.
    fn top_beside(others: &[(f32, f32)]) -> f32 {
        let circle = |(x, y): (f32, f32)| Circle {
            center: Spot {
                x: 100. + x,
                y: 100. + y,
            },
            radius: 10.,
        };
        let mut circles: Vec<Circle> = others.iter().map(|place| circle(*place)).collect();
        circles.push(circle((0., 0.)));
        name_top(others.len(), &circles, (60., 20.), 15.)
    }

    /// The tops of a name below and above its node.
    const BELOW: f32 = 15.;
    const ABOVE: f32 = -35.;

    #[test]
    fn a_name_is_below_its_node_if_it_covers_no_other_node() {
        assert_eq!(top_beside(&[]), BELOW);
        assert_eq!(top_beside(&[(0., 50.), (0., -20.), (45., 25.)]), BELOW);
        // The corner of the name is near the circle, and does not touch it.
        assert_eq!(top_beside(&[(38., 43.)]), BELOW);
    }

    #[test]
    fn a_name_is_above_its_node_if_it_covers_a_node_only_below() {
        assert_eq!(top_beside(&[(0., 40.)]), ABOVE);
        assert_eq!(top_beside(&[(-35., 25.), (0., -50.)]), ABOVE);
        assert_eq!(top_beside(&[(36., 41.)]), ABOVE);
    }

    #[test]
    fn a_name_stays_below_its_node_if_it_covers_nodes_at_both_places() {
        assert_eq!(top_beside(&[(0., 40.), (0., -40.)]), BELOW);
        assert_eq!(top_beside(&[(35., 0.), (20., 30.), (-20., -30.)]), BELOW);
    }

    #[test]
    fn a_name_does_not_cover_the_ring_of_another_node() {
        let circle = |y: f32, radius: f32| Circle {
            center: Spot { x: 0., y },
            radius,
        };
        let top = |radius: f32| {
            let circles = [circle(0., 10.), circle(47., radius)];
            name_top(0, &circles, (60., 20.), 15.)
        };
        assert_eq!(top(10.), BELOW);
        assert_eq!(top(14.), ABOVE);
    }

    #[test]
    fn a_line_ends_at_the_edge_of_a_node() {
        let (a, b) = (Spot { x: 0., y: 0. }, Spot { x: 200., y: 0. });
        let straight = line(a, b, false, 0.);
        let Line::Curve { from, to, .. } = straight else {
            panic!("{straight:?} is no curve");
        };
        assert_eq!((from.x, to.x), (RADIUS, 200. - RADIUS));
        let [tip, left, right] = straight.arrow(1.);
        assert_eq!(tip, to);
        assert!(left.x < tip.x && right.x < tip.x);
        assert!((left.y + right.y).abs() < 0.001);
        // The arrowhead stays visible in a small picture.
        let [tip, left, _] = straight.arrow(0.1);
        assert!(((tip.x - left.x) * 0.1 - ARROW_LENGTH * ARROW_SCALES.0).abs() < 0.001);
    }

    #[test]
    fn a_circle_starts_outside_the_node() {
        let a = Spot { x: 0., y: 0. };
        let middle = line(a, a, true, 0.).middle();
        assert!(distance(a, middle) > RADIUS + LOOP_RADIUS);
    }

    #[test]
    fn the_arrowhead_of_a_circle_touches_the_node() {
        let a = Spot { x: 10., y: 20. };
        for bend in [0., 1., 3.] {
            let circle = line(a, a, true, bend);
            let Line::Loop { center, radius } = circle else {
                panic!("{circle:?} is no circle");
            };
            let [tip, left, right] = circle.arrow(1.);
            assert!((distance(tip, a) - RADIUS).abs() < 0.01);
            assert!((distance(tip, center) - radius).abs() < 0.01);
            // The other corners are outside the node.
            assert!(distance(left, a) > RADIUS && distance(right, a) > RADIUS);
        }
    }
}
