mod collection;
mod manifest;
mod reflections;

pub(crate) use collection::collect_reflective_water_asset_plan;
pub use collection::{WaterAssetPlan, WaterAssetSourceSnapshot, collect_water_asset_plan};
pub use manifest::{
    PACKED_WATER_MANIFEST_PATH, WaterAssetManifest, WaterPackedAsset, read_packed_water,
    verify_packed_water,
};

pub const PACKING_DESCRIPTION: &str = "Pack original liquid files. Off by default. \
    LightmappedGeneric and UnlitGeneric need a base texture. Paired surfaces need a distinct %compilewater 1 bottom. \
    Opaque slime can also refer to itself. A distinct slime bottom needs explicit fog settings. \
    Include base, bump, tool and static detail textures (blend mode 0 or 1), even when a Patch replaces them. \
    A Patch chain can edit each key only once. Use frame zero. Named envmaps need LDR and HDR cubemaps. \
    Water shaders need an explicit envmap. A runtime env_cubemap on a surface requires reflection generation \
    and Direct LDR + HDR. Water-shader bottom and underwater overlay materials require named cubemaps. \
    Missing or unsupported dependencies stop publication.";

const MAX_ROOTS: usize = 1024;
const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;

fn invalid(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.into())
}

fn checkpoint(control: &crate::Control) -> std::io::Result<()> {
    control.checkpoint().map_err(std::io::Error::other)
}
