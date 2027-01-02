use super::super::*;
use crate::session::assistant::{Ask, Edit, Plan};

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
        description = "Ask for advice or a plan using up to two paid calls with the current grid, counts and selection. Requires the provider's dedicated HAMMERR_*_API_KEY environment variable. Never put keys in tool arguments. Poll get_ai_assistant. Does not run tools."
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
        description = "Propose 1 to 12 ordered MCP calls for review without a provider. Each step has tool and arguments. Optional pick lists JSON pointers to show. Use literal values. Omit document_id inside steps except for show_document. No recursive assistant calls. Nothing runs before approval."
    )]
    pub(in crate::mcp) fn propose_ai_plan(&self, Parameters(plan): Parameters<Plan>) -> ToolResult {
        run(|| {
            let token = self.session().propose_ai_plan(plan)?;
            Ok(json!({"token":token}))
        })
    }

    #[tool(
        description = "Start exactly the reviewed MCP plan after user approval. The response acknowledges start only. Poll get_ai_assistant for completion, errors and results. Earlier steps stand on failure. File writes, game actions and workspace effects can be irreversible. Use the original tool for Close, Quit or Restore workspace from MCP."
    )]
    pub(in crate::mcp) fn run_ai_plan(&self, Parameters(args): Parameters<AiToken>) -> ToolResult {
        run(|| {
            self.session().run_ai_plan(Actor::Agent, &args.token)?;
            Ok(json!({"started":true,"token":args.token}))
        })
    }

    #[tool(
        description = "Read the current MCP Ask AI request. Empty token means idle. Wait while waiting is true. Check error, answer, completed and total. Review plan before run_ai_plan or legacy edit before apply_ai_edit. Desktop requests are private.",
        annotations(read_only_hint = true)
    )]
    pub(in crate::mcp) fn get_ai_assistant(&self) -> ToolResult {
        let mut session = self.session();
        let report = match session.ai_report(Actor::Agent) {
            Ok(report) => report,
            Err(error) => return fail(error),
        };
        let mut result = ok(json!(report))?;
        result.content.extend_from_slice(report.attachments);
        Ok(result)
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
        description = "Stop a pending MCP request, stop a running plan after the current tool, or discard an answer or proposal. Use the exact get_ai_assistant token. The provider may bill for a submitted request."
    )]
    pub(in crate::mcp) fn dismiss_ai(&self, Parameters(args): Parameters<AiToken>) -> ToolResult {
        run(|| {
            let dismissed = self.session().dismiss_ai(Actor::Agent, &args.token)?;
            Ok(json!({"dismissed":dismissed, "stopping":!dismissed}))
        })
    }
}
