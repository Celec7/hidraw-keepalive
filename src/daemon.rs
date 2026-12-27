use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::hid::{self, InterfaceInfo};
use crate::matching;
use crate::state::{self, DaemonState, StateWorker};

#[derive(Debug, Clone)]
pub struct Paths {
    pub sysfs: PathBuf,
    pub dev: PathBuf,
    pub state_file: PathBuf,
}

impl Paths {
    pub fn system() -> Self {
        Self {
            sysfs: PathBuf::from("/sys"),
            dev: PathBuf::from("/dev"),
            state_file: PathBuf::from(state::DEFAULT_STATE_DIR).join(state::STATE_FILE_NAME),
        }
    }
}

#[derive(Default)]
struct WorkerStats {
    reports: AtomicU64,
    bytes: AtomicU64,
}

struct Worker {
    id: u64,
    profile: String,
    info: InterfaceInfo,
    usage_summary: String,
    stats: Arc<WorkerStats>,
    _handle: JoinHandle<()>,
}

#[derive(Debug)]
struct WorkerEvent {
    id: u64,
    node: String,
    reason: String,
}

pub struct Manager {
    config: Config,
    paths: Paths,
    workers: HashMap<String, Worker>,
    tx: Sender<WorkerEvent>,
    rx: mpsc::Receiver<WorkerEvent>,
    next_id: u64,
    started_epoch_secs: u64,
    last_errors: HashMap<String, String>,
}

impl Manager {
    pub fn new(config: Config, paths: Paths) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            config,
            paths,
            workers: HashMap::new(),
            tx,
            rx,
            next_id: 1,
            started_epoch_secs: unix_epoch_secs(),
            last_errors: HashMap::new(),
        }
    }

    pub fn run(&mut self) -> io::Result<()> {
        eprintln!(
            "info: hidraw-keepalive {} started (config: {}, scan_interval_ms: {})",
            env!("CARGO_PKG_VERSION"),
            self.config.source,
            self.config.scan_interval_ms
        );
        let changed = self.reconcile();
        if !changed {
            self.write_state_best_effort();
        }

        loop {
            let timeout = Duration::from_millis(self.config.scan_interval_ms);
            match self.rx.recv_timeout(timeout) {
                Ok(event) => {
                    self.handle_event(event);
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.reconcile();
                }
                Err(RecvTimeoutError::Disconnected) => {
                    eprintln!("warn: worker event channel disconnected; exiting");
                    break;
                }
            }
        }
        Ok(())
    }

    fn reconcile(&mut self) -> bool {
        let items = match hid::scan_hidraw(&self.paths.sysfs, &self.paths.dev) {
            Ok(items) => {
                self.last_errors.remove("__scan__");
                items
            }
            Err(err) => {
                self.log_error_once(
                    "__scan__",
                    format!(
                        "scan {}: {err}",
                        self.paths.sysfs.join("class").join("hidraw").display()
                    ),
                );
                return false;
            }
        };

        let mut changed = false;
        for item in items {
            let info = match item.result {
                Ok(info) => info,
                Err(err) => {
                    self.log_error_once(&item.node, format!("probe {}: {err}", item.node));
                    continue;
                }
            };

            let Some(profile) = matching::find_profile(&self.config.profiles, &info) else {
                continue;
            };
            if self.workers.contains_key(&info.node) {
                continue;
            }

            match open_device(&info.dev_path) {
                Ok(file) => {
                    let worker_id = self.next_id;
                    self.next_id += 1;
                    let stats = Arc::new(WorkerStats::default());
                    let tx = self.tx.clone();
                    let thread_node = info.node.clone();
                    let thread_stats = stats.clone();
                    let spawn = thread::Builder::new()
                        .name(format!("hidraw-{}", info.node))
                        .spawn(move || {
                            run_reader(worker_id, thread_node, file, thread_stats, tx);
                        });

                    match spawn {
                        Ok(handle) => {
                            let usage_summary = info
                                .top_level
                                .iter()
                                .map(|collection| format!("0x{:04x}", collection.usage_page))
                                .collect::<Vec<_>>()
                                .join(",");
                            eprintln!(
                                "info: profile {} matched /dev/{} ({:04x}:{:04x}, usage {})",
                                profile.name, info.node, info.vid, info.pid, usage_summary
                            );
                            self.last_errors.remove(&info.node);
                            self.workers.insert(
                                info.node.clone(),
                                Worker {
                                    id: worker_id,
                                    profile: profile.name.clone(),
                                    info,
                                    usage_summary,
                                    stats,
                                    _handle: handle,
                                },
                            );
                            changed = true;
                        }
                        Err(err) => {
                            self.log_error_once(
                                &info.node,
                                format!("spawn reader for /dev/{}: {err}", info.node),
                            );
                        }
                    }
                }
                Err(err) => {
                    self.log_error_once(
                        &info.node,
                        format!("open {}: {err}", info.dev_path.display()),
                    );
                }
            }
        }

        if changed {
            self.write_state_best_effort();
        }
        changed
    }

    fn handle_event(&mut self, event: WorkerEvent) -> bool {
        let matches = self
            .workers
            .get(&event.node)
            .is_some_and(|worker| worker.id == event.id);
        if !matches {
            return false;
        }
        self.workers.remove(&event.node);
        eprintln!(
            "info: worker {} for /dev/{} exited: {}",
            event.id, event.node, event.reason
        );
        self.write_state_best_effort();
        true
    }

    fn log_error_once(&mut self, key: &str, message: String) {
        if self.last_errors.get(key).map(String::as_str) != Some(message.as_str()) {
            eprintln!("warn: {message}");
            self.last_errors.insert(key.to_string(), message);
        }
    }

    fn write_state_best_effort(&self) {
        let mut workers: Vec<&Worker> = self.workers.values().collect();
        workers.sort_by(|a, b| a.info.node.cmp(&b.info.node));
        let state = DaemonState {
            pid: std::process::id(),
            started_epoch_secs: self.started_epoch_secs,
            scan_interval_ms: self.config.scan_interval_ms,
            workers: workers
                .iter()
                .map(|worker| StateWorker {
                    node: worker.info.node.clone(),
                    profile: worker.profile.clone(),
                    vid: worker.info.vid,
                    pid: worker.info.pid,
                    usage: worker.usage_summary.clone(),
                    reports: worker.stats.reports.load(Ordering::Relaxed),
                    bytes: worker.stats.bytes.load(Ordering::Relaxed),
                })
                .collect(),
        };
        if let Err(err) = state::write_state(&self.paths.state_file, &state) {
            eprintln!(
                "warn: cannot write state file {}: {err}",
                self.paths.state_file.display()
            );
        }
    }

    #[cfg(test)]
    fn worker_id(&self, node: &str) -> Option<u64> {
        self.workers.get(node).map(|worker| worker.id)
    }
}

fn unix_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn open_device(path: &std::path::Path) -> io::Result<File> {
    OpenOptions::new().read(true).open(path)
}

fn run_reader(
    id: u64,
    node: String,
    mut file: File,
    stats: Arc<WorkerStats>,
    tx: Sender<WorkerEvent>,
) {
    let mut buffer = [0u8; 4096];
    let reason = loop {
        match file.read(&mut buffer) {
            Ok(0) => break "EOF".to_string(),
            Ok(count) => {
                stats.reports.fetch_add(1, Ordering::Relaxed);
                stats.bytes.fetch_add(count as u64, Ordering::Relaxed);
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => break err.to_string(),
        }
    };
    let _ = tx.send(WorkerEvent { id, node, reason });
}

pub fn run(config: &Config) -> io::Result<()> {
    let mut manager = Manager::new(config.clone(), Paths::system());
    manager.run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    const A87_FF60: &str = "0660ff0961a1010962150026ff009520750881020963150026ff00952075089102c0";

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "hidraw-keepalive-manager-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    fn setup_fake_device(root: &std::path::Path) -> Paths {
        let sysfs = root.join("sys");
        let dev = root.join("dev");
        let state_file = root.join("run").join("state");
        let device = sysfs
            .join("class")
            .join("hidraw")
            .join("hidraw6")
            .join("device");
        fs::create_dir_all(&device).unwrap();
        fs::write(
            device.join("uevent"),
            "HID_ID=0003:0000373B:0000111F\nHID_NAME=ATK A87Pro\nHID_PHYS=usb-test/input3\n",
        )
        .unwrap();
        fs::write(device.join("report_descriptor"), hex(A87_FF60)).unwrap();
        fs::create_dir_all(&dev).unwrap();
        // A regular file reads and then EOFs, exercising the worker lifecycle.
        fs::write(dev.join("hidraw6"), b"abc").unwrap();
        Paths {
            sysfs,
            dev,
            state_file,
        }
    }

    #[test]
    fn reconcile_opens_matching_interface_and_handles_worker_exit() {
        let root = unique_temp_dir("exit");
        let paths = setup_fake_device(&root);
        let mut manager = Manager::new(Config::builtin(), paths.clone());

        manager.reconcile();
        let worker_id = manager
            .worker_id("hidraw6")
            .expect("worker should be started");
        let state_text = fs::read_to_string(&paths.state_file).unwrap();
        assert!(state_text.contains("worker=hidraw6 profile=atk-a87-pro"));
        assert!(state_text.contains("usage=0xff60"));

        let stale_id = worker_id + 999;
        assert!(!manager.handle_event(WorkerEvent {
            id: stale_id,
            node: "hidraw6".to_string(),
            reason: "stale".to_string(),
        }));
        assert!(manager.worker_id("hidraw6").is_some());

        let event = manager
            .rx
            .recv_timeout(Duration::from_millis(1000))
            .expect("worker should exit after reading the regular file");
        assert_eq!(event.id, worker_id);
        assert!(manager.handle_event(event));
        assert!(manager.worker_id("hidraw6").is_none());

        let state_text = fs::read_to_string(&paths.state_file).unwrap();
        assert!(!state_text.contains("worker=hidraw6"));

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn reconcile_skips_non_matching_pid_and_missing_device_file() {
        let root = unique_temp_dir("skip");
        let paths = setup_fake_device(&root);
        let device = paths
            .sysfs
            .join("class")
            .join("hidraw")
            .join("hidraw6")
            .join("device");
        fs::write(
            device.join("uevent"),
            "HID_ID=0003:0000373B:000010C9\nHID_NAME=A9\n",
        )
        .unwrap();

        let mut manager = Manager::new(Config::builtin(), paths);
        manager.reconcile();
        assert!(manager.worker_id("hidraw6").is_none());

        fs::remove_dir_all(&root).unwrap();
    }
}
