# my-mcp

适用于 macOS 桌面端 AI 客户端（如 Gemini 客户端等支持标准 stdio MCP 的客户端）的本地 Shell 命令执行 MCP 服务器，使用 Rust 编写。

## 功能特性

- **双工具分级权限**：
  - `run_safe_command`：标记为只读/非破坏性（`readOnlyHint: true`, `destructiveHint: false`），仅允许执行白名单中的命令前缀（支持 `&&` / `||` / `|` / `;` 串联，例如 `cd web && npm run build && npm test`），配合客户端的免确认/始终允许策略实现常用命令自动放行。
  - `run_command`：用于执行白名单之外的通用非交互式 Shell 命令（标记为 `destructiveHint: true`，由客户端弹出确认）。
- **统一 JSON 配置与热加载**：默认配置文件位于 `~/.config/my-mcp/config.json`（首次启动自动生成），支持配置默认超时时间、最大超时时间、允许的工作目录范围及白名单命令，修改后立即生效，无需重启客户端。
- **工作目录范围限制**：配置 `allowed_working_directories` 后，自动校验 `working_directory` 以及命令中 `cd` 的跳转目标，防止越界执行。
- **自动补全本机 `PATH`**：启动时自动探测并缓存登录 Shell（`~/.zprofile` / `~/.zshrc`）以及 Homebrew、Cargo 等常见路径，解决 macOS 图形界面应用环境变量缺失的问题。
- **超时与输出保护**：超时后自动终止整个子进程组，并对超长输出进行截断保护（单流上限 128 KB）。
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

## 配置文件 (`config.json`)

运行以下命令初始化默认配置文件（首次被客户端启动时也会自动生成）：

```bash
./target/release/my-mcp --init-config
```

默认路径为 `~/.config/my-mcp/config.json`（也支持通过 `--config <路径>` 或环境变量 `MY_MCP_CONFIG` 指定）。

配置示例：

```json
{
  "default_timeout_seconds": 30,
  "max_timeout_seconds": 600,
  "allowed_working_directories": [
    "~/Projects",
    "/Volumes/ExternalDisk/code"
  ],
  "safe_command_allowlist": [
    "cd",
    "ls",
    "git status",
    "git diff",
    "cargo test",
    "cargo build",
    "npm run build",
    "npm test"
  ]
}
```

字段说明：

- `default_timeout_seconds`：未传入 `timeout_seconds` 参数时的默认超时秒数（默认 `30`）。
- `max_timeout_seconds`：单次命令允许的最大超时秒数（默认 `600`）。
- `allowed_working_directories`：允许执行命令的工作目录白名单（支持 `~/`）。**留空数组 `[]` 表示不限制**；配置后同时约束 `working_directory` 参数和命令内的 `cd` 跳转，若调用未传 `working_directory` 且默认目录不在范围内，会自动切换到第一个存在的允许目录。
- `safe_command_allowlist`：`run_safe_command` 自动放行的命令前缀列表（按空格分词匹配，串联命令须全部命中）。

> 修改 `config.json` 后**立即生效**，无需重启客户端。

## 在 Gemini 客户端中配置

打开 **设置自定义的关联应用 -> 本地 MCP**，按如下内容填写：

- **Name**：`Local Shell`（或任意名称）
- **说明**：`在本地 macOS 终端执行命令`
- **命令**：`/path/to/my-mcp/target/release/my-mcp`（若已复制到本地，可填 `/Users/<你的用户名>/.local/bin/my-mcp`）
- **Allow full file access**：按需勾选（未勾选时，客户端默认仅允许访问已授权目录）

> **注意**：重新编译二进制后，建议在 Gemini 客户端中关闭再重新开启该本地 MCP 连接器（或重启客户端），以刷新最新的工具定义。

## 工具说明

| 工具名 | 用途 | 权限策略 |
| :--- | :--- | :--- |
| `run_safe_command` | 执行白名单内的只读/构建/测试命令（禁止向普通文件重定向写入） | 仅放行 `safe_command_allowlist` 前缀，标记 `readOnlyHint: true` |
| `run_command` | 执行白名单之外的通用命令 | 拦截高危破坏性命令，标记 `destructiveHint: true` |

两个工具共用以下参数：

| 参数 | 类型 | 必填 | 说明 |
| :--- | :--- | :--- | :--- |
| `command` | `string` | 是 | 要执行的非交互式 `zsh` 命令 |
| `working_directory` | `string` | 否 | 工作目录路径（支持 `~/`），受 `allowed_working_directories` 约束 |
| `timeout_seconds` | `integer` | 否 | 超时秒数，默认读取 `default_timeout_seconds`，上限为 `max_timeout_seconds` |

## 安全声明

内置的高危命令拦截规则、工作目录限制与白名单机制仅作为基础安全防护网，**并非操作系统级别的强沙盒隔离**。请仅在你信任的本地 MCP 客户端中启用本服务，并谨慎向白名单中添加具有写入或执行任意脚本能力的命令。

## License

[MIT](./LICENSE)
