use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use url::Url;

pub const MAIN_PORTAL: &str = "http://10.253.0.237";
pub const DORM_PORTAL: &str = "http://10.253.0.235";

#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub account: Account,
    pub network: Network,
}

#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Account {
    pub username: String,
    pub password: String,
    pub suffix: String,
}

impl Account {
    pub fn full_username(&self) -> String {
        if self.username.contains('@') {
            self.username.clone()
        } else {
            format!("{}{}", self.username, self.suffix)
        }
    }
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Network {
    pub portal: String,
    pub ac_id: u16,
    pub interface: String,
    pub probe_urls: Vec<String>,
    pub interval_secs: u64,
    pub timeout_secs: u64,
    pub failures_before_login: u8,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            portal: MAIN_PORTAL.into(),
            ac_id: 1,
            interface: String::new(),
            probe_urls: vec![
                "https://connect.rom.miui.com/generate_204".into(),
                "https://www.gstatic.com/generate_204".into(),
            ],
            interval_secs: 20,
            timeout_secs: 5,
            failures_before_login: 2,
        }
    }
}

pub fn default_path() -> Result<PathBuf> {
    Ok(dirs::config_dir()
        .context("无法确定配置目录，请通过 --config 指定配置文件")?
        .join("netkeeper-uestc")
        .join("config.toml"))
}

impl Config {
    pub fn initial() -> Self {
        let mut config = Self::default();
        config.account.suffix = "@dx-uestc".into();
        config
    }

    pub fn load(path: &Path) -> Result<Self> {
        Self::load_optional(path)?
            .with_context(|| format!("找不到配置 {}，请先运行 setup", path.display()))
    }

    pub fn load_optional(path: &Path) -> Result<Option<Self>> {
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| format!("读取配置 {} 失败", path.display()));
            }
        };
        let config = toml::from_str::<Self>(&content).map_err(|error| {
            // A TOML error normally contains the source text, including secrets.
            let location = error.span().map_or(String::new(), |span| {
                let line = content.as_bytes()[..span.start.min(content.len())]
                    .iter()
                    .filter(|byte| **byte == b'\n')
                    .count()
                    + 1;
                format!("（第 {line} 行）")
            });
            anyhow::anyhow!("{} 的 TOML 格式或字段无效{location}", path.display())
        })?;
        Ok(Some(config))
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(!self.account.username.trim().is_empty(), "请输入校园网账号");
        ensure!(!self.account.password.is_empty(), "请输入校园网密码");
        ensure!(
            self.account.suffix.is_empty() || self.account.suffix.starts_with('@'),
            "运营商后缀应以 @ 开头，或留空"
        );
        self.network.portal_url()?;
        ensure!(self.network.ac_id > 0, "ac_id 必须大于 0");
        ensure!(
            (1..=3600).contains(&self.network.interval_secs),
            "检测间隔应为 1–3600 秒"
        );
        ensure!(
            (1..=60).contains(&self.network.timeout_secs),
            "请求超时应为 1–60 秒"
        );
        ensure!(
            self.network.failures_before_login > 0,
            "连续失败次数必须大于 0"
        );
        ensure!(
            !self.network.probe_urls.is_empty(),
            "请设置至少一个联网检测 URL"
        );
        for probe in &self.network.probe_urls {
            let url = Url::parse(probe).map_err(|_| anyhow::anyhow!("联网检测 URL 无效"))?;
            ensure!(
                url.scheme() == "https"
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none(),
                "联网检测 URL 必须使用 HTTPS，且不能包含账号密码"
            );
        }
        Ok(())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).context("创建配置目录失败")?;

        let mut file = NamedTempFile::new_in(parent).context("创建临时配置文件失败")?;
        let content = toml::to_string_pretty(self).context("生成配置失败")?;
        file.write_all(content.as_bytes()).context("写入配置失败")?;
        file.as_file().sync_all().context("保存配置失败")?;
        file.persist(path)
            .with_context(|| format!("替换配置 {} 失败", path.display()))?;
        Ok(())
    }
}

impl Network {
    pub fn portal_url(&self) -> Result<Url> {
        let url = Url::parse(&self.portal).map_err(|_| anyhow::anyhow!("认证网关 URL 无效"))?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none(),
            "认证网关应为 HTTP 或 HTTPS URL，且不能包含账号密码或片段"
        );
        Ok(url)
    }
}

pub fn run_lock(path: &Path) -> Result<File> {
    let mut lock_path = path.canonicalize().context("无法定位配置文件")?;
    lock_path.as_mut_os_string().push(".lock");
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(&lock_path)
        .with_context(|| format!("无法打开运行锁 {}", lock_path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => bail!("此配置已有一个守护进程在运行"),
        Err(error) => Err(error).context("获取运行锁失败"),
    }
}
