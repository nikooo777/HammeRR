use editor_core::shortcuts::{Bindings, Command};
use slint::{Model, ModelRc, VecModel};

use crate::identity::parse_id;
use crate::runtime::DocumentAccess;
use crate::session::{Actor, ObjectFilter, SelectMode, Session};
use crate::{AppWindow, PaletteRow};

const OBJECT_ROWS: usize = 8;

fn shortcut_command(id: &str) -> Option<Command> {
    Some(match id {
        "new-map" => Command::NewMap,
        "open-map" => Command::OpenMap,
        "save-map" => Command::SaveMap,
        "save-map-as" => Command::SaveMapAs,
        "copy" => Command::Copy,
        "cut" => Command::Cut,
        "paste" => Command::Paste,
        "undo" => Command::Undo,
        "redo" => Command::Redo,
        "frame-selection" => Command::FrameSelection,
        "duplicate" => Command::DuplicateSelection,
        "delete" => Command::DeleteSelection,
        "perspective" => Command::Perspective,
        "top" => Command::Top,
        "front" => Command::Front,
        "side" => Command::Side,
        "objects" => Command::Objects,
        "faces" => Command::Faces,
        "show-grid" => Command::ShowGrid,
        "asset-panel" => Command::AssetPanel,
        "snap" => Command::SnapToGrid,
        "tool-textures" => Command::ToolTextures,
        "selection-outlines" => Command::SelectionOutlines,
        "select-tool" => Command::SelectTool,
        "move-tool" => Command::MoveTool,
        "rotate-tool" => Command::RotateTool,
        "scale-tool" => Command::ScaleTool,
        "block" => Command::DrawBrush,
        "clip" => Command::ClipMode,
        "hide-editor" => Command::HideSelectionInEditor,
        "show-editor-hidden" => Command::ShowAllEditorHidden,
        _ => return None,
    })
}

fn command_keys(bindings: &Bindings, id: &str) -> String {
    shortcut_command(id)
        .map(|command| bindings.label(command))
        .filter(|label| label != "Unbound")
        .unwrap_or_default()
}

fn search_terms(id: &str) -> &'static str {
    match id {
        "measure" => "ruler distance length measurements",
        "draw-path" => "linked path_track path_corner train waypoint node",
        "linked-path" => "path_track path_corner train waypoint duplicate",
        "outliner" => "objects tree list hierarchy",
        "inspector" => "properties object entity panel",
        "paste-special" => "clipboard rotate scale offset",
        "browse-materials" => "browser texture",
        "browse-model" => "browse browser prop mesh",
        "browse-sound" => "browse browser audio wav",
        "browse-particle" => "browse browser effect",
        "preferences" => "settings options",
        "world-settings" => "map properties skybox worldspawn",
        "pool-settings" => "water slime liquid current pressure damping physics brush",
        "create-player-current" => "water slime pool flow trigger_push speed yaw swim",
        "textures" => "uv offset scale rotation align justify fit lightmap material",
        "face-textures" => "wrap connected sample paint random offsets uv atlas pack",
        "place-overlay" => "decal poster sign graffiti picture stain",
        "overlay" => "decal cover water transition refit corners",
        "layers" => "visgroup",
        "working-region" => "cordon radius culling",
        "compile-region" => "cordon",
        "reshape" => "vertex edge corner ridge",
        "clip" => "slice cut split",
        "carve" => "subtract boolean",
        "hollow" => "room",
        "tie" => "brush entity func_detail door",
        "place-entity" => "add light prop spawn",
        "repeat-array" => "duplicate copies pattern",
        "surface-scatter" => "random foliage",
        "object-report" => "search entity report go to id",
        "map-checks" => "problems errors validate",
        "pointfile" => "leak",
        "leak-path" => "pointfile",
        "run-map" => "play test launch game",
        "native-view" => "camera perspective native game screenshot capture png lighting skybox",
        "compile" => "bsp vbsp vvis vrad",
        "build-settings" => "compile options quality",
        "compiled-visibility" => "pvs vis portals leaf",
        "baked-lightmaps" => "lighting vrad",
        "sky3d" => "skybox",
        "prefabs" => "library",
        "connections" => "inputs outputs i/o",
        "bulk-connections" => "bulk several inputs outputs i/o",
        "references" => "targetname",
        "arrange-physics" => "drop simulate settle ragdoll",
        "measurements" => "measurements saved ruler grid workplane",
        "create-terrain" => "displacement",
        "edit-terrain" => "displacement sculpt noise smooth blend",
        "asset-panel" => {
            "browser library materials models sounds particles prefabs content textures"
        }
        "edit-overlays" => "refit move corners rebind water transition",
        "terrain-triangles" => "displacement walkable vertices",
        "remove-terrain" => "displacement",
        "manual" => "help documentation",
        "undo" | "redo" => "history",
        "recovery" => "autosave backup crash",
        "frame-selection" => "center zoom focus",
        _ => "",
    }
}

const SCATTERED_MATCH: usize = 3;
const MAKING_VERBS: [&str; 3] = ["place ", "create ", "draw "];

fn word_stem(word: &str) -> &str {
    ["ing", "ers", "er", "es", "e", "s"]
        .iter()
        .find_map(|suffix| word.strip_suffix(suffix).filter(|stem| stem.len() >= 4))
        .unwrap_or(word)
}

fn command_rows(app: &AppWindow, session: &Session, query: &str) -> Vec<PaletteRow> {
    let bindings = session.keyboard_shortcuts_snapshot().current;
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut ranked: Vec<((bool, bool, usize), PaletteRow)> = app
        .get_palette_commands()
        .iter()
        .filter_map(|command| {
            let title = command.title.to_lowercase();
            let text = format!(
                "{title} {} {}",
                command.group.to_lowercase(),
                search_terms(&command.id)
            );
            words
                .iter()
                .all(|word| text.contains(word_stem(word)))
                .then(|| {
                    let first_word = words.first().map_or("", String::as_str);
                    let made_thing = MAKING_VERBS
                        .iter()
                        .find_map(|verb| title.strip_prefix(verb));
                    let distance = if made_thing.is_some_and(|thing| thing.starts_with(first_word))
                    {
                        0
                    } else if title.starts_with(first_word) {
                        1
                    } else if words.iter().all(|word| title.contains(word_stem(word))) {
                        2
                    } else if words.iter().any(|word| title.contains(word_stem(word))) {
                        SCATTERED_MATCH
                    } else {
                        4
                    };
                    let row = PaletteRow {
                        object: false,
                        keys: command_keys(&bindings, &command.id).into(),
                        id: command.id,
                        title: command.title,
                        detail: if command.enabled || command.needs.is_empty() {
                            command.group
                        } else {
                            command.needs
                        },
                        kind: Default::default(),
                        enabled: command.enabled,
                    };
                    ((distance == SCATTERED_MATCH, !row.enabled, distance), row)
                })
        })
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, row)| row).collect()
}

fn object_rows(session: &Session, query: &str) -> Vec<PaletteRow> {
    let query = query.trim();
    if query.chars().count() < 2 {
        return Vec::new();
    }
    let filter = ObjectFilter {
        query: Some(query.to_owned()),
        ..ObjectFilter::default()
    };
    match session.object_report(&filter) {
        Ok(objects) => objects
            .into_iter()
            .take(OBJECT_ROWS)
            .map(|object| {
                let icon =
                    super::entities::object_icon(&object.classname, object.kind != "point_entity");
                let class = if object.classname.is_empty() {
                    "Brush".to_owned()
                } else {
                    object.classname
                };
                let title = if object.targetname.is_empty() {
                    class
                } else {
                    format!("{class} · {}", object.targetname)
                };
                PaletteRow {
                    object: true,
                    kind: icon.into(),
                    id: object.id.into(),
                    title: title.into(),
                    detail: object.kind.into(),
                    keys: Default::default(),
                    enabled: true,
                }
            })
            .collect(),
        Err(error) => vec![PaletteRow {
            object: true,
            kind: Default::default(),
            id: Default::default(),
            title: error.into(),
            detail: Default::default(),
            keys: Default::default(),
            enabled: false,
        }],
    }
}

pub(super) fn pick_object(app: &AppWindow, session: &mut Session, id: &str) -> Result<(), String> {
    session.select(&[parse_id(id)?], SelectMode::Replace)?;
    let aspect = app.get_viewport_width() / app.get_viewport_height().max(1.0);
    session.frame_selection(Actor::User, aspect)
}

pub(super) fn bind(app: &AppWindow, access: &DocumentAccess) {
    app.on_palette_search({
        let callback = super::admission::SessionCallback::new(app, access);
        move |query| {
            callback.input(|app, session| {
                let mut rows = command_rows(&app, session, &query);
                rows.extend(object_rows(session, &query));
                app.set_palette_rows(ModelRc::new(VecModel::from(rows)));
            });
        }
    });
    app.on_palette_pick_object({
        let callback = super::admission::SessionCallback::new(app, access);
        move |id| {
            callback.input(|app, session| {
                if let Err(error) = pick_object(&app, session, &id) {
                    app.set_message(error.into());
                }
            });
        }
    });
}
