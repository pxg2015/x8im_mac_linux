// 邦信 · 前端资源本地热更（Windows）
//
// 形态：不打进安装包，运行时后台把服务器 /app/ 下的前端产物落一份到本机，
//       由 local_assets.rs 拦截 /app/* 从本地目录响应，改前端仍然只发 web、不发壳。
//
// 流程（启动后延迟执行，不阻塞首屏）：
//   1. GET {base}/version.json  取 ver
//   2. 与 fe/active.txt 相同 → 无事可做
//   3. fe/<ver>/index.html 已存在 → 只切换 active 指针
//   4. 否则下载 {base}/fe-<key>.tar.gz 与同名 .sig（服务器由 deploy-web.sh 生成）
//   5. 🔴 先验签（signing.rs 固定 minisign 公钥 + 绑定版本号）→ 解压到 fe/.tmp-<key>/
//      → 校验 index.html → 原子 rename 为 fe/<key>/ → 切换 active.txt
//
// 安全（2026-12-30 P0-1）：热更包是运行于 WebView、可调用全量 Tauri IPC 的 JS，
// 无签名 = 任意可写 server.json / 被篡改服务器即可下发任意代码。验签失败一律拒绝切换。
// 生效时机：下次启动（不强制 reload，避免打断正在使用的用户）。
// 回滚：X8_FE_LOCAL=0 立即绕过本地目录；删除 fe 目录等同全新机器。
// 调试：X8_FE_BASE 仅允许 HTTPS 或环回地址；X8_FE_NOW=1 启动即检查（不等延迟）。

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, Runtime};

const MAX_PKG: u64 = 120 * 1024 * 1024;
const MAX_UNPACKED: u64 = 300 * 1024 * 1024;
const MAX_ENTRIES: usize = 6000;
const MAX_SIG: usize = 8 * 1024;

/// 热更基址必须是 HTTPS（本地环回调试除外），避免明文 HTTP 被中间人替换整包。
fn base() -> Result<String, String> {
    let raw = std::env::var("X8_FE_BASE").unwrap_or_else(|_| crate::server_config::get().app);
    let s = raw.trim().trim_end_matches('/').to_string();
    let loopback = s.starts_with("http://127.0.0.1") || s.starts_with("http://localhost");
    if !(s.starts_with("https://") || loopback) {
        return Err("热更源必须是 HTTPS（仅允许本机环回明文调试）".into());
    }
    Ok(s)
}

static LOG_PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// GUI 进程没有控制台，eprintln 会被丢弃；落一份日志到本地数据目录便于排障。
pub(crate) fn log(msg: &str) {
    eprintln!("{msg}");
    if let Some(p) = LOG_PATH.get() {
        let line = format!(
            "{} {msg}\n",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        );
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn valid_ver(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 40
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
}

/// 日志路径初始化（幂等）。launcher 在注册拦截器之前调用，保证早期日志不丢。
pub fn init_log<R: Runtime>(app: &AppHandle<R>) {
    if LOG_PATH.get().is_some() {
        return;
    }
    if let Ok(d) = app.path().app_local_data_dir() {
        let _ = fs::create_dir_all(&d);
        let _ = LOG_PATH.set(d.join("fe_update.log"));
    }
}

/// 同一时刻只允许一路检查（启动轮询 / 用户点刷新按需触发）。
static CHECK_LOCK: Mutex<()> = Mutex::new(());

/// 串行化执行一次检查。供 x8_reload_ui 在导航前按需调用：
/// 先确保新前端包已下载并切好 active.txt，再导航，否则本地资源永远是旧版。
pub fn ensure_latest<R: Runtime>(app: &AppHandle<R>) -> Result<Option<String>, String> {
    let _g = CHECK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    check_once(app)
}

pub fn spawn<R: Runtime>(app: AppHandle<R>) {
    init_log(&app);
    if std::env::var("X8_FE_LOCAL").map(|v| v == "0").unwrap_or(false) {
        log("[x8][fe-update] X8_FE_LOCAL=0，跳过");
        return;
    }
    let immediate = std::env::var("X8_FE_NOW").map(|v| v == "1").unwrap_or(false);
    std::thread::spawn(move || {
        if !immediate {
            std::thread::sleep(Duration::from_secs(12));
        }
        let base = match base() {
            Ok(b) => b,
            Err(e) => {
                log(&format!("[x8][fe-update] 跳过：{e}"));
                return;
            }
        };
        log(&format!(
            "[x8][fe-update] 开始检查 base={} data={:?}",
            base,
            app.path().app_local_data_dir().ok()
        ));
        // 🔴 2026-12-18 修复「刷新多次仍不换版」：原实现只在启动后检查一次，
        // 运行期间后台发版后永远不再拉新包，前端提示条一直点刷新也只会加载旧本地目录。
        // 改为常驻轮询（15s），配合 x8_reload_ui 的按需检查。
        let mut first = true;
        loop {
            match ensure_latest(&app) {
                Ok(Some(ver)) => log(&format!("[x8][fe-update] 已就绪 ver={ver}（刷新/下次启动生效）")),
                Ok(None) => {
                    if first {
                        log("[x8][fe-update] 已是最新，无需处理");
                    }
                }
                Err(e) => log(&format!("[x8][fe-update] 跳过：{e}")),
            }
            first = false;
            // 2026-12-23 老8 定「不能浪费资源」：15s → 120s。发版后最多 2min 自动换版，
            // 用户点版本号手动触发立即查（updBootCheck 800ms 首查），不依赖这个轮询。
            std::thread::sleep(Duration::from_secs(120));
        }
    });
}

fn fe_root<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    let d = app.path().app_local_data_dir().ok()?.join("fe");
    fs::create_dir_all(&d).ok()?;
    Some(d)
}

fn check_once<R: Runtime>(app: &AppHandle<R>) -> Result<Option<String>, String> {
    let root = fe_root(app).ok_or("取不到本地数据目录")?;
    let base = base()?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;

    let url = format!("{}/version.json?_={}", base, now_ms());
    let txt = client
        .get(&url)
        .send()
        .map_err(|e| format!("version.json 请求失败 {e}"))?
        .error_for_status()
        .map_err(|e| format!("version.json 状态异常 {e}"))?
        .text()
        .map_err(|e| format!("version.json 读取失败 {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(&txt).map_err(|e| format!("version.json 解析失败 {e}"))?;
    let ver = v
        .get("ver")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    // 🔴 包标识必须包含 buildTag：ver 来自壳版本，前端多次部署时 ver 不变，
    // 只用 ver 会导致同名包覆盖、已下载客户端永远停在旧前端。
    let tag = v
        .get("buildTag")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let key = if valid_ver(&tag) {
        format!("{ver}-{tag}")
    } else {
        ver.clone()
    };
    if !valid_ver(&ver) || !valid_ver(&key) {
        return Err(format!("版本号非法 ver={ver:?} tag={tag:?}"));
    }

    let active = fs::read_to_string(root.join("active.txt"))
        .unwrap_or_default()
        .trim()
        .to_string();
    if active == key {
        return Ok(None);
    }
    let dir = root.join(&key);
    if dir.join("index.html").is_file() {
        set_active(&root, &key)?;
        return Ok(Some(key));
    }

    let pkg = root.join(format!("fe-{key}.tar.gz"));
    let url = format!("{}/fe-{key}.tar.gz", base);
    download(&client, &url, &pkg)?;
    // P0-1：先验签再解压/切 active；失败立刻删掉落盘包，绝不让未签名内容生效。
    if let Err(e) = verify_pkg(&client, &format!("{url}.sig"), &pkg, &key) {
        let _ = fs::remove_file(&pkg);
        return Err(e);
    }
    let tmp = root.join(format!(".tmp-{key}"));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| format!("建临时目录失败 {e}"))?;
    if let Err(e) = extract(&pkg, &tmp) {
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_file(&pkg);
        return Err(e);
    }
    if !tmp.join("index.html").is_file() {
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::remove_file(&pkg);
        return Err("包内缺 index.html".into());
    }
    let _ = fs::remove_dir_all(&dir);
    fs::rename(&tmp, &dir).map_err(|e| format!("切换目录失败 {e}"))?;
    let _ = fs::remove_file(&pkg);
    set_active(&root, &key)?;
    prune(&root, &key);
    Ok(Some(key))
}

fn download(client: &reqwest::blocking::Client, url: &str, dest: &Path) -> Result<(), String> {
    let mut resp = client
        .get(url)
        .send()
        .map_err(|e| format!("资源包请求失败 {e}"))?
        .error_for_status()
        .map_err(|e| format!("资源包状态异常 {e}"))?;
    if let Some(len) = resp.content_length() {
        if len > MAX_PKG {
            return Err(format!("资源包过大 {len}"));
        }
    }
    let mut f = fs::File::create(dest).map_err(|e| format!("建包文件失败 {e}"))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = resp.read(&mut buf).map_err(|e| format!("资源包读取失败 {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_PKG {
            return Err("资源包超限".into());
        }
        f.write_all(&buf[..n])
            .map_err(|e| format!("资源包写盘失败 {e}"))?;
    }
    if total == 0 {
        return Err("资源包为空".into());
    }
    Ok(())
}

/// 下载同名 .sig 并用内置固定公钥验签 + 校验绑定的版本号。
fn verify_pkg(
    client: &reqwest::blocking::Client,
    sig_url: &str,
    pkg: &Path,
    key: &str,
) -> Result<(), String> {
    let sig = client
        .get(sig_url)
        .send()
        .map_err(|e| format!("签名请求失败 {e}"))?
        .error_for_status()
        .map_err(|e| format!("签名状态异常 {e}"))?
        .text()
        .map_err(|e| format!("签名读取失败 {e}"))?;
    if sig.len() > MAX_SIG {
        return Err("签名文本超限".into());
    }
    let bytes = fs::read(pkg).map_err(|e| format!("读包失败 {e}"))?;
    crate::signing::verify_bound(&bytes, &sig, &format!("fe-{key}"))
}

fn extract(pkg: &Path, dest: &Path) -> Result<(), String> {
    // 服务器 nginx 可能把不存在的 fe-<ver>.tar.gz 兜底成 index.html（SPA），
    // 拿到 HTML 时直接判失败，避免把整页 HTML 当包解压。
    let head = fs::read(pkg).map_err(|e| format!("打开包失败 {e}"))?;
    if head.len() < 2 || head[0] != 0x1f || head[1] != 0x8b {
        return Err("资源包不是 gzip（可能被 SPA 兜底成 HTML）".into());
    }
    let f = fs::File::open(pkg).map_err(|e| format!("打开包失败 {e}"))?;
    let gz = flate2::read::GzDecoder::new(f);
    let mut ar = tar::Archive::new(gz);
    let entries = ar.entries().map_err(|e| format!("解析包失败 {e}"))?;
    let mut total: u64 = 0;
    let mut count: usize = 0;
    for entry in entries {
        let mut e = entry.map_err(|e| format!("读条目失败 {e}"))?;
        let path = e.path().map_err(|e| format!("条目路径异常 {e}"))?.into_owned();
        if path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(format!("包内路径越界 {path:?}"));
        }
        let et = e.header().entry_type();
        if !et.is_file() && !et.is_dir() {
            continue; // 跳过符号链接/设备等
        }
        total += e.size();
        count += 1;
        if total > MAX_UNPACKED || count > MAX_ENTRIES {
            return Err("包内容超限".into());
        }
        e.unpack_in(dest).map_err(|e| format!("解压失败 {e}"))?;
    }
    Ok(())
}

fn set_active(root: &Path, ver: &str) -> Result<(), String> {
    let tmp = root.join("active.txt.tmp");
    fs::write(&tmp, ver).map_err(|e| format!("写指针失败 {e}"))?;
    fs::rename(&tmp, root.join("active.txt")).map_err(|e| format!("切换指针失败 {e}"))
}

/// 只保留当前版本，避免多版本堆积占盘。
fn prune(root: &Path, keep: &str) {
    let Ok(rd) = fs::read_dir(root) else { return };
    for it in rd.flatten() {
        let name = it.file_name().to_string_lossy().to_string();
        if it.path().is_dir() && valid_ver(&name) && name != keep {
            let _ = fs::remove_dir_all(it.path());
        }
    }
}
