use super::super::*;
use crate::session::model_animation::Action;

#[tool_router(router = model_animation_tools, vis = "pub(in crate::mcp)")]
impl EditorServer {
    #[tool(
        description = "Read the current model animation, sequence names, pose_parameters, pose_overrides, transition steps, time in seconds, duration, owner and control token. Playback advances without changing the token.",
        annotations(read_only_hint = true)
    )]
    pub(in crate::mcp) fn get_model_animation(&self) -> ToolResult {
        ok(self.session().model_animation())
    }

    #[tool(
        description = "Prepare one selected unparented prop_dynamic or prop_dynamic_override with Authored models on and Particle preview off. Preview a local sequence by name. Pose replaces preview-only values by parameter name, pauses and returns to time zero. Use values:{} to reset before Apply or Transition. From a paused preview, transition to a different sequence through its links and fades. Transitions are preview only. A single pose has duration zero. For motion, play, pause or seek in seconds. Seek pauses. Use each new token. Apply writes only DefaultAnim in one undo step. Cancel drops the preview."
    )]
    pub(in crate::mcp) fn set_model_animation(
        &self,
        Parameters(action): Parameters<Action>,
    ) -> ToolResult {
        run(|| {
            self.document_access()
                .change_model_animation(&mut self.session(), Actor::Agent, action)
        })
    }
}
