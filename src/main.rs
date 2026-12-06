mod allowlist;
mod config;
mod executor;
mod mcp;
mod security;

use std::env;
use std::path::PathBuf;
use std::process;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("my-mcp {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("my-mcp {} - 本地命令执行 MCP 服务器 (stdio)", env!("CARGO_PKG_VERSION"));
        println!("用法: my-mcp [--config <路径>]");
        println!("  --config <路径>   指定 config.json 路径（默认 ~/.config/my-mcp/config.json）");
        println!("  --init-config     初始化默认 config.json 配置文件并打印路径");
        return;
    }

    let mut i = 0;
    while i < args.len() {
        if args[i] == "--config" {
            if let Some(p) = args.get(i + 1) {
                config::set_custom_path(PathBuf::from(p));
                i += 2;
                continue;
            }
            eprintln!("错误: --config 需要指定文件路径");
            process::exit(2);
        }
        if args[i] == "--init-config" {
            let path = config::ensure_default_file();
            println!("配置文件已就绪: {}", path.display());
            return;
        }
        i += 1;
    }

    if let Err(err) = mcp::run_stdio_server() {
        eprintln!("my-mcp fatal error: {err}");
        process::exit(1);
    }
}
