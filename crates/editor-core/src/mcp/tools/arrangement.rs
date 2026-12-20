use super::super::*;
use crate::session::arrangement::Change;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(extend("type" = "object"))]
pub enum ArrangementArgs {
    Prepare {},
    Pose {
        token: String,
        entity: u32,
        body: usize,
        angles: [f64; 3],
    },
    Simulate {
        token: String,
        seconds: f64,
        #[serde(default)]
        fixed: Vec<u32>,
    },
    Bake {
        token: String,
        entities: Vec<u32>,
    },
    Cancel {
        token: String,
    },
}

#[tool_router(router = arrangement_tools, vis = "pub(in crate::mcp)")]
impl EditorServer {
    #[tool(
        description = "Read the shared physics arrangement and its current token. Each prop lists its numeric entity ID and physics bodies with world pitch, yaw and roll in degrees.",
        annotations(read_only_hint = true)
    )]
    pub(in crate::mcp) fn get_physics_arrangement(&self) -> ToolResult {
        ok(self.session().arrangement())
    }

    #[tool(
        description = "Prepare the selected props and solid support brushes. Only the selected objects participate. Pose one body and its descendants by world pitch, yaw and roll. Simulate from rest for 1/120 to 10 seconds with optional fixed entity IDs. This editor solver uses Earth gravity and omits contacts within each ragdoll. Use each new token. Bake writes only the listed changed entities in one Undo step and discards the rest. Cancel drops the preview."
    )]
    pub(in crate::mcp) fn set_physics_arrangement(
        &self,
        Parameters(args): Parameters<ArrangementArgs>,
    ) -> ToolResult {
        use ArrangementArgs::*;
        run(|| {
            let (token, change) = match args {
                Prepare {} => (None, Change::Prepare),
                Pose {
                    token,
                    entity,
                    body,
                    angles,
                } => (
                    Some(parse_token(&token)?),
                    Change::Pose {
                        entity,
                        body,
                        angles: glam::DVec3::from_array(angles),
                    },
                ),
                Simulate {
                    token,
                    seconds,
                    fixed,
                } => (
                    Some(parse_token(&token)?),
                    Change::Simulate {
                        seconds,
                        fixed: fixed.into_iter().collect(),
                    },
                ),
                Bake { token, entities } => {
                    return self.session().bake_arrangement(
                        Actor::Agent,
                        parse_token(&token)?,
                        entities.into_iter().collect(),
                    );
                }
                Cancel { token } => {
                    let mut session = self.session();
                    session.cancel_arrangement(Actor::Agent, parse_token(&token)?)?;
                    return Ok(session.arrangement());
                }
            };
            let request = self
                .session()
                .start_arrangement(Actor::Agent, token, change)?;
            let completed = request.run();
            self.session().finish_arrangement(completed)
        })
    }
}
