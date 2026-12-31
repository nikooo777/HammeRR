use super::{Arc, BTreeMap, Collection, Input, Node, Vmf, keyvalues, sound};
use source_formats::vmf::portable;

use sound::SOUNDSCAPE_MANIFEST as MANIFEST;

struct Definition {
    path: Arc<str>,
    commands: Vec<Node>,
    duplicate: bool,
}

pub(super) struct Catalog {
    definitions: BTreeMap<String, Definition>,
    remaining: usize,
}

impl Catalog {
    fn add(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        self.remaining = self
            .remaining
            .checked_sub(bytes.len())
            .ok_or("Soundscapes exceed 8 MiB")?;
        let text = String::from_utf8_lossy(bytes);
        let nodes = keyvalues::parse_bounded(text.trim_start_matches('\u{feff}'), 32, 32768)
            .map_err(|e| format!("{path}: {e}"))?;
        if matches!(text, std::borrow::Cow::Owned(_)) && has_replacement(&nodes) {
            return Err(format!("{path}: invalid UTF-8 outside soundscape comments"));
        }
        let path = Arc::<str>::from(path);
        for node in nodes {
            let keyvalues::Value::Block(commands) = node.value else {
                return Err(format!(
                    "{path}: unsupported soundscape directive {}",
                    node.key
                ));
            };
            if commands.is_empty() {
                continue;
            }
            if node.key.len() > 256 {
                return Err(format!("{path}: soundscape name exceeds 256 bytes"));
            }
            let name = node.key.to_ascii_lowercase();
            let duplicate = self.definitions.contains_key(&name);
            self.definitions.insert(
                name,
                Definition {
                    path: path.clone(),
                    commands,
                    duplicate,
                },
            );
            if self.definitions.len() > 32768 {
                return Err("Soundscape catalog exceeds 32768 definitions".into());
            }
        }
        Ok(())
    }

    fn visit(
        &self,
        collection: &mut Collection<'_>,
        name: &str,
        from: &str,
        stack: &mut Vec<String>,
    ) -> Result<(), String> {
        let key = name.to_ascii_lowercase();
        let definition = self
            .definitions
            .get(&key)
            .ok_or_else(|| format!("{from}: unresolved soundscape {name}"))?;
        if stack.is_empty() && definition.duplicate {
            return Err(format!("{from}: ambiguous soundscape {name}"));
        }
        if stack.contains(&key) {
            return Err(format!("{from}: soundscape cycle at {name}"));
        }
        if stack.len() > 8 {
            return Err(format!(
                "{from}: {name} exceeds the client soundscape nesting limit"
            ));
        }
        let usage = (key.clone(), stack.len());
        if collection.used_soundscapes.contains(&usage) {
            return Ok(());
        }
        stack.push(key);
        let at = format!("{from} → {} → {name}", definition.path);
        for command in &definition.commands {
            let fields = command.children().unwrap_or_default();
            let field = |key: &str| {
                let mut values = fields
                    .iter()
                    .filter(|node| node.key.eq_ignore_ascii_case(key));
                match (values.next(), values.next()) {
                    (Some(value), None) => Ok(value),
                    _ => Err(format!("{at}: {} needs one {key}", command.key)),
                }
            };
            match command.key.to_ascii_lowercase().as_str() {
                "playlooping" => collection.enqueue_audio(text(field("wave")?, &at)?, &at)?,
                "playrandom" => {
                    let waves = field("rndwave")?
                        .children()
                        .filter(|v| !v.is_empty())
                        .ok_or_else(|| {
                            format!("{at}: playrandom needs a nonempty rndwave block")
                        })?;
                    for wave in waves {
                        if !wave.key.eq_ignore_ascii_case("wave") {
                            return Err(format!("{at}: expected wave in rndwave"));
                        }
                        collection.enqueue_audio(text(wave, &at)?, &at)?;
                    }
                }
                "playsoundscape" => {
                    self.visit(collection, text(field("name")?, &at)?, &at, stack)?
                }
                _ if command.children().is_some() || command.key.starts_with('#') => {
                    return Err(format!(
                        "{at}: unsupported soundscape command {}",
                        command.key
                    ));
                }
                _ => {}
            }
        }
        stack.pop();
        collection.used_soundscapes.insert(usage);
        Ok(())
    }
}

fn has_replacement(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| {
        node.key.contains(char::REPLACEMENT_CHARACTER)
            || match &node.value {
                keyvalues::Value::String(value) => value.contains(char::REPLACEMENT_CHARACTER),
                keyvalues::Value::Block(fields) => has_replacement(fields),
            }
    })
}

fn text<'a>(node: &'a Node, from: &str) -> Result<&'a str, String> {
    node.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("{from}: invalid soundscape {}", node.key))
}

impl Collection<'_> {
    pub(super) fn retain_soundscapes(&mut self, vmf: &Vmf) -> Result<(), String> {
        if self.soundscapes.is_none()
            && let Some(map) = self.source.or(self.destination)
            && let Input::Package(package) = &self.input
            && portable::uses_soundscapes(vmf, map, |path| package.assets.contains_key(path))
        {
            self.soundscapes = Some(Ok(self.load_soundscapes()?));
        }
        Ok(())
    }

    fn load_soundscapes(&mut self) -> Result<Arc<Catalog>, String> {
        let data = self.read_required(MANIFEST, "soundscapes", sound::MAX_SCRIPT_BYTES)?;
        let text = std::str::from_utf8(&data).map_err(|e| format!("{MANIFEST}: {e}"))?;
        let mut files = sound::soundscape_files(text).map_err(|e| format!("{MANIFEST}: {e}"))?;
        self.registry_sources.insert(MANIFEST.into());
        let mut catalog = Catalog {
            remaining: 8 * 1024 * 1024,
            definitions: BTreeMap::new(),
        };
        for file in &files {
            let data = self.read_required(file, MANIFEST, sound::MAX_SCRIPT_BYTES)?;
            catalog.add(file, &data)?;
            self.registry_sources.insert(file.clone());
        }
        files.push(MANIFEST.into());
        if let Some((path, data)) =
            self.map_script(sound::soundscape_path, &files, sound::MAX_SCRIPT_BYTES)?
        {
            catalog.add(&path, &data)?;
        }
        Ok(Arc::new(catalog))
    }

    pub(super) fn soundscape(&mut self, name: &str, from: &str) -> Result<(), String> {
        if self.soundscapes.is_none() {
            self.soundscapes = Some(self.load_soundscapes());
        }
        let catalog = self
            .soundscapes
            .as_ref()
            .ok_or("Missing soundscape catalog")?
            .as_ref()
            .map_err(|error| format!("{from}: {error}"))?
            .clone();
        catalog.visit(self, name, from, &mut Vec::new())
    }
}
