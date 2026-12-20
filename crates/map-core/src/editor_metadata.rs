pub fn is_storage_key(key: &str) -> bool {
    crate::context::is_storage_key(key) || crate::instance_order::is_storage_key(key)
}

pub fn check_storage_limit(vmf: &source_formats::vmf::Vmf) -> Result<(), String> {
    let properties = &vmf.world.properties;
    if properties.iter().any(|(key, _)| is_storage_key(key)) {
        crate::retained_metadata::check_property_count(properties.0.len(), "Editor metadata")?;
    }
    Ok(())
}
