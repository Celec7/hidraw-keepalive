# hidraw-keepalive

English | [简体中文](README_zh-CN.md)

Keeps selected USB HID vendor interfaces open on Linux so wireless dongles that
stall when the keyboard sleeps keep working.

The first built-in profile targets the **ATK A87 Pro 2.4G receiver**
(`373b:111f`), whose Linux problem is:

- after the keyboard goes to idle/sleep, pressing keys does nothing;
- turning the keyboard off/on does not recover it;
- unplugging/replugging the USB receiver recovers it;
- Windows works with the same dongle.

The cause is that Linux `usbhid` only submits interrupt IN URBs for a HID
interface while someone has it open. The A87 receiver exposes two vendor HID
interfaces (`0xFF60`, `0xFF59`) that no input driver opens, so the receiver
stalls after sleep. Holding those interfaces open read-only keeps the receiver's
vendor endpoint polled, the same way Windows does.

## Requirements

- Linux with systemd (Arch, Fedora, Ubuntu, Debian, etc.)
- Root access for installation; the daemon runs as a system service
- Tested on: ATK A87 Pro 2.4G dongle `373b:111f` (`0xFF60`/`0xFF59`)

## Build and install

```sh
cargo build --release
sudo ./install.sh
```

`install.sh` copies the binary to `/usr/local/bin/hidraw-keepalive`, installs
`/etc/systemd/system/hidraw-keepalive.service`, enables and starts it, and runs
`check`.

To install a binary from another path:

```sh
sudo ./install.sh ./target/release/hidraw-keepalive
```

A static release binary can be built with
`cargo build --release --target x86_64-unknown-linux-musl` (requires the musl
Rust target).

## Usage

```sh
hidraw-keepalive run [--config PATH]   # run the daemon in the foreground (systemd uses this)
hidraw-keepalive check [--config PATH] # scan hidraw devices and show profile matches (no root needed)
hidraw-keepalive status                # show daemon state from /run/hidraw-keepalive/state
hidraw-keepalive completions SHELL     # generate shell completions (bash, zsh, fish, elvish, powershell)
hidraw-keepalive --version
hidraw-keepalive --help
```

Running `hidraw-keepalive` with no arguments prints help; `run` is explicit and
is what the systemd unit executes. The daemon scans `/sys/class/hidraw` every
`scan_interval_ms` (default `2000` ms), opens matching `/dev/hidrawN` nodes
read-only, and keeps one blocking reader thread per matched interface. Removal
is detected immediately through a read error; new devices are picked up on the
next scan. No udev rule or helper script is required.

Shell completion examples:

```sh
mkdir -p ~/.local/share/bash-completion/completions
hidraw-keepalive completions bash > ~/.local/share/bash-completion/completions/hidraw-keepalive

mkdir -p ~/.zfunc
hidraw-keepalive completions zsh > ~/.zfunc/_hidraw-keepalive

mkdir -p ~/.config/fish/completions
hidraw-keepalive completions fish > ~/.config/fish/completions/hidraw-keepalive.fish
```

See `hidraw-keepalive completions --help` for supported shells.

## Finding your dongle's VID/PID and usage pages

`hidraw-keepalive check` prints the USB VID/PID, HID name, and top-level usage
pages for every `/dev/hidraw*` on the machine, and shows which profile matched.
Use it first when adding a profile.

To inspect sysfs without this tool:

```sh
for h in /sys/class/hidraw/hidraw*; do
  n=${h##*/}
  id=$(awk -F= '$1 == "HID_ID" {print $2}' "$h/device/uevent")
  name=$(awk -F= '$1 == "HID_NAME" {print $2}' "$h/device/uevent")
  desc=$(od -An -tx1 -N4 "$h/device/report_descriptor" | tr -d ' \n')
  printf '/dev/%s  HID_ID=%s  name=%s  desc_prefix=%s\n' "$n" "$id" "$name" "$desc"
done
```

- `HID_ID=0003:0000373B:0000111F` means bus `0003` (USB), VID `0x373b`, PID
  `0x111f`. `lsusb` also shows these IDs as `ID 373b:111f`.
- A report descriptor prefix `06 60 ff` is Usage Page `0xFF60`; `06 59 ff` is
  `0xFF59` (`06` = Usage Page item, followed by little-endian page bytes). Use
  these values in `usage_pages`, or use `select = "vendor"` to match all
  top-level vendor usage pages of the PID.

## Configuration

The default config path is `/etc/hidraw-keepalive.toml`. It is optional: if it
does not exist, only the built-in `atk-a87-pro` profile is used. An explicit
file can be passed with `run --config PATH` or `check --config PATH`.

```toml
version = 1
scan_interval_ms = 2000   # 250..=60000, default 2000

# Exact vendor usage pages (recommended for known firmware)
[[profile]]
name = "atk-a87-pro"
vid = "0x373b"
pid = "0x111f"
select = "usage_pages"
usage_pages = ["0xFF60", "0xFF59"]

# Or keep every top-level vendor usage page (0xFF00-0xFFFF) of this PID open,
# covering firmware variants whose report descriptors changed:
# [[profile]]
# name = "atk-a87-pro-any-firmware"
# vid = "0x373b"
# pid = "0x111f"
# select = "vendor"
```

Profiles are evaluated in configuration order, then the built-in profile is
used as a fallback. `vid`/`pid` accept hex strings (`"0x373b"`, `"373b"`) or
TOML integers. Only top-level collections with matching usage pages are opened;
standard keyboard/mouse/consumer interfaces are never selected unless their PID
is explicitly configured for them.

A sample file is at `packaging/hidraw-keepalive.toml.example`.

## Verify

```sh
hidraw-keepalive check
hidraw-keepalive status
systemctl status hidraw-keepalive --no-pager
```

On an A87 Pro, `check` should show `/dev/hidraw6` and `/dev/hidraw7` (the
numbers can vary) matching `atk-a87-pro`, and `status` should list two open
workers. Then let the keyboard idle past 3 minutes (and optionally past 10
minutes) and press a key; it should wake normally. Also test unplug/replug and a
reboot.

## Troubleshooting

- `journalctl -u hidraw-keepalive -n 50 --no-pager`
- `hidraw-keepalive check --config /path/to/file.toml`
- A malformed config exits with status 2 and prints a field-specific error.
- The daemon must run as root (or otherwise have read access to `/dev/hidrawN`)
  to open receivers; `check` only reads sysfs and works as a normal user.
- If your A87 firmware uses a different PID, add a profile with
  `select = "vendor"` and confirm with `check`.

## Uninstall

```sh
sudo systemctl disable --now hidraw-keepalive.service
sudo rm -f /etc/systemd/system/hidraw-keepalive.service /usr/local/bin/hidraw-keepalive
sudo systemctl daemon-reload
sudo rm -rf /run/hidraw-keepalive
# Optional: remove your config if you created one
# sudo rm -f /etc/hidraw-keepalive.toml
```

## Limitations

- This works around a specific vendor-interface polling issue; it is not a
  firmware update and does not write to the receiver.
- It supports Linux with systemd only for installation. The binary itself can be
  run in the foreground under another service manager.
- `select = "vendor"` matches all top-level vendor usage pages of the configured
  PID; use explicit `usage_pages` to restrict to the two A87 interfaces.
- Vendor interfaces nested under a standard non-vendor top-level collection are
  not matched by `select = "vendor"`.

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

