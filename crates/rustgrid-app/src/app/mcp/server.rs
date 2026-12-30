use std::sync::{Arc, atomic::Ordering};

use rmcp::schemars::JsonSchema;
use rmcp::serde::{Deserialize, Serialize};
use rmcp::{
    ServiceExt,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    tool, tool_router,
};
use tokio::io::{AsyncRead, AsyncWrite};

use super::host::HostClient;

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub(super) struct ToolArgs {
    /// Stable RustGrid connection profile id.
    pub connection_id: Option<String>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub table: Option<String>,
    pub query_id: Option<String>,
    pub name: Option<String>,
    pub sql: Option<String>,
    pub revision: Option<String>,
    pub result_id: Option<String>,
    pub offset: Option<usize>,
    pub page_size: Option<usize>,
    pub timeout_ms: Option<u64>,
}

#[derive(Clone)]
struct AppMcpServer {
    host: HostClient,
}

#[tool_router(server_handler)]
impl AppMcpServer {
    fn new(host: HostClient) -> Self {
        Self { host }
    }

    async fn invoke(&self, tool: &str, args: Parameters<ToolArgs>) -> CallToolResult {
        let value = serde_json::to_value(args.0).unwrap_or_default();
        match self.host.call(tool, value).await {
            Ok(value) => CallToolResult::success(vec![
                ContentBlock::json(value).unwrap_or_else(|_| ContentBlock::text("{}")),
            ]),
            Err(error) => CallToolResult::error(vec![ContentBlock::text(error)]),
        }
    }

    #[tool(description = "List the active workspace and its enabled database connections.")]
    async fn list_workspaces(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("list_workspaces", args).await
    }
    #[tool(description = "List database connections enabled for AI agents.")]
    async fn list_connections(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("list_connections", args).await
    }
    #[tool(description = "List schemas in an enabled connection and database.")]
    async fn list_schemas(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("list_schemas", args).await
    }
    #[tool(description = "List tables in an enabled connection and database.")]
    async fn list_tables(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("list_tables", args).await
    }
    #[tool(description = "Describe a table in an enabled connection.")]
    async fn describe_table(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("describe_table", args).await
    }
    #[tool(description = "List saved queries visible in RustGrid.")]
    async fn list_queries(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("list_queries", args).await
    }
    #[tool(description = "Read a saved query and get its revision token.")]
    async fn read_query(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("read_query", args).await
    }
    #[tool(description = "Create a saved query and open it in a visible tab.")]
    async fn create_query(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("create_query", args).await
    }
    #[tool(description = "Update a query only if its revision and visible tab are unchanged.")]
    async fn update_query(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("update_query", args).await
    }
    #[tool(description = "Check SQL diagnostics without executing the query.")]
    async fn check_query(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("check_query", args).await
    }
    #[tool(description = "Run SQL in a visible RustGrid query tab.")]
    async fn run_query(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("run_query", args).await
    }
    #[tool(description = "Read a page from a result started by this agent.")]
    async fn read_result(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("read_result", args).await
    }
    #[tool(description = "Cancel a running query started by this agent.")]
    async fn cancel_query(&self, args: Parameters<ToolArgs>) -> CallToolResult {
        self.invoke("cancel_query", args).await
    }
}

struct AgentGuard(Arc<std::sync::atomic::AtomicUsize>);
impl Drop for AgentGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Serve one application MCP client over any Tokio async read/write transport.
pub(crate) async fn serve_agent<R, W>(host: HostClient, read: R, write: W) -> Result<(), String>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let _guard = AgentGuard(host.connected.clone());
    host.connected.fetch_add(1, Ordering::Relaxed);
    let transport = (read, write);
    let service = AppMcpServer::new(host)
        .serve(transport)
        .await
        .map_err(|error| error.to_string())?;
    service
        .waiting()
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::{
        RoleClient, ServiceExt, model::CallToolRequestParams, transport::async_rw::AsyncRwTransport,
    };

    #[tokio::test]
    async fn rmcp_client_initializes_lists_tools_and_dispatches_to_host_channel() {
        let mut state = super::super::host::AgentState::default();
        let mut requests = state.take_receiver().unwrap();
        let client = state.client();
        let (peer, ours) = tokio::io::duplex(64 * 1024);
        let (peer_read, peer_write) = tokio::io::split(peer);
        let (ours_read, ours_write) = tokio::io::split(ours);
        tokio::spawn(async move {
            let _ = serve_agent(client, peer_read, peer_write).await;
        });
        tokio::spawn(async move {
            while let Some(request) = requests.recv().await {
                let value = match request.tool.as_str() {
                    "list_connections" => serde_json::json!({"connections":[]}),
                    "create_query" => serde_json::json!({"id":"query-test","revision":"r1"}),
                    _ => serde_json::json!({}),
                };
                let _ = request.answer.send(Ok(value));
            }
        });
        let transport = AsyncRwTransport::<RoleClient, _, _>::new(ours_read, ours_write);
        let mcp = ().serve(transport).await.unwrap();
        let tools = mcp.list_tools(None).await.unwrap();
        assert_eq!(tools.tools.len(), 13);
        let result = mcp
            .call_tool(CallToolRequestParams::new("create_query"))
            .await
            .unwrap();
        assert!(!result.is_error.unwrap_or(false));
        assert!(result.content.iter().any(|item| {
            item.as_text()
                .is_some_and(|text| text.text.contains("query-test"))
        }));
    }
}
