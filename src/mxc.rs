use crate::project::{validate_id, Project};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::{io::{Read, Write}, path::PathBuf, process::{Command, Stdio}, sync::mpsc::SyncSender, thread};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation { Probe, Provision, Start, Exec, Stop, Deprovision }
impl Operation {
    pub fn name(self) -> &'static str { match self { Self::Probe => "probe", Self::Provision => "provision", Self::Start => "start", Self::Exec => "exec", Self::Stop => "stop", Self::Deprovision => "deprovision" } }
    fn config(self) -> &'static str { match self { Self::Provision => "provision.json", Self::Exec => "exec.json", _ => "lifecycle.json" } }
    fn envelope(self) -> bool { !matches!(self, Self::Exec | Self::Probe) }
}
#[derive(Clone, Debug)]
pub struct Client { pub executable: PathBuf, pub project: Project }
#[derive(Debug)]
pub enum Message { Line(String), Done(Operation, std::result::Result<String, String>) }

impl Client {
    pub fn run(&self, op: Operation, custom: Option<&str>, tx: &SyncSender<Message>) -> Result<String> {
        let _lock = self.project.lock()?;
        let mut command = Command::new(&self.executable);
        command.current_dir(&self.project.root).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut temp = None;
        if op == Operation::Probe {
            command.arg("--probe");
        } else {
            let id = self.project.id()?;
            if op == Operation::Provision && id.is_some() { bail!("container.id already exists. Deprovision first; refusing duplicate provisioning."); }
            if op != Operation::Provision && id.is_none() { bail!("No container.id. Provision a container first."); }
            let mut cfg = self.project.read_config(op.config())?;
            if let Some(line) = custom {
                if op != Operation::Exec || line.trim().is_empty() { bail!("Expected a non-empty exec command"); }
                if !cfg.get("process").is_some_and(Value::is_object) { bail!("exec.json must contain a process object"); }
                cfg["process"]["commandLine"] = Value::String(line.to_owned());
                // Preserve the user's exec.json and pass the exact command line to MXC.
                let mut file = tempfile::Builder::new().prefix(".lazymxc-exec-").suffix(".json").tempfile_in(&self.project.root)?;
                serde_json::to_writer_pretty(&mut file, &cfg)?;
                file.flush()?;
                temp = Some(file.into_temp_path());
            }
            let path = temp.as_ref().map(|p| p.to_path_buf()).unwrap_or_else(|| self.project.path(op.config()));
            command.arg(path).arg("--operation").arg(op.name());
            if let Some(id) = id { command.arg("--container-id").arg(id); }
        }
        send(tx, format!("$ {} {:?}", self.executable.display(), command.get_args().collect::<Vec<_>>()));
        let mut child = command.spawn().with_context(|| format!("Launch {} (run through mise exec or set --executor)", self.executable.display()))?;
        let stdout = child.stdout.take().context("Missing stdout pipe")?;
        let stderr = child.stderr.take().context("Missing stderr pipe")?;
        let tx_out = tx.clone();
        let tx_err = tx.clone();
        let capture = op.envelope();
        let out = thread::spawn(move || pump(stdout, "", capture, &tx_out));
        let err = thread::spawn(move || pump(stderr, "[stderr] ", false, &tx_err));
        let status = child.wait();
        let out = out.join().map_err(|_| anyhow!("Stdout reader panicked"))??;
        err.join().map_err(|_| anyhow!("Stderr reader panicked"))??;
        let status = status?;
        send(tx, format!("[exit] {status}"));
        if !op.envelope() {
            if !status.success() { bail!("{} failed: {status}", op.name()); }
            return Ok(format!("{} completed", op.name()));
        }
        let result = parse_envelope(&out)?;
        if !status.success() { bail!("{} returned a result but failed: {status}", op.name()); }
        match op {
            Operation::Provision => {
                let id = result.get("sandboxId").and_then(Value::as_str).context("MXC result lacks sandboxId")?;
                validate_id(id)?;
                self.project.save_id(id).with_context(|| format!("Provision succeeded but ID persistence failed. RECOVER THIS ID: {id}"))?;
                Ok("Provisioned; session not started".into())
            }
            Operation::Start => Ok("Start succeeded (last observed)".into()),
            Operation::Stop => Ok("Stop succeeded (last observed)".into()),
            Operation::Deprovision => {
                self.project.remove_id().context("MXC removed the container, but container.id could not be deleted; remove the stale file manually")?;
                Ok("Deprovisioned; ID removed".into())
            }
            _ => unreachable!(),
        }
    }
}
fn send(tx: &SyncSender<Message>, line: String) { let _ = tx.send(Message::Line(line)); }

// Capture only the bounded lifecycle JSON; stream all operations to the log pane.
fn pump(mut reader: impl Read, prefix: &str, capture: bool, tx: &SyncSender<Message>) -> Result<Vec<u8>> {
    const CAP: usize = 1024 * 1024;
    let mut buffer = [0u8; 4096];
    let mut captured = Vec::new();
    let mut overflow = false;
    let mut line = Vec::new();
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 { break; }
        if capture {
            if captured.len() + n <= CAP && !overflow { captured.extend_from_slice(&buffer[..n]); }
            else { overflow = true; }
        }
        for &b in &buffer[..n] {
            if b == b'\n' || b == b'\r' {
                if !line.is_empty() { emit_line(tx, prefix, &line); line.clear(); }
            } else {
                line.push(b);
                if line.len() >= 8192 { emit_line(tx, prefix, &line); line.clear(); }
            }
        }
    }
    if !line.is_empty() { emit_line(tx, prefix, &line); }
    if overflow { bail!("MXC lifecycle response exceeds 1 MiB; review output before retrying"); }
    Ok(captured)
}
fn emit_line(tx: &SyncSender<Message>, prefix: &str, bytes: &[u8]) {
    let text: String = String::from_utf8_lossy(bytes).chars().filter(|c| !c.is_control() || *c == '\t').collect();
    send(tx, format!("{prefix}{text}"));
}
fn parse_envelope(bytes: &[u8]) -> Result<Value> {
    let text = std::str::from_utf8(bytes).context("MXC returned non-UTF-8 JSON")?;
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).context("Invalid MXC lifecycle JSON envelope; review output before retrying")?;
    if let Some(e) = value.get("error") { bail!("MXC error: {e}"); }
    value.get("result").filter(|v| v.is_object()).cloned().context("MXC response missing result object")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn result_envelope() { assert_eq!(parse_envelope(br#"{"result":{"sandboxId":"iso:abc"}}"#).unwrap()["sandboxId"], "iso:abc"); }
    #[test] fn error_envelope() { assert!(parse_envelope(br#"{"error":{"code":"stale_id","message":"gone"}}"#).unwrap_err().to_string().contains("stale_id")); }
    #[test] fn missing_result() { assert!(parse_envelope(b"{}").is_err()); }
    #[cfg(unix)]
    #[test]
    fn mock_executor_lifecycle() {
        use std::{fs, os::unix::fs::PermissionsExt, sync::mpsc};
        let dir = tempfile::tempdir().unwrap();
        let project = Project::open(dir.path()).unwrap();
        project.init().unwrap();
        let executable = dir.path().join("mock-wxc");
        fs::write(&executable, r#"#!/bin/sh
case "$3" in
  provision) printf '%s\n' '{"result":{"sandboxId":"iso:mock"}}' ;;
  start|stop) [ "$4" = '--container-id' ] && [ "$5" = 'iso:mock' ] || exit 9; printf '%s\n' '{"result":{}}' ;;
  exec) cat "$1"; printf '\nmock output\n' ;;
  deprovision)
    if [ -f fail-delete ]; then printf '%s\n' '{"error":{"code":"backend_error","message":"refused"}}'; exit 1; fi
    printf '%s\n' '{"result":{}}' ;;
  *) exit 2 ;;
esac
"#).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let client = Client { executable, project: project.clone() };
        let (tx, rx) = mpsc::sync_channel(256);
        client.run(Operation::Provision, None, &tx).unwrap();
        assert_eq!(project.id().unwrap().as_deref(), Some("iso:mock"));
        assert!(client.run(Operation::Provision, None, &tx).is_err());
        client.run(Operation::Start, None, &tx).unwrap();
        let original = fs::read_to_string(project.path("exec.json")).unwrap();
        client.run(Operation::Exec, Some("echo custom"), &tx).unwrap();
        assert_eq!(fs::read_to_string(project.path("exec.json")).unwrap(), original);
        assert!(rx.try_iter().any(|m| matches!(m, Message::Line(s) if s.contains("echo custom"))));
        client.run(Operation::Stop, None, &tx).unwrap();
        fs::write(project.path("fail-delete"), "1").unwrap();
        assert!(client.run(Operation::Deprovision, None, &tx).is_err());
        assert_eq!(project.id().unwrap().as_deref(), Some("iso:mock"));
        fs::remove_file(project.path("fail-delete")).unwrap();
        client.run(Operation::Deprovision, None, &tx).unwrap();
        assert!(project.id().unwrap().is_none());
    }

}
