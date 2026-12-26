use super::super::*;
use crate::session::instance_contents::{ChildChange, Request};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
enum ContentsToken {
    Number(u64),
    Text(String),
}

impl ContentsToken {
    fn value(self) -> Result<u64, String> {
        match self {
            Self::Number(value) => Ok(value),
            Self::Text(value) => parse_token(&value),
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum SourceAction {
    Objects,
    Preview,
    Save,
    Discard,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceSourceArgs {
    action: SourceAction,
    /// Token from the latest instance contents. Preview returns a new token for Save or Discard.
    token: ContentsToken,
    /// Exact path from stats.dependencies. Required for Objects and Preview.
    file: Option<String>,
    /// Objects only. Pages contain up to 64 eligible child objects.
    offset: Option<usize>,
    /// Preview only. Use child-local solid: or entity: IDs.
    ids: Option<Vec<String>>,
    change: Option<ChildChange>,
    background: Option<bool>,
}

impl EditorServer {
    fn run_instance_refresh(&self, request: Request, background: bool) -> Result<Value, String> {
        let token = request.token();
        if background {
            let shared = self.session.clone();
            let spawned = std::thread::Builder::new()
                .name("instance-contents".into())
                .spawn(self.worker(move || {
                    let result = request.run();
                    let _ = ToolSession::lock(&shared)
                        .finish_instance_contents_refresh(Actor::Agent, result);
                }));
            if let Err(error) = spawned {
                return self.session().fail_instance_contents_refresh(
                    Actor::Agent,
                    token,
                    format!("Could not start instance refresh: {error}"),
                );
            }
            Ok(json!({"token":token.to_string(),"background":true}))
        } else {
            let result = request.run();
            self.session()
                .finish_instance_contents_refresh(Actor::Agent, result)
        }
    }
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectInstanceContentsArgs {
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstanceContentsAction {
    Refresh,
    Cancel,
    Clear,
    Frame,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceContentsArgs {
    action: InstanceContentsAction,
    token: Option<ContentsToken>,
    ids: Option<Vec<String>>,
    aspect: Option<f32>,
    background: Option<bool>,
}

#[tool_router(router = instance_contents_tools, vis = "pub(in crate::mcp)")]
impl EditorServer {
    #[tool(
        description = "Read the current Instance contents snapshot without opening files or loading models. Page reference owners with offset and limit (1–64). Check state, error, suppression_reason and limits before using the counts or source routes. Stats count expanded objects before region filtering. static_prop_preview and runtime_prop_preview share a model cache and geometry budget. Model bounds can be null until display, picking or framing loads the models. Runtime props show their authored pose. Child hits select the outer reference. For source edits use edit_instance_source.",
        annotations(read_only_hint = true)
    )]
    pub(in crate::mcp) fn inspect_instance_contents(
        &self,
        Parameters(args): Parameters<InspectInstanceContentsArgs>,
    ) -> ToolResult {
        run(|| {
            self.session()
                .inspect_instance_contents(args.offset.unwrap_or(0), args.limit.unwrap_or(64))
        })
    }

    #[tool(
        description = "Manage Instance contents. Refresh reads the saved child VMFs through four levels, resolves whole and embedded replacements and scoped names, and checks geometry and materials. Use get_compile_settings.light_value_bindings for fields. Refresh accepts optional background:true. Poll inspect_instance_contents and use its current token for cancel, clear or frame. Frame takes optional reference ids (default selection) and aspect (default 1). Display with set_view or render_view using instance_contents:true in Objects mode. Textured shows child surfaces, a shared water pool, projections and authored prop meshes. lighting_preview includes supported child lights. Refresh after child edits. Use Reload models after asset changes. Does not build the BSP, capture reflections or simulate runtime entities."
    )]
    pub(in crate::mcp) fn set_instance_contents(
        &self,
        Parameters(args): Parameters<InstanceContentsArgs>,
    ) -> ToolResult {
        run(|| match args.action {
            InstanceContentsAction::Refresh => {
                if args.token.is_some() || args.ids.is_some() || args.aspect.is_some() {
                    return Err("Refresh accepts only action and optional background".into());
                }
                let request = self
                    .session()
                    .begin_instance_contents_refresh(Actor::Agent)?;
                self.run_instance_refresh(request, args.background.unwrap_or(false))
            }
            action => {
                if args.background.is_some() {
                    return Err("background is accepted only for Refresh".into());
                }
                let token = args
                    .token
                    .ok_or("Supply the current instance contents token")?
                    .value()?;
                let mut session = self.session();
                match action {
                    InstanceContentsAction::Cancel | InstanceContentsAction::Clear
                        if args.ids.is_some() || args.aspect.is_some() =>
                    {
                        Err("Cancel and Clear accept only action and token".into())
                    }
                    InstanceContentsAction::Cancel => {
                        session.cancel_instance_contents_refresh(Actor::Agent, token)
                    }
                    InstanceContentsAction::Clear => {
                        session.clear_instance_contents(Actor::Agent, token)
                    }
                    InstanceContentsAction::Frame => {
                        let ids = ids_or_selection(&session, args.ids.as_deref())?;
                        session.frame_instance_contents(
                            Actor::Agent,
                            token,
                            &ids,
                            args.aspect.unwrap_or(1.0),
                        )
                    }
                    InstanceContentsAction::Refresh => unreachable!(),
                }
            }
        })
    }
    #[tool(
        description = "Edit a saved child in the current parent. Refresh with set_instance_contents first. Objects lists eligible source objects. Preview moves or rotates whole brushes, detail entities, static and runtime props and nested references in child XYZ, scales brushes, or changes one nested name scope. Use local X/Y/Z degrees and pivot. Preview expands every use without writing. Save atomically replaces the child for all maps. Parent Undo cannot undo it. Discard clears the preview. Refresh after either action."
    )]
    pub(in crate::mcp) fn edit_instance_source(
        &self,
        Parameters(args): Parameters<InstanceSourceArgs>,
    ) -> ToolResult {
        run(|| {
            let token = args.token.value()?;
            if !matches!(args.action, SourceAction::Objects) && args.offset.is_some() {
                return Err("Only Objects accepts offset".into());
            }
            if !matches!(args.action, SourceAction::Preview)
                && (args.ids.is_some() || args.change.is_some() || args.background.is_some())
            {
                return Err("Only Preview accepts ids, change and background".into());
            }
            match args.action {
                SourceAction::Objects => self.session().instance_source_objects(
                    token,
                    &args.file.ok_or("Objects requires file")?,
                    args.offset.unwrap_or(0),
                ),
                SourceAction::Preview => {
                    let request = self.session().begin_instance_source_preview(
                        Actor::Agent,
                        token,
                        args.file.ok_or("Preview requires file")?,
                        parse_ids(&args.ids.ok_or("Preview requires ids")?)?,
                        args.change.ok_or("Preview requires change")?,
                    )?;
                    self.run_instance_refresh(request, args.background.unwrap_or(false))
                }
                SourceAction::Save | SourceAction::Discard if args.file.is_some() => {
                    Err("Save and Discard only accept action and token".into())
                }
                SourceAction::Save => self.session().save_instance_source(Actor::Agent, token),
                SourceAction::Discard => {
                    self.session().discard_instance_source(Actor::Agent, token)
                }
            }
        })
    }
}
