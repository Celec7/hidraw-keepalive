use std::io;
use std::path::{Path, PathBuf};

use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

use hidraw_keepalive::config::{Config, ConfigError};
use hidraw_keepalive::daemon;
use hidraw_keepalive::hid;
use hidraw_keepalive::matching;
use hidraw_keepalive::state;

const AFTER_HELP: &str = "\
Discovery:
  Run 'hidraw-keepalive check' to print each hidraw device's VID/PID, HID
  name, top-level usage pages, and matching profile.
  Raw sysfs: /sys/class/hidraw/hidrawN/device/uevent
             /sys/class/hidraw/hidrawN/device/report_descriptor";

#[derive(Debug, Parser)]
#[command(
    name = "hidraw-keepalive",
    version,
    about = "Keep selected USB HID vendor interfaces open",
    arg_required_else_help = true,
    after_help = AFTER_HELP
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the keepalive daemon in the foreground
    Run(RunArgs),
    /// Scan hidraw devices and print profile matches
    Check(CheckArgs),
    /// Show the daemon's /run state
    Status,
    /// Generate shell completion scripts to stdout
    Completions(CompletionsArgs),
}

#[derive(Debug, Args)]
struct RunArgs {
    /// Config file (default: /etc/hidraw-keepalive.toml if present, otherwise built-in profiles)
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct CheckArgs {
    /// Config file (default: /etc/hidraw-keepalive.toml if present, otherwise built-in profiles)
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
}

#[derive(Debug, Args)]
struct CompletionsArgs {
    /// Shell to generate completions for
    #[arg(value_enum)]
    shell: Shell,
}

fn load_config(config: &Option<PathBuf>) -> Result<Config, ConfigError> {
    match config {
        Some(path) => Config::load_explicit(path),
        None => Config::load_default(),
    }
}

fn run_check(config: &Config) -> i32 {
    let sysfs = Path::new("/sys");
    let dev = Path::new("/dev");
    let items = match hid::scan_hidraw(sysfs, dev) {
        Ok(items) => items,
        Err(err) => {
            eprintln!("error: scan hidraw: {err}");
            return 1;
        }
    };

    println!(
        "config: {} (scan_interval_ms={})",
        config.source, config.scan_interval_ms
    );
    println!("profiles:");
    for profile in &config.profiles {
        println!(
            "  {} vid={:04x} pid={:04x} {}",
            profile.name, profile.vid, profile.pid, profile.selection
        );
    }

    println!("devices:");
    if items.is_empty() {
        println!("  (none)");
    }
    for item in items {
        match item.result {
            Ok(info) => {
                let pages = info
                    .top_level
                    .iter()
                    .map(|collection| format!("0x{:04x}", collection.usage_page))
                    .collect::<Vec<_>>()
                    .join(",");
                let matched = matching::find_profile(&config.profiles, &info);
                match matched {
                    Some(profile) => println!(
                        "  /dev/{}  {:04x}:{:04x}  {}  usage=[{}]  MATCH {}",
                        info.node, info.vid, info.pid, info.hid_name, pages, profile.name
                    ),
                    None => println!(
                        "  /dev/{}  {:04x}:{:04x}  {}  usage=[{}]  skip",
                        info.node, info.vid, info.pid, info.hid_name, pages
                    ),
                }
            }
            Err(err) => println!("  /dev/{}  probe error: {err}", item.node),
        }
    }
    0
}

fn run_status() -> i32 {
    let state_path = Path::new(state::DEFAULT_STATE_DIR).join(state::STATE_FILE_NAME);
    let text = match state::read_state(&state_path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!(
                "hidraw-keepalive: daemon is not running (no state file at {})",
                state_path.display()
            );
            return 1;
        }
        Err(err) => {
            eprintln!(
                "hidraw-keepalive: cannot read state file {}: {err}",
                state_path.display()
            );
            return 1;
        }
    };

    match state::pid_from_state(&text) {
        Some(pid) if state::is_pid_alive(pid) => {
            print!("{text}");
            0
        }
        Some(pid) => {
            eprintln!(
                "hidraw-keepalive: stale state file at {} (pid {pid} is not running)",
                state_path.display()
            );
            1
        }
        None => {
            eprintln!(
                "hidraw-keepalive: malformed state file at {}",
                state_path.display()
            );
            1
        }
    }
}

fn print_completions(shell: Shell) {
    let mut command = Cli::command();
    let mut stdout = io::stdout();
    clap_complete::generate(shell, &mut command, "hidraw-keepalive", &mut stdout);
}

fn run_cli(cli: Cli) -> i32 {
    match cli.command {
        Command::Run(args) => match load_config(&args.config) {
            Ok(config) => match daemon::run(&config) {
                Ok(()) => 0,
                Err(err) => {
                    eprintln!("error: {err}");
                    1
                }
            },
            Err(err) => {
                eprintln!("error: {err}");
                2
            }
        },
        Command::Check(args) => match load_config(&args.config) {
            Ok(config) => run_check(&config),
            Err(err) => {
                eprintln!("error: {err}");
                2
            }
        },
        Command::Status => run_status(),
        Command::Completions(args) => {
            print_completions(args.shell);
            0
        }
    }
}

fn main() {
    let cli = Cli::parse();
    std::process::exit(run_cli(cli));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_run_and_check_with_config() {
        let cli =
            Cli::try_parse_from(["hidraw-keepalive", "run", "--config", "/tmp/x.toml"]).unwrap();
        match cli.command {
            Command::Run(args) => assert_eq!(args.config, Some(PathBuf::from("/tmp/x.toml"))),
            other => panic!("unexpected command: {other:?}"),
        }

        let cli =
            Cli::try_parse_from(["hidraw-keepalive", "check", "--config=/tmp/y.toml"]).unwrap();
        match cli.command {
            Command::Check(args) => assert_eq!(args.config, Some(PathBuf::from("/tmp/y.toml"))),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parses_status_and_completions() {
        let cli = Cli::try_parse_from(["hidraw-keepalive", "status"]).unwrap();
        assert!(matches!(cli.command, Command::Status));

        let cli = Cli::try_parse_from(["hidraw-keepalive", "completions", "bash"]).unwrap();
        match cli.command {
            Command::Completions(args) => assert!(matches!(args.shell, Shell::Bash)),
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn rejects_missing_or_invalid_subcommands() {
        assert!(Cli::try_parse_from(["hidraw-keepalive"]).is_err());
        assert!(Cli::try_parse_from(["hidraw-keepalive", "bogus"]).is_err());
        assert!(Cli::try_parse_from(["hidraw-keepalive", "completions", "bogus"]).is_err());
    }

    #[test]
    fn status_rejects_config_option() {
        assert!(
            Cli::try_parse_from(["hidraw-keepalive", "status", "--config", "/tmp/x.toml"]).is_err()
        );
    }
}
