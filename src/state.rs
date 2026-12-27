use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

pub const DEFAULT_STATE_DIR: &str = "/run/hidraw-keepalive";
pub const STATE_FILE_NAME: &str = "state";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateWorker {
    pub node: String,
    pub profile: String,
    pub vid: u16,
    pub pid: u16,
    pub usage: String,
    pub reports: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonState {
    pub pid: u32,
    pub started_epoch_secs: u64,
    pub scan_interval_ms: u64,
    pub workers: Vec<StateWorker>,
}

impl DaemonState {
    pub fn render(&self) -> String {
        let mut output = String::new();
        let _ = writeln!(output, "pid={}", self.pid);
        let _ = writeln!(output, "started_epoch={}", self.started_epoch_secs);
        let _ = writeln!(output, "scan_interval_ms={}", self.scan_interval_ms);
        for worker in &self.workers {
            let _ = writeln!(
                output,
                "worker={} profile={} vid={:04x} pid={:04x} usage={} reports={} bytes={}",
                worker.node,
                worker.profile,
                worker.vid,
                worker.pid,
                worker.usage,
                worker.reports,
                worker.bytes
            );
        }
        output
    }
}

pub fn write_state(path: &Path, state: &DaemonState) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp_path = path.with_extension(format!("tmp-{}", std::process::id()));
    let contents = state.render();
    fs::write(&temp_path, contents)?;
    let permissions = fs::Permissions::from_mode(0o644);
    let _ = fs::set_permissions(&temp_path, permissions);
    if let Err(err) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }
    Ok(())
}

pub fn read_state(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
}

pub fn pid_from_state(text: &str) -> Option<u32> {
    text.lines()
        .find_map(|line| line.strip_prefix("pid="))
        .and_then(|value| value.trim().parse().ok())
}

pub fn is_pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_state_path(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "hidraw-keepalive-state-{label}-{}-{nanos}/state",
            std::process::id()
        ))
    }

    #[test]
    fn renders_and_writes_state_atomically() {
        let path = temp_state_path("render");
        let state = DaemonState {
            pid: 1234,
            started_epoch_secs: 5678,
            scan_interval_ms: 2000,
            workers: vec![StateWorker {
                node: "hidraw6".to_string(),
                profile: "atk-a87-pro".to_string(),
                vid: 0x373b,
                pid: 0x111f,
                usage: "0xff60".to_string(),
                reports: 12,
                bytes: 384,
            }],
        };

        let rendered = state.render();
        assert_eq!(pid_from_state(&rendered), Some(1234));
        assert!(rendered.contains("scan_interval_ms=2000"));
        assert!(rendered.contains(
            "worker=hidraw6 profile=atk-a87-pro vid=373b pid=111f usage=0xff60 reports=12 bytes=384"
        ));

        write_state(&path, &state).unwrap();
        let read_back = read_state(&path).unwrap();
        assert_eq!(read_back, rendered);
        let permissions = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(permissions, 0o644);

        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn pid_parser_handles_missing_pid() {
        assert_eq!(pid_from_state("worker=x\n"), None);
        assert_eq!(pid_from_state("pid=abc\n"), None);
    }
}
