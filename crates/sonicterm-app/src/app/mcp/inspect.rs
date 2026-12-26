//! What `inspect_pane` may read of a pane's inline images: their metadata, never their pixels.

use sonicterm_mcp_server::inspect::{ImageInfo, ImageShow, ImageSource, KittyImage};
use sonicterm_render_model::{InlineImage, KittyShow};

use crate::app::media::InlineImageStore;

impl ImageSource for InlineImageStore {
    fn try_images(&self) -> Option<Vec<ImageInfo>> {
        Some(self.try_snapshot()?.iter().map(image_info).collect())
    }
}

/// `image` without its pixels.
fn image_info(image: &InlineImage) -> ImageInfo {
    let kitty = image.kitty.map(|tag| KittyImage {
        image_id: tag.image_id,
        image_number: tag.image_number,
        placement_id: tag.placement_id,
        show: match tag.show {
            KittyShow::Upload => ImageShow::Upload,
            KittyShow::Anchored { cols, rows } => ImageShow::Anchored { cols, rows },
            KittyShow::Virtual { cols, rows } => ImageShow::Virtual { cols, rows },
        },
        source_px: tag.source_px,
        source_rect: tag.source_rect,
    });
    ImageInfo { row: image.row, col: image.col, width: image.width, height: image.height, kitty }
}

#[cfg(test)]
#[path = "inspect_tests.rs"]
mod inspect_tests;
