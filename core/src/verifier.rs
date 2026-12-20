//! Verifier protocol v1: one JSON request on stdin, one JSON report on stdout.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub const MANIFEST_SCHEMA: &str = include_str!("../protocol/verifier.schema.json");
pub const REQUEST_SCHEMA: &str = include_str!("../protocol/request.schema.json");
pub const REPORT_SCHEMA: &str = include_str!("../protocol/report.schema.json");
pub const SPEC_SCHEMA: &str = include_str!("../protocol/specification.schema.json");
pub const MAX_JSON: u64 = 1024 * 1024;
pub const MAX_ASSET: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub protocol_version: u32,
    pub id: String,
    pub version: String,
    pub runtime: String,
    pub entrypoint: String,
    #[serde(default)]
    pub interpreter: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub input_schema: String,
    pub timeout_seconds: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub evidence_id: String,
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub protocol_version: u32,
    pub run_id: String,
    pub job_id: String,
    pub spec_revision_id: String,
    pub check_id: String,
    pub inputs: BTreeMap<String, Input>,
    pub params: Value,
    pub output_dir: String,
}

#[derive(Debug, Serialize)]
pub struct Execution {
    pub report: Option<Value>,
    pub error: Option<String>,
    pub exit_code: Option<i32>,
    pub duration_ms: u64,
    pub stderr: String,
    pub runtime: String,
    pub host_os: String,
    pub host_arch: String,
    pub interpreter_sha256: Option<String>,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
}

pub fn read_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&crate::assets::read_bounded(
        path, MAX_JSON,
    )?)?)
}

pub fn validate_schema(schema: &Value, value: &Value) -> Result<()> {
    fn local_only(value: &Value) -> Result<()> {
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    if matches!(key.as_str(), "$ref" | "$dynamicRef" | "$recursiveRef") {
                        ensure!(
                            value.as_str().is_some_and(|s| s.starts_with('#')),
                            "Only local schema references are supported"
                        );
                    }
                    local_only(value)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    local_only(item)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    local_only(schema)?;
    let validator =
        jsonschema::validator_for(schema).map_err(|e| anyhow::anyhow!("Invalid schema: {e}"))?;
    validator
        .validate(value)
        .map_err(|e| anyhow::anyhow!("Schema violation: {e}"))?;
    Ok(())
}

pub fn validate_document(schema: &str, value: &Value) -> Result<()> {
    validate_schema(&serde_json::from_str(schema)?, value)
}

pub fn relative_file(root: &Path, relative: &str) -> Result<PathBuf> {
    let path = Path::new(relative);
    ensure!(
        !relative.is_empty()
            && !relative.contains('\\')
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "Expected a portable relative file path"
    );
    let path = root.join(path);
    let resolved = path.canonicalize()?;
    ensure!(
        resolved.starts_with(root.canonicalize()?) && resolved.is_file(),
        "File escapes its workspace"
    );
    // Do not silently turn symlinked package contents into a different plugin.
    let mut cursor = root.to_path_buf();
    for part in Path::new(relative).components() {
        cursor.push(part);
        ensure!(
            !crate::notes::is_link(&fs::symlink_metadata(&cursor)?),
            "Symlinks are not supported"
        );
    }
    Ok(resolved)
}

pub fn hash_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    ensure!(file.metadata()?.len() <= MAX_ASSET, "Asset exceeds 1 GiB");
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        ensure!(size <= MAX_ASSET, "Asset exceeds 1 GiB");
        digest.update(&buffer[..n]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

pub fn package_files(root: &Path) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let mut size = 0;
    for entry in walkdir::WalkDir::new(root).min_depth(1).max_depth(16) {
        let entry = entry?;
        ensure!(
            !entry.file_type().is_symlink(),
            "Plugin symlinks are not supported"
        );
        if entry.file_type().is_file() {
            size += entry.metadata()?.len();
            ensure!(
                size <= 128 * 1024 * 1024 && files.len() < 1000,
                "Plugin package is too large"
            );
            files.push(
                entry
                    .path()
                    .strip_prefix(root)?
                    .to_str()
                    .context("UTF-8 plugin paths required")?
                    .replace('\\', "/"),
            );
        } else {
            ensure!(
                entry.file_type().is_dir() && entry.depth() < 16,
                "Unsupported plugin entry or depth"
            );
        }
    }
    files.sort();
    Ok(files)
}

pub fn package_digest(root: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    for name in package_files(root)? {
        hash.update(serde_json::to_vec(&json!([
            name,
            hash_file(&relative_file(root, &name)?)?
        ]))?);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub fn load_plugin(root: &Path) -> Result<Manifest> {
    let value = read_json(&relative_file(root, "verifier.json")?)?;
    validate_document(MANIFEST_SCHEMA, &value)?;
    let manifest: Manifest = serde_json::from_value(value)?;
    relative_file(root, &manifest.entrypoint)?;
    let schema = read_json(&relative_file(root, &manifest.input_schema)?)?;
    // Compile schemas even when there is not yet an input instance.
    validate_schema(&schema, &json!({})).or_else(|error| {
        if error.to_string().starts_with("Schema violation:") {
            Ok(())
        } else {
            Err(error)
        }
    })?;
    if manifest.runtime == "python" {
        let interpreter = manifest
            .interpreter
            .as_deref()
            .context("Python interpreter must be configured")?;
        ensure!(
            Path::new(interpreter).is_absolute(),
            "Python interpreter must be an absolute path"
        );
    }
    Ok(manifest)
}

pub fn validate_request(plugin: &Path, manifest: &Manifest, request: &Request) -> Result<()> {
    validate_document(REQUEST_SCHEMA, &json!(request))?;
    validate_schema(
        &read_json(&relative_file(plugin, &manifest.input_schema)?)?,
        &request.params,
    )
}

pub fn validate_report(request: &Request, report: &Value) -> Result<()> {
    validate_document(REPORT_SCHEMA, report)?;
    ensure!(
        report["run_id"] == request.run_id,
        "Report belongs to a different run"
    );
    Ok(())
}

pub fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn drain(mut input: impl Read, overflow: &AtomicBool) -> Vec<u8> {
    let mut output = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        match input.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let available = (MAX_JSON as usize).saturating_sub(output.len());
                output.extend_from_slice(&buffer[..n.min(available)]);
                if n > available {
                    overflow.store(true, Ordering::Release);
                    break;
                }
            }
        }
    }
    output
}

#[cfg(windows)]
pub(crate) struct ProcessTree(windows_sys::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl ProcessTree {
    pub(crate) fn attach(child: &std::process::Child) -> Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            ensure!(!handle.is_null(), "Cannot create process job");
            let tree = Self(handle);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            ensure!(
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    &limits as *const _ as *const _,
                    std::mem::size_of_val(&limits) as u32
                ) != 0,
                "Cannot configure process job"
            );
            ensure!(
                AssignProcessToJobObject(handle, child.as_raw_handle() as _) != 0,
                "Cannot assign process job"
            );
            Ok(tree)
        }
    }
}
#[cfg(windows)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1);
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

pub fn execute(
    plugin: &Path,
    request: &Request,
    cancelled: impl Fn() -> bool,
) -> Result<Execution> {
    let manifest = load_plugin(plugin)?;
    validate_request(plugin, &manifest, request)?;
    ensure!(!cancelled(), "CANCELLED");
    let work = PathBuf::from(&request.output_dir);
    ensure!(
        work.is_absolute() && work.is_dir(),
        "Output directory must exist and be absolute"
    );
    for input in request.inputs.values() {
        ensure!(
            hash_file(Path::new(&input.path))? == input.sha256,
            "Input evidence changed"
        );
    }
    // Input files are separate from plugin output; plugin cannot block a pipe writer.
    let request_path = work
        .parent()
        .context("Missing run directory")?
        .join("request.json");
    write_new(&request_path, &serde_json::to_vec(request)?)?;
    let entry = relative_file(plugin, &manifest.entrypoint)?;
    let interpreter_sha256 = manifest
        .interpreter
        .as_deref()
        .filter(|_| manifest.runtime == "python")
        .map(|path| hash_file(Path::new(path)))
        .transpose()?;
    let mut command = if manifest.runtime == "python" {
        let mut command = Command::new(
            manifest
                .interpreter
                .as_deref()
                .context("Missing interpreter")?,
        );
        command.arg("-B").arg(&entry);
        command
    } else {
        Command::new(&entry)
    };
    command
        .args(&manifest.args)
        .current_dir(&work)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(File::open(request_path)?)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let start = Instant::now();
    let mut child = command.spawn().context("Cannot start verifier runtime")?;
    #[cfg(windows)]
    let tree = match ProcessTree::attach(&child) {
        Ok(tree) => tree,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    };
    let overflow = Arc::new(AtomicBool::new(false));
    let stdout = child.stdout.take().context("Missing stdout")?;
    let stderr = child.stderr.take().context("Missing stderr")?;
    std::thread::scope(|scope| -> Result<Execution> {
        let out = scope.spawn(|| drain(stdout, &overflow));
        let err = scope.spawn(|| drain(stderr, &overflow));
        let mut error = None;
        let status = loop {
            if cancelled() {
                error = Some("CANCELLED".to_owned());
                break None;
            }
            if overflow.load(Ordering::Acquire) {
                error = Some("OUTPUT_LIMIT".to_owned());
                break None;
            }
            if start.elapsed() >= Duration::from_secs(manifest.timeout_seconds) {
                error = Some("TIMEOUT".to_owned());
                break None;
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(problem) => {
                    error = Some(problem.to_string());
                    break None;
                }
            }
        };
        // Reap the complete process group, including children retaining stdout pipes.
        #[cfg(unix)]
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        #[cfg(windows)]
        drop(tree);
        let _ = child.kill();
        let _ = child.wait();
        let output = out
            .join()
            .map_err(|_| anyhow::anyhow!("stdout reader failed"))?;
        let logs = err
            .join()
            .map_err(|_| anyhow::anyhow!("stderr reader failed"))?;
        if overflow.load(Ordering::Acquire) {
            error = Some("OUTPUT_LIMIT".into());
        }
        if error.is_none() && !status.is_some_and(|s| s.success()) {
            error = Some("NONZERO_EXIT".into());
        }
        let mut report = None;
        if error.is_none() {
            match serde_json::from_slice::<Value>(&output)
                .map_err(anyhow::Error::from)
                .and_then(|value| {
                    validate_report(request, &value)?;
                    Ok(value)
                }) {
                Ok(value) => report = Some(value),
                Err(problem) => error = Some(format!("PROTOCOL_ERROR: {problem}")),
            }
        }
        for input in request.inputs.values() {
            if hash_file(Path::new(&input.path)).ok().as_deref() != Some(&input.sha256) {
                error = Some("INPUT_CHANGED".into());
            }
        }
        if let Some(value) = &report {
            let check_artifacts = (|| -> Result<()> {
                let mut size = 0;
                for artifact in value["artifacts"].as_array().context("Missing artifacts")? {
                    let path = relative_file(
                        &work,
                        artifact["path"].as_str().context("Missing artifact path")?,
                    )?;
                    size += fs::metadata(path)?.len();
                    ensure!(size <= 64 * 1024 * 1024, "ARTIFACT_LIMIT");
                }
                Ok(())
            })();
            if let Err(problem) = check_artifacts {
                error = Some(format!("ARTIFACT_ERROR: {problem}"));
            }
        }
        if error.is_some() {
            report = None;
        }
        Ok(Execution {
            report,
            error,
            exit_code: status.and_then(|s| s.code()),
            duration_ms: start.elapsed().as_millis().min(u64::MAX as u128) as u64,
            stderr: String::from_utf8_lossy(&logs).into_owned(),
            runtime: manifest
                .interpreter
                .unwrap_or_else(|| manifest.runtime.clone()),
            host_os: std::env::consts::OS.into(),
            host_arch: std::env::consts::ARCH.into(),
            interpreter_sha256,
            stdout_bytes: output.len(),
            stderr_bytes: logs.len(),
        })
    })
}

pub fn init_python(directory: &Path, interpreter: &Path) -> Result<()> {
    ensure!(
        interpreter.is_absolute(),
        "Use an absolute Python interpreter path"
    );
    ensure!(!directory.exists(), "Destination already exists");
    fs::create_dir_all(directory)?;
    write_new(
        &directory.join("verifier.json"),
        &serde_json::to_vec_pretty(&json!({
            "protocol_version":1,"id":"file-size-check","version":"1.0.0","runtime":"python",
            "interpreter":interpreter,"entrypoint":"main.py","args":[],
            "input_schema":"input.schema.json","timeout_seconds":30
        }))?,
    )?;
    write_new(&directory.join("input.schema.json"), br#"{"type":"object","properties":{"min_bytes":{"type":"integer","minimum":0}},"required":["min_bytes"],"additionalProperties":false}"#)?;
    write_new(
        &directory.join("main.py"),
        include_bytes!("../protocol/example.py"),
    )?;
    write_new(
        &directory.join("AGENTS.md"),
        include_bytes!("../protocol/PLUGIN_AGENTS.md"),
    )?;
    for (name, schema) in [
        ("request.schema.json", REQUEST_SCHEMA),
        ("report.schema.json", REPORT_SCHEMA),
        ("verifier.schema.json", MANIFEST_SCHEMA),
    ] {
        write_new(&directory.join(name), schema.as_bytes())?;
    }
    Ok(())
}
