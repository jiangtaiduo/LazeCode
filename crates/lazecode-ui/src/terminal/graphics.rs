//! Terminal graphics: cached kitty image textures and placement UV mapping.

use super::prelude::*;

pub struct TerminalOutput {
    pub focus_requested: bool,
    /// The caller must not record this session wake as presented: the
    /// snapshot was held back for a synchronized update or a resize settle.
    pub refresh_pending: bool,
}

/// Per-pane egui texture cache for kitty images, mirroring the terminal's own
/// byte cap.
#[derive(Default)]
pub struct GraphicsCache {
    pub(super) images: HashMap<u32, CachedImage>,
    /// Image IDs the terminal still holds but whose payload produced no usable
    /// texture (zero-sized, unsupported colour type, or above
    /// `max_texture_side`). Retrying those every frame would re-clone and
    /// re-convert the same pixels, so they are skipped until a new
    /// transmission or the terminal drops the id. IDs the terminal does not
    /// hold are *not* recorded here: those are pending, not unrecoverable.
    unrecoverable: std::collections::HashSet<u32>,
}

pub(super) struct CachedImage {
    pub(super) generation: u64,
    pub(super) texture: egui::TextureHandle,
}

impl GraphicsCache {
    /// Upload decoded images from the current snapshot and recover any placed
    /// images missing from the frontend texture cache.
    ///
    /// Pruning against `snapshot.graphics_images` only runs when
    /// `snapshot_updated` is true (so `updates` and `snapshot` were captured
    /// atomically under the terminal lock). Held or unrefreshed frames leave
    /// unrelated queued updates untouched so newer textures are never dropped
    /// against a stale snapshot.
    pub fn sync_snapshot(
        &mut self,
        ctx: &egui::Context,
        session: &Session,
        snapshot: &Snapshot,
        updates: Vec<lazecode_terminal::KittyImage>,
        snapshot_updated: bool,
    ) {
        if snapshot_updated {
            self.apply(ctx, updates, &snapshot.graphics_images);
        }
        // Only ids the terminal still holds can be recovered from its store;
        // the rest are pending (bytes still in flight, or the placement landed
        // a frame before the pixels) and are asked for again next snapshot.
        // Blacklisting those instead is what turned a one-frame race into a
        // permanently blank chip.
        let held: Vec<u32> = self
            .missing_placed_ids(snapshot)
            .into_iter()
            .filter(|id| snapshot.graphics_images.binary_search(id).is_ok())
            .collect();
        if held.is_empty() {
            return;
        }
        let recovered = session.read_kitty_images(&held);
        self.upload_images(ctx, recovered);
        // The terminal holds these payloads but they cannot become textures
        // (zero-sized, unsupported colour type or above the GPU limit), so
        // stop re-reading them; a new transmission clears the mark.
        for id in held {
            if !self.images.contains_key(&id) {
                self.unrecoverable.insert(id);
            }
        }
    }

    fn missing_placed_ids(&self, snapshot: &Snapshot) -> Vec<u32> {
        let mut missing = Vec::new();
        for id in snapshot
            .graphics
            .iter()
            .map(|placement| placement.image_id)
            .chain(snapshot.virtual_graphics.iter().map(|run| run.image_id))
            // Placeholder runs whose pixels/placement did not resolve still
            // name the image, so the next snapshot can paint them.
            .chain(snapshot.virtual_pending.iter().copied())
        {
            if !self.images.contains_key(&id) && !self.unrecoverable.contains(&id) {
                missing.push(id);
            }
        }
        missing.sort_unstable();
        missing.dedup();
        missing
    }

    fn upload_images(&mut self, ctx: &egui::Context, images: Vec<lazecode_terminal::KittyImage>) {
        if images.is_empty() {
            return;
        }
        let max_side = ctx.input(|input| input.max_texture_side);
        for image in images {
            self.unrecoverable.remove(&image.id);
            if image.width == 0
                || image.height == 0
                || image.width > max_side
                || image.height > max_side
            {
                self.unrecoverable.insert(image.id);
                continue;
            }
            if self
                .images
                .get(&image.id)
                .is_some_and(|cached| cached.generation >= image.generation)
            {
                continue;
            }
            let pixels =
                egui::ColorImage::from_rgba_unmultiplied([image.width, image.height], &image.rgba);
            let texture = ctx.load_texture(
                format!("kitty-image-{}", image.id),
                pixels,
                egui::TextureOptions::LINEAR,
            );
            self.images.insert(
                image.id,
                CachedImage {
                    generation: image.generation,
                    texture,
                },
            );
        }
    }

    /// Upload `images` and drop every texture not in `live_ids`.
    pub(super) fn apply(
        &mut self,
        ctx: &egui::Context,
        images: Vec<lazecode_terminal::KittyImage>,
        live_ids: &[u32],
    ) {
        self.upload_images(ctx, images);
        self.images.retain(|id, _| live_ids.contains(id));
        self.unrecoverable.retain(|id| live_ids.contains(id));
    }

    /// Paint the placements that intersect the visible viewport.
    pub(super) fn paint(
        &self,
        painter: &egui::Painter,
        snapshot: &Snapshot,
        inner: Rect,
        char_w: f32,
        line_h: f32,
        rows: usize,
    ) {
        if snapshot.graphics.is_empty() && snapshot.virtual_graphics.is_empty() {
            return;
        }
        for placement in &snapshot.graphics {
            let Some(cached) = self.images.get(&placement.image_id) else {
                continue;
            };
            let row = placement.row as f32 + snapshot.display_offset as f32;
            if row + placement.rows as f32 <= 0.0 || row >= rows as f32 {
                continue;
            }
            let rect = Rect::from_min_size(
                Pos2::new(
                    inner.left() + placement.col as f32 * char_w,
                    inner.top() + row * line_h,
                ),
                Vec2::new(
                    placement.columns as f32 * char_w,
                    placement.rows as f32 * line_h,
                ),
            );
            let size = cached.texture.size_vec2();
            let uv = source_uv(placement, size);
            painter.image(cached.texture.id(), rect, uv, Color32::WHITE);
        }
        // Kitty placeholder runs: rio-vt supplies the sub-cell rect and source
        // slice; painting replaces the placeholder glyphs with the image.
        for run in &snapshot.virtual_graphics {
            let Some(cached) = self.images.get(&run.image_id) else {
                continue;
            };
            let rect = Rect::from_min_size(
                Pos2::new(
                    inner.left() + run.col * char_w,
                    inner.top() + run.row * line_h,
                ),
                Vec2::new(run.columns * char_w, run.rows * line_h),
            );
            let uv = Rect::from_min_max(
                Pos2::new(run.source_uv[0], run.source_uv[1]),
                Pos2::new(run.source_uv[2], run.source_uv[3]),
            );
            painter.image(cached.texture.id(), rect, uv, Color32::WHITE);
        }
    }
}

/// Normalise a kitty source rectangle (`x`,`y`,`w`,`h`; 0 = to the edge) into
/// the texture's UV space.
pub(super) fn source_uv(placement: &ImagePlacement, size: Vec2) -> Rect {
    let (source_x, source_y, source_w, source_h) = placement.source;
    let width = size.x.max(1.0);
    let height = size.y.max(1.0);
    let x = (source_x as f32).min(width);
    let y = (source_y as f32).min(height);
    let crop_w = if source_w > 0 {
        (source_w as f32).min(width - x)
    } else {
        width - x
    };
    let crop_h = if source_h > 0 {
        (source_h as f32).min(height - y)
    } else {
        height - y
    };
    if crop_w <= 0.0 || crop_h <= 0.0 {
        return Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    }
    Rect::from_min_max(
        Pos2::new(x / width, y / height),
        Pos2::new((x + crop_w) / width, (y + crop_h) / height),
    )
}
