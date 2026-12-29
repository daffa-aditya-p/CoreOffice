//! Tile geometry for the tiled renderer. Pure math, no FFI.
//!
//! Coordinates are twips (1440/inch), LOK's document space. A viewport is
//! covered by a grid of square tiles; `INVALIDATE_TILES` rectangles from
//! the engine map back to the tiles that must be repainted.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileId {
    pub col: i32,
    pub row: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn intersects(&self, other: &Rect) -> bool {
        self.w > 0
            && self.h > 0
            && other.w > 0
            && other.h > 0
            && self.x < other.x.saturating_add(other.w)
            && other.x < self.x.saturating_add(self.w)
            && self.y < other.y.saturating_add(other.h)
            && other.y < self.y.saturating_add(self.h)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TileGrid {
    /// Tile edge in twips (square tiles).
    pub tile_twips: i32,
}

impl TileGrid {
    pub fn new(tile_twips: i32) -> Option<TileGrid> {
        (tile_twips > 0).then_some(TileGrid { tile_twips })
    }

    pub fn tile_rect(&self, id: TileId) -> Rect {
        Rect {
            x: id.col.saturating_mul(self.tile_twips),
            y: id.row.saturating_mul(self.tile_twips),
            w: self.tile_twips,
            h: self.tile_twips,
        }
    }

    /// Tiles covering `viewport`, row-major. Empty for empty viewports.
    pub fn tiles_covering(&self, viewport: Rect) -> Vec<TileId> {
        if viewport.w <= 0 || viewport.h <= 0 {
            return Vec::new();
        }
        let t = self.tile_twips;
        let col0 = viewport.x.div_euclid(t);
        let row0 = viewport.y.div_euclid(t);
        let col1 = (viewport.x.saturating_add(viewport.w) - 1).div_euclid(t);
        let row1 = (viewport.y.saturating_add(viewport.h) - 1).div_euclid(t);
        let mut out = Vec::new();
        for row in row0..=row1 {
            for col in col0..=col1 {
                out.push(TileId { col, row });
            }
        }
        out
    }

    /// Of `visible`, the tiles an invalidation rectangle dirties.
    pub fn invalidated(&self, visible: &[TileId], dirty: Rect) -> Vec<TileId> {
        visible
            .iter()
            .copied()
            .filter(|id| self.tile_rect(*id).intersects(&dirty))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_viewport_exactly() {
        let g = TileGrid::new(1440).unwrap(); // 1-inch tiles
        // 8.5x11in page at origin: 9 cols (last partial) x 11 rows.
        let tiles = g.tiles_covering(Rect { x: 0, y: 0, w: 12240, h: 15840 });
        assert_eq!(tiles.len(), 9 * 11);
        assert_eq!(tiles[0], TileId { col: 0, row: 0 });
        assert_eq!(*tiles.last().unwrap(), TileId { col: 8, row: 10 });
    }

    #[test]
    fn offset_viewport_and_empty() {
        let g = TileGrid::new(1000).unwrap();
        let tiles = g.tiles_covering(Rect { x: 500, y: 1500, w: 1000, h: 1000 });
        assert_eq!(
            tiles,
            vec![
                TileId { col: 0, row: 1 },
                TileId { col: 1, row: 1 },
                TileId { col: 0, row: 2 },
                TileId { col: 1, row: 2 },
            ]
        );
        assert!(g.tiles_covering(Rect { x: 0, y: 0, w: 0, h: 10 }).is_empty());
        assert!(TileGrid::new(0).is_none());
    }

    #[test]
    fn invalidation_hits_only_intersecting() {
        let g = TileGrid::new(1440).unwrap();
        let visible = g.tiles_covering(Rect { x: 0, y: 0, w: 4320, h: 2880 });
        // Dirty rect inside tile (1,0) only.
        let dirty = g.invalidated(&visible, Rect { x: 1500, y: 10, w: 100, h: 100 });
        assert_eq!(dirty, vec![TileId { col: 1, row: 0 }]);
        // Dirty rect straddling the cross at (1440,1440): four tiles.
        let dirty = g.invalidated(&visible, Rect { x: 1400, y: 1400, w: 100, h: 100 });
        assert_eq!(dirty.len(), 4);
        // Fully outside: none.
        assert!(g
            .invalidated(&visible, Rect { x: 99_000, y: 99_000, w: 10, h: 10 })
            .is_empty());
    }
}

/// Viewport zoom math, mirrored by the Kotlin PageView. Zoom 1.0 fits
/// the document width to the view width; pinch multiplies zoom and
/// keeps the document point under the focal pixel fixed on screen.
pub mod viewport {
    pub const MIN_ZOOM: f64 = 0.5;
    pub const MAX_ZOOM: f64 = 4.0;

    pub fn clamp_zoom(zoom: f64) -> f64 {
        if zoom.is_finite() {
            zoom.clamp(MIN_ZOOM, MAX_ZOOM)
        } else {
            1.0
        }
    }

    /// Twips per screen pixel at `zoom` (fit-width at zoom 1.0).
    pub fn twips_per_px(doc_w_twips: i64, view_w_px: i32, zoom: f64) -> f64 {
        if doc_w_twips > 0 && view_w_px > 0 {
            doc_w_twips as f64 / view_w_px as f64 / clamp_zoom(zoom)
        } else {
            15.0
        }
    }

    /// New scroll (twips) after zooming so the document point under
    /// `focal_px` stays under it: scroll' = focal_doc - focal_px*tpp'.
    pub fn zoom_at(scroll_twips: i32, focal_px: f32, old_tpp: f64, new_tpp: f64) -> i32 {
        let focal_doc = scroll_twips as f64 + focal_px as f64 * old_tpp;
        (focal_doc - focal_px as f64 * new_tpp).round() as i32
    }

    /// Keep the viewport inside the document; a viewport larger than
    /// the document pins scroll to 0 on that axis.
    pub fn clamp_scroll(scroll_twips: i32, doc_twips: i64, view_twips: i32) -> i32 {
        let max = (doc_twips - view_twips as i64).max(0);
        (scroll_twips as i64).clamp(0, max) as i32
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn zoom_clamps_and_scales_tpp() {
            assert_eq!(clamp_zoom(0.1), MIN_ZOOM);
            assert_eq!(clamp_zoom(99.0), MAX_ZOOM);
            assert_eq!(clamp_zoom(f64::NAN), 1.0);
            // A4-ish width 11906 twips on a 1000px view: fit, then 2x.
            assert!((twips_per_px(11906, 1000, 1.0) - 11.906).abs() < 1e-9);
            assert!((twips_per_px(11906, 1000, 2.0) - 5.953).abs() < 1e-9);
            assert_eq!(twips_per_px(0, 1000, 1.0), 15.0);
        }

        #[test]
        fn focal_point_stays_put() {
            // Scroll 2000, focal at px 300, zoom in halving tpp 10 -> 5.
            // Focal doc point 5000 must stay at px 300: 5000-1500=3500.
            assert_eq!(zoom_at(2000, 300.0, 10.0, 5.0), 3500);
            // Zoom back out returns to the original scroll.
            assert_eq!(zoom_at(3500, 300.0, 5.0, 10.0), 2000);
            // Focal at origin: scroll unchanged.
            assert_eq!(zoom_at(2000, 0.0, 10.0, 5.0), 2000);
        }

        #[test]
        fn scroll_clamps_to_document() {
            assert_eq!(clamp_scroll(-50, 11906, 6000), 0);
            assert_eq!(clamp_scroll(99_999, 11906, 6000), 5906);
            assert_eq!(clamp_scroll(3000, 11906, 6000), 3000);
            // Viewport wider than document pins to 0.
            assert_eq!(clamp_scroll(3000, 5000, 6000), 0);
        }
    }
}
