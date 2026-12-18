//! Bounded subprocess execution.
//!
//! Every external binary goes through [`run`], which enforces a wall-clock
//! limit, an address-space limit, and cooperative cancellation. Without the
//! address-space limit a single pathological alignment can drive the box into
//! swap and take the API down with it — on a small VPS that is the difference
//! between a slow query and an outage.

use crate::{Result, ToolError};
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

#[derive(Debug, Clone)]
pub struct Limits {
    pub wall_clock_s: u64,
    pub memory_mb: u64,
    pub threads: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { wall_clock_s: 900, memory_mb: 2048, threads: 2 }
    }
}

#[derive(Debug)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

/// Progress lines parsed out of a tool's stderr, forwarded to the UI.
pub type ProgressSink = Arc<dyn Fn(&str) + Send + Sync>;

pub async fn version_of(tool: &'static str, arg: &str) -> Result<String> {
    let out = Command::new(tool)
        .arg(arg)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ToolError::NotInstalled { tool }
            } else {
                ToolError::Io(e)
            }
        })?;
    let text = if out.stdout.is_empty() { out.stderr } else { out.stdout };
    Ok(String::from_utf8_lossy(&text).lines().next().unwrap_or("unknown").trim().to_string())
}

pub async fn run(
    tool: &'static str,
    args: &[String],
    limits: &Limits,
    cancel: watch::Receiver<bool>,
    progress: Option<ProgressSink>,
) -> Result<Output> {
    let started = std::time::Instant::now();
    let mut cmd = Command::new(tool);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    // Thread caps for the libraries that read them, so a `threads: 2` job does
    // not quietly fan out to every core on the host.
    cmd.env("OMP_NUM_THREADS", limits.threads.to_string());
    cmd.env("OPENBLAS_NUM_THREADS", limits.threads.to_string());
    cmd.env("MKL_NUM_THREADS", limits.threads.to_string());

    #[cfg(unix)]
    {
        let bytes = limits.memory_mb.saturating_mul(1024 * 1024);
        // SAFETY: pre_exec runs between fork and exec in the child. setrlimit is
        // async-signal-safe and touches only the child's own limits.
        unsafe {
            cmd.pre_exec(move || {
                let lim = libc::rlimit { rlim_cur: bytes, rlim_max: bytes };
                if libc::setrlimit(libc::RLIMIT_AS, &lim) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ToolError::NotInstalled { tool }
        } else {
            ToolError::Io(e)
        }
    })?;

    let stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");

    let out_task = tokio::spawn(async move {
        let mut buf = String::new();
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            buf.push_str(&l);
            buf.push('\n');
        }
        buf
    });

    let err_task = tokio::spawn(async move {
        let mut buf = String::new();
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            if let Some(sink) = &progress {
                sink(&l);
            }
            buf.push_str(&l);
            buf.push('\n');
            // Long-running tools emit megabytes of progress chatter; keep only a
            // bounded tail so a runaway job cannot exhaust memory in the parent.
            if buf.len() > 256 * 1024 {
                let keep = buf.len() - 128 * 1024;
                buf.drain(..keep);
            }
        }
        buf
    });

    let mut cancel = cancel;
    let status = tokio::select! {
        s = child.wait() => s?,
        _ = tokio::time::sleep(std::time::Duration::from_secs(limits.wall_clock_s)) => {
            let _ = child.kill().await;
            return Err(ToolError::Timeout { tool, limit_s: limits.wall_clock_s });
        }
        _ = async {
            while !*cancel.borrow_and_update() {
                if cancel.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        } => {
            let _ = child.kill().await;
            return Err(ToolError::Cancelled);
        }
    };

    let stdout = out_task.await.unwrap_or_default();
    let stderr = err_task.await.unwrap_or_default();

    if !status.success() {
        let code = status.code().unwrap_or(-1);
        // Allocation failure under RLIMIT_AS surfaces as a generic failure;
        // distinguishing it lets the caller suggest a smaller cohort rather than
        // a bug report.
        if looks_like_oom(&stderr) {
            return Err(ToolError::OutOfMemory { tool, limit_mb: limits.memory_mb });
        }
        return Err(ToolError::Failed { tool, code, stderr: tail(&stderr, 2000) });
    }

    Ok(Output { stdout, stderr, duration_ms: started.elapsed().as_millis() as u64 })
}

fn looks_like_oom(stderr: &str) -> bool {
    let s = stderr.to_ascii_lowercase();
    ["std::bad_alloc", "cannot allocate memory", "out of memory", "memory exhausted"]
        .iter()
        .any(|p| s.contains(p))
}

fn tail(s: &str, n: usize) -> String {
    if s.len() <= n {
        s.to_string()
    } else {
        format!("...{}", &s[s.len() - n..])
    }
}
