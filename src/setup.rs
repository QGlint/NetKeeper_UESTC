use std::{
    env,
    io::{self, IsTerminal, Read, Write},
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use tiny_http::{Header, Method, Request, Response, Server};
use uuid::Uuid;

use crate::{
    config::{Config, DORM_PORTAL, MAIN_PORTAL},
    network,
};

pub fn interactive(path: &Path) -> Result<()> {
    let remote = ["SSH_CONNECTION", "SSH_TTY"]
        .iter()
        .any(|name| env::var_os(name).is_some_and(|value| !value.is_empty()));
    let linux_without_desktop = cfg!(target_os = "linux")
        && ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .all(|name| env::var_os(name).is_none_or(|value| value.is_empty()));

    if remote || linux_without_desktop {
        console(path)
    } else {
        browser(path)
    }
}

pub fn console(path: &Path) -> Result<()> {
    require_terminal()?;
    let mut config = Config::load_optional(path)?.unwrap_or_else(Config::initial);
    println!("NetKeeper UESTC 终端配置");
    println!("1. 主楼（{MAIN_PORTAL}, ac_id=1）");
    println!("2. 宿舍（{DORM_PORTAL}, ac_id=3）");
    println!("3. 手动填写网关和 ac_id");
    loop {
        match ask("网关预设（直接回车保留当前值）")?.as_str() {
            "" => break,
            "1" => {
                config.network.portal = MAIN_PORTAL.into();
                config.network.ac_id = 1;
                break;
            }
            "2" => {
                config.network.portal = DORM_PORTAL.into();
                config.network.ac_id = 3;
                break;
            }
            "3" => {
                let portal = ask(&format!("网关地址 [{}]", config.network.portal))?;
                if !portal.is_empty() {
                    config.network.portal = portal;
                }
                let ac_id = ask(&format!("ac_id [{}]", config.network.ac_id))?;
                if !ac_id.is_empty() {
                    config.network.ac_id = ac_id.parse().context("ac_id 应为正整数")?;
                }
                break;
            }
            _ => println!("请输入 1、2 或 3。"),
        }
    }

    show_interfaces()?;
    let interface = ask("网卡（回车保留，输入 - 使用系统路由）")?;
    match interface.as_str() {
        "" => {}
        "-" => config.network.interface.clear(),
        _ => config.network.interface = interface,
    }
    let suffix = ask(&format!(
        "运营商后缀 [{}]（校园网 @dx-uestc、电信 @dx、移动 @cmcc、输入 - 清空）",
        config.account.suffix
    ))?;
    match suffix.as_str() {
        "" => {}
        "-" => config.account.suffix.clear(),
        _ => config.account.suffix = suffix,
    }

    read_credentials(&mut config)?;
    save(path, &config)
}

pub fn credentials(path: &Path) -> Result<()> {
    require_terminal()?;
    let mut config = Config::load(path)?;
    read_credentials(&mut config)?;
    save(path, &config)
}

fn require_terminal() -> Result<()> {
    ensure!(
        io::stdin().is_terminal(),
        "请在交互式终端中运行此命令。通过 SSH 登录时可使用 ssh -t 分配终端。"
    );
    Ok(())
}

pub fn show_interfaces() -> Result<()> {
    println!("可用的 IPv4 网卡");
    for (name, ip) in network::interfaces()? {
        println!("  {name}  {ip}");
    }
    Ok(())
}

fn ask(prompt: &str) -> Result<String> {
    print!("{prompt}：");
    io::stdout().flush()?;
    let mut input = String::new();
    ensure!(io::stdin().read_line(&mut input)? != 0, "配置输入已结束");
    Ok(input.trim().to_owned())
}

fn read_credentials(config: &mut Config) -> Result<()> {
    let existing = !config.account.username.is_empty();
    let username = ask(if existing {
        "校园网账号（回车保留）"
    } else {
        "校园网账号"
    })?;
    if !username.is_empty() {
        config.account.username = username;
    }
    let password = prompt_password("校园网密码（输入不可见）")?;
    ensure!(!password.is_empty(), "请输入校园网密码");
    let confirmation = prompt_password("再次输入密码")?;
    ensure!(password == confirmation, "两次输入的密码不一致");
    config.account.password = password;
    Ok(())
}

fn prompt_password(prompt: &str) -> Result<String> {
    inquire::Password::new(prompt)
        .without_confirmation()
        .prompt()
        .context("无法从终端读取密码")
}

fn save(path: &Path, config: &Config) -> Result<()> {
    config.save(path)?;
    println!("配置已保存到 {}", path.display());
    Ok(())
}

fn browser(path: &Path) -> Result<()> {
    let mut config = Config::load_optional(path)?.unwrap_or_else(Config::initial);
    let server =
        Server::http(("127.0.0.1", 0)).map_err(|_| anyhow::anyhow!("无法启动本地配置窗口"))?;
    let address = server
        .server_addr()
        .to_ip()
        .context("无法读取配置窗口地址")?;
    let route = format!("/{}", Uuid::new_v4().simple());
    let host = address.to_string();
    let origin = format!("http://{host}");
    let url = format!("{origin}{route}");

    match webbrowser::open(&url) {
        Ok(()) => println!("在浏览器中打开 {url}"),
        Err(_) if io::stdin().is_terminal() => {
            drop(server);
            eprintln!("无法打开浏览器，进入终端配置。");
            return console(path);
        }
        Err(_) => println!("请在本机浏览器中手动打开 {url}"),
    }

    let deadline = Instant::now() + Duration::from_secs(10 * 60);
    while let Some(mut request) =
        server.recv_timeout(deadline.saturating_duration_since(Instant::now()))?
    {
        if request.url() != route || header(&request, "Host") != Some(&host) {
            respond(request, 404, String::new());
            continue;
        }
        match *request.method() {
            Method::Get => respond(request, 200, page(&config, "")),
            Method::Post if header(&request, "Origin") == Some(&origin) => {
                if let Err(error) = apply_form(&mut request, path, &mut config) {
                    respond(request, 400, page(&config, &error.to_string()));
                } else {
                    respond(
                        request,
                        200,
                        "<!doctype html><html lang=zh-CN><meta charset=utf-8><title>配置已保存</title><h1>配置已保存</h1><p>可以关闭此页。</p></html>".into(),
                    );
                    return Ok(());
                }
            }
            _ => respond(request, 403, String::new()),
        }
        if Instant::now() >= deadline {
            break;
        }
    }
    bail!("配置窗口已超时，请重新运行 setup")
}

fn header<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv(name))
        .map(|header| header.value.as_str())
}

fn respond(request: Request, status: u16, html: String) {
    let mut response = Response::from_string(html).with_status_code(status);
    for (name, value) in [
        ("Content-Type", "text/html; charset=utf-8"),
        ("Cache-Control", "no-store"),
        ("Referrer-Policy", "no-referrer"),
        ("X-Content-Type-Options", "nosniff"),
        (
            "Content-Security-Policy",
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
        ),
    ] {
        response.add_header(Header::from_bytes(name, value).expect("static response header"));
    }
    // The browser may close the tab while the server is writing the response.
    let _ = request.respond(response);
}

#[derive(Deserialize)]
struct Form {
    username: String,
    password: String,
    suffix: String,
    portal: String,
    ac_id: u16,
    interface: String,
}

fn apply_form(request: &mut Request, path: &Path, config: &mut Config) -> Result<()> {
    ensure!(
        header(request, "Content-Type").and_then(|content_type| content_type.split(';').next())
            == Some("application/x-www-form-urlencoded"),
        "请使用本地配置窗口提交表单"
    );
    const MAX_FORM: usize = 8 * 1024;
    ensure!(
        request
            .body_length()
            .is_some_and(|length| length <= MAX_FORM),
        "表单内容过长或长度无效"
    );
    let mut body = Vec::new();
    request
        .as_reader()
        .take(MAX_FORM as u64)
        .read_to_end(&mut body)?;
    let form: Form = serde_urlencoded::from_bytes(&body)
        .map_err(|_| anyhow::anyhow!("请填写完整的配置，ac_id 应为正整数"))?;

    let mut updated = Config::load_optional(path)?.unwrap_or_else(Config::initial);
    updated.account.username = form.username.trim().into();
    if !form.password.is_empty() {
        updated.account.password = form.password;
    }
    updated.account.suffix = form.suffix.trim().into();
    updated.network.portal = form.portal.trim().into();
    updated.network.ac_id = form.ac_id;
    updated.network.interface = form.interface.trim().into();
    save(path, &updated)?;
    *config = updated;
    Ok(())
}

fn page(config: &Config, error: &str) -> String {
    use html_escape::{encode_double_quoted_attribute, encode_text};

    let mut options = String::new();
    let interfaces = network::interfaces().unwrap_or_default();
    let mut previous = None;
    for (name, _) in &interfaces {
        if previous != Some(name) {
            options.push_str(&format!(
                "<option value=\"{}\"></option>",
                encode_double_quoted_attribute(name)
            ));
            previous = Some(name);
        }
    }

    let ac_id = config.network.ac_id.to_string();
    let error = if error.is_empty() {
        String::new()
    } else {
        format!(
            "<p class=\"error\" role=\"alert\">{}</p>",
            encode_text(error)
        )
    };
    let template = include_str!("setup.html");
    let mut html = String::with_capacity(template.len() + options.len() + error.len());
    for (index, part) in template.split("{{").enumerate() {
        if index == 0 {
            html.push_str(part);
            continue;
        }
        let (key, rest) = part.split_once("}}").expect("HTML template marker");
        match key {
            "error" => html.push_str(&error),
            "interfaces" => html.push_str(&options),
            "password_required" if config.account.password.is_empty() => html.push_str("required"),
            "password_required" => html.push_str("placeholder=\"留空保留现有密码\""),
            _ => {
                let value = match key {
                    "username" => &config.account.username,
                    "suffix" => &config.account.suffix,
                    "portal" => &config.network.portal,
                    "ac_id" => &ac_id,
                    "interface" => &config.network.interface,
                    _ => unreachable!("unknown HTML template marker"),
                };
                html.push_str(&encode_double_quoted_attribute(value));
            }
        }
        html.push_str(rest);
    }
    html
}
