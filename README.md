# my-mcp

适用于 macOS 桌面端 AI 客户端（如 Gemini 客户端等支持标准 stdio MCP 的客户端）的本地 Shell 命令执行 MCP 服务器，使用 Rust 编写。

## 功能特性

- **标准 MCP 工具 (`run_command`)**：通过 `stdio` JSON-RPC 2.0 协议暴露工具，在本地 `/bin/zsh` 中执行单次非交互式命令。
- **自动补全本机 `PATH`**：启动时自动探测并缓存登录 Shell（`~/.zprofile` / `~/.zshrc`）以及 Homebrew、Cargo 等常见路径，解决 macOS 图形界面应用环境变量缺失的问题。
- **工作目录与超时保护**：支持自定义 `working_directory`（支持 `~/` 展开）与 `timeout_seconds`（默认 30 秒，范围 1~600 秒）；超时后自动终止整个子进程组，并对超长输出进行截断保护（单流上限 128 KB）。
- **高危命令安全拦截**：内置常见高危操作拦截规则，包括 `sudo`/`su` 提权、`rm -rf /` 或主目录/整盘删除、`diskutil erase*`/`mkfs`/`dd` 磁盘破坏、`shutdown`/`reboot`、`csrutil`、Fork 炸弹及子命令注入等。

## 环境要求

- macOS
- Rust 1.85+（项目使用 Rust 2024 edition）

## 编译与安装

```bash
git clone https://github.com/wisarmy/my-mcp.git
cd my-mcp
cargo build --release
```

编译产物位于：

```text
<项目路径>/target/release/my-mcp
```

可选：将其安装到用户目录，便于固定路径引用：

```bash
mkdir -p ~/.local/bin
cp target/release/my-mcp ~/.local/bin/my-mcp
```

## 在 Gemini 客户端中配置

打开 **设置自定义的关联应用 -> 本地 MCP**，按如下内容填写：

- **Name**：`Local Shell`（或任意名称）
- **说明**：`在本地 macOS 终端执行命令`
- **命令**：`/path/to/my-mcp/target/release/my-mcp`（若已复制到本地，可填 `/Users/<你的用户名>/.local/bin/my-mcp`）
- **Allow full file access**：按需勾选（未勾选时，客户端默认仅允许访问已授权目录）

## 工具参数说明 (`run_command`)

| 参数 | 类型 | 必填 | 说明 |
| :--- | :--- | :--- | :--- |
| `command` | `string` | 是 | 要执行的非交互式 `zsh` 命令 |
| `working_directory` | `string` | 否 | 工作目录路径（支持 `~/`），默认使用用户主目录 |
| `timeout_seconds` | `integer` | 否 | 超时秒数，默认 `30`，范围 `1`~`600` |

## 安全声明

内置的高危命令拦截规则仅作为基础安全防护网，**并非操作系统级别的强沙盒隔离**。请仅在你信任的本地 MCP 客户端中启用本服务，并在执行修改类操作前留意客户端的授权确认。

## License

[MIT](./LICENSE)
