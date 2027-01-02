use std::sync::{OnceLock, Weak};

use rmcp::RoleServer;
use rmcp::model::{
    CallToolRequest, CallToolRequestParams, CallToolResult, ClientJsonRpcMessage, ClientRequest,
    JsonObject, RequestId, ServerResult, Tool,
};
use rmcp::transport::OneshotTransport;

use super::{Core, EditorServer, Workspace, WorkspaceServer, routing};
use crate::mcp::{close, params::CloseDocumentArgs};
use crate::runtime::SharedSession;

pub(crate) fn catalog() -> Result<&'static [Tool], String> {
    static CATALOG: OnceLock<Vec<Tool>> = OnceLock::new();
    let tools = routing::tools()?;
    Ok(CATALOG.get_or_init(|| {
        let assistant = EditorServer::assistant_tools();
        tools
            .iter()
            .filter(|tool| !assistant.has_route(tool.name.as_ref()))
            .cloned()
            .collect()
    }))
}

pub(crate) fn definition(name: &str) -> Result<&'static Tool, String> {
    catalog()?
        .iter()
        .find(|t| t.name == name)
        .ok_or_else(|| format!("Unknown tool or recursive assistant call: {name}"))
}

pub(crate) fn terminal(name: &str) -> bool {
    matches!(name, close::TOOL_NAME | "quit_all" | "restore_workspace")
}

#[derive(Clone)]
pub(crate) struct Route {
    workspace: Weak<Core>,
    selector: String,
}

impl Route {
    pub(super) fn new(workspace: &Workspace, selector: &str) -> Self {
        Self {
            workspace: std::sync::Arc::downgrade(&workspace.0),
            selector: selector.into(),
        }
    }

    fn workspace(&self) -> Result<Workspace, String> {
        self.workspace
            .upgrade()
            .map(Workspace)
            .ok_or("The workspace is closed.".into())
    }

    pub(crate) fn session(&self) -> Result<SharedSession, String> {
        let entry = self.workspace()?.0.factory.resolve(Some(&self.selector))?;
        Ok(entry.document().session().clone())
    }

    pub(crate) async fn call(
        &self,
        name: String,
        mut args: JsonObject,
    ) -> Result<CallToolResult, String> {
        let workspace = self.workspace()?;
        let entry = workspace.0.factory.resolve(Some(&self.selector))?;
        if name == close::TOOL_NAME {
            let args: CloseDocumentArgs = routing::parse(Some(args)).map_err(|e| e.to_string())?;
            let review = entry.document().document_close_review()?;
            if args.review_token != review.token() {
                return Err("Close review expired. Check get_map_info again.".into());
            }
            workspace.close_native(&self.selector, &review, args.discard_changes)?;
            return crate::mcp::ok(serde_json::json!({"accepted":true})).map_err(|e| e.to_string());
        }
        if name == "quit_all" {
            let args: routing::QuitArgs = routing::parse(Some(args)).map_err(|e| e.to_string())?;
            let review = workspace.quit_review()?;
            if args.review_token != review.token() {
                return Err("Quit review expired. Check get_quit_review again.".into());
            }
            workspace.quit_all_native(&review, args.discard_changes)?;
            return crate::mcp::ok(serde_json::json!({"accepted":true})).map_err(|e| e.to_string());
        }
        if !routing::workspace_command(&name) {
            args.insert("document_id".into(), self.selector.clone().into());
        }
        let params = CallToolRequestParams::new(name).with_arguments(args);
        let request = ClientRequest::CallToolRequest(CallToolRequest::new(params));
        let message = ClientJsonRpcMessage::request(request, RequestId::Number(1));
        let (transport, mut replies) = OneshotTransport::<RoleServer>::new(message);
        let service = rmcp::service::serve_directly(WorkspaceServer(workspace), transport, None);
        while let Some(message) = replies.recv().await {
            if let Some((result, _)) = message.into_result() {
                service
                    .waiting()
                    .await
                    .map_err(|e| format!("MCP dispatch failed: {e}"))?;
                return match result {
                    Ok(ServerResult::CallToolResult(result)) => Ok(result),
                    Ok(_) => Err("The tool did not return a completed MCP result.".into()),
                    Err(error) => Err(error.to_string()),
                };
            }
        }
        Err("MCP stopped before its tool returned a result. Check the map.".into())
    }
}
