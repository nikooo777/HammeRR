#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum LightingChannel {
    #[default]
    Ldr,
    Hdr,
}

impl LightingChannel {
    pub fn bsp_kind(self) -> source_formats::bsp::LightingKind {
        match self {
            Self::Ldr => source_formats::bsp::LightingKind::Ldr,
            Self::Hdr => source_formats::bsp::LightingKind::Hdr,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ldr => "ldr",
            Self::Hdr => "hdr",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "ldr" => Ok(Self::Ldr),
            "hdr" => Ok(Self::Hdr),
            _ => Err("Lighting channel must be ldr or hdr".into()),
        }
    }
}
