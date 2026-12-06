use crate::security;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

static CUSTOM_CONFIG_PATH: OnceLock<PathBuf> = OnceLock::new();

pub const DEFAULT_TIMEOUT_SECS: u64 = 30;
pub const DEFAULT_MAX_TIMEOUT_SECS: u64 = 600;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_timeout_secs")]
    pub default_timeout_seconds: u64,
    #[serde(default = "default_max_timeout_secs")]
    pub max_timeout_seconds: u64,
    /// 允许执行命令的工作目录范围（支持 ~/ 开头）。留空数组 [] 表示不限制。
    #[serde(default)]
    pub allowed_working_directories: Vec<String>,
    /// run_safe_command 自动放行的命令前缀白名单
    #[serde(default = "default_safe_command_allowlist")]
    pub safe_command_allowlist: Vec<String>,
}

fn default_timeout_secs() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

fn default_max_timeout_secs() -> u64 {
    DEFAULT_MAX_TIMEOUT_SECS
}

pub fn default_safe_command_allowlist() -> Vec<String> {
    [
        // 目录切换与只读查看
        "cd",
        "pwd",
        "ls",
        "tree",
        "cat",
        "head",
        "tail",
        "wc",
        "file",
        "stat",
        "which",
        "echo",
        "printf",
        "uname",
        "sw_vers",
        "date",
        "whoami",
        "rg",
        "grep",
        "fd",
        "diff",
        "sort",
        "uniq",
        "cut",
        "tr",
        "jq",
        // Git 只读查询
        "git status",
        "git diff",
        "git log",
        "git show",
        "git rev-parse",
        "git branch --list",
        "git branch --show-current",
        // Rust / Cargo 常用构建与测试
        "cargo test",
        "cargo check",
        "cargo build",
        "cargo clippy",
        "cargo fmt --check",
        "cargo metadata",
        "cargo --version",
        "rustc --version",
        // Node / 前端常用构建与测试
        "npm test",
        "npm run test",
        "npm run build",
        "npm run lint",
        "npm run typecheck",
        "npm run check",
        "pnpm test",
        "pnpm build",
        "pnpm run test",
        "pnpm run build",
        "pnpm run lint",
        "pnpm run typecheck",
        "yarn test",
        "yarn build",
        "npx tsc --noEmit",
        "node --version",
        "npm --version",
        // Python / Go / Make 常用测试与构建
        "pytest",
        "python3 --version",
        "go test",
        "go build",
        "go vet",
        "make test",
        "make build",
        "make check",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            default_timeout_seconds: default_timeout_secs(),
            max_timeout_seconds: default_max_timeout_secs(),
            allowed_working_directories: Vec::new(),
            safe_command_allowlist: default_safe_command_allowlist(),
        }
    }
}

impl AppConfig {
    pub fn effective_timeout_secs(&self, requested: Option<u64>) -> u64 {
        let max_t = self.max_timeout_seconds.max(1);
        let default_t = self.default_timeout_seconds.clamp(1, max_t);
        requested.unwrap_or(default_t).clamp(1, max_t)
    }

    pub fn parsed_allowlist_rules(&self) -> Vec<Vec<String>> {
        self.safe_command_allowlist
            .iter()
            .filter_map(|line| {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    return None;
                }
                let tokens = security::tokenize(trimmed);
                if tokens.is_empty() {
                    None
                } else {
                    Some(tokens)
                }
            })
            .collect()
    }

    /// 解析并校验工作目录；若配置了 allowed_working_directories，则确保工作目录在允许范围内。
    pub fn resolve_and_validate_working_dir(&self, raw_cwd: Option<&str>) -> Result<PathBuf, String> {
        let allowed_roots = self.resolved_allowed_roots()?;

        let candidate = match raw_cwd.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => expand_tilde(p)?,
            None => {
                // 若未指定 working_directory：
                // 1) 若配置了允许目录范围且默认目录不在范围内，则自动回退到第一个存在的允许目录
                let default_dir = match env::current_dir() {
                    Ok(cur) if cur != Path::new("/") => cur,
                    _ => home_dir().unwrap_or_else(|| PathBuf::from("/tmp")),
                };
                if allowed_roots.is_empty()
                    || is_within_allowed_roots(&default_dir, &allowed_roots)
                {
                    default_dir
                } else if let Some(first_existing) = allowed_roots.iter().find(|p| p.is_dir()) {
                    first_existing.clone()
                } else {
                    default_dir
                }
            }
        };

        if !candidate.exists() {
            return Err(format!("指定的工作目录不存在: `{}`", candidate.display()));
        }
        if !candidate.is_dir() {
            return Err(format!("指定的工作路径不是目录: `{}`", candidate.display()));
        }

        if !allowed_roots.is_empty() && !is_within_allowed_roots(&candidate, &allowed_roots) {
            return Err(format!(
                "工作目录 `{}` 不在允许范围内（可在 {} 的 allowed_working_directories 中配置）",
                candidate.display(),
                config_path().display()
            ));
        }

        Ok(candidate)
    }

    /// 校验命令中的 `cd` 跳转目标是否仍位于 allowed_working_directories 范围内
    pub fn validate_cd_targets(&self, command: &str, initial_cwd: &Path) -> Result<(), String> {
        let allowed_roots = self.resolved_allowed_roots()?;
        if allowed_roots.is_empty() {
            return Ok(());
        }

        let mut current = canonical_or_normalized(initial_cwd);
        for segment in security::split_shell_segments(command) {
            let tokens = security::tokenize(&segment);
            let mut idx = 0;
            while idx < tokens.len() && security::is_env_assignment(&tokens[idx]) {
                idx += 1;
            }
            if idx >= tokens.len() {
                continue;
            }
            if security::basename(&tokens[idx]) != "cd" {
                continue;
            }

            let target_arg = tokens.get(idx + 1).map(String::as_str);
            let next_dir = match target_arg {
                None | Some("--") => home_dir().ok_or_else(|| "无法解析用户主目录 (~)".to_string())?,
                Some("-") => {
                    return Err("在配置了 allowed_working_directories 时，禁止使用 `cd -` 跳转".to_string());
                }
                Some(raw) => {
                    let expanded = expand_tilde(raw)?;
                    if expanded.is_absolute() {
                        expanded
                    } else {
                        current.join(expanded)
                    }
                }
            };

            let resolved_next = canonical_or_normalized(&next_dir);
            if !is_within_allowed_roots(&resolved_next, &allowed_roots) {
                return Err(format!(
                    "命令中的 `cd` 目标 `{}` 超出了 allowed_working_directories 允许范围",
                    resolved_next.display()
                ));
            }
            current = resolved_next;
        }

        Ok(())
    }

    fn resolved_allowed_roots(&self) -> Result<Vec<PathBuf>, String> {
        let mut roots = Vec::new();
        for raw in &self.allowed_working_directories {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let expanded = expand_tilde(trimmed)?;
            roots.push(canonical_or_normalized(&expanded));
        }
        Ok(roots)
    }
}

pub fn set_custom_path(path: PathBuf) {
    let _ = CUSTOM_CONFIG_PATH.set(path);
}

pub fn config_path() -> PathBuf {
    if let Some(p) = CUSTOM_CONFIG_PATH.get() {
        return p.clone();
    }
    if let Ok(env_path) = env::var("MY_MCP_CONFIG") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(home) = env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("my-mcp")
            .join("config.json");
    }
    PathBuf::from("/tmp/my-mcp-config.json")
}

/// 确保默认 config.json 存在（若不存在则自动写入默认配置）
pub fn ensure_default_file() -> PathBuf {
    let path = config_path();
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&AppConfig::default()) {
            let _ = fs::write(&path, format!("{json}\n"));
        }
    }
    path
}

/// 热加载 config.json；若文件存在但 JSON 格式错误，明确报错提示用户修复
pub fn load_config() -> Result<(AppConfig, PathBuf), String> {
    let path = ensure_default_file();
    if !path.exists() {
        return Ok((AppConfig::default(), path));
    }
    let content = fs::read_to_string(&path)
        .map_err(|e| format!("读取配置文件 {} 失败: {e}", path.display()))?;
    let cfg: AppConfig = serde_json::from_str(&content)
        .map_err(|e| format!("解析配置文件 {} 失败，请检查 JSON 格式: {e}", path.display()))?;
    Ok((cfg, path))
}

pub fn expand_tilde(raw: &str) -> Result<PathBuf, String> {
    if raw == "~" {
        home_dir().ok_or_else(|| "无法解析用户主目录 (~)".to_string())
    } else if let Some(rest) = raw.strip_prefix("~/") {
        let home = home_dir().ok_or_else(|| "无法解析用户主目录 (~)".to_string())?;
        Ok(home.join(rest))
    } else {
        Ok(PathBuf::from(raw))
    }
}

fn is_within_allowed_roots(target: &Path, allowed_roots: &[PathBuf]) -> bool {
    let target_norm = canonical_or_normalized(target);
    allowed_roots.iter().any(|root| target_norm.starts_with(root))
}

fn canonical_or_normalized(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    // 路径尚未存在时做词法归一化，消除 `..` 与 `.`
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_clamping_uses_config_defaults() {
        let cfg = AppConfig {
            default_timeout_seconds: 45,
            max_timeout_seconds: 120,
            ..AppConfig::default()
        };
        assert_eq!(cfg.effective_timeout_secs(None), 45);
        assert_eq!(cfg.effective_timeout_secs(Some(10)), 10);
        assert_eq!(cfg.effective_timeout_secs(Some(999)), 120);
        assert_eq!(cfg.effective_timeout_secs(Some(0)), 1);
    }

    #[test]
    fn validates_working_dir_and_cd_boundaries() {
        let cfg = AppConfig {
            allowed_working_directories: vec!["/tmp".to_string()],
            ..AppConfig::default()
        };

        assert!(cfg.resolve_and_validate_working_dir(Some("/tmp")).is_ok());
        assert!(cfg.resolve_and_validate_working_dir(Some("/")).is_err());

        let tmp = Path::new("/tmp");
        assert!(cfg.validate_cd_targets("cd /tmp && ls", tmp).is_ok());
        assert!(cfg.validate_cd_targets("cd /etc && ls", tmp).is_err());
        assert!(cfg.validate_cd_targets("cd .. && ls", tmp).is_err());
    }
}
