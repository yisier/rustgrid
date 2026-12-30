//! RustGrid application MCP service. Protocol work stays on Tokio; all application state is
//! reached through the GPUI host channel.
mod approval;
mod host;
mod results;
mod server;

pub(crate) use host::AgentState;
