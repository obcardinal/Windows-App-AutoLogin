use std::fmt;
use std::io::{self, BufRead, Read, Write};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::macos_mcp_clients::Provider;
use crate::single_instance::{
    mcp_client_enabled, mcp_enter_account, mcp_list_accounts, mcp_open_vm, normalized_mcp_company,
    McpAccount, McpResponse,
};

mod t3_host;

const MAX_LINE_BYTES: usize = 64 * 1024;
const MODERN_VERSION: &str = "2026-07-28";
const LEGACY_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18"];
const VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_META: &str = "io.modelcontextprotocol/clientCapabilities";
const SIGN_IN_GUIDANCE: &str = "After a launch is accepted, observe Windows App and the requested VM with your desktop observation tool. \
    While two-factor authentication (2FA) is pending, let AutoLogin handle it. Keep the task running and recheck every few seconds in the same turn. \
    Do not ask the user to take over, request a code, or start another sign-in. If the prompt disappears, keep observing through the connection transition. \
    Resume the original task when the requested VM shows its unlocked desktop. Report a 2FA failure only when the request is confirmed denied or expired \
    and the VM is still unauthenticated. If you cannot observe the session, say so.";

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) enum McpError {
    Disabled,
    Unavailable,
    AccountUnavailable,
    AccessibilityRequired,
    Busy,
}

impl fmt::Display for McpError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Disabled => "Enable this client in Windows App AutoLogin under Settings → Integrations.",
            Self::Unavailable => "Open Windows App AutoLogin and check that it is ready.",
            Self::AccountUnavailable => {
                "This account is unavailable. Use list_accounts to select an available account."
            }
            Self::AccessibilityRequired => "Allow Windows App AutoLogin in System Settings → Privacy & Security → Accessibility to open a desktop.",
            Self::Busy => "Windows App AutoLogin is busy. Wait for the current operation to finish.",
        })
    }
}

impl std::error::Error for McpError {}

pub(crate) fn run(args: &[String]) -> Result<()> {
    let client = match args {
        [] => None,
        [flag, key] if flag == "--client" => {
            let registered =
                Provider::from_key(key).ok_or_else(|| anyhow::anyhow!("Unknown MCP client."))?;
            Some(t3_host::effective_client(registered))
        }
        _ => anyhow::bail!("Expected --mcp or --mcp --client <client>."),
    };
    serve(
        io::stdin().lock(),
        io::stdout().lock(),
        || client.map_or(Ok(true), mcp_client_enabled),
        || mcp_list_accounts(client),
        |id| mcp_enter_account(client, id),
        |company| mcp_open_vm(client, company),
    )
}

fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    tools_enabled: impl FnMut() -> Result<bool>,
    list: impl FnMut() -> Result<Vec<McpAccount>>,
    enter: impl FnMut(&str) -> Result<()>,
    open_vm: impl FnMut(&str) -> Result<McpResponse>,
) -> Result<()> {
    let mut server = Server {
        legacy: LegacySession::New,
        tools_enabled,
        last_tools_enabled: true,
        list,
        enter,
        open_vm,
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        let size = (&mut input)
            .take(MAX_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if size == 0 {
            return Ok(());
        }
        let response = if size > MAX_LINE_BYTES {
            if !line.ends_with(b"\n") {
                input.skip_until(b'\n')?;
            }
            Some(rpc_error(
                &Value::Null,
                -32600,
                "Request exceeds the message size limit.",
            ))
        } else {
            match serde_json::from_slice(&line) {
                Ok(request) => server.request(request),
                Err(_) => Some(rpc_error(&Value::Null, -32700, "Parse error")),
            }
        };
        if let Some(response) = response {
            serde_json::to_writer(&mut output, &response)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
}

#[derive(PartialEq)]
enum LegacySession {
    New,
    Initializing,
    Ready,
}

struct Server<V, L, E, O> {
    legacy: LegacySession,
    tools_enabled: V,
    last_tools_enabled: bool,
    list: L,
    enter: E,
    open_vm: O,
}

impl<V, L, E, O> Server<V, L, E, O>
where
    V: FnMut() -> Result<bool>,
    L: FnMut() -> Result<Vec<McpAccount>>,
    E: FnMut(&str) -> Result<()>,
    O: FnMut(&str) -> Result<McpResponse>,
{
    fn request(&mut self, request: Value) -> Option<Value> {
        let Some(method) = request.get("method").and_then(Value::as_str) else {
            return Some(rpc_error(&Value::Null, -32600, "Invalid Request"));
        };
        if request["jsonrpc"] != "2.0"
            || request.get("result").is_some()
            || request.get("error").is_some()
        {
            return Some(rpc_error(&Value::Null, -32600, "Invalid Request"));
        }
        let Some(id) = request.get("id") else {
            if method == "notifications/initialized" && self.legacy == LegacySession::Initializing {
                self.legacy = LegacySession::Ready;
            }
            return None;
        };
        if !(id.is_string() || id.is_i64() || id.is_u64()) {
            return Some(rpc_error(&Value::Null, -32600, "Invalid request ID"));
        }
        let empty = Map::new();
        let params = match request.get("params") {
            Some(Value::Object(params)) => params,
            None => &empty,
            _ => return Some(rpc_error(id, -32602, "Expected a params object")),
        };
        let modern = match modern_request(id, method, params) {
            Ok(modern) => modern,
            Err(response) => return Some(response),
        };
        let mut result = match method {
            "server/discover" => json!({
                "supportedVersions": supported_versions(), "capabilities": {"tools": {}}
            }),
            "initialize" if !modern => match initialize_legacy(id, params, &mut self.legacy) {
                Ok(result) => result,
                Err(response) => return Some(response),
            },
            "ping" if !modern => json!({}),
            _ if !modern && self.legacy != LegacySession::Ready => {
                return Some(rpc_error(
                    id,
                    -32602,
                    "Initialize the MCP session or supply per-request protocol metadata",
                ));
            }
            "tools/list" if params.get("cursor").is_some_and(|cursor| !cursor.is_null()) => {
                return Some(rpc_error(id, -32602, "Invalid cursor"));
            }
            "tools/list" => {
                // Discovery can run while AutoLogin is restarting. Keep the last known
                // visibility for this session; calls always require the live supervisor.
                if let Ok(enabled) = (self.tools_enabled)() {
                    self.last_tools_enabled = enabled;
                }
                json!({"tools": if self.last_tools_enabled { tool_descriptors() } else { json!([]) }})
            }
            "tools/call" => match self.call_tool(params) {
                Ok(result) => result,
                Err(message) => return Some(rpc_error(id, -32602, message)),
            },
            _ => return Some(rpc_error(id, -32601, "Method not found")),
        };
        if modern {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": server_info()});
            if matches!(method, "tools/list" | "server/discover") {
                result["ttlMs"] = json!(0);
                result["cacheScope"] = json!("private");
            }
        }
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn call_tool(
        &mut self,
        params: &Map<String, Value>,
    ) -> std::result::Result<Value, &'static str> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or("Missing tool name")?;
        let empty = Map::new();
        let args = match params.get("arguments") {
            Some(Value::Object(args)) => args,
            None => &empty,
            _ => return Err("Expected an arguments object"),
        };
        let result = match name {
            "list_accounts" => {
                if !args.is_empty() {
                    return Ok(tool_result("list_accounts takes no arguments.", true));
                }
                (self.list)()
                    .map(|accounts| tool_result(&json!({"accounts": accounts}).to_string(), false))
            }
            "enter_account" => {
                let id = args
                    .get("account_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty() && args.len() == 1);
                let Some(id) = id else {
                    return Ok(tool_result(
                        "Provide only account_id, using an exact ID returned by list_accounts or open_vm.",
                        true,
                    ));
                };
                (self.enter)(id).map(|()| accepted_launch("Enter request accepted."))
            }
            "open_vm" => {
                let company = args
                    .get("company")
                    .and_then(Value::as_str)
                    .and_then(normalized_mcp_company);
                let Some(company) = company.filter(|_| args.len() == 1) else {
                    return Ok(tool_result(
                        "Provide only company, with a company name such as Contoso.",
                        true,
                    ));
                };
                (self.open_vm)(company).map(|reply| match reply {
                    McpResponse::Accepted => accepted_launch(r#"{"status":"accepted"}"#),
                    McpResponse::Accounts(accounts) if accounts.is_empty() => {
                        tool_result(r#"{"status":"no_match"}"#, false)
                    }
                    McpResponse::Accounts(accounts) => tool_result(
                        &json!({"status": "multiple_matches", "accounts": accounts}).to_string(),
                        false,
                    ),
                })
            }
            _ => return Err("Unknown tool"),
        };
        Ok(match result {
            Ok(result) => result,
            Err(error) => {
                // Transport and storage errors can carry private paths or account data.
                let public = error
                    .downcast_ref::<McpError>()
                    .unwrap_or(&McpError::Unavailable);
                tool_result(&public.to_string(), true)
            }
        })
    }
}

fn modern_request(
    id: &Value,
    method: &str,
    params: &Map<String, Value>,
) -> std::result::Result<bool, Value> {
    let meta = params.get("_meta");
    if meta.is_some_and(|value| !value.is_object()) {
        return Err(rpc_error(id, -32602, "Expected a metadata object"));
    }
    let version = meta.and_then(|m| m.get(VERSION_META));
    if let Some(version) = version {
        let Some(version) = version.as_str() else {
            return Err(rpc_error(id, -32602, "Expected a protocol version string"));
        };
        if version != MODERN_VERSION {
            let mut error = rpc_error(id, -32022, "Unsupported protocol version");
            error["error"]["data"] =
                json!({"supported": supported_versions(), "requested": version});
            return Err(error);
        }
        if !meta
            .and_then(|m| m.get(CAPABILITIES_META))
            .is_some_and(Value::is_object)
        {
            return Err(rpc_error(
                id,
                -32602,
                "Missing client capabilities in request metadata",
            ));
        }
    } else if method == "server/discover" {
        return Err(rpc_error(
            id,
            -32602,
            "Missing protocol version in request metadata",
        ));
    }
    Ok(version.is_some())
}

fn initialize_legacy(
    id: &Value,
    params: &Map<String, Value>,
    session: &mut LegacySession,
) -> std::result::Result<Value, Value> {
    let Some(version) = params.get("protocolVersion").and_then(Value::as_str) else {
        return Err(rpc_error(id, -32602, "Missing protocolVersion"));
    };
    if !params.get("capabilities").is_some_and(Value::is_object)
        || !params
            .get("clientInfo")
            .is_some_and(|client| client["name"].is_string() && client["version"].is_string())
    {
        return Err(rpc_error(
            id,
            -32602,
            "Missing client capabilities or identity",
        ));
    }
    if *session != LegacySession::New {
        return Err(rpc_error(id, -32600, "Session is already initialized"));
    }
    *session = LegacySession::Initializing;
    let negotiated = LEGACY_VERSIONS
        .iter()
        .find(|candidate| **candidate == version)
        .unwrap_or(&LEGACY_VERSIONS[0]);
    Ok(
        json!({"protocolVersion": negotiated, "capabilities": {"tools": {}}, "serverInfo": server_info(), "instructions": SIGN_IN_GUIDANCE}),
    )
}

fn server_info() -> Value {
    json!({"name": "windows-app-autologin", "version": env!("CARGO_PKG_VERSION")})
}

fn supported_versions() -> Vec<&'static str> {
    std::iter::once(MODERN_VERSION)
        .chain(LEGACY_VERSIONS.iter().copied())
        .collect()
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tool_result(text: &str, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn accepted_launch(status: &str) -> Value {
    json!({"content": [
        {"type": "text", "text": status},
        {"type": "text", "text": SIGN_IN_GUIDANCE}
    ], "isError": false})
}

fn tool_descriptors() -> Value {
    json!([
        {
            "name": "list_accounts", "description": "List the accounts available to open on this Mac, with their IDs and email addresses.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "enter_account", "description": "Open a Windows desktop by its selected account ID. After acceptance, follow the returned sign-in instructions and wait for AutoLogin to complete pending 2FA.",
            "inputSchema": {"type": "object", "properties": {"account_id": {"type": "string", "minLength": 1, "description": "Exact account ID returned by list_accounts or open_vm."}}, "required": ["account_id"], "additionalProperties": false},
            "annotations": {"readOnlyHint": false, "idempotentHint": false, "openWorldHint": true}
        },
        {
            "name": "open_vm", "description": "Use when asked to open a Windows VM by company name, for example “Open the Contoso VM”. Call this tool directly with the company name. On accepted, follow the returned sign-in instructions and wait for AutoLogin to complete pending 2FA. For multiple_matches, ask the user to choose from the returned accounts, then call enter_account with the chosen ID. For no_match, report that no matching linked desktop was found.",
            "inputSchema": {"type": "object", "properties": {"company": {"type": "string", "minLength": 1, "description": "Company name to match against the email domain of a linked account, ignoring case. For the example above, pass Contoso."}}, "required": ["company"], "additionalProperties": false},
            "annotations": {"readOnlyHint": false, "idempotentHint": false, "openWorldHint": true}
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn rpc(id: i32, method: &str, params: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    }

    fn modern(id: i32, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({ (VERSION_META): MODERN_VERSION, (CAPABILITIES_META): {} });
        rpc(id, method, params)
    }

    fn run_lines(
        input: &[u8],
        list: impl FnMut() -> Result<Vec<McpAccount>>,
        enter: impl FnMut(&str) -> Result<()>,
    ) -> Vec<Value> {
        let mut output = Vec::new();
        serve(input, &mut output, || Ok(true), list, enter, never_open_vm).unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn lines(requests: &[Value]) -> Vec<u8> {
        requests
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            .into_bytes()
    }

    fn never_list() -> Result<Vec<McpAccount>> {
        panic!("unexpected account listing")
    }
    fn never_enter(_: &str) -> Result<()> {
        panic!("unexpected Enter invocation")
    }
    fn never_open_vm(_: &str) -> Result<McpResponse> {
        panic!("unexpected VM lookup")
    }

    #[test]
    fn tools_list_refreshes_client_visibility_without_reading_accounts_or_opening_a_desktop() {
        let mut states = [None, Some(false), None, Some(true)].into_iter();
        let mut server = Server {
            legacy: LegacySession::New,
            tools_enabled: || {
                states
                    .next()
                    .unwrap()
                    .ok_or_else(|| anyhow::anyhow!("offline"))
            },
            last_tools_enabled: true,
            list: never_list,
            enter: never_enter,
            open_vm: never_open_vm,
        };
        let initialize = json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "1"}
        });
        let response = server.request(rpc(0, "initialize", initialize)).unwrap();
        assert!(response["result"].is_object());
        assert!(server
            .request(json!({"jsonrpc":"2.0", "method":"notifications/initialized"}))
            .is_none());
        for (request, count) in [
            (modern(1, "tools/list", json!({})), 3),
            (rpc(2, "tools/list", json!({})), 0),
            (modern(3, "tools/list", json!({})), 0),
            (rpc(4, "tools/list", json!({})), 3),
        ] {
            let result = server.request(request).unwrap();
            assert_eq!(result["result"]["tools"].as_array().unwrap().len(), count);
        }
    }

    #[test]
    fn legacy_client_initializes_lists_and_enters_the_selected_account_once() {
        let enter = json!({"name": "enter_account", "arguments": {"account_id": "id-b"}});
        let requests = lines(&[
            rpc(
                0,
                "initialize",
                json!({
                    "protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}
                }),
            ),
            rpc(1, "tools/call", enter.clone()),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            rpc(2, "tools/list", json!({})),
            rpc(3, "tools/call", json!({"name": "list_accounts"})),
            rpc(4, "tools/call", enter),
        ]);
        let mut entered = Vec::new();
        let responses = run_lines(
            &requests,
            || {
                Ok(vec![McpAccount {
                    id: "id-b".into(),
                    email: "tester@example.invalid".into(),
                }])
            },
            |id| {
                entered.push(id.to_owned());
                Ok(())
            },
        );
        assert_eq!(entered, ["id-b"]);
        assert_eq!(responses.len(), 5);
        assert_eq!(responses[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(responses[0]["result"]["instructions"], SIGN_IN_GUIDANCE);
        assert!(responses[1].get("error").is_some());
        let tools = responses[2]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 3);
        assert_eq!(tools[0]["name"], "list_accounts");
        assert_eq!(tools[1]["name"], "enter_account");
        assert_eq!(tools[2]["name"], "open_vm");
        assert_eq!(tools[2]["inputSchema"]["required"], json!(["company"]));
        let listed: Value = serde_json::from_str(
            responses[3]["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            listed,
            json!({"accounts":[{"id":"id-b","email":"tester@example.invalid"}]})
        );
        assert_eq!(responses[4]["result"]["isError"], false);
        assert_eq!(
            responses[4]["result"]["content"][0]["text"],
            "Enter request accepted."
        );
        assert_eq!(
            responses[4]["result"]["content"][1]["text"],
            SIGN_IN_GUIDANCE
        );
    }

    #[test]
    fn modern_calls_work_without_a_handshake_and_validate_each_requests_version_and_capabilities() {
        let mut unsupported = modern(2, "tools/call", json!({"name": "list_accounts"}));
        unsupported["params"]["_meta"][VERSION_META] = json!("1900-01-01");
        let mut missing_caps = modern(3, "tools/call", json!({"name": "list_accounts"}));
        missing_caps["params"]["_meta"][CAPABILITIES_META] = Value::Null;
        let requests = lines(&[
            modern(1, "server/discover", json!({})),
            unsupported,
            missing_caps,
            modern(4, "tools/list", json!({})),
            modern(5, "tools/call", json!({"name": "list_accounts"})),
            rpc(6, "tools/call", json!({"name": "list_accounts"})),
        ]);
        let listed = Cell::new(0);
        let responses = run_lines(
            &requests,
            || {
                listed.set(listed.get() + 1);
                Ok(vec![])
            },
            never_enter,
        );
        assert_eq!(listed.get(), 1);
        assert_eq!(
            responses[0]["result"]["supportedVersions"][0],
            MODERN_VERSION
        );
        assert_eq!(responses[0]["result"]["resultType"], "complete");
        assert_eq!(responses[1]["error"]["code"], -32022);
        assert_eq!(responses[1]["error"]["data"]["requested"], "1900-01-01");
        assert_eq!(responses[2]["error"]["code"], -32602);
        assert_eq!(responses[3]["result"]["cacheScope"], "private");
        assert_eq!(responses[4]["result"]["isError"], false);
        assert_eq!(responses[4]["result"]["resultType"], "complete");
        assert_eq!(responses[5]["error"]["code"], -32602);
    }

    #[test]
    fn open_vm_dispatches_only_valid_company_requests_and_returns_the_supervisor_outcome() {
        let mut calls = Vec::new();
        let mut server = Server {
            legacy: LegacySession::New,
            tools_enabled: || Ok(true),
            last_tools_enabled: true,
            list: never_list,
            enter: never_enter,
            open_vm: |company: &str| {
                calls.push(company.to_owned());
                match company {
                    "Contoso" => Ok(McpResponse::Accepted),
                    "unmatched" => Ok(McpResponse::Accounts(vec![])),
                    "example" => Ok(McpResponse::Accounts(vec![
                        McpAccount {
                            id: "id-a".into(),
                            email: "one@example.test".into(),
                        },
                        McpAccount {
                            id: "id-b".into(),
                            email: "two@example.test".into(),
                        },
                    ])),
                    _ => Err(McpError::Disabled.into()),
                }
            },
        };
        let mut call = |arguments| {
            server
                .request(modern(
                    1,
                    "tools/call",
                    json!({"name": "open_vm", "arguments": arguments}),
                ))
                .unwrap()["result"]
                .clone()
        };
        for invalid in [
            json!({}),
            json!({"company": " "}),
            json!({"company": 1}),
            json!({"company": "ok\ninvalid"}),
            json!({"company": "Contoso", "account_id": "id-a"}),
        ] {
            assert_eq!(call(invalid)["isError"], true);
        }
        for (company, expected) in [
            ("  Contoso  ", json!({"status": "accepted"})),
            ("unmatched", json!({"status": "no_match"})),
            (
                "example",
                json!({"status": "multiple_matches", "accounts":[
                    {"id": "id-a", "email": "one@example.test"}, {"id": "id-b", "email": "two@example.test"}
                ]}),
            ),
        ] {
            let result = call(json!({"company": company}));
            assert_eq!(result["isError"], false);
            let content = result["content"].as_array().unwrap();
            if expected["status"] == "accepted" {
                assert_eq!(content[1]["text"], SIGN_IN_GUIDANCE);
            } else {
                assert_eq!(content.len(), 1);
            }
            assert_eq!(
                serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap())
                    .unwrap(),
                expected
            );
        }
        let denied = call(json!({"company": "disabled"}));
        assert_eq!(denied["isError"], true);
        assert_eq!(denied["content"][0]["text"], McpError::Disabled.to_string());
        assert_eq!(calls, ["Contoso", "unmatched", "example", "disabled"]);
    }

    #[test]
    fn notifications_unexpected_arguments_and_malformed_requests_never_trigger_tools() {
        let mut notification = modern(
            1,
            "tools/call",
            json!({"name":"enter_account","arguments":{"account_id":"a"}}),
        );
        notification.as_object_mut().unwrap().remove("id");
        let mut null_id = notification.clone();
        null_id["id"] = Value::Null;
        let results = run_lines(
            &lines(&[
                notification,
                null_id,
                modern(
                    2,
                    "tools/call",
                    json!({"name":"enter_account","arguments":{"account_id":"a","email":"b"}}),
                ),
                modern(
                    3,
                    "tools/call",
                    json!({"name":"enter_account","arguments":{"email":"b"}}),
                ),
                modern(
                    4,
                    "tools/call",
                    json!({"name":"enter_account","arguments":{"account_id":" "}}),
                ),
                modern(
                    5,
                    "tools/call",
                    json!({"name":"list_accounts","arguments":{"debug":true}}),
                ),
                modern(
                    6,
                    "tools/call",
                    json!({"name":"enter_account","arguments":"a"}),
                ),
                modern(7, "tools/call", json!({"name":"unsupported"})),
            ]),
            never_list,
            never_enter,
        );
        assert_eq!(results.len(), 7);
        assert_eq!(results[0]["error"]["code"], -32600);
        for result in &results[1..5] {
            assert_eq!(result["result"]["isError"], true);
        }
        assert_eq!(results[5]["error"]["code"], -32602);
        assert_eq!(results[6]["error"]["code"], -32602);
    }

    #[test]
    fn every_tool_call_checks_the_backend_and_only_reports_public_errors() {
        let enabled = Cell::new(true);
        let requests = lines(&[
            modern(1, "tools/call", json!({"name":"list_accounts"})),
            modern(
                2,
                "tools/call",
                json!({"name":"enter_account","arguments":{"account_id":"id-b"}}),
            ),
            modern(3, "tools/call", json!({"name":"list_accounts"})),
        ]);
        let results = run_lines(
            &requests,
            || {
                if enabled.replace(false) {
                    return Ok(vec![]);
                }
                anyhow::bail!("private diagnostic");
            },
            |_| {
                assert!(!enabled.get());
                Err(McpError::Disabled.into())
            },
        );
        assert_eq!(results[0]["result"]["isError"], false);
        assert_eq!(
            results[1]["result"]["content"][0]["text"],
            McpError::Disabled.to_string()
        );
        assert_eq!(results[2]["result"]["isError"], true);
        assert_eq!(
            results[2]["result"]["content"][0]["text"],
            McpError::Unavailable.to_string()
        );
    }

    #[test]
    fn oversized_and_malformed_lines_do_not_consume_or_execute_the_next_request() {
        let mut input = vec![b' '; MAX_LINE_BYTES + 2];
        input.extend(lines(&[modern(
            1,
            "tools/call",
            json!({"name":"enter_account","arguments":{"account_id":"a"}}),
        )]));
        input.extend(b"\n{\n");
        input.extend(lines(&[rpc(2, "ping", json!({}))]));
        let results = run_lines(&input, never_list, never_enter);
        assert_eq!(results.len(), 3);
        assert_eq!(results[0]["error"]["code"], -32600);
        assert_eq!(results[1]["error"]["code"], -32700);
        assert_eq!(results[2]["result"], json!({}));
    }
}
