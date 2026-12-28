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
