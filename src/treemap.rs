//! Squarified treemap layout (the drawing lives in the UI).

use crate::scan::{Node, Tree};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl R {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
}

fn worst(row: &[f64], short: f64) -> f64 {
    let sum: f64 = row.iter().sum();
    let mx = row.iter().cloned().fold(f64::MIN, f64::max);
    let mn = row.iter().cloned().fold(f64::MAX, f64::min);
    if sum <= 0.0 || mn <= 0.0 {
        return f64::MAX;
    }
    ((short * short * mx) / (sum * sum)).max((sum * sum) / (short * short * mn))
}

/// Lay out `values` (largest first) inside `r`. Returns one rectangle per
/// value, in the same order. Zero values get an empty rectangle.
pub fn squarify(values: &[f64], r: R) -> Vec<R> {
    let mut out = vec![
        R {
            x: r.x,
            y: r.y,
            w: 0.0,
            h: 0.0
        };
        values.len()
    ];
    let total: f64 = values.iter().filter(|v| **v > 0.0).sum();
    if total <= 0.0 || r.w <= 0.0 || r.h <= 0.0 {
        return out;
    }
    let scale = (r.w as f64 * r.h as f64) / total;
    let idx: Vec<usize> = (0..values.len()).filter(|&i| values[i] > 0.0).collect();
    let areas: Vec<f64> = idx.iter().map(|&i| values[i] * scale).collect();

    let (mut x, mut y, mut w, mut h) = (r.x as f64, r.y as f64, r.w as f64, r.h as f64);
    let mut start = 0usize;
    while start < areas.len() {
        let short = w.min(h).max(1e-9);
        let mut end = start + 1;
        while end < areas.len()
            && worst(&areas[start..=end], short) <= worst(&areas[start..end], short)
        {
            end += 1;
        }
        let row = &areas[start..end];
        let rs: f64 = row.iter().sum();
        if w >= h {
            let cw = if h > 0.0 { rs / h } else { 0.0 };
            let mut cy = y;
            for (k, a) in row.iter().enumerate() {
                let rh = if cw > 0.0 { a / cw } else { 0.0 };
                out[idx[start + k]] = R {
                    x: x as f32,
                    y: cy as f32,
                    w: cw as f32,
                    h: rh as f32,
                };
                cy += rh;
            }
            x += cw;
            w -= cw;
        } else {
            let rh = if w > 0.0 { rs / w } else { 0.0 };
            let mut cx = x;
            for (k, a) in row.iter().enumerate() {
                let rw = if rh > 0.0 { a / rh } else { 0.0 };
                out[idx[start + k]] = R {
                    x: cx as f32,
                    y: y as f32,
                    w: rw as f32,
                    h: rh as f32,
                };
                cx += rw;
            }
            y += rh;
            h -= rh;
        }
        start = end;
    }
    out
}

#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub r: R,
    pub node: u32,
    pub depth: u8,
    /// Folder drawn with a name strip and its contents inside.
    pub framed: bool,
}

/// Lay out the contents of `dir`. Parents come before their children, so
/// drawing in order paints folders under their contents.
pub fn layout(
    tree: &Tree,
    dir: u32,
    r: R,
    value: &dyn Fn(&Node) -> u64,
    max_depth: u8,
    max_blocks: usize,
) -> Vec<Block> {
    let mut out = Vec::new();
    rec(tree, dir, r, 0, value, max_depth, max_blocks, &mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn rec(
    tree: &Tree,
    dir: u32,
    r: R,
    depth: u8,
    value: &dyn Fn(&Node) -> u64,
    max_depth: u8,
    max_blocks: usize,
    out: &mut Vec<Block>,
) {
    let mut kids: Vec<(u32, u64)> = tree.nodes[dir as usize]
        .children
        .iter()
        .map(|&c| (c, value(&tree.nodes[c as usize])))
        .filter(|(_, v)| *v > 0)
        .collect();
    if kids.is_empty() {
        return;
    }
    kids.sort_by(|a, b| b.1.cmp(&a.1));
    let vals: Vec<f64> = kids.iter().map(|k| k.1 as f64).collect();
    let rects = squarify(&vals, r);
    for ((node, _), rr) in kids.iter().zip(rects) {
        if out.len() >= max_blocks {
            return;
        }
        if rr.w < 1.0 || rr.h < 1.0 {
            continue;
        }
        let is_dir = tree.nodes[*node as usize].is_dir;
        let can_open = is_dir && depth + 1 < max_depth && rr.w > 24.0 && rr.h > 24.0;
        let framed = can_open && rr.w > 60.0 && rr.h > 40.0;
        out.push(Block {
            r: rr,
            node: *node,
            depth,
            framed,
        });
        if can_open {
            let header = if framed { 16.0 } else { 2.0 };
            let inner = R {
                x: rr.x + 2.0,
                y: rr.y + header,
                w: rr.w - 4.0,
                h: rr.h - header - 2.0,
            };
            if inner.w > 4.0 && inner.h > 4.0 {
                rec(tree, *node, inner, depth + 1, value, max_depth, max_blocks, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_match_and_fit() {
        let vals = [600.0, 300.0, 100.0, 0.0, 50.0];
        let r = R {
            x: 10.0,
            y: 20.0,
            w: 400.0,
            h: 250.0,
        };
        let rects = squarify(&vals, r);
        let total: f64 = vals.iter().sum();
        for (v, rr) in vals.iter().zip(&rects) {
            let want = v / total * (400.0 * 250.0);
            let got = rr.w as f64 * rr.h as f64;
            assert!((want - got).abs() < 1.0, "{want} vs {got}");
            if *v > 0.0 {
                assert!(rr.x >= 9.99 && rr.y >= 19.99);
                assert!(rr.x + rr.w <= 410.01 && rr.y + rr.h <= 270.01);
            }
        }
        assert_eq!(rects[3].w, 0.0);
    }

    #[test]
    fn empty_input() {
        let r = R {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        assert!(squarify(&[], r).is_empty());
        assert_eq!(squarify(&[0.0], r)[0].w, 0.0);
    }
}
