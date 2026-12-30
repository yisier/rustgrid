//! RustGrid's application MCP service: AI agents create queries, run them and read results
//! through the window the user is looking at.
//!
//! Protocol work stays on Tokio (`server`); every application state access goes through one
//! channel handled on the GPUI thread (`host`). `access` decides which SQL may run without asking,
//! `approval` queues the rest, and `runs` keeps what each agent started.
mod access;
mod approval;
mod bridge;
mod host;
mod panel;
mod runs;
mod server;
#[cfg(test)]
mod tests;

pub(crate) use host::AgentState;
