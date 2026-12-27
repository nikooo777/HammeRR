use super::super::*;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveDetailDictionaryArgs {
    token: String,
    text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelDetailDictionaryArgs {
    token: String,
}

#[tool_router(router = detail_dictionary_tools, vis = "pub(in crate::mcp)")]
impl EditorServer {
    #[tool(
        description = "Read the applied World's mounted detail dictionary for editing, up to 2 MiB of UTF-8. Returns the exact text, logical and physical path, and an edit token for an eligible loose file. VPK and packaged map dictionaries are read-only. This replaces a previous MCP token without writing a file. Save or cancel an open dictionary editor first."
    )]
    pub(in crate::mcp) fn open_detail_dictionary(&self) -> ToolResult {
        run(|| Ok(json!(self.session().open_detail_dictionary(Actor::Agent)?)))
    }

    #[tool(
        description = "Save the full dictionary text with the token from open_detail_dictionary. Validates UTF-8 KeyValues structure and atomically replaces the original loose file only while its binding, content and map context still match. Compile checks the active types and referenced assets. A successful save closes the draft. The file can be shared by other maps and its changes are outside map Undo."
    )]
    pub(in crate::mcp) fn save_detail_dictionary(
        &self,
        Parameters(args): Parameters<SaveDetailDictionaryArgs>,
    ) -> ToolResult {
        run(|| {
            let token = args
                .token
                .parse()
                .map_err(|_| "Use the returned detail dictionary token")?;
            Ok(json!(self.session().save_detail_dictionary(
                Actor::Agent,
                token,
                &args.text
            )?))
        })
    }

    #[tool(
        description = "Close the detail dictionary edit identified by its token without writing the file."
    )]
    pub(in crate::mcp) fn cancel_detail_dictionary(
        &self,
        Parameters(args): Parameters<CancelDetailDictionaryArgs>,
    ) -> ToolResult {
        run(|| {
            let token = args
                .token
                .parse()
                .map_err(|_| "Use the returned detail dictionary token")?;
            self.session()
                .cancel_detail_dictionary(Actor::Agent, token)?;
            Ok(json!({"cancelled": true}))
        })
    }
}
