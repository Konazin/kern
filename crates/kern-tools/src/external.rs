//! What a tool from outside Kern looks like, such as those of an MCP server.

use kern_llm::Cancel;
use serde_json::Value;

/// A tool that Kern did not write. The person always decides whether each call runs.
pub trait ExternalTool: Send + Sync {
    /// Who provides it, shown to the person when asking.
    fn source(&self) -> &str;

    fn name(&self) -> &str;

    fn description(&self) -> &str;

    /// JSON schema of the arguments.
    fn parameters(&self) -> Value;

    /// Whether it claims to change nothing. It only decides if the tool exists while planning; nobody
    /// checks the claim, so it never replaces the approval.
    fn reads_only(&self) -> bool {
        false
    }

    /// Returns the text for the model. It should give up soon after `cancel` is set.
    fn call(&self, arguments: &Value, cancel: &Cancel) -> Result<String, String>;
}
