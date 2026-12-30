//! 服务端域名配置（商业化私有化部署）。
//!
//! 读取优先级（高 → 低，2026-12-30 P0-1 收紧：移除「exe 上级目录 / 当前目录」两处
//! 低权限可写的 `server.json` 候选，防止在下载目录或安装父目录投毒改写热更源）：
//!   1. 预发模式固定 `https://stage.x8fde.com`（忽略一切配置文件）
//!   2. 环境变量 `X8_SERVER`（直接给站点根地址，调试/运维）
//!   3. 环境变量 `X8_SERVER_JSON` 指定的配置文件路径
//!   4. 可执行文件同目录 `server.json`（安装器从安装包同目录复制；下载时随包提供）
//!   5. AppImage 同目录 `server.json`
//!   6. `/etc/x8im/server.json`（Linux 一键安装写入）与用户数据目录 `app_local_data_dir()/server.json`
//!   7. 内置默认 `https://im.x8fde.com`
//! 且所有地址仅接受 HTTPS（或本机环回），叠加 fe_update.rs 的 minisign 验签，
//! 即便配置文件被改写也无法下发未签名前端。
//!
//! server.json 示例：
//! ```json
//! { "server": "https://im.customer.com", "portal": "https://www.customer.com",
//!   "download": "https://download.customer.com", "app": "https://im.customer.com/app",
//!   "tenant": "customer" }
//! ```
//! 仅 `server` 必填；`app` 缺省为 `{server}/app`，`portal`/`download` 缺省沿用默认域。

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use tauri::{AppHandle, Manager, Runtime};

pub const DEFAULT_SERVER: &str = "https://im.x8fde.com";
pub const DEFAULT_PORTAL: &str = "https://www.x8fde.com";
pub const DEFAULT_DOWNLOAD: &str = "https://im.x8fde.com";
/// 预发（stage）环境入口站点（2026-12-24 新增）。
pub const STAGE_SERVER: &str = "https://stage.x8fde.com";

/// 显式指定的环境（命令行 / 环境变量）：
///   · `--env stage` / `--env=stage` / `--stage` / `X8_ENV=stage`  → Some(true)
///   · `--env prod` / `--env=prod` / `--prod` / `X8_ENV=prod`       → Some(false)
///   · 都没写                                                       → None
pub fn stage_forced() -> Option<bool> {
    if let Ok(v) = std::env::var("X8_ENV") {
        let s = v.trim();
        if s.eq_ignore_ascii_case("stage") {
            return Some(true);
        }
        if s.eq_ignore_ascii_case("prod") || s.eq_ignore_ascii_case("stable") {
            return Some(false);
        }
    }
    let mut it = std::env::args().skip(1);
    let mut forced: Option<bool> = None;
    while let Some(a) = it.next() {
        if a.eq_ignore_ascii_case("--stage") {
            forced = Some(true);
        } else if a.eq_ignore_ascii_case("--prod") {
            forced = Some(false);
        } else if a == "--env" {
            // `--env` 后跟的参数若是 prod 才覆写；stage 同理；其它值（如 RC 参数）忽略
            match it.next().map(|v| v.trim().to_ascii_lowercase()) {
                Some(v) if v == "stage" => forced = Some(true),
                Some(v) if v == "prod" || v == "stable" => forced = Some(false),
                _ => {}
            }
        } else if let Some(v) = a.strip_prefix("--env=") {
            let v = v.trim();
            if v.eq_ignore_ascii_case("stage") {
                forced = Some(true);
            } else if v.eq_ignore_ascii_case("prod") || v.eq_ignore_ascii_case("stable") {
                forced = Some(false);
            }
        }
    }
    forced
}

/// 尝鲜（预览版）模式标记文件：客户端「尝鲜模式」开关写入，生产/预览两种数据目录共用同一份。
/// 位置：{LOCALAPPDATA}/BangXin/preview.on（mac: ~/Library/Application Support/BangXin/，linux: ~/.config/BangXin/）
pub fn preview_flag_path() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var("LOCALAPPDATA")
            .ok()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    } else if cfg!(target_os = "macos") {
        std::env::var("HOME")
            .ok()
            .map(|h| PathBuf::from(h).join("Library/Application Support"))
            .unwrap_or_else(|| PathBuf::from("."))
    } else {
        std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".config"))
            })
            .unwrap_or_else(|| PathBuf::from("."))
    };
    base.join("BangXin").join("preview.on")
}

pub fn preview_flag_on() -> bool {
    preview_flag_path().is_file()
}

pub fn set_preview_flag(on: bool) -> Result<(), String> {
    let p = preview_flag_path();
    if on {
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("mkdir: {e}"))?;
        }
        std::fs::write(&p, b"1").map_err(|e| format!("write flag: {e}"))?;
    } else if p.exists() {
        std::fs::remove_file(&p).map_err(|e| format!("remove flag: {e}"))?;
    }
    Ok(())
}

/// 是否以预发（预览版/尝鲜）环境启动：
///   · 命令行 `--env stage` / `--env=stage` / `--stage`（显式优先，最高）
///   · 环境变量 `X8_ENV=stage`
///   · 都没有时：读「尝鲜模式」标记文件 preview.on（客户端内置开关）
/// 触发后：站点/前端/热更源全部指向 stage.x8fde.com，数据目录与生产完全隔离
/// （见 stage_data_root），不参与客户端自动升级。
pub fn stage_requested() -> bool {
    match stage_forced() {
        Some(v) => v,
        None => preview_flag_on(),
    }
}

static STAGE: OnceLock<bool> = OnceLock::new();

/// 本次进程是否运行在预发环境（全进程只判定一次）。
pub fn is_stage() -> bool {
    *STAGE.get_or_init(stage_requested)
}

/// 预发客户端的独立数据根目录（生产是 `{data_local}/com.x8fde.im`、`{data}/com.x8fde.im`）。
/// 与生产完全分开：WebView2 用户数据（登录态/localStorage）、fe 热更包、mail.db、
/// auth.json、日志全部落在下面，同一台机器可同时跑生产客户端与预发客户端互不干扰。
pub fn stage_data_root() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var("LOCALAPPDATA").ok().map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var("HOME")
            .ok()
            .map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var("XDG_DATA_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".local/share"))
            })
    };
    base.unwrap_or_else(|| PathBuf::from("."))
        .join("com.x8fde.im-stage")
}

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub server: String,
    pub portal: String,
    pub download: String,
    pub app: String,
    pub tenant: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            server: DEFAULT_SERVER.to_string(),
            portal: DEFAULT_PORTAL.to_string(),
            download: DEFAULT_DOWNLOAD.to_string(),
            app: format!("{DEFAULT_SERVER}/app"),
            tenant: String::new(),
        }
    }
}

fn norm_base(raw: &str) -> Option<String> {
    let s = raw.trim().trim_end_matches('/');
    if s.starts_with("https://")
        || s.starts_with("http://127.0.0.1")
        || s.starts_with("http://localhost")
    {
        Some(s.to_string())
    } else {
        None
    }
}

fn join_url(base: &str, path: &str) -> String {
    let b = base.trim_end_matches('/');
    if path.is_empty() {
        return b.to_string();
    }
    if path.starts_with('/') {
        format!("{b}{path}")
    } else {
        format!("{b}/{path}")
    }
}

fn host_of(url: &str) -> String {
    let rest = url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(url);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn host_only(host_port: &str) -> String {
    if let Some(rest) = host_port.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return rest[..end].to_string();
        }
    }
    host_port.split(':').next().unwrap_or("").to_string()
}

impl ServerConfig {
    fn from_value(v: &serde_json::Value) -> Option<Self> {
        let raw = v
            .get("server")
            .or_else(|| v.get("site_base"))
            .and_then(|x| x.as_str())?;
        let server = norm_base(raw)?;
        let is_default = server == DEFAULT_SERVER;
        let portal = v
            .get("portal")
            .or_else(|| v.get("portal_base"))
            .and_then(|x| x.as_str())
            .and_then(norm_base)
            .unwrap_or_else(|| if is_default { DEFAULT_PORTAL.to_string() } else { server.clone() });
        let download = v
            .get("download")
            .or_else(|| v.get("download_base"))
            .and_then(|x| x.as_str())
            .and_then(norm_base)
            .unwrap_or_else(|| if is_default { DEFAULT_DOWNLOAD.to_string() } else { server.clone() });
        let app = v
            .get("app")
            .or_else(|| v.get("app_base"))
            .and_then(|x| x.as_str())
            .and_then(norm_base)
            .unwrap_or_else(|| format!("{server}/app"));
        let tenant = v
            .get("tenant")
            .or_else(|| v.get("tenant_code"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        Some(Self {
            server,
            portal,
            download,
            app,
            tenant,
        })
    }

    fn from_server(server: String) -> Self {
        let is_default = server == DEFAULT_SERVER;
        let portal = if is_default { DEFAULT_PORTAL.to_string() } else { server.clone() };
        let download = if is_default { DEFAULT_DOWNLOAD.to_string() } else { server.clone() };
        Self {
            app: format!("{server}/app"),
            portal,
            download,
            server,
            tenant: String::new(),
        }
    }

    pub fn site_url(&self, path: &str) -> String {
        join_url(&self.server, path)
    }

    pub fn app_url(&self, path: &str) -> String {
        join_url(&self.app, path)
    }

    pub fn app_entry(&self, ver: &str) -> String {
        format!("{}/?v={}", self.app.trim_end_matches('/'), ver)
    }

    pub fn latest_json(&self) -> String {
        self.app_url("/latest.json")
    }

    pub fn mac_latest_json(&self) -> String {
        self.app_url("/latest-mac.json")
    }

    pub fn host_port(&self) -> String {
        let hp = host_of(&self.server);
        if hp.contains(':') {
            hp
        } else if self.server.starts_with("https://") {
            format!("{hp}:443")
        } else {
            format!("{hp}:80")
        }
    }

    pub fn host(&self) -> String {
        host_only(&host_of(&self.server))
    }

    pub fn app_host(&self) -> String {
        host_only(&host_of(&self.app))
    }

    /// 主窗允许加载/允许调用 IPC 的站点域（server 与 app 同域或子域）
    pub fn is_site_host(&self, host: &str) -> bool {
        let h = host_only(host);
        h == self.host() || h == self.app_host()
    }
}

fn read_json_file(p: &Path) -> Option<ServerConfig> {
    let txt = std::fs::read_to_string(p).ok()?;
    let clean = txt.trim_start_matches('\u{feff}').trim();
    let v: serde_json::Value = serde_json::from_str(clean).ok()?;
    ServerConfig::from_value(&v)
}

fn load_config(user_dir: Option<&Path>) -> ServerConfig {
    // 预发环境最高优先：忽略 server.json / X8_SERVER，一律指向 stage 站点
    if is_stage() {
        return ServerConfig::from_server(STAGE_SERVER.to_string());
    }
    if let Ok(s) = std::env::var("X8_SERVER") {
        if let Some(base) = norm_base(&s) {
            return ServerConfig::from_server(base);
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("X8_SERVER_JSON") {
        if !p.trim().is_empty() {
            candidates.push(PathBuf::from(p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("server.json"));
        }
    }
    if let Ok(appimage) = std::env::var("APPIMAGE") {
        if let Some(dir) = Path::new(&appimage).parent() {
            candidates.push(dir.join("server.json"));
        }
    }
    // 2026-12-30 P0-1：不再读「当前目录 server.json」——进程工作目录常是下载目录/桌面，
    // 属于低权限可写位置，不应具备改写服务端点的权力。
    #[cfg(unix)]
    candidates.push(PathBuf::from("/etc/x8im/server.json"));
    if let Some(ud) = user_dir {
        candidates.push(ud.join("server.json"));
    }
    for p in candidates {
        if let Some(c) = read_json_file(&p) {
            return c;
        }
    }
    ServerConfig::default()
}

static CFG: OnceLock<RwLock<ServerConfig>> = OnceLock::new();

fn cell() -> &'static RwLock<ServerConfig> {
    CFG.get_or_init(|| RwLock::new(load_config(None)))
}

pub fn get() -> ServerConfig {
    cell()
        .read()
        .map(|g| g.clone())
        .unwrap_or_else(|_| ServerConfig::default())
}

/// 启动最早阶段调用：补上用户数据目录里的 server.json（优先级低于 exe 同目录/env）。
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let user_dir = app.path().app_local_data_dir().ok();
    let cfg = load_config(user_dir.as_deref());
    if let Ok(mut g) = cell().write() {
        *g = cfg;
    }
}

pub fn site_url(path: &str) -> String {
    get().site_url(path)
}

pub fn app_url(path: &str) -> String {
    get().app_url(path)
}

pub fn app_entry(ver: &str) -> String {
    get().app_entry(ver)
}

pub fn is_site_host(host: &str) -> bool {
    get().is_site_host(host)
}

/// http_local 落盘服务的 Origin 校验：站点域 / tauri 外壳 / localhost / 空 Origin 放行。
pub fn origin_allowed(origin: &str) -> bool {
    if origin.is_empty()
        || origin.contains("tauri.localhost")
        || origin.contains("localhost")
        || origin.contains("127.0.0.1")
    {
        return true;
    }
    let host = host_of(origin);
    is_site_host(&host)
}
