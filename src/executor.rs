use std::collections::HashSet;
use std::env;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

const DEFAULT_TIMEOUT_SECS: u64 = 30;
const MAX_TIMEOUT_SECS: u64 = 600;
const MAX_STREAM_BYTES: usize = 128 * 1024; // 单流最大保留 128KB，防止超大输出卡死客户端

static RESOLVED_PATH: OnceLock<String> = OnceLock::new();

pub struct ExecutionResult {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u128,
    pub working_directory: String,
    pub stdout: String,
    pub stderr: String,
}

/// 获取并缓存合并后的本机完整 PATH（兼容 macOS GUI 客户端环境变量缺失问题）
pub fn get_resolved_path() -> &'static str {
    RESOLVED_PATH.get_or_init(resolve_login_path)
}

fn resolve_login_path() -> String {
    let mut entries = Vec::new();
    let mut seen = HashSet::new();

    let mut push_paths = |raw: &str| {
        for part in raw.split(':') {
            let p = part.trim();
            if !p.is_empty() && seen.insert(p.to_string()) {
                entries.push(p.to_string());
            }
        }
    };

    // 1. 尝试通过交互式登录 zsh 提取用户在 ~/.zprofile 和 ~/.zshrc 中配置的真实 PATH
    if let Some(probed) = probe_zsh_path() {
        push_paths(&probed);
    }

    // 2. 补充当前进程已有的 PATH
    if let Ok(current) = env::var("PATH") {
        push_paths(&current);
    }

    // 3. 兜底补充 macOS 常见工具链路径
    let home = home_dir();
    let mut fallbacks = vec![
        "/opt/homebrew/bin".to_string(),
        "/opt/homebrew/sbin".to_string(),
        "/usr/local/bin".to_string(),
        "/usr/local/sbin".to_string(),
        "/usr/bin".to_string(),
        "/bin".to_string(),
        "/usr/sbin".to_string(),
        "/sbin".to_string(),
    ];
    if let Some(h) = &home {
        let h_str = h.to_string_lossy();
        fallbacks.insert(0, format!("{h_str}/.cargo/bin"));
        fallbacks.insert(1, format!("{h_str}/.local/bin"));
        fallbacks.insert(2, format!("{h_str}/.orbstack/bin"));
    }
    for fb in fallbacks {
        if Path::new(&fb).exists() && seen.insert(fb.clone()) {
            entries.push(fb);
        }
    }

    entries.join(":")
}

fn probe_zsh_path() -> Option<String> {
    const START_MARKER: &str = "__MCP_PATH_START__";
    const END_MARKER: &str = "__MCP_PATH_END__";

    let script = format!("printf '{START_MARKER}%s{END_MARKER}' \"$PATH\"");
    let mut child = Command::new("/bin/zsh")
        .args(["-lic", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;

    let pid = child.id() as i32;
    let stdout_pipe = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.take(64 * 1024).read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    });

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_process_group(pid);
                    let _ = child.wait();
                    return None;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }

    let output = reader.join().ok()?;
    let start = output.find(START_MARKER)? + START_MARKER.len();
    let end = output[start..].find(END_MARKER)? + start;
    Some(output[start..end].to_string())
}

pub fn expand_working_dir(raw_cwd: Option<&str>) -> Result<PathBuf, String> {
    let path = match raw_cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some("~") => home_dir().ok_or_else(|| "无法解析用户主目录 (~)".to_string())?,
        Some(p) if p.starts_with("~/") => {
            let home = home_dir().ok_or_else(|| "无法解析用户主目录 (~)".to_string())?;
            home.join(&p[2..])
        }
        Some(p) => PathBuf::from(p),
        None => {
            // GUI 应用启动时默认 cwd 往往是只读根目录 `/`；若当前为 `/` 则默认切到用户主目录
            match env::current_dir() {
                Ok(cur) if cur != Path::new("/") => cur,
                _ => home_dir().unwrap_or_else(|| PathBuf::from("/tmp")),
            }
        }
    };

    if !path.exists() {
        return Err(format!("指定的工作目录不存在: `{}`", path.display()));
    }
    if !path.is_dir() {
        return Err(format!("指定的工作路径不是目录: `{}`", path.display()));
    }

    Ok(path)
}

pub fn execute_shell_command(
    command: &str,
    working_dir: Option<&str>,
    timeout_secs: Option<u64>,
) -> Result<ExecutionResult, String> {
    let cwd = expand_working_dir(working_dir)?;
    let timeout = Duration::from_secs(
        timeout_secs
            .unwrap_or(DEFAULT_TIMEOUT_SECS)
            .clamp(1, MAX_TIMEOUT_SECS),
    );

    let resolved_path = get_resolved_path();
    let mut cmd = Command::new("/bin/zsh");
    cmd.args(["-c", command])
        .current_dir(&cwd)
        .env("PATH", resolved_path)
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);

    if env::var_os("LANG").is_none() {
        cmd.env("LANG", "en_US.UTF-8");
    }

    let start = Instant::now();
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 /bin/zsh 失败: {e}"))?;

    let pgid = child.id() as i32;
    let stdout_pipe = child.stdout.take().ok_or("无法获取子进程 stdout")?;
    let stderr_pipe = child.stderr.take().ok_or("无法获取子进程 stderr")?;

    let out_handle = thread::spawn(move || read_bounded(stdout_pipe, MAX_STREAM_BYTES));
    let err_handle = thread::spawn(move || read_bounded(stderr_pipe, MAX_STREAM_BYTES));

    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    timed_out = true;
                    kill_process_group(pgid);
                    break child.wait().ok();
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                kill_process_group(pgid);
                return Err(format!("等待子进程状态失败: {e}"));
            }
        }
    };

    let duration_ms = start.elapsed().as_millis();
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();

    Ok(ExecutionResult {
        exit_code: status.and_then(|s| s.code()),
        timed_out,
        duration_ms,
        working_directory: cwd.display().to_string(),
        stdout,
        stderr,
    })
}

fn read_bounded<R: Read>(mut reader: R, max_bytes: usize) -> String {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut truncated = false;

    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buffer.len() < max_bytes {
                    let remain = max_bytes - buffer.len();
                    let to_copy = n.min(remain);
                    buffer.extend_from_slice(&chunk[..to_copy]);
                    if to_copy < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }

    let mut text = String::from_utf8_lossy(&buffer).into_owned();
    if truncated {
        text.push_str(&format!(
            "\n... [输出超出 {} KB 上限，已截断]",
            max_bytes / 1024
        ));
    }
    text
}

fn kill_process_group(pgid: i32) {
    if pgid <= 0 {
        return;
    }
    // 先发送 SIGTERM 给整个进程组，给予短暂清理时间后再发送 SIGKILL
    unsafe {
        libc::kill(-pgid, libc::SIGTERM);
    }
    thread::sleep(Duration::from_millis(150));
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
}

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}
