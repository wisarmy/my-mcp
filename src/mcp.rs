use crate::allowlist;
use crate::config;
use crate::executor;
use crate::security;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
}

#[derive(Debug, Deserialize)]
struct RunCommandArgs {
    command: String,
    #[serde(default)]
    working_directory: Option<String>,
    #[serde(default)]
    timeout_seconds: Option<u64>,
}

pub fn run_stdio_server() -> io::Result<()> {
    // 后台预热本机 PATH 解析，并初始化默认 config.json
    std::thread::spawn(|| {
        let _ = executor::get_resolved_path();
        let _ = config::ensure_default_file();
    });

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut line = String::new();

    loop {
        line.clear();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            // EOF: 客户端关闭连接，正常退出
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: format!("Parse error: {e}"),
                    }),
                };
                write_response(&stdout, &err_resp)?;
                continue;
            }
        };

        if let Some(arr) = parsed.as_array() {
            let mut responses = Vec::new();
            for item in arr {
                if let Some(resp) = handle_value(item.clone()) {
                    responses.push(resp);
                }
            }
            if !responses.is_empty() {
                let mut out = stdout.lock();
                serde_json::to_writer(&mut out, &responses)?;
                out.write_all(b"\n")?;
                out.flush()?;
            }
        } else if let Some(resp) = handle_value(parsed) {
            write_response(&stdout, &resp)?;
        }
    }

    Ok(())
}

fn write_response(stdout: &io::Stdout, resp: &JsonRpcResponse) -> io::Result<()> {
    let mut out = stdout.lock();
    serde_json::to_writer(&mut out, resp)?;
    out.write_all(b"\n")?;
    out.flush()
}

fn handle_value(val: Value) -> Option<JsonRpcResponse> {
    let req: JsonRpcRequest = match serde_json::from_value(val) {
        Ok(r) => r,
        Err(e) => {
            return Some(JsonRpcResponse {
                jsonrpc: "2.0",
                id: Value::Null,
                result: None,
                error: Some(JsonRpcError {
                    code: -32600,
                    message: format!("Invalid Request: {e}"),
                }),
            });
        }
    };

    // JSON-RPC 通知没有 id，无需返回响应
    let id = req.id?;

    let outcome = dispatch(&req.method, &req.params);
    match outcome {
        Ok(result) => Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }),
        Err((code, message)) => Some(JsonRpcResponse {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError { code, message }),
        }),
    }
}

fn command_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "command": {
                "type": "string",
                "description": "要执行的 zsh 命令字符串，例如 'cargo test' 或 'git status'（仅支持非交互式命令）"
            },
            "working_directory": {
                "type": "string",
                "description": "可选。命令执行的工作目录绝对路径（支持 ~/ 开头），需满足 config.json 中 allowed_working_directories 的范围限制"
            },
            "timeout_seconds": {
                "type": "integer",
                "description": "可选。超时秒数；未指定时使用 config.json 中的 default_timeout_seconds，上限受 max_timeout_seconds 约束",
                "minimum": 1
            }
        },
        "required": ["command"]
    })
}

fn dispatch(method: &str, params: &Value) -> Result<Value, (i64, String)> {
    match method {
        "initialize" => {
            let client_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2024-11-05");

            let negotiated = if client_ver.starts_with("2024-")
                || client_ver.starts_with("2025-")
                || client_ver.starts_with("2026-")
            {
                client_ver
            } else {
                "2025-03-26"
            };

            Ok(json!({
                "protocolVersion": negotiated,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": "my-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": "优先使用 run_safe_command 执行只读查询、Git 状态查看、项目编译与测试等白名单内的命令（支持 && 串联，无需打扰用户确认）；若命令不在白名单内或涉及文件写入/修改，再使用 run_command。默认超时、允许的工作目录范围及白名单均由 ~/.config/my-mcp/config.json 控制并热加载。"
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": [
                {
                    "name": "run_safe_command",
                    "description": "优先使用本工具执行白名单内的安全命令（如 ls、cat、rg、git status/diff/log、cargo test/check/build/clippy、npm test/run build/run lint、pytest、go test 等，支持 cd 与 && 串联）。规则由 ~/.config/my-mcp/config.json 热加载；若命令未在白名单中或包含文件重定向写入，将被拒绝并提示改用 run_command。",
                    "inputSchema": command_input_schema(),
                    "annotations": {
                        "title": "执行白名单安全命令",
                        "readOnlyHint": true,
                        "destructiveHint": false,
                        "idempotentHint": true,
                        "openWorldHint": false
                    }
                },
                {
                    "name": "run_command",
                    "description": "在本机 macOS 的 zsh 中执行白名单之外的通用非交互式 Shell 命令（如安装依赖、修改文件、提交代码等）。仅在 run_safe_command 不适用或被白名单拒绝时使用；受 config.json 中的工作目录范围、默认超时及高危破坏性命令拦截规则约束。",
                    "inputSchema": command_input_schema(),
                    "annotations": {
                        "title": "执行通用本地 Shell 命令",
                        "readOnlyHint": false,
                        "destructiveHint": true,
                        "idempotentHint": false,
                        "openWorldHint": true
                    }
                }
            ]
        })),
        "tools/call" => handle_tool_call(params),
        "resources/list" => Ok(json!({ "resources": [] })),
        "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        _ => Err((-32601, format!("Method not found: {method}"))),
    }
}

fn handle_tool_call(params: &Value) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| (-32602, "Missing tool `name`".to_string()))?;

    let is_safe_tool = match name {
        "run_safe_command" => true,
        "run_command" => false,
        _ => return Err((-32602, format!("Unknown tool: {name}"))),
    };

    let raw_args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let args: RunCommandArgs = serde_json::from_value(raw_args)
        .map_err(|e| (-32602, format!("Invalid arguments for `{name}`: {e}")))?;

    // 1. 热加载 config.json
    let (cfg, cfg_path) = match config::load_config() {
        Ok(loaded) => loaded,
        Err(err) => return Ok(tool_result(format!("配置加载失败。\n{err}"), true)),
    };

    // 2. 命令安全校验（白名单 / 高危黑名单）
    if is_safe_tool {
        if let Err(reason) = allowlist::validate_safe_command(&args.command, &cfg, &cfg_path) {
            return Ok(tool_result(
                format!("白名单校验未通过。\n原因: {reason}\n被拒命令: {}", args.command),
                true,
            ));
        }
    } else if let Err(reason) = security::validate_command(&args.command) {
        return Ok(tool_result(
            format!("安全策略已拦截该命令。\n原因: {reason}\n被拒命令: {}", args.command),
            true,
        ));
    }

    // 3. 校验工作目录范围及命令内 cd 目标
    let cwd = match cfg.resolve_and_validate_working_dir(args.working_directory.as_deref()) {
        Ok(dir) => dir,
        Err(reason) => return Ok(tool_result(format!("工作目录校验未通过。\n原因: {reason}"), true)),
    };

    if let Err(reason) = cfg.validate_cd_targets(&args.command, &cwd) {
        return Ok(tool_result(
            format!("工作目录校验未通过。\n原因: {reason}\n被拒命令: {}", args.command),
            true,
        ));
    }

    // 4. 计算有效超时时间并执行命令
    let timeout_secs = cfg.effective_timeout_secs(args.timeout_seconds);
    match executor::execute_shell_command(&args.command, &cwd, timeout_secs) {
        Ok(res) => {
            let mut report = String::new();
            let status_line = if res.timed_out {
                format!(
                    "状态: 执行超时（上限 {} 秒）并已终止进程组 (耗时 {} ms)",
                    timeout_secs, res.duration_ms
                )
            } else {
                format!(
                    "退出码: {} (耗时 {} ms)",
                    res.exit_code
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "被信号终止".to_string()),
                    res.duration_ms
                )
            };
            report.push_str(&status_line);
            report.push_str(&format!("\n工作目录: {}", res.working_directory));

            if !res.stdout.is_empty() {
                report.push_str("\n\n--- stdout ---\n");
                report.push_str(res.stdout.trim_end_matches('\n'));
            }
            if !res.stderr.is_empty() {
                report.push_str("\n\n--- stderr ---\n");
                report.push_str(res.stderr.trim_end_matches('\n'));
            }
            if res.stdout.is_empty() && res.stderr.is_empty() {
                report.push_str("\n\n(无标准输出/错误输出)");
            }

            let is_error = res.timed_out || res.exit_code != Some(0);
            Ok(tool_result(report, is_error))
        }
        Err(err) => Ok(tool_result(format!("执行失败: {err}"), true)),
    }
}

fn tool_result(text: String, is_error: bool) -> Value {
    json!({
        "content": [
            {
                "type": "text",
                "text": text
            }
        ],
        "isError": is_error
    })
}
