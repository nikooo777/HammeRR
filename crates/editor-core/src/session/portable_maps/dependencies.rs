use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use compiler::portable::{self, Imports};
use source_formats::{
    bsp::{Bsp, PakLimits},
    fgd::Catalog,
    gamefs::GameFs,
    vmf::Vmf,
};

use crate::bounded_file::Source;

#[derive(Default, Clone)]
pub(in crate::session) struct Sources {
    pub bsp: Option<crate::path_claims::Claim>,
    pub roots: Vec<PathBuf>,
}

pub(in crate::session) struct Prepared {
    pub package: portable::Prepared,
    bsp: Option<Source>,
}

impl Prepared {
    pub fn verify(&self) -> Result<(), String> {
        self.package
            .verify_sources(&compiler::Control::default())
            .map_err(|e| e.to_string())?;
        if let Some(source) = &self.bsp {
            source.verify().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

pub(super) fn collect(
    vmf: &Vmf,
    game: &Arc<GameFs>,
    base: &Arc<GameFs>,
    catalog: &Catalog,
    sources: &Sources,
    source: Option<&Path>,
    destination: Option<&Path>,
) -> Result<Prepared, String> {
    let mut bsp_source = None;
    let companion = if let Some(claim) = &sources.bsp {
        let bound = claim.destination();
        let path = bound.authored_path();
        let source = Source::capture(path, PakLimits::default().max_bsp_bytes as u64)
            .map_err(|e| e.to_string())?;
        bound
            .verify()
            .map_err(|error| format!("Companion BSP {}: {error}", path.display()))?;
        let bytes = source
            .clone()
            .read()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        bsp_source = Some(source);
        let bsp = Bsp::parse_bounded(&bytes, 256 * 1024 * 1024, 4096)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let archive = bsp
            .pak_data(PakLimits::default())
            .map_err(|e| format!("{} PAK: {e}", path.display()))?;
        Some(archive)
    } else {
        None
    };
    let imports = Imports {
        roots: &sources.roots,
        companion,
    };
    let package = portable::refresh(vmf, game, base, catalog, imports, source, destination)?;
    let prepared = Prepared {
        package,
        bsp: bsp_source,
    };
    prepared.verify()?;
    Ok(prepared)
}
