//! Where Paint's canvas is. Paint reports only the area around it, so it is read from the picture.

use leap_protocol::brain::AxElement;

/// JPEG noise stays above this on white; Paint's own light colors do not.
const WHITE: u8 = 250;
/// Smaller than this, on either side, is a color or an icon.
const MIN: usize = 60;

/// Left, top, right and bottom of the white canvas in `window` (the same four), in frame pixels.
/// `bgr` holds three bytes per pixel. None when no white area is large enough.
pub fn find(bgr: &[u8], width: usize, window: [usize; 4], els: &[AxElement]) -> Option<[usize; 4]> {
    if width == 0 {
        return None;
    }
    let height = bgr.len() / 3 / width;
    let [x0, y0, x1, y1] = [window[0], window[1], window[2].min(width), window[3].min(height)];
    let middle = |e: &AxElement| ((e.x + e.w / 2) as usize, (e.y + e.h / 2) as usize);
    let inside = |[l, t, r, b]: [usize; 4], (x, y): (usize, usize)| x >= l && x <= r && y >= t && y <= b;
    let mut open: Vec<bool> = bgr
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| p.iter().all(|v| *v >= WHITE))
        .collect();
    let mut best: Option<[usize; 4]> = None;
    let area = |[l, t, r, b]: [usize; 4]| (r - l) * (b - t);
    for y in y0..y1 {
        for x in x0..x1 {
            if !std::mem::take(&mut open[y * width + x]) {
                continue;
            }
            // One connected white area. A drawing leaves its canvas a white rim, so the largest box is the canvas.
            let mut found = [x, y, x, y];
            let mut todo = vec![(x, y)];
            while let Some((x, y)) = todo.pop() {
                found = [found[0].min(x), found[1].min(y), found[2].max(x), found[3].max(y)];
                for (x, y) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                    if (x0..x1).contains(&x) && (y0..y1).contains(&y) && std::mem::take(&mut open[y * width + x]) {
                        todo.push((x, y));
                    }
                }
            }
            // A white toolbar holds the tool and color choices.
            let toolbar = els.iter().any(|e| e.role == "radio" && inside(found, middle(e)));
            let large = found[2] - found[0] >= MIN && found[3] - found[1] >= MIN;
            if large && !toolbar && best.is_none_or(|b| area(found) > area(b)) {
                best = Some(found);
            }
        }
    }
    let mut canvas = best?;
    // The upright size and opacity sliders float over the left of a large canvas and catch strokes.
    for e in els.iter().filter(|e| e.role == "slider" && e.h > e.w) {
        let (x, y) = middle(e);
        if inside(canvas, (x, y)) && x < (canvas[0] + canvas[2]) / 2 {
            canvas[0] = canvas[0].max(x + e.h as usize / 10);
        }
    }
    Some(canvas)
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 400;

    fn paint(img: &mut [u8], [l, t, r, b]: [usize; 4], v: u8) {
        for y in t..b {
            img[(y * W + l) * 3..(y * W + r) * 3].fill(v);
        }
    }

    fn el(role: &str, [x, y, w, h]: [i64; 4]) -> AxElement {
        AxElement {
            role: role.into(),
            x,
            y,
            w,
            h,
            ..Default::default()
        }
    }

    #[test]
    fn the_canvas_is_found_blank_and_drawn_on() {
        let mut img = vec![30; W * 300 * 3];
        paint(&mut img, [0, 0, 400, 70], 255); // a white toolbar
        paint(&mut img, [100, 90, 300, 250], 255);
        let els = [el("radio", [10, 10, 20, 20])];
        let window = [0, 0, 400, 300];
        assert_eq!(find(&img, W, window, &els), Some([100, 90, 299, 249]));
        paint(&mut img, [110, 100, 290, 240], 0);
        paint(&mut img, [112, 102, 288, 238], 255); // a large outline
        assert_eq!(find(&img, W, window, &els), Some([100, 90, 299, 249]));
        assert_eq!(find(&img, W, [0, 0, 400, 80], &els), None);
        assert_eq!(find(&img, 0, window, &els), None);
    }

    #[test]
    fn the_sliders_over_a_large_canvas_are_left_out() {
        let img = vec![255; W * 300 * 3];
        let els = [el("slider", [10, 50, 20, 200]), el("slider", [40, 50, 20, 200])];
        assert_eq!(find(&img, W, [0, 0, 400, 300], &els), Some([70, 0, 399, 299]));
    }
}
