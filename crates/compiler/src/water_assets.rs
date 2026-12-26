mod collection;
mod manifest;
mod reflections;

pub(crate) use collection::collect_reflective_water_asset_plan;
pub use collection::{WaterAssetPlan, WaterAssetSourceSnapshot, collect_water_asset_plan};
pub use manifest::{
    PACKED_WATER_MANIFEST_PATH, WaterAssetManifest, WaterPackedAsset, read_packed_water,
    verify_packed_water,
};

pub const PACKING_DESCRIPTION: &str = "Pack original files for supported Water and opaque slime materials. Off by default. \
    Slime requires LightmappedGeneric or UnlitGeneric, a base texture and a self-referencing $bottommaterial. \
    Slime packing includes base, bump, tool and static detail textures (blend mode 0 or 1), even when a Patch replaces them. \
    A Patch chain can edit each key only once. Named envmaps need matching LDR and HDR cubemaps. \
    Use frame zero. Water needs an explicit envmap. A runtime env_cubemap on a Water surface or slime \
    requires reflection generation and Direct LDR + HDR. Water bottom and underwater overlay materials \
    require named cubemaps. Missing or unsupported dependencies stop publication.";

const MAX_ROOTS: usize = 1024;
const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;

fn invalid(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.into())
}

fn checkpoint(control: &crate::Control) -> std::io::Result<()> {
    control.checkpoint().map_err(std::io::Error::other)
}
