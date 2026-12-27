# hidraw-keepalive

[English](README.md) | 简体中文

在 Linux 上保持指定的 USB HID vendor 接口处于打开状态，让键盘休眠后卡死的无线接收器继续工作。

首个内置 profile 针对 **ATK A87 Pro 2.4G 接收器**（`373b:111f`），它在 Linux 下的问题表现为：

- 键盘静置/休眠后，按任意键没有反应；
- 开关键盘电源无法恢复；
- 拔插一次 USB 接收器才能恢复；
- 同一个接收器在 Windows 下正常。

原因在于 Linux 的 `usbhid` 只会在某个 HID 接口被程序打开时，才向该接口提交 interrupt IN URB。A87 接收器暴露出两个 vendor HID 接口（`0xFF60`、`0xFF59`），没有 input 驱动会打开它们，因此接收器在休眠后卡住。以只读方式保持这些接口打开，就能让接收器的 vendor 端点持续被轮询，效果与 Windows 一致。

## 环境要求

- 使用 systemd 的 Linux（Arch、Fedora、Ubuntu、Debian 等）
- 安装需要 root 权限；daemon 以系统服务运行
- 已验证设备：ATK A87 Pro 2.4G 接收器 `373b:111f`（`0xFF60`/`0xFF59`）

## 编译与安装

```sh
cargo build --release
sudo ./install.sh
```

`install.sh` 会：

- 把二进制安装到 `/usr/local/bin/hidraw-keepalive`；
- 安装 `/etc/systemd/system/hidraw-keepalive.service`；
- enable 并启动服务；
- 执行 `check`。

如果要安装其他位置的二进制：

```sh
sudo ./install.sh ./target/release/hidraw-keepalive
```

静态 release 二进制可通过
`cargo build --release --target x86_64-unknown-linux-musl` 编译（需要安装 musl Rust target）。

## 使用方式

```sh
hidraw-keepalive run [--config PATH]   # 前台运行 daemon（systemd 使用此命令）
hidraw-keepalive check [--config PATH] # 扫描 hidraw 设备并输出匹配结果（不需要 root）
hidraw-keepalive status                # 读取 /run/hidraw-keepalive/state 显示 daemon 状态
hidraw-keepalive completions SHELL     # 生成 shell 补全（bash、zsh、fish、elvish、powershell）
hidraw-keepalive --version
hidraw-keepalive --help
```

不传子命令运行 `hidraw-keepalive` 会显示帮助；`run` 是显式命令，systemd unit 执行的正是它。daemon 每隔 `scan_interval_ms`（默认 `2000` 毫秒）扫描 `/sys/class/hidraw`，以只读方式打开匹配的 `/dev/hidrawN`，并为每个匹配接口保持一个阻塞读取线程。设备拔掉时通过 `read` 报错立即感知；新设备在下一次扫描时被发现。不需要 udev 规则或 helper 脚本。

shell 补全示例：

```sh
mkdir -p ~/.local/share/bash-completion/completions
hidraw-keepalive completions bash > ~/.local/share/bash-completion/completions/hidraw-keepalive

mkdir -p ~/.zfunc
hidraw-keepalive completions zsh > ~/.zfunc/_hidraw-keepalive

mkdir -p ~/.config/fish/completions
hidraw-keepalive completions fish > ~/.config/fish/completions/hidraw-keepalive.fish
```

支持的 shell 见 `hidraw-keepalive completions --help`。

## 查询设备的 VID/PID 和 usage page

运行 `hidraw-keepalive check` 会列出机器上每个 `/dev/hidraw*` 的 USB VID/PID、HID 名称、顶层 usage page，以及匹配到的 profile。新增 profile 前先看它的输出即可。

不借助本工具时，也可以直接查看 sysfs：

```sh
for h in /sys/class/hidraw/hidraw*; do
  n=${h##*/}
  id=$(awk -F= '$1 == "HID_ID" {print $2}' "$h/device/uevent")
  name=$(awk -F= '$1 == "HID_NAME" {print $2}' "$h/device/uevent")
  desc=$(od -An -tx1 -N4 "$h/device/report_descriptor" | tr -d ' \n')
  printf '/dev/%s  HID_ID=%s  name=%s  desc_prefix=%s\n' "$n" "$id" "$name" "$desc"
done
```

- `HID_ID=0003:0000373B:0000111F` 表示总线 `0003`（USB）、VID `0x373b`、PID `0x111f`；`lsusb` 中也会以 `ID 373b:111f` 显示。
- report descriptor 前缀 `06 60 ff` 表示 Usage Page `0xFF60`，`06 59 ff` 表示 `0xFF59`（`06` 是 Usage Page 项，后面两个字节是小端序的 page）。把这些值填进 `usage_pages`，或者用 `select = "vendor"` 匹配该 PID 下所有顶层 vendor usage page。

## 配置

默认配置路径为 `/etc/hidraw-keepalive.toml`。配置文件是可选的：不存在时只使用内置的 `atk-a87-pro` profile。也可以用 `run --config PATH` 或 `check --config PATH` 指定其他路径。

```toml
version = 1
scan_interval_ms = 2000   # 250..=60000，默认 2000

# 精确匹配 vendor usage page（已知固件推荐）
[[profile]]
name = "atk-a87-pro"
vid = "0x373b"
pid = "0x111f"
select = "usage_pages"
usage_pages = ["0xFF60", "0xFF59"]

# 或者保持该 PID 下所有顶层 vendor usage page（0xFF00-0xFFFF）接口常开，
# 可覆盖 report descriptor 发生变化的固件版本：
# [[profile]]
# name = "atk-a87-pro-any-firmware"
# vid = "0x373b"
# pid = "0x111f"
# select = "vendor"
```

profile 按配置中的顺序匹配，之后使用内置 profile 兜底。`vid`/`pid` 支持十六进制字符串（`"0x373b"`、`"373b"`）或 TOML 整数。默认只打开顶层 collection 的 usage page 与规则匹配的接口，不会选中标准键盘/鼠标/消费键接口——除非你显式用对应的 PID 配置了它们。

示例配置见 `packaging/hidraw-keepalive.toml.example`。

## 验证

```sh
hidraw-keepalive check
hidraw-keepalive status
systemctl status hidraw-keepalive --no-pager
```

在 A87 Pro 上，`check` 应当显示 `/dev/hidraw6` 和 `/dev/hidraw7`（编号可能变化）匹配 `atk-a87-pro`，`status` 应列出两个已打开的 worker。随后让键盘静置超过 3 分钟（可再测超过 10 分钟），按任意键应能正常唤醒。也建议测试拔插接收器和重启系统。

## 排查

- `journalctl -u hidraw-keepalive -n 50 --no-pager`
- `hidraw-keepalive check --config /path/to/file.toml`
- 配置格式错误时进程以退出码 2 退出，并打印具体字段错误
- daemon 需要以 root 运行（或拥有读取 `/dev/hidrawN` 的权限）才能打开接收器；`check` 只读 sysfs，普通用户即可运行
- 如果 A87 固件使用了不同的 PID，可添加 `select = "vendor"` 的 profile，并用 `check` 确认

## 卸载

```sh
sudo systemctl disable --now hidraw-keepalive.service
sudo rm -f /etc/systemd/system/hidraw-keepalive.service /usr/local/bin/hidraw-keepalive
sudo systemctl daemon-reload
sudo rm -rf /run/hidraw-keepalive
# 可选：删除你创建的配置文件
# sudo rm -f /etc/hidraw-keepalive.toml
```

## 限制

- 该工具针对的是一类特定的 vendor 接口轮询问题；它不是固件更新，不会向接收器写入数据。
- 安装流程只支持使用 systemd 的 Linux；二进制本身可以在前台运行，也能交给其他服务管理器。
- `select = "vendor"` 会匹配配置 PID 下所有顶层 vendor usage page；如果只想保持 A87 的两个接口，请使用显式的 `usage_pages`。
- 对于嵌套在非 vendor 顶层 collection 之下的 vendor 接口，`select = "vendor"` 不会匹配。

## 许可证

本项目采用以下任选其一的双许可：

- Apache License, Version 2.0（[LICENSE-APACHE](LICENSE-APACHE)）
- MIT 许可证（[LICENSE-MIT](LICENSE-MIT)）

