use std::collections::BTreeMap;
use std::sync::Arc;

use compiler::asset_sources::AssetSourceGuard;
use compiler::materials::FlatTerrainMaterial;
use map_core::clip::TerrainTexture;
use map_core::surface::FaceId;
use serde_json::{Value, json};
use source_formats::gamefs::GameFs;

use super::Session;

pub(in crate::session) struct Prepared {
    pub(in crate::session) textures: BTreeMap<FaceId, TerrainTexture>,
    materials_by_name: BTreeMap<String, FlatTerrainMaterial>,
    sources: AssetSourceGuard,
    content: u64,
    materials: u64,
}

impl Prepared {
    pub(in crate::session) fn prepare(
        session: &Session,
        faces: &[FaceId],
    ) -> Result<Option<Arc<Self>>, String> {
        if faces.is_empty() {
            return Ok(None);
        }
        let (mappings, sources) = compiler::materials::capture_flat_terrain_materials(
            &session.game,
            &session.document,
            faces,
            &compiler::Control::default(),
        )?;
        Ok(Some(Arc::new(Self {
            textures: mappings.textures,
            materials_by_name: mappings.materials,
            sources,
            content: session.build_content_epoch(),
            materials: session.materials.generation(),
        })))
    }

    pub(in crate::session) fn current(&self, session: &Session) -> Result<(), String> {
        if self.content != session.build_content_epoch()
            || self.materials != session.materials.generation()
        {
            return Err(
                "Material or content settings changed; preview the retiled terrain cut again"
                    .into(),
            );
        }
        self.sources
            .verify_metadata()
            .map_err(|error| format!("Retiled terrain material sources changed: {error}"))
    }

    pub(in crate::session) fn verify(&self, game: &GameFs) -> Result<(), String> {
        self.sources
            .verify_sources(game, &compiler::Control::default())
            .map_err(|error| format!("Retiled terrain material sources changed: {error}"))
    }

    pub(in crate::session) fn report(&self) -> Value {
        let materials = self
            .materials_by_name
            .iter()
            .map(|(name, material)| {
                json!({
                    "name": name,
                    "mapping_size": material.mapping_size,
                    "detail_scale": material.detail_scale,
                    "has_secondary_surface": material.has_secondary_surface,
                })
            })
            .collect::<Vec<_>>();
        json!({"faces": self.textures.len(), "materials": materials})
    }
}
