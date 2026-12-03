use anyhow::{bail, Context, Result};
use fs2::FileExt;
use serde_json::Value;
use std::{fs::{self, File, OpenOptions}, io::Write, path::{Path, PathBuf}};

pub const CONFIGS: [&str; 3] = ["provision.json", "lifecycle.json", "exec.json"];
const TEMPLATES: [&str; 3] = [
    include_str!("../examples/isolation-session/provision.json"),
    include_str!("../examples/isolation-session/lifecycle.json"),
    include_str!("../examples/isolation-session/exec.json"),
];

#[derive(Clone, Debug)]
pub struct Project { pub root: PathBuf }
impl Project {
    pub fn open(path: &Path) -> Result<Self> {
        let root = path.canonicalize().with_context(|| format!("Open {}", path.display()))?;
        if !root.is_dir() { bail!("Not a directory: {}", root.display()); }
        // Avoid extended-length path syntax when passing ordinary local paths to MXC.
        #[cfg(windows)]
        let root = {
            let s = root.to_string_lossy();
            if let Some(unc) = s.strip_prefix(r"\\?\UNC\") { PathBuf::from(format!(r"\\{unc}")) }
            else if let Some(local) = s.strip_prefix(r"\\?\") { PathBuf::from(local) }
            else { root.clone() }
        };
        Ok(Self { root })
    }
    pub fn path(&self, name: &str) -> PathBuf { self.root.join(name) }
    pub fn name(&self) -> String {
        self.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.root.display().to_string())
    }
    pub fn lock(&self) -> Result<File> {
        let f = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(self.path(".lazymxc.lock"))?;
        // Retry briefly: flock can still report a just-closed lock on loaded CI filesystems.
        let mut last = None;
        for attempt in 0..40 {
            match FileExt::try_lock_exclusive(&f) {
                Ok(()) => return Ok(f),
                Err(e) => {
                    last = Some(e);
                    if attempt < 39 { std::thread::sleep(std::time::Duration::from_millis(5)); }
                }
            }
        }
        Err(last.unwrap()).context("Another lazymxc operation holds the project lock")
    }
    pub fn id(&self) -> Result<Option<String>> {
        match fs::read_to_string(self.path("container.id")) {
            Ok(s) => {
                let id = s.trim_start_matches('\u{feff}').trim();
                validate_id(id)?;
                Ok(Some(id.to_owned()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).context("Read container.id"),
        }
    }
    pub fn save_id(&self, id: &str) -> Result<()> {
        validate_id(id)?;
        // Never replace an existing ID. Persist the new ID before reporting success.
        let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
        writeln!(file, "{id}")?;
        file.as_file().sync_all()?;
        file.persist_noclobber(self.path("container.id")).map_err(|e| e.error)?;
        Ok(())
    }
    pub fn remove_id(&self) -> Result<()> { Ok(fs::remove_file(self.path("container.id"))?) }
    pub fn init(&self) -> Result<Vec<String>> {
        let _lock = self.lock()?;
        let mut notes = Vec::new();
        for (name, contents) in CONFIGS.iter().zip(TEMPLATES) {
            match OpenOptions::new().write(true).create_new(true).open(self.path(name)) {
                Ok(mut file) => { file.write_all(contents.as_bytes())?; notes.push(format!("Created {name}")); }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => notes.push(format!("Kept existing {name}")),
                Err(e) => return Err(e).with_context(|| format!("Create {name}")),
            }
        }
        Ok(notes)
    }
    pub fn read_config(&self, name: &str) -> Result<Value> {
        let text = fs::read_to_string(self.path(name)).with_context(|| format!("Read {name}"))?;
        let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).with_context(|| format!("Invalid JSON in {name}"))?;
        if !value.is_object() || value.get("version").and_then(Value::as_str).is_none() {
            bail!("{name} must be a JSON object with a version string");
        }
        if value.get("phase").is_some() || value.get("sandboxId").is_some() {
            bail!("{name}: remove phase and sandboxId; lazymxc passes them through the CLI");
        }
        Ok(value)
    }
}

pub fn validate_id(id: &str) -> Result<()> {
    let payload = id.strip_prefix("iso:").or_else(|| id.strip_prefix("wslc:"));
    if payload.is_none_or(|p| p.is_empty()) || id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("Invalid container.id: expected an opaque iso: or wslc: identifier");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn init_does_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let p = Project::open(dir.path()).unwrap();
        p.init().unwrap();
        fs::write(p.path("exec.json"), "custom").unwrap();
        p.init().unwrap();
        assert_eq!(fs::read_to_string(p.path("exec.json")).unwrap(), "custom");
    }
    #[test]
    fn id_roundtrip_and_no_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let p = Project::open(dir.path()).unwrap();
        assert!(p.id().unwrap().is_none());
        p.save_id("iso:abc").unwrap();
        assert!(p.save_id("iso:def").is_err());
        assert_eq!(p.id().unwrap().as_deref(), Some("iso:abc"));
        p.remove_id().unwrap();
        assert!(p.id().unwrap().is_none());
    }
    #[test]
    fn rejects_invalid_id_and_routing_fields() {
        assert!(validate_id("iso:").is_err());
        assert!(validate_id("iso:abc\nxyz").is_err());
        let dir = tempfile::tempdir().unwrap();
        let p = Project::open(dir.path()).unwrap();
        fs::write(p.path("exec.json"), r#"{"version":"1.0.0","phase":"exec"}"#).unwrap();
        assert!(p.read_config("exec.json").is_err());
    }
}
