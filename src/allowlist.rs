use crate::config::AppConfig;
use crate::security;
use std::path::Path;

/// 校验命令是否满足 `run_safe_command` 白名单
pub fn validate_safe_command(
    command: &str,
    config: &AppConfig,
    config_file: &Path,
) -> Result<(), String> {
    let rules = config.parsed_allowlist_rules();
    validate_safe_command_with_rules(command, &rules, config_file)
}

pub fn validate_safe_command_with_rules(
    command: &str,
    rules: &[Vec<String>],
    config_file: &Path,
) -> Result<(), String> {
    // 1. 先过一遍高危黑名单作为纵深防御
    security::validate_command(command)?;

    // 2. 禁止向普通文件重定向写入（允许 2>&1、1>&2、>/dev/null 等无害重定向）
    if has_unsafe_output_redirection(command) {
        return Err(
            "安全命令工具 (run_safe_command) 不允许向文件重定向写入（如 `>` 或 `>>`），请改用 `run_command`"
                .to_string(),
        );
    }

    let segments = security::split_shell_segments(command);
    if segments.is_empty() {
        return Err("命令不能为空".to_string());
    }

    for segment in &segments {
        let tokens = security::tokenize(segment);
        let mut idx = 0;
        while idx < tokens.len() && security::is_env_assignment(&tokens[idx]) {
            idx += 1;
        }
        if idx >= tokens.len() {
            continue;
        }

        let cmd_tokens = &tokens[idx..];
        if !matches_any_rule(cmd_tokens, rules) {
            return Err(format!(
                "子命令 `{segment}` 不在白名单中，请改用 `run_command`（若希望以后自动放行，可将该命令前缀添加到 {} 的 safe_command_allowlist 中）",
                config_file.display()
            ));
        }
    }

    Ok(())
}

fn matches_any_rule(cmd_tokens: &[String], rules: &[Vec<String>]) -> bool {
    if cmd_tokens.is_empty() {
        return false;
    }
    let cmd_base = security::basename(&cmd_tokens[0]);

    for rule in rules {
        if cmd_tokens.len() < rule.len() {
            continue;
        }
        let rule_base = security::basename(&rule[0]);
        if cmd_base != rule_base {
            continue;
        }
        if rule[1..]
            .iter()
            .zip(&cmd_tokens[1..rule.len()])
            .all(|(r, t)| r == t)
        {
            return true;
        }
    }
    false
}

/// 检测引号外部是否存在向普通文件的输出重定向（放行 `2>&1`、`1>&2` 及 `/dev/null`）
fn has_unsafe_output_redirection(input: &str) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    while i < len {
        let c = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if c == '\\' && !in_single {
            escaped = true;
            i += 1;
            continue;
        }
        if c == '\'' && !in_double {
            in_single = !in_single;
            i += 1;
            continue;
        }
        if c == '"' && !in_single {
            in_double = !in_double;
            i += 1;
            continue;
        }

        if !in_single && !in_double && c == '>' {
            // 跳过 >> 或 >|
            let mut j = i + 1;
            if j < len && (chars[j] == '>' || chars[j] == '|') {
                j += 1;
            }
            // 跳过重定向符号与目标之间的空白
            while j < len && chars[j].is_whitespace() {
                j += 1;
            }
            let rest: String = chars[j..].iter().collect();
            // 放行 >&1, >&2（注意 & 本身是分隔符，需在拆分前优先匹配）
            if rest.starts_with("&1") || rest.starts_with("&2") {
                let after = rest.as_bytes().get(2).copied();
                if after.is_none()
                    || matches!(
                        after.unwrap() as char,
                        ' ' | '\t' | '\n' | ';' | '|' | '&' | ')'
                    )
                {
                    i = j + 2;
                    continue;
                }
            }

            let target = rest
                .split(|ch: char| ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | ')' | '\n'))
                .next()
                .unwrap_or("");

            // 放行 /dev/null
            if target == "/dev/null" {
                i = j;
                continue;
            }
            return true;
        }

        i += 1;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_chained_dev_build_and_test_commands() {
        let cfg = AppConfig::default();
        let cfg_path = Path::new("/tmp/config.json");

        let allowed = [
            "cd /path/to/project && cargo test --workspace --locked && cd web && npm run build && npm test",
            "git status -s && git diff --stat",
            "RUST_LOG=debug cargo clippy --all-targets 2>&1",
            "ls -la | head -n 20",
            "rg 'TODO' src/ >/dev/null",
            "echo 'a > b is safe inside quotes'",
        ];

        for cmd in allowed {
            assert!(
                validate_safe_command(cmd, &cfg, cfg_path).is_ok(),
                "Expected safe command to pass: {cmd}, got {:?}",
                validate_safe_command(cmd, &cfg, cfg_path)
            );
        }
    }

    #[test]
    fn rejects_non_allowlisted_or_writing_commands() {
        let cfg = AppConfig::default();
        let cfg_path = Path::new("/tmp/config.json");

        let rejected = [
            "rm -rf target",
            "git push origin main",
            "git commit -m 'test'",
            "curl https://example.com",
            "npm install lodash",
            "echo hacked > ~/.zshrc",
            "cargo test && rm -rf ./dist",
            "echo $(rm -rf target)",
            "sudo ls",
        ];

        for cmd in rejected {
            assert!(
                validate_safe_command(cmd, &cfg, cfg_path).is_err(),
                "Expected unsafe/non-allowlisted command to be rejected: {cmd}"
            );
        }
    }
}
