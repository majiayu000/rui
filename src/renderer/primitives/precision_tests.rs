use super::*;

#[test]
fn padding_large_quads_does_not_cut_off_the_far_edge() {
    let size = 33_554_432.;
    let bounds = Bounds::from_xywh(-size + 10., -size + 10., size, size);
    let reach = quad_reach(bounds);
    assert!(reach.max_x() >= bounds.max_x() && reach.max_y() >= bounds.max_y());
}

#[test]
fn path_reach_keeps_both_extremes_after_translation() {
    let far = 134_217_728.;
    for (start, end, offset, stroke) in [
        (-far, 22., 0., None),
        (-far, 18., 4., None),
        (-far * 8., 22., 0., Some(2.)),
        (8., 22., far, None),
        (-1e30, 22., 0., None),
    ] {
        let vertices = [PathVertex::new(start, start), PathVertex::new(end, end)];
        let Reach::Within(reach) = path_reach(&vertices, Point::new(offset, offset), stroke)
        else {
            panic!("finite path");
        };
        let pad = f64::from(stroke.unwrap_or(0.) * MITER_REACH + EDGE);
        let left = f64::from(start) + f64::from(offset) - pad;
        let right = f64::from(end) + f64::from(offset) + pad;
        assert!(
            f64::from(reach.max_x()) >= right && f64::from(reach.max_y()) >= right,
            "{reach:?} must reach {right}"
        );
        assert!(f64::from(reach.x()) <= left && f64::from(reach.y()) <= left);
    }
}
