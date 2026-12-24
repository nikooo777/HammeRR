use std::collections::HashMap;
use std::time::{Duration, Instant};

use slint::{Image, Model, ModelRc};

use crate::AssetTile;
use crate::model_preview::PreviewRenderer;
use crate::session::{PictureSources, Session};
use crate::ui::pixels_image;

const PICTURE_SIZE: (u32, u32) = (224, 152);
const MAX_MODEL_PICTURES: usize = 512;
const PICTURES_KEPT_AROUND: usize = MAX_MODEL_PICTURES / 2;
const DRAWING_TIME: Duration = Duration::from_millis(12);
const SHORT_NAME: usize = 19;
const NO_PICTURE: &str = "No picture";

#[derive(Default)]
pub struct ModelPictures {
    renderer: PreviewRenderer,
    drawn: HashMap<String, Result<Image, String>>,
    sources: Option<PictureSources>,
}

impl ModelPictures {
    fn outdated(&self, session: &Session) -> bool {
        self.sources
            .is_some_and(|sources| sources != session.picture_sources())
    }

    pub fn picture(&mut self, session: &Session, path: &str) -> Result<Image, String> {
        let sources = session.picture_sources();
        if self.sources != Some(sources) || self.drawn.len() >= MAX_MODEL_PICTURES {
            self.drawn.clear();
            self.sources = Some(sources);
        }
        if let Some(drawn) = self.drawn.get(path) {
            return drawn.clone();
        }
        let (width, height) = PICTURE_SIZE;
        let drawn = self
            .renderer
            .render(session, path, 0, 0, width, height)
            .map(|pixels| pixels_image(&pixels, width, height));
        self.drawn.insert(path.into(), drawn.clone());
        drawn
    }
}

pub fn forget_outdated(
    pictures: &ModelPictures,
    session: &Session,
    tiles: &ModelRc<AssetTile>,
) -> bool {
    let outdated = pictures.outdated(session);
    if outdated {
        forget_pictures(tiles, |_, tile| tile.pictured || tile.status == NO_PICTURE);
    }
    outdated
}

pub fn draw_tiles(
    tiles: &ModelRc<AssetTile>,
    first: i32,
    count: i32,
    mut picture: impl FnMut(&str) -> Result<Option<Image>, String>,
) -> bool {
    let first = first.max(0) as usize;
    let last = (first + count.max(0) as usize).min(tiles.row_count());
    let near = first.saturating_sub(PICTURES_KEPT_AROUND)..last + PICTURES_KEPT_AROUND;
    forget_pictures(tiles, |index, tile| tile.pictured && !near.contains(&index));
    let started = Instant::now();
    for index in first..last {
        let Some(mut tile) = tiles.row_data(index) else {
            break;
        };
        if tile.pictured || !tile.status.is_empty() {
            continue;
        }
        if started.elapsed() > DRAWING_TIME {
            return false;
        }
        match picture(&tile.id) {
            Ok(Some(image)) => {
                tile.picture = image;
                tile.pictured = true;
            }
            Ok(None) | Err(_) => tile.status = NO_PICTURE.into(),
        }
        tiles.set_row_data(index, tile);
    }
    true
}

fn forget_pictures(tiles: &ModelRc<AssetTile>, forgets: impl Fn(usize, &AssetTile) -> bool) {
    for (index, mut tile) in tiles.iter().enumerate() {
        if forgets(index, &tile) {
            tile.pictured = false;
            tile.picture = Image::default();
            tile.status = Default::default();
            tiles.set_row_data(index, tile);
        }
    }
}

pub fn shorten_names(tiles: &mut [AssetTile]) {
    for tile in tiles {
        tile.short_name = short_name(&tile.name).into();
    }
}

fn short_name(name: &str) -> String {
    let length = name.chars().count();
    if length <= SHORT_NAME {
        return name.into();
    }
    let ending = (SHORT_NAME - 1) / 2;
    let beginning = SHORT_NAME - 1 - ending;
    let start = name.chars().take(beginning).collect::<String>();
    let end = name.chars().skip(length - ending).collect::<String>();
    format!("{start}…{end}")
}
