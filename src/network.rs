use std::{
    collections::BTreeSet,
    io::Read,
    net::{IpAddr, Ipv4Addr},
    sync::LazyLock,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use if_addrs::Interface;
use regex::Regex;
use reqwest::{
    StatusCode,
    blocking::{Client, ClientBuilder, Response},
    redirect::Policy,
};
use scraper::{Html, Selector};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::{
    config::{Config, Network},
    protocol::{CALLBACK, LoginQuery},
};

const MAX_BODY: u64 = 1024 * 1024;
const MAX_PAGE_REQUESTS: usize = 8;
static PAGE_IP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?im)(?:^|[,{;])\s*["']?(?:ip|user_ip|client_ip)["']?\s*[:=]\s*["']([\d.]+)["']"#)
        .expect("portal IP syntax")
});

pub fn interfaces() -> Result<Vec<(String, Ipv4Addr)>> {
    let interfaces = if_addrs::get_if_addrs().context("无法枚举网络接口")?;
    let mut devices = BTreeSet::new();
    for interface in interfaces {
        if let IpAddr::V4(ip) = interface.ip()
            && interface.is_oper_up()
            && !ip.is_loopback()
            && !ip.is_link_local()
            && !ip.is_unspecified()
        {
            devices.insert((interface.name, ip));
        }
    }
    Ok(devices.into_iter().collect())
}

fn interface_matches(interface: &Interface, name: &str) -> bool {
    #[cfg(windows)]
    {
        interface.name.eq_ignore_ascii_case(name)
            || interface.adapter_name.eq_ignore_ascii_case(name)
    }
    #[cfg(not(windows))]
    {
        interface.name == name
    }
}

fn client_builder(network: &Network) -> Result<ClientBuilder> {
    let timeout = Duration::from_secs(network.timeout_secs);
    let mut builder = Client::builder()
        .timeout(timeout)
        .connect_timeout(timeout)
        .no_proxy()
        .redirect(Policy::none())
        .user_agent(concat!("NetKeeper-UESTC/", env!("CARGO_PKG_VERSION")));
    if !network.interface.is_empty() {
        let interface = if_addrs::get_if_addrs()
            .context("无法枚举网络接口")?
            .into_iter()
            .find(|interface| {
                interface_matches(interface, &network.interface)
                    && interface.is_oper_up()
                    && matches!(interface.ip(), IpAddr::V4(ip) if !ip.is_unspecified() && !ip.is_link_local())
            })
            .context("指定的网络接口当前没有可用的 IPv4 地址")?;
        builder = builder.local_address(interface.ip());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            builder = builder.interface(&interface.name);
        }
    }
    Ok(builder)
}

pub struct NetworkClient {
    client: Client,
}

#[derive(Clone, Copy)]
pub enum LoginOutcome {
    Authenticated,
    AlreadyOnline,
}

impl LoginOutcome {
    pub fn message(self) -> &'static str {
        match self {
            Self::Authenticated => "校园网认证成功",
            Self::AlreadyOnline => "此账号的校园网会话已在线",
        }
    }
}

impl NetworkClient {
    pub fn new(network: &Network) -> Result<Self> {
        let client = client_builder(network)?
            .build()
            .context("无法初始化网络客户端")?;
        Ok(Self { client })
    }

    pub fn online(&self, network: &Network) -> bool {
        network.probe_urls.iter().any(|url| {
            self.client
                .get(url)
                .send()
                .is_ok_and(|response| response.status() == StatusCode::NO_CONTENT)
        })
    }

    pub fn portal_ip(&self, network: &Network) -> Result<Ipv4Addr> {
        let mut url = network.portal_url()?;
        let origin = url.origin();
        for _ in 0..MAX_PAGE_REQUESTS {
            let response = self
                .client
                .get(url.clone())
                .send()
                .map_err(|error| request_error("无法访问校园网认证页", error))?;
            if response.status().is_redirection() {
                let target = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .context("认证页的 HTTP 跳转缺少有效地址")?;
                url = same_origin_redirect(&url, &origin, target)?;
                continue;
            }

            let body = response_body(response, "读取认证页失败")?;
            let html = Html::parse_document(&body);
            if let Some(target) = meta_redirect(&html) {
                url = same_origin_redirect(&url, &origin, target)?;
                continue;
            }
            return page_ip(&url, &html, &body).context("认证页未提供有效的客户端 IPv4 地址");
        }
        bail!("认证页跳转次数过多")
    }

    pub fn login(&self, config: &Config) -> Result<LoginOutcome> {
        let ip = self.portal_ip(&config.network)?.to_string();
        let origin = config.network.portal_url()?;
        let username = config.account.full_username();
        if self.session_matches(&origin, &username, &ip) {
            return Ok(LoginOutcome::AlreadyOnline);
        }

        let challenge_url = origin.join("/cgi-bin/get_challenge")?;
        let challenge: PortalReply = jsonp(response_body(
            self.client
                .get(challenge_url)
                .query(&[("callback", CALLBACK), ("username", &username), ("ip", &ip)])
                .send()
                .map_err(|error| request_error("请求校园网挑战令牌失败", error))?,
            "读取令牌响应失败",
        )?)
        .context("解析校园网挑战响应失败")?;
        let token = challenge
            .challenge
            .as_deref()
            .filter(|token| !token.is_empty())
            .with_context(|| format!("网关未返回挑战令牌{}", challenge.error_code()))?;

        let ac_id = config.network.ac_id.to_string();
        let query = LoginQuery::new(&username, &config.account.password, &ip, &ac_id, token);
        let reply: PortalReply = jsonp(response_body(
            self.client
                .get(origin.join("/cgi-bin/srun_portal")?)
                .query(&query)
                .send()
                .map_err(|error| request_error("提交校园网认证失败", error))?,
            "读取认证响应失败",
        )?)
        .context("解析校园网登录响应失败")?;
        if reply.suc_msg.as_deref() == Some("ip_already_online_error")
            || reply.error.as_deref() == Some("ip_already_online_error")
        {
            ensure!(
                self.session_matches(&origin, &username, &ip),
                "网关报告 IP 已在线，但无法确认当前会话属于已配置账号"
            );
            return Ok(LoginOutcome::AlreadyOnline);
        }
        ensure!(
            reply.error.as_deref() == Some("ok"),
            "校园网认证被拒绝{}",
            reply.error_code()
        );
        Ok(LoginOutcome::Authenticated)
    }

    fn session_matches(&self, origin: &Url, username: &str, ip: &str) -> bool {
        (|| -> Result<bool> {
            let reply: PortalReply = jsonp(response_body(
                self.client
                    .get(origin.join("/cgi-bin/rad_user_info")?)
                    .query(&[("callback", CALLBACK), ("ip", ip)])
                    .send()
                    .map_err(|error| request_error("请求校园网会话状态失败", error))?,
                "读取校园网会话失败",
            )?)?;
            let expected = username.split_once('@').unwrap_or((username, ""));
            let matches_account = reply.user_name.as_deref() == Some(username)
                || (reply.user_name.as_deref() == Some(expected.0)
                    && reply
                        .domain
                        .as_deref()
                        .unwrap_or_default()
                        .trim_start_matches('@')
                        == expected.1);
            Ok(reply.error.as_deref() == Some("ok")
                && matches_account
                && reply.online_ip.as_deref() == Some(ip))
        })()
        .unwrap_or(false)
    }
}

fn request_error(stage: &str, error: reqwest::Error) -> anyhow::Error {
    // Login query strings contain account information and authentication material.
    anyhow::Error::from(error.without_url()).context(stage.to_owned())
}

fn response_body(mut response: Response, stage: &str) -> Result<String> {
    ensure!(
        response.status().is_success(),
        "{stage}（HTTP {}）",
        response.status()
    );
    let mut body = Vec::new();
    response
        .by_ref()
        .take(MAX_BODY + 1)
        .read_to_end(&mut body)
        .map_err(|_| anyhow::anyhow!("{stage}"))?;
    ensure!(body.len() as u64 <= MAX_BODY, "{stage}（响应过大）");
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn same_origin_redirect(current: &Url, origin: &url::Origin, target: &str) -> Result<Url> {
    let mut next = current
        .join(target.trim())
        .map_err(|_| anyhow::anyhow!("认证页跳转地址无效"))?;
    ensure!(
        &next.origin() == origin && next.username().is_empty() && next.password().is_none(),
        "认证页跳转到其他来源，请在 setup 中填写最终校园网认证网关"
    );
    next.set_fragment(None);
    Ok(next)
}

fn meta_redirect(html: &Html) -> Option<&str> {
    static META: LazyLock<Selector> =
        LazyLock::new(|| Selector::parse("meta[http-equiv][content]").expect("meta selector"));
    html.select(&META).find_map(|element| {
        let value = element.value();
        if !value.attr("http-equiv")?.eq_ignore_ascii_case("refresh") {
            return None;
        }
        let (_, directive) = value.attr("content")?.split_once(';')?;
        let (key, target) = directive.split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case("url")
            .then(|| target.trim().trim_matches(['\'', '"']))
    })
}

fn valid_ip(value: &str) -> Option<Ipv4Addr> {
    let ip = value.trim().parse::<Ipv4Addr>().ok()?;
    (!ip.is_unspecified() && !ip.is_broadcast() && !ip.is_multicast()).then_some(ip)
}

fn page_ip(url: &Url, html: &Html, body: &str) -> Option<Ipv4Addr> {
    static INPUT: LazyLock<Selector> = LazyLock::new(|| {
        Selector::parse(
            "input#user_ip, input[name=user_ip], input#client_ip, input[name=client_ip]",
        )
        .expect("IP selector")
    });
    url.query_pairs()
        .filter(|(name, _)| matches!(name.as_ref(), "ip" | "user_ip" | "client_ip"))
        .find_map(|(_, value)| valid_ip(&value))
        .or_else(|| {
            html.select(&INPUT)
                .find_map(|input| valid_ip(input.value().attr("value")?))
        })
        .or_else(|| {
            PAGE_IP
                .captures_iter(body)
                .find_map(|capture| valid_ip(&capture[1]))
        })
}

#[derive(Deserialize)]
struct PortalReply {
    challenge: Option<String>,
    error: Option<String>,
    // SRun returns a numeric code on success and can return a string on failure.
    ecode: Option<Value>,
    suc_msg: Option<String>,
    online_ip: Option<String>,
    user_name: Option<String>,
    domain: Option<String>,
}

impl PortalReply {
    fn error_code(&self) -> String {
        match self.ecode.as_ref() {
            Some(Value::Number(code)) if code.as_i64().is_some_and(|code| code != 0) => {
                format!("（{code}）")
            }
            Some(Value::String(code))
                if code.len() == 5
                    && code.starts_with('E')
                    && code.as_bytes()[1..].iter().all(u8::is_ascii_digit) =>
            {
                format!("（{code}）")
            }
            _ => String::new(),
        }
    }
}

fn jsonp(body: String) -> Result<PortalReply> {
    let body = body.trim().trim_start_matches('\u{feff}').trim();
    let json = if body.starts_with('{') {
        body
    } else {
        body.strip_prefix(CALLBACK)
            .and_then(|body| body.trim_start().strip_prefix('('))
            .and_then(|body| body.trim_end_matches(';').trim_end().strip_suffix(')'))
            .context("网关响应不是有效的 JSON 或 JSONP")?
    };
    serde_json::from_str(json).map_err(|_| anyhow::anyhow!("无法解析网关 JSON 响应"))
}

#[cfg(test)]
mod tests {
    use std::thread;

    use tiny_http::{Header, Response, Server};

    use super::*;

    #[test]
    fn logs_in_through_new_uestc_portal() {
        let server = Server::http(("127.0.0.1", 0)).unwrap();
        let mut config = Config::initial();
        config.account.username = "example".into();
        config.account.password = "p@ss123".into();
        config.network.portal = format!("http://{}", server.server_addr());

        let gateway = thread::spawn(move || {
            let replies = [
                ("/", ""),
                (
                    "/index_1.html",
                    r#"<meta content="0;url=/srun_portal_pc?ac_id=1&amp;theme=pro" http-equiv="refresh">"#,
                ),
                (
                    "/srun_portal_pc?ac_id=1&theme=pro",
                    r#"<script>var CONFIG = { ip : "192.0.2.15", }</script>"#,
                ),
                (
                    "/cgi-bin/rad_user_info",
                    r#"netkeeper({"error": "not_online_error"});"#,
                ),
                (
                    "/cgi-bin/get_challenge",
                    r#"netkeeper( {"error": "ok", "ecode": 0, "challenge":"0123456789abcdef0123456789abcdef"} );"#,
                ),
                (
                    "/cgi-bin/srun_portal",
                    r#"netkeeper({"error": "ok", "ecode": 0, "suc_msg":"login_ok"});"#,
                ),
            ];
            for (expected, body) in replies {
                let request = server
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap()
                    .unwrap();
                if expected.starts_with("/cgi-bin/") {
                    let url = Url::parse(&format!("http://localhost{}", request.url())).unwrap();
                    let parameters: std::collections::HashMap<_, _> = url.query_pairs().collect();
                    assert_eq!(url.path(), expected);
                    assert_eq!(parameters["callback"], CALLBACK);
                    assert_eq!(parameters["ip"], "192.0.2.15");
                    if expected == "/cgi-bin/get_challenge" {
                        assert_eq!(parameters["username"], "example@dx-uestc");
                    }
                    if expected == "/cgi-bin/srun_portal" {
                        assert_eq!(parameters["username"], "example@dx-uestc");
                        assert_eq!(parameters["ac_id"], "1");
                        assert_eq!(
                            parameters["password"],
                            "{MD5}0f6f4922615a39e6d3924178856f12d7"
                        );
                        assert_eq!(
                            parameters["chksum"],
                            "28c0c32393f510b6c30e34bd408b114fc92f2f5d"
                        );
                    }
                } else {
                    assert_eq!(request.url(), expected);
                }
                let response = Response::from_string(body);
                if expected == "/" {
                    request
                        .respond(
                            response.with_status_code(302).with_header(
                                Header::from_bytes("Location", "/index_1.html").unwrap(),
                            ),
                        )
                        .unwrap();
                } else {
                    request.respond(response).unwrap();
                }
            }
        });

        let result = NetworkClient::new(&config.network).unwrap().login(&config);
        assert!(matches!(result.unwrap(), LoginOutcome::Authenticated));
        gateway.join().unwrap();
    }

    #[test]
    fn reports_numeric_and_string_gateway_error_codes() {
        for (response, expected) in [
            (r#"{"ecode":0}"#, ""),
            (r#"{"ecode":1}"#, "（1）"),
            (r#"{"ecode":"E2553"}"#, "（E2553）"),
            (r#"{"ecode":"private response text"}"#, ""),
        ] {
            assert_eq!(jsonp(response.into()).unwrap().error_code(), expected);
        }
    }

    #[test]
    fn never_follows_a_portal_redirect_to_another_origin() {
        let url = Url::parse("http://10.253.0.237/index_1.html").unwrap();
        assert!(same_origin_redirect(&url, &url.origin(), "http://example.org/").is_err());
        assert!(same_origin_redirect(&url, &url.origin(), "http://user@10.253.0.237/").is_err());
    }
}
