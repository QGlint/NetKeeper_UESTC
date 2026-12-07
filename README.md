# NetKeeper UESTC

电子科技大学校园网自动认证与断线重连工具。支持 Windows、Linux 和 macOS，可选择校园网网卡，也可配置为系统开机后、用户登录前运行。

## 快速开始

1. 先将电脑接入校园网的有线或 Wi-Fi 网络。
2. 从 [GitHub Releases](https://github.com/QGlint/NetKeeper_UESTC/releases) 下载对应系统和架构的压缩包，并解压。一般 Windows 和 Intel 电脑选 `x86_64`，Apple Silicon 和 ARM 电脑选 `aarch64`。
3. Windows 可双击 `netkeeper-uestc.exe`。Linux 和 macOS 从终端运行 `./netkeeper-uestc`。首次运行会打开本机浏览器配置窗口，SSH 或无桌面的 Linux 会直接进入终端向导。保存后，程序开始监测网络。
4. 选择接入点、填写校园网账号与密码。校园网后缀通常是 `@dx-uestc`，电信为 `@dx`，移动为 `@cmcc`。账号中已带 `@` 后缀时，会直接使用完整账号。

| 接入点 | 网关 | `ac_id` |
| --- | --- | --- |
| 主楼有线 | `http://10.253.0.237` | `1` |
| 宿舍公寓 | `http://10.253.0.235` | `3` |

macOS 若拦截下载的程序，可到「系统设置 → 隐私与安全性」允许你确认来源的二进制运行。

### 纯终端配置

首次配置时执行 `./netkeeper-uestc setup --cli`，按提示选择接入点并输入账号和密码。配置完成后可用 `./netkeeper-uestc run` 前台运行。

之后执行 `./netkeeper-uestc credentials` 更新账号密码。只改密码时，在账号提示处直接按回车。密码输入和确认均不回显，守护进程会在下一轮检测时读取新配置。通过 SSH 执行命令时，可用 `ssh -t` 分配交互式终端。

## 常用命令

以下命令以解压目录中的 Linux 或 macOS 终端为例。Windows PowerShell 中将 `./netkeeper-uestc` 换成 `.\netkeeper-uestc.exe`。

| 命令 | 用途 |
| --- | --- |
| `./netkeeper-uestc setup` | 自动选择浏览器配置窗口或终端向导 |
| `./netkeeper-uestc setup --cli` | 使用终端配置向导 |
| `./netkeeper-uestc credentials` | 重新输入账号和密码，输入密码时终端不回显 |
| `./netkeeper-uestc status` | 检测互联网和校园网认证网关 |
| `./netkeeper-uestc login` | 立即认证一次。网关确认当前账号已在线时，沿用当前会话 |
| `./netkeeper-uestc interfaces` | 查看拥有 IPv4 地址的网卡 |
| `./netkeeper-uestc run` | 持续监测并自动重连 |
| `./netkeeper-uestc config-path` | 查看正在使用的配置路径 |

配置窗口只监听本机回环地址，保存后关闭。守护进程会在下一轮检测时读取更新后的配置。网卡留空时使用系统路由。选定网卡后，Linux 和 macOS 同时绑定网卡和源 IPv4，Windows 绑定所选网卡的源 IPv4。网卡通过 DHCP 更换地址后，每轮检测会重新读取地址。

## 开机自启

开机服务需要相应网卡能在桌面登录前接入校园网并取得 IPv4。服务会短间隔重试，等指定网卡取得 IPv4 后开始检测联网状态。使用 Wi-Fi 时，请在系统中设置为自动连接。Windows 按任务计划程序运行，macOS 按 LaunchDaemon 运行，Linux 按 systemd 用户服务运行。

### Linux（systemd）

在解压目录运行。以下服务使用 `~/.config/netkeeper-uestc/config.toml`。

```sh
install -Dm755 netkeeper-uestc "$HOME/.local/bin/netkeeper-uestc"
install -Dm644 deploy/netkeeper-uestc.service "$HOME/.config/systemd/user/netkeeper-uestc.service"
"$HOME/.local/bin/netkeeper-uestc" --config "$HOME/.config/netkeeper-uestc/config.toml" setup
systemctl --user daemon-reload
loginctl enable-linger
systemctl --user enable --now netkeeper-uestc.service
```

若 logind 要求管理员授权，执行 `sudo loginctl enable-linger "$USER"`。开启 linger 后，systemd 会在开机时启动用户管理器，并在退出登录后保留服务。[systemd loginctl 文档](https://www.freedesktop.org/software/systemd/man/latest/loginctl.html)

更新服务使用的账号密码时，指定与服务相同的配置文件。

```sh
"$HOME/.local/bin/netkeeper-uestc" --config "$HOME/.config/netkeeper-uestc/config.toml" credentials
```

```sh
systemctl --user status netkeeper-uestc.service
journalctl --user -u netkeeper-uestc.service -f
systemctl --user disable --now netkeeper-uestc.service
```

### Windows（任务计划程序）

在解压目录，以管理员身份打开 Windows PowerShell。脚本会交互配置账号，并把程序与开机配置装到 `%ProgramData%\NetKeeperUESTC`。该目录允许 SYSTEM 和管理员访问。

```powershell
powershell.exe -ExecutionPolicy Bypass -File .\deploy\install-windows.ps1
Get-ScheduledTask -TaskName NetKeeperUESTC
Get-ScheduledTaskInfo -TaskName NetKeeperUESTC
```

更新开机服务使用的账号密码时，在管理员 PowerShell 指定同一个配置路径。

```powershell
$dir = Join-Path $env:ProgramData "NetKeeperUESTC"
& (Join-Path $dir "netkeeper-uestc.exe") --config (Join-Path $dir "config.toml") credentials
```

用 `Disable-ScheduledTask -TaskName NetKeeperUESTC` 停止后续开机启动，用 `Stop-ScheduledTask -TaskName NetKeeperUESTC` 停止当前进程。[Microsoft 开机触发器文档](https://learn.microsoft.com/en-us/powershell/module/scheduledtasks/new-scheduledtasktrigger)

### macOS（launchd）

在解压目录以日常账号运行。脚本会复用该账号的配置，并通过 `sudo` 安装 LaunchDaemon。守护进程在开机后以该账号运行。

```sh
./deploy/install-macos.sh ./netkeeper-uestc
sudo launchctl print system/org.qglint.netkeeper-uestc
sudo tail -f /var/log/netkeeper-uestc.log
```

撤销开机启动时，执行 `sudo launchctl disable system/org.qglint.netkeeper-uestc`，再用 `sudo launchctl bootout system/org.qglint.netkeeper-uestc` 停止当前进程。[Apple launchd 文档](https://support.apple.com/guide/terminal/script-management-with-launchd-apdc6c1077b-5d5d-4d35-9c19-60f2397b2369/mac)

## 配置文件

配置存为 TOML，可通过全局参数 `--config 路径` 指定文件。默认路径随系统变化。

| 平台 | 默认路径 |
| --- | --- |
| Linux | `${XDG_CONFIG_HOME:-$HOME/.config}/netkeeper-uestc/config.toml` |
| macOS | `~/Library/Application Support/netkeeper-uestc/config.toml` |
| Windows 交互运行 | `%APPDATA%\netkeeper-uestc\config.toml` |

密码保存在本机配置里，供无交互开机认证。程序在 Unix 上以 `0600` 写入配置。请勿把自己的 `config.toml` 提交到公开仓库。

平常通过向导配置即可。需要修改检测行为时，可编辑 `[network]` 中的以下键。

| 键 | 默认值 | 用途 |
| --- | --- | --- |
| `interval_secs` | `20` | 检测间隔，单位为秒 |
| `timeout_secs` | `5` | 单次请求超时，单位为秒 |
| `failures_before_login` | `2` | 达到连续失败次数后尝试认证 |
| `probe_urls` | 小米、Google 的 HTTPS 204 探测地址 | 有任一地址返回 HTTP 204 即认为互联网可达 |

## 构建与发布

本地构建需要 Rust 1.89 或更新版本。

```sh
cargo build --release --locked
cargo test --locked
```

GitHub Actions 在 `main` 和针对 `main` 的 PR 上验证各平台构建。发布时，先更新 `Cargo.toml` 和 `Cargo.lock` 的版本，再推送与版本号相同的标签，例如 `v0.1.0`。工作流会在 GitHub 托管运行器上构建 Windows、Linux 和 macOS 的 x86_64 与 ARM64 压缩包，全部通过后将压缩包及 SHA-256 校验文件发布到 GitHub Releases。

## 致谢 / Acknowledgements

本项目基于以下开源项目的校园网认证逻辑进行 Rust 重写，并独立扩展了网络接口绑定、连接状态监测、自动重连及后台守护等功能。

- [AutoLoginUESTC](https://github.com/b71db892/AutoLoginUESTC) — 电子科技大学校园网自动认证实现。
- [BIT-srun-login-script](https://github.com/coffeehat/BIT-srun-login-script) — 深澜校园网认证协议的 Python 实现。

感谢原项目作者及贡献者。

## License

本项目采用 MIT License 开源，详见 [LICENSE](LICENSE)。

原始代码的版权及许可声明予以保留。
