use std::collections::BTreeSet;
use std::io;
use std::path::Path;

use crate::{
    gamefs::asset_relative,
    keyvalues::{self, Node},
};

pub const MAX_MANIFEST_SCRIPTS: usize = 128;
pub const MAX_SCRIPT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_CUES: usize = 8192;
pub const MAX_VARIANTS: usize = 128;

pub fn level_script_path(path: &Path) -> Result<String, String> {
    crate::entity_resources::map_script_path(path, "maps/", "_level_sounds")
}

pub fn uses_soundscape(class: &str) -> bool {
    class.eq_ignore_ascii_case("env_soundscape")
        || class.eq_ignore_ascii_case("env_soundscape_triggerable")
}

#[derive(Debug, Clone)]
pub struct Cue {
    pub name: String,
    pub waves: Vec<String>,
    pub channel: Option<String>,
    pub volume: Option<String>,
    pub pitch: Option<String>,
    pub sound_level: Option<String>,
}

#[derive(Debug)]
pub struct AudioInfo {
    pub codec: &'static str,
    pub channels: Option<u16>,
    pub sample_rate: Option<u32>,
    pub duration: Option<f64>,
    pub loops: bool,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn document(text: &str) -> io::Result<Vec<Node>> {
    if text.len() > MAX_SCRIPT_BYTES {
        return Err(invalid("Sound script exceeds its byte limit"));
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut depth = 0usize;
    let mut quoted = false;
    while index < bytes.len() {
        if !quoted && bytes[index..].starts_with(b"//") {
            index += bytes[index..]
                .iter()
                .position(|byte| *byte == b'\n')
                .unwrap_or(bytes.len() - index);
            continue;
        }
        if !quoted && bytes[index..].starts_with(b"/*") {
            index += 2;
            index += bytes[index..]
                .windows(2)
                .position(|part| part == b"*/")
                .map_or(bytes.len() - index, |end| end + 2);
            continue;
        }
        match bytes[index] {
            b'"' => quoted = !quoted,
            b'{' if !quoted => {
                depth += 1;
                if depth > 32 {
                    return Err(invalid("Sound script nesting exceeds 32 blocks"));
                }
            }
            b'}' if !quoted => depth = depth.saturating_sub(1),
            _ => {}
        }
        index += 1;
    }
    keyvalues::parse_lenient(text).map_err(|error| invalid(&error.to_string()))
}

pub struct ManifestScript {
    pub path: String,
    pub preload: bool,
}

fn manifest_fields(text: &str, root_name: Option<&str>) -> io::Result<Vec<Node>> {
    let nodes = document(text)?;
    let [root]: [Node; 1] = nodes
        .try_into()
        .map_err(|_| invalid("Sound manifest needs one root block"))?;
    if root_name.is_some_and(|name| !root.key.eq_ignore_ascii_case(name)) {
        return Err(invalid("Sound manifest root is missing"));
    }
    let keyvalues::Value::Block(fields) = root.value else {
        return Err(invalid("Sound manifest requires a block"));
    };
    if fields.len() > MAX_MANIFEST_SCRIPTS {
        return Err(invalid("Sound manifest exceeds 128 scripts"));
    }
    Ok(fields)
}

fn script_path(field: &Node) -> io::Result<String> {
    let path = asset_relative(
        field
            .as_str()
            .ok_or_else(|| invalid("Sound script path must be a string"))?,
    )?;
    if !path.starts_with("scripts/") || !path.ends_with(".txt") {
        return Err(invalid("Sound script paths require scripts/*.txt"));
    }
    Ok(path)
}

pub const SOUNDSCAPE_MANIFEST: &str = "scripts/soundscapes_manifest.txt";

pub fn soundscape_path(map: &std::path::Path) -> Result<String, String> {
    crate::entity_resources::map_script_path(map, "scripts/soundscapes_", "")
}

pub fn soundscape_files(text: &str) -> io::Result<Vec<String>> {
    manifest_fields(text, None)?
        .iter()
        .map(|field| {
            if !field.key.eq_ignore_ascii_case("file") {
                return Err(invalid("Expected file in soundscape manifest"));
            }
            script_path(field)
        })
        .collect()
}

pub fn manifest_scripts(text: &str) -> io::Result<Vec<ManifestScript>> {
    manifest_fields(text, Some("game_sounds_manifest"))?
        .iter()
        .map(|field| {
            if !field.key.eq_ignore_ascii_case("preload_file")
                && !field.key.eq_ignore_ascii_case("precache_file")
            {
                return Err(invalid("Unsupported sound manifest declaration"));
            }
            Ok(ManifestScript {
                path: script_path(field)?,
                preload: field.key.eq_ignore_ascii_case("preload_file"),
            })
        })
        .collect()
}

pub fn parse_script(text: &str) -> io::Result<Vec<Cue>> {
    let nodes = document(text)?;
    if nodes.len() > MAX_CUES {
        return Err(invalid("Sound script has too many entries"));
    }
    let mut result = Vec::with_capacity(nodes.len());
    for node in nodes {
        if node.key.eq_ignore_ascii_case("#include") || node.key.eq_ignore_ascii_case("#base") {
            return Err(invalid(
                "Sound-script include/base directives are not resolved; choose a sound file or a flattened script",
            ));
        }
        let Some(fields) = node.children() else {
            continue;
        };
        if node.key.is_empty() || node.key.len() > 255 || node.key.contains(['\0', '\n', '\r']) {
            return Err(invalid("Sound script entry name is invalid"));
        }
        let field = |key: &str| {
            fields
                .iter()
                .find(|node| node.key.eq_ignore_ascii_case(key))
                .and_then(Node::as_str)
                .map(str::to_owned)
        };
        let mut waves = Vec::new();
        for field in fields {
            if field.key.eq_ignore_ascii_case("wave") {
                let value = field.as_str().ok_or_else(|| {
                    invalid(&format!("Sound entry {}: wave must be a string", node.key))
                })?;
                waves.push(value.to_owned());
            } else if field.key.eq_ignore_ascii_case("rndwave") {
                let variants = field.children().ok_or_else(|| {
                    invalid(&format!(
                        "Sound entry {}: rndwave must be a block",
                        node.key
                    ))
                })?;
                for variant in variants {
                    if variant.key.eq_ignore_ascii_case("wave") {
                        let value = variant.as_str().ok_or_else(|| {
                            invalid(&format!(
                                "Sound entry {}: rndwave wave must be a string",
                                node.key
                            ))
                        })?;
                        waves.push(value.to_owned());
                    }
                }
            }
            if waves.len() > MAX_VARIANTS {
                return Err(invalid("Sound entry has too many wave variants"));
            }
        }
        result.push(Cue {
            name: node.key.clone(),
            waves,
            channel: field("channel"),
            volume: field("volume"),
            pitch: field("pitch"),
            sound_level: field("soundlevel"),
        });
    }
    Ok(result)
}

pub fn level_overrides(path: &str, bytes: &[u8]) -> Result<Vec<Cue>, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| format!("{path}: {error}"))?;
    let cues = parse_script(text).map_err(|error| format!("{path}: {error}"))?;
    let mut names = BTreeSet::new();
    for cue in &cues {
        if !names.insert(cue.name.to_ascii_lowercase()) {
            return Err(format!("{path}: ambiguous level sound cue {}", cue.name));
        }
        if cue.waves.is_empty() {
            return Err(format!(
                "{path}: sound cue {} has no declared waves",
                cue.name
            ));
        }
    }
    Ok(cues)
}

pub fn is_audio_file(value: &str) -> bool {
    value
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("mp3"))
}

pub fn dependency_path(value: &str) -> io::Result<String> {
    if value.to_ascii_lowercase().contains("$gender") {
        return Err(invalid("dynamic $gender sound paths are unsupported"));
    }
    audio_path(value).map(|relative| format!("sound/{relative}"))
}

pub fn audio_path(value: &str) -> io::Result<String> {
    let value = value.trim();
    let flags = value
        .chars()
        .take_while(|character| "*?!#><^@)}".contains(*character))
        .collect::<String>();
    if flags.contains(['?', '!']) {
        return Err(invalid(
            "Voice and sentence sounds need the game; choose a WAV/MP3 file for audition",
        ));
    }
    let path = asset_relative(&value[flags.len()..])?;
    let path = path.strip_prefix("sound/").unwrap_or(&path);
    if !is_audio_file(path) || path.len() > 1024 {
        return Err(invalid("Choose a relative WAV or MP3 sound path"));
    }
    Ok(path.to_owned())
}

pub fn inspect_audio(path: &str, data: &[u8]) -> io::Result<AudioInfo> {
    if path.ends_with(".mp3") {
        if !data.starts_with(b"ID3")
            && !(data.len() >= 2 && data[0] == 0xff && data[1] & 0xe0 == 0xe0)
        {
            return Err(invalid("MP3 header is missing"));
        }
        return Ok(AudioInfo {
            codec: "MP3",
            channels: None,
            sample_rate: None,
            duration: None,
            loops: false,
        });
    }
    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(invalid("A little-endian RIFF/WAVE file is required"));
    }
    let integer = |offset: usize| u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
    let end = 8usize
        .checked_add(integer(4) as usize)
        .filter(|&end| end >= 12 && end <= data.len())
        .ok_or_else(|| invalid("WAV RIFF size exceeds its data"))?;
    let mut offset = 12;
    let mut format = None;
    let mut samples = None;
    let mut audio_bytes = 0usize;
    let mut loops = false;
    while offset < end {
        if end - offset < 8 {
            return Err(invalid("WAV chunk header is incomplete"));
        }
        let size = integer(offset + 4) as usize;
        let start = offset + 8;
        let stop = start
            .checked_add(size)
            .filter(|&stop| stop <= end)
            .ok_or_else(|| invalid("WAV chunk exceeds its RIFF data"))?;
        match &data[offset..offset + 4] {
            b"fmt " => {
                if size < 16 {
                    return Err(invalid("WAV format chunk is incomplete"));
                }
                let short =
                    |index: usize| u16::from_le_bytes(data[index..index + 2].try_into().unwrap());
                let (codec, channels, rate, bytes) = (
                    short(start),
                    short(start + 2),
                    integer(start + 4),
                    integer(start + 8),
                );
                if !(1..=8).contains(&channels) || !(1..=384000).contains(&rate) || bytes == 0 {
                    return Err(invalid("WAV channels or sample rate exceed preview limits"));
                }
                format = Some((codec, channels, rate, bytes));
            }
            b"cue " if size >= 4 => loops |= integer(start) > 0,
            b"smpl" if size >= 32 => loops |= integer(start + 28) > 0,
            b"fact" if size >= 4 => samples = Some(integer(start)),
            b"data" => {
                audio_bytes = audio_bytes
                    .checked_add(size)
                    .ok_or_else(|| invalid("WAV data length overflow"))?
            }
            _ => {}
        }
        offset = stop
            .checked_add(size % 2)
            .ok_or_else(|| invalid("WAV padding overflow"))?;
        if offset > end {
            return Err(invalid("WAV chunk padding is missing"));
        }
    }
    let (codec, channels, rate, bytes) =
        format.ok_or_else(|| invalid("WAV format chunk is missing"))?;
    Ok(AudioInfo {
        codec: match codec {
            1 => "PCM WAV",
            3 => "Float WAV",
            2 => "MS ADPCM WAV",
            17 => "IMA ADPCM WAV",
            _ => "Compressed WAV",
        },
        channels: Some(channels),
        sample_rate: Some(rate),
        duration: if matches!(codec, 1 | 3) {
            Some(audio_bytes as f64 / f64::from(bytes))
        } else {
            samples.map(|samples| f64::from(samples) / f64::from(rate))
        },
        loops,
    })
}
