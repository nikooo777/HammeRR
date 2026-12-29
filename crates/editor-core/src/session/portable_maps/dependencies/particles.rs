use super::{Arc, BTreeSet, Collection, Input, Vmf, vmt};
use crate::session::particles::catalog::{self, Catalog, Entry};
use source_formats::particle;

#[derive(Default)]
pub(super) struct Dependencies {
    catalog: Option<Result<Arc<Catalog>, String>>,
    resolved: BTreeSet<(String, Option<[u8; 16]>)>,
}

impl Collection<'_> {
    fn particle_manifest(&mut self, vmf: &Vmf) -> Result<Option<(String, Vec<u8>)>, String> {
        let packed = match &self.input {
            Input::Package(package) => package.assets.contains_key(particle::PACKED_MANIFEST),
            Input::Mounted { .. } => catalog::packed_manifest(vmf),
        };
        if packed {
            let path = particle::PACKED_MANIFEST;
            let data = self.read_required(
                path,
                "packed particle manifest",
                particle::MAX_MANIFEST_BYTES,
            )?;
            self.registry_sources.insert(path.into());
            return Ok(Some((path.into(), data)));
        }
        self.map_script(
            catalog::map_manifest_path,
            &[],
            particle::MAX_MANIFEST_BYTES,
        )
    }

    pub(super) fn prepare_particles(&mut self, vmf: &Vmf) -> Result<(), String> {
        let imported = match &self.input {
            Input::Package(package) => {
                package.assets.contains_key(catalog::GLOBAL_MANIFEST)
                    || package.assets.keys().any(|path| path.ends_with(".pcf"))
            }
            Input::Mounted { .. } => false,
        };
        match self.particle_manifest(vmf) {
            Ok(None) if !imported => Ok(()),
            Ok(manifest) => self.load_particles(manifest),
            Err(error) => {
                self.particles.catalog = Some(Err(error.clone()));
                Err(error)
            }
        }
    }

    fn load_particles(&mut self, manifest: Option<(String, Vec<u8>)>) -> Result<(), String> {
        let result = catalog::load_with_reader(manifest, |path, limit| {
            let path = self.path(path).map_err(|error| error.to_string())?;
            let bytes = self.read_required(&path, "particle catalog", limit)?;
            self.registry_sources.insert(path);
            Ok(bytes)
        })
        .map(Arc::new);
        self.particles.catalog = Some(result.clone());
        let catalog = result?;
        for entry in catalog.precached() {
            self.particle_resources(&catalog, entry, &entry.manifest, &mut Vec::new())?;
        }
        Ok(())
    }

    pub(super) fn particle(&mut self, name: &str, from: &str) -> Result<(), String> {
        if self.particles.catalog.is_none() {
            self.load_particles(None)
                .map_err(|error| format!("{from}: {error}"))?;
        }
        let catalog = self
            .particles
            .catalog
            .as_ref()
            .ok_or("Missing particle catalog")?
            .as_ref()
            .map_err(|error| format!("{from}: {error}"))?
            .clone();
        let entry = catalog
            .unique_entry(&name.to_ascii_lowercase())
            .map_err(|error| format!("{from} → {name}: {}", error.preview_message()))?;
        self.particle_resources(&catalog, entry, from, &mut Vec::new())
    }

    fn particle_resources<'a>(
        &mut self,
        catalog: &'a Catalog,
        entry: &'a Entry,
        from: &str,
        stack: &mut Vec<&'a Entry>,
    ) -> Result<(), String> {
        let definition = &entry.definition;
        let name = &definition.name;
        let key = (name.to_ascii_lowercase(), definition.private_id);
        if key.1.is_none() && catalog.ambiguous.contains(&key.0) {
            return Err(format!("{from}: ambiguous particle system {name}"));
        }
        if self.particles.resolved.contains(&key) {
            return Ok(());
        }
        if stack.iter().any(|parent| std::ptr::eq(*parent, entry)) {
            return Err(format!("{from}: particle dependency cycle at {name}"));
        }
        if stack.len() >= 64 {
            return Err(format!(
                "{from}: particle dependency depth exceeds 64 at {name}"
            ));
        }
        stack.push(entry);
        let at = format!("{from} → {} → {name}", entry.source);
        let material = definition
            .material
            .as_deref()
            .unwrap_or(particle::DEFAULT_MATERIAL);
        if material.trim().is_empty() || material.len() >= 260 {
            return Err(format!("{at}: particle material must be 1 to 259 bytes"));
        }
        self.enqueue(vmt::material_path(material), &at)?;
        for child in &definition.children {
            let next = catalog
                .child(child)
                .map_err(|error| format!("{at} → {}: {}", child.name, error.preview_message()))?;
            self.particle_resources(catalog, next, &at, stack)?;
        }
        if let Some(replacement) = &definition.cull_replacement {
            let next = catalog
                .unique_entry(&replacement.to_ascii_lowercase())
                .map_err(|error| format!("{at} → {replacement}: {}", error.preview_message()))?;
            self.particle_resources(catalog, next, &at, stack)?;
        }
        stack.pop();
        self.particles.resolved.insert(key);
        Ok(())
    }
}
