use regex::Regex;
use std::sync::LazyLock;

static RAW_PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    vec![
        (
            Regex::new(r":\s*\(\s*\)\s*\{\s*:\s*\|\s*:\s*&\s*\}\s*;?\s*:").unwrap(),
            "检测到疑似 Fork 炸弹",
        ),
        (
            Regex::new(r"(?i)osascript\b.*administrator\s+privileges").unwrap(),
            "禁止通过 osascript 请求管理员提权",
        ),
        (
            Regex::new(r">\s*/dev/r?disk\d*").unwrap(),
            "禁止直接向原始磁盘设备写入数据",
        ),
        (
            Regex::new(r"(?i)\bdd\b[^\n;|]*\bof=/dev/").unwrap(),
            "禁止使用 dd 写入 /dev 设备",
        ),
        (
            Regex::new(r"(?i)\bfind\s+(/\s+|~\s+|\$HOME\b)[^\n;|]*\s-(delete|exec\s+rm)\b").unwrap(),
            "禁止从根目录或主目录执行批量删除",
        ),
    ]
});

/// 校验命令是否安全。若安全返回 Ok(())，若命中高危规则返回 Err(原因)。
pub fn validate_command(command: &str) -> Result<(), String> {
    validate_command_depth(command, 0)
}

fn validate_command_depth(command: &str, depth: usize) -> Result<(), String> {
    if depth > 5 {
        return Err("命令嵌套层级过深，已拒绝执行".to_string());
    }

    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err("命令不能为空".to_string());
    }

    for (re, reason) in RAW_PATTERNS.iter() {
        if re.is_match(trimmed) {
            return Err((*reason).to_string());
        }
    }

    for segment in split_shell_segments(trimmed) {
        check_segment(&segment, depth)?;
    }

    Ok(())
}

/// 将复合 Shell 命令按常见分隔符拆分为独立子命令片段（感知引号与命令替换）。
pub(crate) fn split_shell_segments(input: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut chars = input.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    while let Some(c) = chars.next() {
        if escaped {
            current.push(c);
            escaped = false;
            continue;
        }

        if c == '\\' && !in_single {
            escaped = true;
            current.push(c);
            continue;
        }

        if c == '\'' && !in_double {
            in_single = !in_single;
            current.push(c);
            continue;
        }

        if c == '"' && !in_single {
            in_double = !in_double;
            current.push(c);
            continue;
        }

        // 在非单引号中捕获 $(...) 和 `...` 内部子命令
        if !in_single && c == '$' && chars.peek() == Some(&'(') {
            chars.next();
            let sub = collect_balanced(&mut chars, '(', ')');
            if !sub.trim().is_empty() {
                segments.extend(split_shell_segments(&sub));
            }
            continue;
        }

        if !in_single && c == '`' {
            let mut sub = String::new();
            while let Some(sc) = chars.next() {
                if sc == '\\' {
                    if let Some(next_c) = chars.next() {
                        sub.push(next_c);
                    }
                    continue;
                }
                if sc == '`' {
                    break;
                }
                sub.push(sc);
            }
            if !sub.trim().is_empty() {
                segments.extend(split_shell_segments(&sub));
            }
            continue;
        }

        if !in_single && !in_double {
            // 保留文件描述符重定向如 2>&1 / 1>&2，不要在 >& 或 <& 处拆分
            if c == '&' && (current.ends_with('>') || current.ends_with('<')) {
                current.push(c);
                continue;
            }
            if matches!(c, ';' | '|' | '&' | '\n' | '(' | ')') {
                if !current.trim().is_empty() {
                    segments.push(current.trim().to_string());
                }
                current.clear();
                continue;
            }
        }

        current.push(c);
    }

    if !current.trim().is_empty() {
        segments.push(current.trim().to_string());
    }

    segments
}

fn collect_balanced(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    open: char,
    close: char,
) -> String {
    let mut out = String::new();
    let mut depth = 1usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for c in chars.by_ref() {
        if escaped {
            out.push(c);
            escaped = false;
            continue;
        }
        if c == '\\' && !in_single {
            escaped = true;
            out.push(c);
            continue;
        }
        if c == '\'' && !in_double {
            in_single = !in_single;
            out.push(c);
            continue;
        }
        if c == '"' && !in_single {
            in_double = !in_double;
            out.push(c);
            continue;
        }
        if !in_single && !in_double {
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
        }
        out.push(c);
    }
    out
}

/// 简单但感知引号的参数分词
pub(crate) fn tokenize(segment: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for c in segment.chars() {
        if escaped {
            current.push(c);
            escaped = false;
            continue;
        }
        if c == '\\' && !in_single {
            escaped = true;
            continue;
        }
        if c == '\'' && !in_double {
            in_single = !in_single;
            continue;
        }
        if c == '"' && !in_single {
            in_double = !in_double;
            continue;
        }
        if c.is_whitespace() && !in_single && !in_double {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(c);
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn check_segment(segment: &str, depth: usize) -> Result<(), String> {
    let tokens = tokenize(segment);
    if tokens.is_empty() {
        return Ok(());
    }

    // 跳过前置环境变量赋值 (FOO=bar) 与常见命令包装器 (env, command, exec, nohup, nice, time, xargs)
    let mut idx = 0;
    while idx < tokens.len() {
        let t = &tokens[idx];
        if is_env_assignment(t) {
            idx += 1;
            continue;
        }
        let base = basename(t);
        if matches!(
            base,
            "command" | "builtin" | "exec" | "nohup" | "env" | "nice" | "time" | "xargs"
        ) {
            idx += 1;
            // 跳过包装器自身的短参数，例如 env -i 或 command -p
            while idx < tokens.len() && tokens[idx].starts_with('-') && base != "xargs" {
                idx += 1;
            }
            continue;
        }
        break;
    }

    if idx >= tokens.len() {
        return Ok(());
    }

    let cmd = basename(&tokens[idx]);
    let args = &tokens[idx + 1..];

    // 1. 提权命令拦截
    if matches!(cmd, "sudo" | "su" | "doas" | "pkexec" | "visudo") {
        return Err(format!("禁止执行提权命令: `{cmd}`"));
    }

    // 2. 关机 / 重启 / 系统完整性修改拦截
    if matches!(
        cmd,
        "shutdown" | "reboot" | "halt" | "poweroff" | "csrutil" | "fdisk" | "pdisk"
    ) {
        return Err(format!("禁止执行高危系统/磁盘命令: `{cmd}`"));
    }

    // 3. 格式化工具拦截 (mkfs*, newfs*)
    if cmd.starts_with("mkfs") || cmd.starts_with("newfs") {
        return Err(format!("禁止执行磁盘格式化命令: `{cmd}`"));
    }

    // 4. macOS diskutil 破坏性子命令拦截（保留 diskutil list / info 等只读操作）
    if cmd == "diskutil" {
        check_diskutil(args)?;
    }

    // 5. spctl / nvram 安全策略篡改拦截
    if cmd == "spctl" && args.iter().any(|a| a.contains("disable")) {
        return Err("禁止关闭 Gatekeeper 安全策略 (spctl)".to_string());
    }
    if cmd == "nvram" && !args.iter().all(|a| a == "-p" || a == "-xp") {
        return Err("禁止修改 NVRAM 启动参数（仅允许 nvram -p 查看）".to_string());
    }

    // 6. 子 Shell 递归检查 (sh/bash/zsh -c "...")
    if matches!(cmd, "sh" | "bash" | "zsh" | "dash" | "ksh") {
        for (i, arg) in args.iter().enumerate() {
            if (arg == "-c" || (arg.starts_with('-') && !arg.starts_with("--") && arg.ends_with('c')))
                && let Some(sub_cmd) = args.get(i + 1)
            {
                validate_command_depth(sub_cmd, depth + 1)?;
            }
        }
    }

    // 7. rm 高危路径拦截
    if cmd == "rm" {
        check_rm(args)?;
    }

    // 8. chmod / chown 递归修改根目录或系统关键目录拦截
    if matches!(cmd, "chmod" | "chown" | "chgrp") {
        check_chmod_chown(cmd, args)?;
    }

    Ok(())
}

fn check_diskutil(args: &[String]) -> Result<(), String> {
    let joined = args.join(" ").to_lowercase();
    let dangerous = [
        "erasedisk",
        "erasevolume",
        "eraseoptical",
        "reformat",
        "partitiondisk",
        "zerodisk",
        "randomdisk",
        "secureerase",
        "deletecontainer",
        "deletevolume",
        "erase",
        "raiddelete",
        "destroy",
    ];
    for kw in dangerous {
        if joined.contains(kw) {
            return Err(format!("禁止执行破坏性磁盘操作: `diskutil {kw}`"));
        }
    }
    Ok(())
}

fn check_rm(args: &[String]) -> Result<(), String> {
    let mut has_recursive = false;
    let mut targets = Vec::new();
    let mut after_double_dash = false;

    for arg in args {
        if after_double_dash {
            targets.push(arg.as_str());
            continue;
        }
        if arg == "--" {
            after_double_dash = true;
            continue;
        }
        if arg == "--no-preserve-root" {
            return Err("禁止使用 `rm --no-preserve-root`".to_string());
        }
        if arg == "--recursive" {
            has_recursive = true;
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 && !arg.starts_with("--") {
            if arg.contains('r') || arg.contains('R') {
                has_recursive = true;
            }
            continue;
        }
        if arg.starts_with("--") {
            continue;
        }
        targets.push(arg.as_str());
    }

    for raw_target in targets {
        if is_critical_path(raw_target, has_recursive) {
            return Err(format!("禁止删除受保护的关键路径: `{raw_target}`"));
        }
    }

    Ok(())
}

fn check_chmod_chown(cmd: &str, args: &[String]) -> Result<(), String> {
    let recursive = args.iter().any(|a| {
        a == "-R"
            || a == "--recursive"
            || (a.starts_with('-') && !a.starts_with("--") && a.contains('R'))
    });
    if !recursive {
        return Ok(());
    }
    for arg in args {
        if arg.starts_with('-') {
            continue;
        }
        if is_critical_path(arg, true) {
            return Err(format!("禁止对关键系统或主目录递归执行 `{cmd}`: `{arg}`"));
        }
    }
    Ok(())
}

fn is_critical_path(raw: &str, recursive: bool) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }

    // 去除末尾通配符如 /* 或 ~/* 以识别父级目标
    let stripped_glob = trimmed.trim_end_matches('*').trim_end_matches('/');
    let norm = if stripped_glob.is_empty() && trimmed.starts_with('/') {
        "/"
    } else if stripped_glob.is_empty() {
        trimmed
    } else {
        stripped_glob
    };

    // 根目录、通配符全删、主目录变量
    if matches!(
        norm,
        "/" | "*" | "~" | "$HOME" | "${HOME}" | "$USER"
    ) {
        return true;
    }

    // 递归删除当前目录或上级目录 (rm -rf . / rm -rf .. / rm -rf ../..)
    if recursive && norm.split('/').all(|p| p == "." || p == "..") {
        return true;
    }

    // ~ 开头：禁止直接删除 ~ 或 ~/Desktop 等一级目录？不，至少禁止 ~ 本身；若直接 ~/* 也会被 norm == "~" 拦截
    if trimmed == "~/*" || trimmed == "$HOME/*" || trimmed == "${HOME}/*" {
        return true;
    }

    // 绝对路径深度与系统目录保护
    if norm.starts_with('/') {
        let parts: Vec<&str> = norm
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();

        if parts.is_empty() {
            return true;
        }

        let top = parts[0];
        let protected_roots = [
            "System",
            "Library",
            "Applications",
            "bin",
            "sbin",
            "usr",
            "etc",
            "var",
            "private",
            "dev",
            "cores",
            "opt",
        ];

        // 顶层系统目录本身（如 /System, /usr, /etc, /Library, /Applications）
        if parts.len() == 1 && protected_roots.contains(&top) {
            return true;
        }

        // /System 下任何内容都受 SIP 保护，一律拦截
        if top == "System" {
            return true;
        }

        // /Users 或 /Users/<username> 本身（防止删除整个用户主目录，但允许删除 /Users/<username>/project/dist）
        if top == "Users" && parts.len() <= 2 {
            return true;
        }

        // /Volumes 或 /Volumes/<DiskName> 本身（防止清空整块外接硬盘，但允许操作盘内子项目目录）
        if top == "Volumes" && parts.len() <= 2 {
            return true;
        }
    }

    false
}

pub(crate) fn is_env_assignment(token: &str) -> bool {
    if let Some((k, _)) = token.split_once('=') {
        !k.is_empty()
            && k.chars()
                .enumerate()
                .all(|(i, c)| c == '_' || (i == 0 && c.is_ascii_alphabetic()) || (i > 0 && c.is_ascii_alphanumeric()))
    } else {
        false
    }
}

pub(crate) fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_high_risk_commands() {
        let blocked = [
            "sudo ls",
            "/usr/bin/sudo rm -rf /tmp/foo",
            "echo hello && sudo whoami",
            "echo $(sudo id)",
            "zsh -c 'sudo ls'",
            "rm -rf /",
            "rm -rf /*",
            "rm -rf ~",
            "rm -rf ~/*",
            "rm -rf $HOME",
            "rm -rf /Users/alice",
            "rm -rf /Volumes/ExternalDisk",
            "rm -rf ..",
            "rm -rf .",
            "mkfs.ext4 /dev/disk2",
            "diskutil eraseDisk APFS Test /dev/disk2",
            "dd if=/dev/zero of=/dev/disk2 bs=1m",
            "shutdown -h now",
            "reboot",
            "csrutil disable",
            "chmod -R 777 /",
            ":(){ :|:& };:",
            "osascript -e 'do shell script \"id\" with administrator privileges'",
        ];

        for cmd in blocked {
            assert!(
                validate_command(cmd).is_err(),
                "Expected command to be blocked: {cmd}"
            );
        }
    }

    #[test]
    fn allows_normal_commands() {
        let allowed = [
            "ls -la",
            "pwd && git status",
            "cargo build --release",
            "rm -rf target",
            "rm -rf ./dist",
            "rm -rf /Volumes/ExternalDisk/projects/my-mcp/target",
            "rm -rf /Users/alice/Downloads/temp_folder",
            "diskutil list",
            "nvram -p",
            "chmod +x ./scripts/build.sh",
            "chmod -R 755 ./dist",
            "echo 'sudo is just text inside single quotes'",
        ];

        for cmd in allowed {
            assert!(
                validate_command(cmd).is_ok(),
                "Expected command to be allowed: {cmd}, got {:?}",
                validate_command(cmd)
            );
        }
    }
}
