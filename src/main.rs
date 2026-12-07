mod config;
mod network;
mod protocol;
mod setup;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};

use crate::{config::Config, network::NetworkClient};

const INTERFACE_RECHECK_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Parser)]
#[command(version, about = "电子科技大学校园网自动认证与断线重连")]
struct Cli {
    /// 指定配置文件路径
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 配置校园网账号和接入点
    Setup {
        /// 使用终端向导
        #[arg(long)]
        cli: bool,
    },
    /// 重新输入账号和密码
    Credentials,
    /// 在前台持续监测并自动重连
    Run,
    /// 立即向校园网网关认证一次
    Login,
    /// 检测互联网和认证网关是否可达
    Status,
    /// 列出当前拥有 IPv4 地址的网卡
    Interfaces,
    /// 显示当前配置文件路径
    ConfigPath,
}

fn main() -> ExitCode {
    match execute(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

fn execute(cli: Cli) -> Result<()> {
    if matches!(cli.command, Some(Command::Interfaces)) {
        return setup::show_interfaces();
    }
    let path = cli.config.map_or_else(config::default_path, Ok)?;
    match cli.command {
        Some(Command::Setup { cli: true }) => setup::console(&path),
        Some(Command::Setup { cli: false }) => setup::interactive(&path),
        Some(Command::Credentials) => setup::credentials(&path),
        Some(Command::Run) => run(&path),
        Some(Command::Login) => {
            let config = valid_config(&path)?;
            let client = NetworkClient::new(&config.network)?;
            println!("{}", client.login(&config)?.message());
            Ok(())
        }
        Some(Command::Status) => {
            let config = valid_config(&path)?;
            let client = NetworkClient::new(&config.network)?;
            let online = client.online(&config.network);
            println!("互联网{}", if online { "可达" } else { "检测失败" });
            match client.portal_ip(&config.network) {
                Ok(_) => println!("校园网认证网关可达，已识别客户端 IPv4"),
                Err(error) => eprintln!("校园网认证网关检测失败：{error:#}"),
            }
            ensure!(online, "当前无法确认互联网连通");
            Ok(())
        }
        Some(Command::ConfigPath) => {
            println!("{}", path.display());
            Ok(())
        }
        Some(Command::Interfaces) => unreachable!("handled before resolving config"),
        None => {
            if !path.try_exists()? {
                setup::interactive(&path)?;
            }
            run(&path)
        }
    }
}

fn valid_config(path: &Path) -> Result<Config> {
    let config = Config::load(path)?;
    config.validate()?;
    Ok(config)
}

fn run(path: &Path) -> Result<()> {
    let mut config = valid_config(path)?;
    let _lock = config::run_lock(path)?;
    println!("校园网监测已启动");

    let mut failures = 0_u8;
    let mut online = None;
    let mut next_login = Instant::now();
    let mut retry = 30;
    let mut last_error = None;

    loop {
        let current = match valid_config(path) {
            Ok(config) => config,
            Err(error) => {
                report_error(&mut last_error, format!("配置读取失败：{error:#}"));
                thread::sleep(Duration::from_secs(config.network.interval_secs));
                continue;
            }
        };
        if current != config {
            config = current;
            failures = 0;
            online = None;
            next_login = Instant::now();
            retry = 30;
            println!("已重新加载配置");
        }
        let network = &config.network;
        let interval = Duration::from_secs(network.interval_secs);
        let client = match NetworkClient::new(network) {
            Ok(client) => client,
            Err(error) => {
                report_error(&mut last_error, format!("{error:#}"));
                online = None;
                failures = 0;
                next_login = Instant::now();
                retry = 30;
                thread::sleep(interval.min(INTERFACE_RECHECK_INTERVAL));
                continue;
            }
        };
        last_error = None;

        if client.online(network) {
            if online != Some(true) {
                println!("互联网可达");
            }
            online = Some(true);
            failures = 0;
            retry = 30;
            next_login = Instant::now();
        } else {
            failures = failures.saturating_add(1);
            if failures >= network.failures_before_login && Instant::now() >= next_login {
                if online != Some(false) {
                    println!("连续检测失败，开始检查校园网认证");
                }
                online = Some(false);
                match client.login(&config) {
                    Ok(outcome) => println!("{}", outcome.message()),
                    Err(error) => eprintln!("{error:#}"),
                }
                next_login = Instant::now() + Duration::from_secs(retry);
                retry = (retry * 2).min(300);
            }
        }

        thread::sleep(interval);
    }
}

fn report_error(previous: &mut Option<String>, message: String) {
    if previous.as_ref() != Some(&message) {
        eprintln!("{message}");
        *previous = Some(message);
    }
}
