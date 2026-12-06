mod executor;
mod mcp;
mod security;

use std::env;
use std::process;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("my-mcp {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("my-mcp {} - 本地命令执行 MCP 服务器 (stdio)", env!("CARGO_PKG_VERSION"));
        println!("用法: 直接将本二进制文件的绝对路径填入 MCP 客户端的启动命令中。");
        return;
    }

    if let Err(err) = mcp::run_stdio_server() {
        eprintln!("my-mcp fatal error: {err}");
        process::exit(1);
    }
}
