use super::super::*;
use crate::session::instance_extraction::Pivot;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Action {
    Prepare,
    Extract,
    Review,
    Cancel,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ExtractionPivotArgs {
    WorldOrigin {},
    SelectionCentre {},
    Custom { position: [f64; 3] },
}

impl From<ExtractionPivotArgs> for Pivot {
    fn from(value: ExtractionPivotArgs) -> Self {
        match value {
            ExtractionPivotArgs::WorldOrigin {} => Self::WorldOrigin,
            ExtractionPivotArgs::SelectionCentre {} => Self::SelectionCentre,
            ExtractionPivotArgs::Custom { position } => Self::Custom(DVec3::from_array(position)),
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceExtractionArgs {
    action: Action,
    token: Option<u64>,
    /// Prepare only: a new explicit relative .vmf under an existing parent directory.
    file: Option<String>,
    /// Prepare only: world_origin (default), selection_centre, or custom position.
    pivot: Option<ExtractionPivotArgs>,
    /// Prepare/Extract only; default false waits for bounded off-lock validation.
    background: Option<bool>,
}

#[tool_router(router = instance_extraction_tools, vis = "pub(in crate::mcp)")]
impl EditorServer {
    #[tool(
        description = "Inspect the owned Extract selection to instance… review, source/selection staleness, final relative path, frozen pivot choice/XYZ, exact serialized/compiler-resolved validation, world/detail/face counts and child byte hash. No reads, graphics or edits beyond cheap identity metadata checks. Undo restores only the parent; an exported child remains a file artifact.",
        annotations(read_only_hint = true)
    )]
    pub(in crate::mcp) fn get_instance_extraction(&self) -> ToolResult {
        ok(self.session().get_instance_extraction())
    }

    #[tool(
        description = "Extract visible world brushes, whole func_detail entities and existing func_instance references into a new relative child VMF. Select complete group and visibility layer trees. Object notes move too. Prepare with file, optional pivot (world_origin by default) and optional background. Extraction verifies placement, native projections, name scopes, dependencies and compiler order. It refuses unsupported metadata, partitions, inbound bindings, direct terrain or runtime selections, and depth over four. The new wrapper uses None for name fixup. Use extract with the owned token to publish without overwrite. Review transfers ownership. Cancel releases staging. Undo restores the parent only. Load contents before using edit_instance_source."
    )]
    pub(in crate::mcp) fn set_instance_extraction(
        &self,
        Parameters(args): Parameters<InstanceExtractionArgs>,
    ) -> ToolResult {
        run(|| {
            let request = match args.action {
                Action::Prepare => {
                    if args.token.is_some() {
                        return Err(
                            "Prepare accepts only file, optional pivot and optional background"
                                .into(),
                        );
                    }
                    self.session().begin_instance_extraction_with_pivot(
                        Actor::Agent,
                        args.file.as_deref().ok_or("Prepare requires file")?,
                        args.pivot.map(Pivot::from).unwrap_or_default(),
                    )?
                }
                Action::Extract => {
                    if args.file.is_some() || args.pivot.is_some() {
                        return Err("file and pivot are accepted only for Prepare".into());
                    }
                    self.session().publish_instance_extraction(
                        Actor::Agent,
                        args.token.ok_or("Extract requires token")?,
                    )?
                }
                action => {
                    if args.file.is_some() || args.pivot.is_some() || args.background.is_some() {
                        return Err("Review/Cancel accept only token".into());
                    }
                    let token = args.token.ok_or("Supply the current extraction token")?;
                    return match action {
                        Action::Review => self
                            .session()
                            .review_instance_extraction(Actor::Agent, token),
                        Action::Cancel => self
                            .session()
                            .cancel_instance_extraction(Actor::Agent, token),
                        _ => unreachable!(),
                    };
                }
            };
            if args.background.unwrap_or(false) {
                let token = request.token();
                let shared = self.session.clone();
                if let Err(error) = std::thread::Builder::new()
                    .name("instance-extraction".into())
                    .spawn(self.worker(move || {
                        let completed = request.run();
                        let _ = ToolSession::lock(&shared)
                            .finish_instance_extraction(Actor::Agent, completed);
                    }))
                {
                    let _ = self
                        .session()
                        .cancel_instance_extraction(Actor::Agent, token);
                    return Err(format!("Could not start extraction worker: {error}"));
                }
                Ok(json!({"token":token,"background":true}))
            } else {
                let completed = request.run();
                self.session()
                    .finish_instance_extraction(Actor::Agent, completed)
            }
        })
    }
}
