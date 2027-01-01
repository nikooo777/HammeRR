use super::super::*;
use crate::session::assistant::{Ask, Edit};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AiToken {
    token: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    edit: Edit,
}

#[tool_router(router = assistant_tools, vis = "pub(in crate::mcp)")]
impl EditorServer {
    #[tool(
        description = "Send one paid Ask AI request with the current grid, counts and selection. Requires the chosen provider's dedicated HAMMERR_*_API_KEY environment variable. Never put keys in tool arguments. Poll get_ai_assistant. Does not apply edits."
    )]
    pub(in crate::mcp) fn ask_ai(&self, Parameters(args): Parameters<Ask>) -> ToolResult {
        run(|| {
            let token = self.session().ask_ai(Actor::Agent, args, None)?;
            Ok(json!({"token":token}))
        })
    }

    #[tool(
        description = "Queue a single structured edit for review in Ask AI without contacting a provider or using a key. Targets the current selection where applicable. Return the token to the user. Leave approval to the user unless asked to apply."
    )]
    pub(in crate::mcp) fn propose_ai_edit(
        &self,
        Parameters(args): Parameters<Proposal>,
    ) -> ToolResult {
        run(|| {
            let token = self.session().propose_ai_edit(args.edit)?;
            Ok(json!({"token":token}))
        })
    }

    #[tool(
        description = "Read the current MCP Ask AI request. Empty token means idle. Wait while waiting is true. Check error, answer, review and edit. Desktop prompts, replies and keys are private.",
        annotations(read_only_hint = true)
    )]
    pub(in crate::mcp) fn get_ai_assistant(&self) -> ToolResult {
        run(|| Ok(json!(self.session().ai_report(Actor::Agent)?)))
    }

    #[tool(
        description = "Apply the reviewed MCP proposal once as an undoable agent edit. Requires the exact get_ai_assistant token and the same map and selection. Never applies private desktop requests."
    )]
    pub(in crate::mcp) fn apply_ai_edit(
        &self,
        Parameters(args): Parameters<AiToken>,
    ) -> ToolResult {
        run(|| {
            self.session().apply_ai_edit(Actor::Agent, &args.token)?;
            Ok(json!({"applied":true}))
        })
    }

    #[tool(
        description = "Stop a pending MCP request or discard its answer or proposal. Use the exact get_ai_assistant token. The provider may bill for an already submitted request."
    )]
    pub(in crate::mcp) fn dismiss_ai(&self, Parameters(args): Parameters<AiToken>) -> ToolResult {
        run(|| {
            self.session().dismiss_ai(Actor::Agent, &args.token)?;
            Ok(json!({"dismissed":true}))
        })
    }
}
