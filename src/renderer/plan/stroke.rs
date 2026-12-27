//! A stroked path as polygon edges. Each segment is a rectangle, with a
//! miter or bevel filling the wedge on the outside of each turn. All are
//! wound the same way, so where they overlap the stroke is covered once.

/// Miters longer than this many stroke widths are cut to bevels, as SVG's
/// default `stroke-miterlimit` cuts them.
pub(super) const MITER_LIMIT: f32 = 4.0;

/// Appends the edges of `points` stroked `half_width` either side, butt ended,
/// to `edges`. Coincident points are skipped.
pub(super) fn stroke_edges(
    points: impl IntoIterator<Item = [f32; 2]>,
    half_width: f32,
    edges: &mut Vec<[f32; 4]>,
) {
    let mut points = points.into_iter();
    let Some(mut from) = points.next() else {
        return;
    };
    let mut previous = None;
    for to in points {
        let ([x0, y0], [x1, y1]) = (from, to);
        let length = ((x1 - x0) * (x1 - x0) + (y1 - y0) * (y1 - y0)).sqrt();
        if length <= f32::EPSILON {
            continue;
        }
        let direction = [(x1 - x0) / length, (y1 - y0) / length];
        let [nx, ny] = normal(direction, half_width);
        let (left, right) = if let Some(before) = previous {
            push_join(from, before, direction, half_width, edges)
        } else {
            let (left, right) = ([x0 + nx, y0 + ny], [x0 - nx, y0 - ny]);
            push_edge(right, left, edges);
            (left, right)
        };
        // Keep both sides last, including any that round to a point. The
        // next miter can extend either side to its tip.
        edges.push([left[0], left[1], x1 + nx, y1 + ny]);
        edges.push([x1 - nx, y1 - ny, right[0], right[1]]);
        previous = Some(direction);
        from = to;
    }
    if let Some(direction) = previous {
        let [x, y] = from;
        let [nx, ny] = normal(direction, half_width);
        push_edge([x + nx, y + ny], [x - nx, y - ny], edges);
    }
}

fn normal([dx, dy]: [f32; 2], half_width: f32) -> [f32; 2] {
    [-dy * half_width, dx * half_width]
}

/// Each side of the wedge from the corner to an outer vertex runs along
/// half a rectangle cap in the opposite direction. Those two halves cancel
/// exactly. Keep the inner halves, including their overlap on sharp turns.
/// Return where the two sides of the outgoing segment start.
fn push_join(
    corner: [f32; 2],
    before: [f32; 2],
    after: [f32; 2],
    half_width: f32,
    edges: &mut Vec<[f32; 4]>,
) -> ([f32; 2], [f32; 2]) {
    let incoming = edges.len() - 2;
    let [x, y] = corner;
    let [ax, ay] = normal(before, half_width);
    let [bx, by] = normal(after, half_width);
    let (a0, a1) = ([x + ax, y + ay], [x - ax, y - ay]);
    let (b0, b1) = ([x + bx, y + by], [x - bx, y - by]);
    let turn = before[0] * after[1] - before[1] * after[0];
    if turn.abs() < 1e-6 {
        // No wedge on a straight line or reversal: keep both caps.
        push_edge(a0, a1, edges);
        push_edge(b1, b0, edges);
        return (b0, b1);
    }
    let (outer_start, outer_end, side) = if turn > 0.0 {
        push_edge(a0, corner, edges);
        push_edge(corner, b0, edges);
        (b1, a1, -1.0)
    } else {
        push_edge(corner, a1, edges);
        push_edge(b1, corner, edges);
        (a0, b0, 1.0)
    };
    // The miter is 1 / sin(half the angle between the segments) widths long.
    let cos_angle = -(before[0] * after[0] + before[1] * after[1]);
    let sin_half = ((1.0 - cos_angle) * 0.5).max(0.0).sqrt();
    let bisector = [(ax + bx) * side, (ay + by) * side];
    let bisector_length = (bisector[0] * bisector[0] + bisector[1] * bisector[1]).sqrt();
    if sin_half > 1e-6 && 1.0 / sin_half <= MITER_LIMIT && bisector_length > 0.0 {
        let reach = half_width / (bisector_length * sin_half);
        let tip = [x + bisector[0] * reach, y + bisector[1] * reach];
        // The two outer sides meet at the tip. Extend them to their
        // intersection instead of tiling two extra collinear edges.
        if turn > 0.0 {
            edges[incoming + 1][..2].copy_from_slice(&tip);
            (b0, tip)
        } else {
            edges[incoming][2..].copy_from_slice(&tip);
            (tip, b1)
        }
    } else {
        push_edge(outer_start, outer_end, edges);
        (b0, b1)
    }
}

fn push_edge(a: [f32; 2], b: [f32; 2], edges: &mut Vec<[f32; 4]>) {
    if a != b {
        edges.push([a[0], a[1], b[0], b[1]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The winding of `edges` around `point`, by a ray to the right.
    fn winding(edges: &[[f32; 4]], [px, py]: [f32; 2]) -> i32 {
        edges
            .iter()
            .filter(|&&[_, ay, _, by]| (ay <= py) != (by <= py))
            .map(|&[ax, ay, bx, by]| {
                let x = ax + (py - ay) / (by - ay) * (bx - ax);
                match (x > px, by > ay) {
                    (true, true) => 1,
                    (true, false) => -1,
                    _ => 0,
                }
            })
            .sum()
    }

    #[test]
    fn a_right_angle_is_mitered_and_wound_like_its_segments() {
        let mut edges = Vec::new();
        // Right, then down: the outside of the turn is up and right.
        stroke_edges([[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], 2.0, &mut edges);
        let inside = winding(&edges, [5.0, 0.5]);
        assert_ne!(inside, 0);
        // The miter's corner, which butt-ended rectangles leave empty.
        assert_eq!(winding(&edges, [11.5, -1.5]).signum(), inside.signum());
        assert_eq!(winding(&edges, [12.5, -2.5]), 0, "past the miter tip");
    }

    #[test]
    fn a_sharp_turn_past_the_limit_is_beveled() {
        let mut edges = Vec::new();
        // Out and almost straight back: a miter would reach about 20 widths.
        stroke_edges([[0.0, 0.0], [20.0, 0.0], [0.0, 2.0]], 1.0, &mut edges);
        // Past both segments' ends, between them: only the bevel covers it.
        assert_ne!(winding(&edges, [20.05, 0.3]), 0);
        assert_eq!(winding(&edges, [23.0, 0.0]), 0, "no miter spike");
    }

    #[test]
    fn both_turn_directions_bevel_only_past_the_miter_limit() {
        // The miter length reaches four half-widths at dot = -7/8.
        let [x, y] = [20.375, 40.625];
        for sign in [-1.0, 1.0] {
            for (dot, miter) in [(-0.8749_f32, true), (-0.8751_f32, false)] {
                let dy = (1.0 - dot * dot).sqrt() * sign;
                let points = [[x - 10.0, y], [x, y], [x + 10.0 * dot, y + 10.0 * dy]];
                let mut edges = Vec::new();
                stroke_edges(points, 1.0, &mut edges);
                let inside = winding(&edges, [x - 8.0, y]);
                let tip = winding(&edges, [x + 2.5, y - sign * 0.625]);
                assert_ne!(inside, 0);
                assert_eq!(tip, if miter { inside } else { 0 }, "{points:?}");
            }
        }
    }

    #[test]
    fn successive_miters_share_their_outer_sides_and_keep_both_inner_caps() {
        let mut edges = Vec::new();
        let points = [[1., 1.], [9., 1.], [9., 1.], [9., 9.], [17., 9.]];
        for reverse in [false, true] {
            let mut points = points;
            if reverse {
                points.reverse();
            }
            edges.clear();
            stroke_edges(points, 1., &mut edges);
            // Two sides per segment, both end caps and two inner halves
            // per join. Each miter extends the two incident sides.
            assert_eq!(edges.len(), 12);
            for point in [[9.5, 0.5], [8.5, 9.5], [9., 5.]] {
                assert_eq!(winding(&edges, point), -1, "{point:?}");
            }
            for point in [[8.5, 1.5], [9.5, 8.5]] {
                assert_eq!(winding(&edges, point), -2, "{point:?}");
            }
            for point in [[10.5, 0.5], [7.5, 9.5]] {
                assert_eq!(winding(&edges, point), 0, "{point:?}");
            }
        }
    }
}
