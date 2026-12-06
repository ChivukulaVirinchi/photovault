//! The Assistant's on-device model.
//!
//! llama.cpp's `llama-server` runs as a child process on a free localhost
//! port and speaks the same OpenAI-style chat API, tools included, that
//! cloud providers do, so the Assistant's tool loop doesn't change. It's
//! started on the first request, reused after that, and stopped when the
//! app exits. Nothing listens beyond 127.0.0.1.
//!
//! Files come from an add-on folder like the other models:
//! `<asset root>/assistant/llama-server[.exe]` (with its libraries) and
//! `<asset root>/assistant/model.gguf`.

use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const DIR: &str = "assistant";
const MODEL_FILE: &str = "model.gguf";
#[cfg(windows)]
const SERVER_FILE: &str = "llama-server.exe";
#[cfg(not(windows))]
const SERVER_FILE: &str = "llama-server";
/// Requests share one conversation-sized context; tool definitions alone
/// are a few thousand tokens.
const CONTEXT_TOKENS: &str = "8192";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(90);

struct Server {
    child: Child,
    base_url: String,
}

static SERVER: Mutex<Option<Server>> = Mutex::new(None);

/// The server and model files, when the Assistant add-on is installed.
pub fn assets() -> Option<(PathBuf, PathBuf)> {
    smriti::bootstrap::asset_roots()
        .into_iter()
        .map(|root| root.join(DIR))
        .map(|dir| (dir.join(SERVER_FILE), dir.join(MODEL_FILE)))
        .find(|(server, model)| server.is_file() && model.is_file())
}

/// The running server's OpenAI-style base URL, starting it if needed.
pub async fn base_url() -> Result<String, String> {
    if let Some(url) = running_url() {
        return Ok(url);
    }
    let (server, model) = assets().ok_or_else(|| {
        "The on-device Assistant isn't installed. Set it up from Settings.".to_string()
    })?;
    let port = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map_err(|e| format!("no free local port: {e}"))?
        .port();
    let threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 2).max(2))
        .unwrap_or(2)
        .to_string();
    let mut command = Command::new(&server);
    command
        .arg("--model")
        .arg(&model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .args(["--ctx-size", CONTEXT_TOKENS, "--threads", &threads])
        // Tool calls follow the model's own chat template; no thinking out
        // loud, just the call.
        .args(["--jinja", "--reasoning-budget", "0"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = server.parent() {
        command.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let child = command
        .spawn()
        .map_err(|e| format!("couldn't start the on-device Assistant: {e}"))?;
    #[cfg(windows)]
    ends_with_app(&child);
    let base_url = format!("http://127.0.0.1:{port}/v1");
    *SERVER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Server {
        child,
        base_url: base_url.clone(),
    });
    wait_until_ready(port).await?;
    Ok(base_url)
}

fn running_url() -> Option<String> {
    let mut guard = SERVER.lock().unwrap_or_else(|e| e.into_inner());
    let alive = guard
        .as_mut()
        .is_some_and(|s| matches!(s.child.try_wait(), Ok(None)));
    if !alive {
        *guard = None;
    }
    guard.as_ref().map(|s| s.base_url.clone())
}

/// Loading the model takes a few seconds; `/health` answers once it's in.
async fn wait_until_ready(port: u16) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!("http://127.0.0.1:{port}/health");
    let started = Instant::now();
    while started.elapsed() < STARTUP_TIMEOUT {
        if client
            .get(&url)
            .send()
            .await
            .is_ok_and(|res| res.status().is_success())
        {
            return Ok(());
        }
        if running_url().is_none() {
            return Err("the on-device Assistant stopped while starting".into());
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    stop();
    Err("the on-device Assistant took too long to start".into())
}

/// Tie the server's life to the app's. `stop` only runs on a clean exit;
/// after a crash or a forced close the server stayed behind, holding half a
/// gigabyte. A job object that ends its processes when closed does it
/// whichever way the app goes: Windows closes the app's handle to it.
#[cfg(windows)]
fn ends_with_app(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    // One job for the app's lifetime, never closed by hand. Stored as an
    // address so it can live in a static.
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    let job = JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(None, windows::core::PCWSTR::null()).ok()?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
        .ok()?;
        Some(job.0 as usize)
    });
    let Some(job) = job else {
        tracing::warn!("Assistant server isn't tied to the app; it may outlive a crash");
        return;
    };
    let process = HANDLE(child.as_raw_handle());
    if let Err(e) = unsafe { AssignProcessToJobObject(HANDLE(*job as *mut _), process) } {
        tracing::warn!("Assistant server isn't tied to the app: {e}");
    }
}

/// Stop the server, if it's running. Called when the app exits.
pub fn stop() {
    if let Some(mut server) = SERVER.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = server.child.kill();
        let _ = server.child.wait();
    }
}
