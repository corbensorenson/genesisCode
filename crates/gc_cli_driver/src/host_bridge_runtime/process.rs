use super::*;

fn process_record_dir() -> Result<PathBuf, String> {
    let dir = state_root()?.join("process");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn process_record_path(id: &str) -> Result<PathBuf, String> {
    Ok(process_record_dir()?.join(format!("{id}.json")))
}

#[cfg(unix)]
fn process_runtime_dir(id: &str) -> Result<PathBuf, String> {
    let dir = process_record_dir()?.join("runtime").join(id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn save_process_record(id: &str, rec: &ProcessRecord) -> Result<(), String> {
    let path = process_record_path(id)?;
    let body = serde_json::to_vec_pretty(rec).map_err(|e| e.to_string())?;
    std::fs::write(path, body).map_err(|e| e.to_string())
}

fn load_process_record(id: &str) -> Result<ProcessRecord, String> {
    let path = process_record_path(id)?;
    let body = std::fs::read(path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

fn process_program_and_args(payload: &Term) -> Result<(String, Vec<String>), String> {
    let program = req_string(payload, ":program")?;
    let mm = as_map(payload)?;
    let args = match mm.get(&map_key(":args")) {
        Some(Term::Vector(v)) => {
            let mut out = Vec::with_capacity(v.len());
            for item in v {
                match item {
                    Term::Str(s) | Term::Symbol(s) => out.push(s.clone()),
                    _ => return Err("`:args` entries must be string|symbol".to_string()),
                }
            }
            out
        }
        Some(Term::Nil) | None => Vec::new(),
        _ => return Err("`:args` must be vector|nil".to_string()),
    };
    Ok((program, args))
}

fn run_process(program: &str, args: &[String]) -> Result<(i64, String, String), String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("spawn `{program}`: {e}"))?;
    let exit = output.status.code().unwrap_or(1) as i64;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    Ok((exit, stdout, stderr))
}

#[cfg(unix)]
fn spawn_process_record(
    process_id: &str,
    program: &str,
    args: &[String],
) -> Result<ProcessRecord, String> {
    let runtime_dir = process_runtime_dir(process_id)?;
    let stdout_path = runtime_dir.join("stdout.log");
    let stderr_path = runtime_dir.join("stderr.log");
    let exit_path = runtime_dir.join("exit.code");
    let pid_path = runtime_dir.join("child.pid");
    let stdin_fifo = runtime_dir.join("stdin.fifo");
    let _ = std::fs::remove_file(&stdin_fifo);
    let status = std::process::Command::new("mkfifo")
        .arg(&stdin_fifo)
        .status()
        .map_err(|e| format!("create stdin fifo: {e}"))?;
    if !status.success() {
        return Err("create stdin fifo failed".to_string());
    }

    let shell = r#"child_pid_file="$1"
exit_file="$2"
stdout_file="$3"
stderr_file="$4"
stdin_fifo="$5"
shift 5
child_pid_tmp="${child_pid_file}.tmp.$$"
exit_tmp="${exit_file}.tmp.$$"
exec 3<>"$stdin_fifo"
"$@" <&3 >"$stdout_file" 2>"$stderr_file" &
child="$!"
printf '%s\n' "$child" >"$child_pid_tmp"
mv -f "$child_pid_tmp" "$child_pid_file"
wait "$child"
code="$?"
printf '%s\n' "$code" >"$exit_tmp"
mv -f "$exit_tmp" "$exit_file"
"#;

    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c")
        .arg(shell)
        .arg("genesis-bridge-process-wrapper")
        .arg(pid_path.to_string_lossy().to_string())
        .arg(exit_path.to_string_lossy().to_string())
        .arg(stdout_path.to_string_lossy().to_string())
        .arg(stderr_path.to_string_lossy().to_string())
        .arg(stdin_fifo.to_string_lossy().to_string())
        .arg(program);
    for arg in args {
        cmd.arg(arg);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::null());
    let supervisor = cmd
        .spawn()
        .map_err(|e| format!("spawn process supervisor for `{program}`: {e}"))?;

    Ok(ProcessRecord {
        exit: None,
        stdout: String::new(),
        stderr: String::new(),
        killed: false,
        stdin_writes: Vec::new(),
        child_pid: None,
        supervisor_pid: Some(supervisor.id()),
        stdin_fifo: Some(stdin_fifo.to_string_lossy().to_string()),
        stdout_path: Some(stdout_path.to_string_lossy().to_string()),
        stderr_path: Some(stderr_path.to_string_lossy().to_string()),
        exit_path: Some(exit_path.to_string_lossy().to_string()),
        pid_path: Some(pid_path.to_string_lossy().to_string()),
    })
}

#[cfg(not(unix))]
fn spawn_process_record(
    _process_id: &str,
    program: &str,
    args: &[String],
) -> Result<ProcessRecord, String> {
    let (exit, stdout, stderr) = run_process(program, args)?;
    Ok(ProcessRecord {
        exit: Some(exit),
        stdout,
        stderr,
        ..ProcessRecord::default()
    })
}

pub(super) fn read_process_exit_code(rec: &ProcessRecord) -> Result<Option<i64>, String> {
    let Some(path) = rec.exit_path.as_ref() else {
        return Ok(rec.exit);
    };
    if !Path::new(path).is_file() {
        return Ok(rec.exit);
    }
    let src = std::fs::read_to_string(path).map_err(|e| format!("read process exit code: {e}"))?;
    let value = src.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let parsed = value
        .parse::<i64>()
        .map_err(|e| format!("parse process exit code `{value}`: {e}"))?;
    Ok(Some(parsed))
}

pub(super) fn read_child_pid_from_file(rec: &ProcessRecord) -> Result<Option<u32>, String> {
    let Some(path) = rec.pid_path.as_ref() else {
        return Ok(rec.child_pid);
    };
    if !Path::new(path).is_file() {
        return Ok(rec.child_pid);
    }
    let src = std::fs::read_to_string(path).map_err(|e| format!("read process pid file: {e}"))?;
    let value = src.trim();
    if value.is_empty() {
        return Ok(None);
    }
    let pid = value
        .parse::<u32>()
        .map_err(|e| format!("parse process pid `{value}`: {e}"))?;
    Ok(Some(pid))
}

#[cfg(unix)]
fn pid_is_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(not(unix))]
fn pid_is_alive(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
fn send_term_signal(pid: u32) -> Result<bool, String> {
    let status = std::process::Command::new("kill")
        .arg("-TERM")
        .arg(pid.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("kill -TERM {pid}: {e}"))?;
    Ok(status.success())
}

#[cfg(not(unix))]
fn send_term_signal(_pid: u32) -> Result<bool, String> {
    Ok(false)
}

fn refresh_process_runtime_state(rec: &mut ProcessRecord) -> Result<(), String> {
    if rec.child_pid.is_none() {
        rec.child_pid = read_child_pid_from_file(rec)?;
    }
    if rec.exit.is_none() {
        rec.exit = read_process_exit_code(rec)?;
    }
    if rec.exit.is_none()
        && let Some(pid) = rec.child_pid
        && !pid_is_alive(pid)
    {
        rec.exit = read_process_exit_code(rec)?;
        if rec.exit.is_none() && rec.supervisor_pid.is_none_or(|spid| !pid_is_alive(spid)) {
            rec.exit = Some(if rec.killed { 137 } else { 1 });
        }
    }
    Ok(())
}

fn read_process_stream_output(rec: &ProcessRecord, stdout_stream: bool) -> Result<String, String> {
    let path = if stdout_stream {
        rec.stdout_path.as_ref()
    } else {
        rec.stderr_path.as_ref()
    };
    let fallback = if stdout_stream {
        rec.stdout.clone()
    } else {
        rec.stderr.clone()
    };
    let Some(path) = path else {
        return Ok(fallback);
    };
    if !Path::new(path).exists() {
        return Ok(fallback);
    }
    let bytes = std::fs::read(path).map_err(|e| format!("read process stream `{path}`: {e}"))?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

pub(super) fn process_exec(payload: &Term) -> Result<Term, String> {
    let (program, args) = process_program_and_args(payload)?;
    let (exit, stdout, stderr) = run_process(&program, &args)?;
    Ok(ok_term(vec![
        (":exit", Term::Int(exit.into())),
        (":stdout", Term::Str(stdout)),
        (":stderr", Term::Str(stderr)),
    ]))
}

pub(super) fn process_spawn(payload: &Term) -> Result<Term, String> {
    let (program, args) = process_program_and_args(payload)?;
    let process_id = format!("proc-{}", next_counter("process_id")?);
    let record = spawn_process_record(&process_id, &program, &args)?;
    save_process_record(&process_id, &record)?;
    Ok(ok_term(vec![(":process-id", Term::Str(process_id))]))
}

pub(super) fn process_wait(payload: &Term) -> Result<Term, String> {
    let process_id = req_string(payload, ":process-id")?;
    let mut rec = load_process_record(&process_id)?;
    while rec.exit.is_none() {
        refresh_process_runtime_state(&mut rec)?;
        if rec.exit.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let exit = rec.exit.unwrap_or(1);
    save_process_record(&process_id, &rec)?;
    Ok(ok_term(vec![
        (":exit", Term::Int(exit.into())),
        (":killed", Term::Bool(rec.killed)),
        (":running", Term::Bool(false)),
    ]))
}

pub(super) fn process_kill(payload: &Term) -> Result<Term, String> {
    let process_id = req_string(payload, ":process-id")?;
    let mut rec = load_process_record(&process_id)?;
    refresh_process_runtime_state(&mut rec)?;
    let mut signalled = false;
    if let Some(pid) = rec.child_pid {
        signalled |= send_term_signal(pid)?;
    }
    if let Some(pid) = rec.supervisor_pid {
        signalled |= send_term_signal(pid)?;
    }
    rec.killed = true;
    if rec.exit.is_none() {
        rec.exit = Some(137);
    }
    save_process_record(&process_id, &rec)?;
    Ok(ok_term(vec![
        (":killed", Term::Bool(true)),
        (":signalled", Term::Bool(signalled)),
    ]))
}

pub(super) fn process_read_stream(payload: &Term, stdout_stream: bool) -> Result<Term, String> {
    let process_id = req_string(payload, ":process-id")?;
    let mut rec = load_process_record(&process_id)?;
    refresh_process_runtime_state(&mut rec)?;
    let data = read_process_stream_output(&rec, stdout_stream)?;
    save_process_record(&process_id, &rec)?;
    Ok(ok_term(vec![(
        if stdout_stream { ":stdout" } else { ":stderr" },
        Term::Str(data),
    )]))
}

pub(super) fn process_stdin_write(payload: &Term) -> Result<Term, String> {
    let process_id = req_string(payload, ":process-id")?;
    let data = req_bytes(payload, ":data")?;
    let mut rec = load_process_record(&process_id)?;
    refresh_process_runtime_state(&mut rec)?;
    if rec.exit.is_some() {
        return Err("process already exited".to_string());
    }
    let mut wrote = false;
    if let Some(path) = rec.stdin_fifo.as_ref() {
        let fifo_path = Path::new(path);
        if fifo_path.exists() {
            let mut fifo = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(fifo_path)
                .map_err(|e| format!("open process stdin fifo `{path}`: {e}"))?;
            fifo.write_all(&data)
                .map_err(|e| format!("write process stdin fifo `{path}`: {e}"))?;
            fifo.flush()
                .map_err(|e| format!("flush process stdin fifo `{path}`: {e}"))?;
            wrote = true;
        }
    }
    rec.stdin_writes
        .push(String::from_utf8_lossy(&data).to_string());
    save_process_record(&process_id, &rec)?;
    Ok(ok_term(vec![
        (":written-bytes", Term::Int((data.len() as i64).into())),
        (":ok", Term::Bool(wrote)),
    ]))
}
