//! macOS / Linux ?????(2026-11-02 ??;2026-11-04 ???? + ???)
//!
//! ## ??:mac ????????,??????
//! 1.5.28 ~ 1.5.43 ??,mac ??? `tauri-plugin-updater` ????:
//! `latest.json` ?? `platforms.darwin-aarch64` / `darwin-x86_64` ??(? tauri minisign ??),
//! ??? `.app.tar.gz` + `.app.tar.gz.sig`(??? `latest.json.bak_1531` /
//! `bak_20261023_090356` / `bak_20261023_230833` ??????????,???)?
//!
//! ?????????:
//! 1. ???? + ?????,CI ??? `.app.tar.gz` / `.sig`(`tauri.macos.conf.json` ?
//!    `createUpdaterArtifacts` ? false),`latest.json` ????? darwin ?;
//! 2. `patch_darwin_sig.py` ?? URL ??? `/app/mac/X8.IM-*.app.tar.gz`,????
//!    `/opt/x8im/mac/` ??????(??????)? ?? URL ???;
//! 3. 2026-10-26 ?? P0 ????:???(https://im.x8fde.com/app/)? **async ????
//!    ? IPC ??? pending**,`plugin:updater|check` ??? rid,???? Windows ??
//!    ??? lite ?(????)?mac ?????"?? dmg ???"?
//!
//! ## ????????(?**???? Windows**)
//! - **???????????**(`main.rs` ? `.plugin(tauri_plugin_updater::Builder::new().build())`),
//!   ???? mac ?????????? `plugin:updater|check` ???????????,
//!   ??**?? Rust ?????** `app.updater()`(?? IPC pending ??)?
//! - **????**:mac ? `https://im.x8fde.com/app/latest-mac.json`(?? `version` = mac ???)?
//!   Windows ? `updater.rs` ???? `latest.json` ?**?? version**(? updater.rs ?
//!   `.get("version")`),?? mac ??????? latest.json ??? version,?? Windows
//!   ???? windows-x86_64 ?????? ? ?????? ? ??????
//!   ???? + ?? version,???????
//! - **??????**:???? `tauri.macos.conf.json`(Tauri v2 ?? mac ?????????,
//!   ? `tauri.linux.conf.json` ??),Windows ? `tauri.conf.json` ???????
//! - ????:`.app.tar.gz`(?? `BangXin.app`),? CI ? dmg ? `tar` ??;???**??**
//!   ? `tauri signer sign` ?(?? `keys/xim.key` ??? CI ?)?
//!
//! ## 2026-11-04 ?8 ?:??????????
//! ??:?mac ?????????,?????????????????,?????? im ?
//! ????,???,????????????,????????????
//!
//! ???:??? 60s ?? ? ???? ? ?? `download_and_install` ? ?? .app ?
//! ??? AppleScript ?????????????????????????????
//!
//! ??????(`stage`):
//! ```text
//! idle ??check??> available ?????????????> downloading ??> installing ??> started(??)
//!   ^                 ?                                    ?
//!   ??????????????                                    ???????> failed ??(?????)???
//! ```
//! - **???????**:`probe()` ?? check,???????? `available`,
//!   ?? emit `x8-upd-ask`;??(IM ???)????,????????? `mac_self_update`?
//! - **??**:`download_and_install` ? on_chunk ????????????,??? 800ms
//!   ?? `mac_upd_status`(**??????**--???? IPC ?????),??
//!   stage/got/total ???? `onAutoUpdProg` ?????? + ????????
//! - **???**:`mac_upd_snooze(hours)` ???? + ????????,???????
//!   ?????????????:tauri-plugin-updater ? download_and_install ?? abort?
//! - **????**:??????????(< 1.6.54)???? UI ??,?????????
//!   ?????? `needs_confirm()` ?????:< 1.6.54 ?????????(????),
//!   >= 1.6.54 ???????????????
//!
//! ## ????
//! - ?? 60s ???,??? 15 ????;????????
//! - ???? ? `mac_self_update` ???? `accepted`,??????????

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// ???????(?)???????????????
const FIRST_CHECK_SECS: u64 = 60;
/// ????(?)?
const RECHECK_SECS: u64 = 900;
/// ?????,??????????(? `needs_confirm`)?
const CONFIRM_SINCE: &str = "1.6.54";
/// ??????????????
static BUSY: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------------------
// 2026-11-04 Linux ????(AppImage)
// Linux ????? `app.updater()` ??:???? `APPIMAGE` ????,? extracted path
// ???? AppImage ??,???? tar ???? `.AppImage` ??????(??????)?
// ??:
//   - **?? AppImage ?**?????(deb/rpm ??? /usr/bin/x8im,??? root);
//   - deb/rpm ?? main.rs ? `linux_self_update`(pkexec ???????);
//   - ???? CI ? AppImage ?? `.AppImage.tar.gz`(build-linux.yml ? Collect artifacts),
//     ????????,????? `latest.json` ? `platforms.linux-*` ??
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// ????(???? `mac_upd_status` ??)
// ---------------------------------------------------------------------------
#[derive(Clone, Default)]
#[allow(dead_code)]
struct UpdSt {
    /// idle | available | downloading | installing | started | failed
    stage: String,
    ver: String,
    cur: String,
    got: u64,
    total: u64,
    err: String,
    /// ??????:?????????????????
    snooze_ver: String,
    snooze_until: i64,
}

#[allow(dead_code)]
fn state() -> &'static Mutex<UpdSt> {
    static S: OnceLock<Mutex<UpdSt>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(UpdSt {
            stage: "idle".to_string(),
            ..Default::default()
        })
    })
}

#[allow(dead_code)]
fn st_get() -> UpdSt {
    state().lock().map(|g| g.clone()).unwrap_or_default()
}

#[allow(dead_code)]
fn st_set(f: impl FnOnce(&mut UpdSt)) {
    if let Ok(mut g) = state().lock() {
        f(&mut g);
    }
}

#[allow(dead_code)]
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[allow(dead_code)]
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// ???????:a >= b??????? 0 ??(??????????????)?
#[allow(dead_code)]
fn ver_ge(a: &str, b: &str) -> bool {
    let pa: Vec<i32> = a.split('.').map(|x| x.trim().parse().unwrap_or(0)).collect();
    let pb: Vec<i32> = b.split('.').map(|x| x.trim().parse().unwrap_or(0)).collect();
    for i in 0..pa.len().max(pb.len()) {
        let x = *pa.get(i).unwrap_or(&0);
        let y = *pb.get(i).unwrap_or(&0);
        if x != y {
            return x > y;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// ???????:mac ?? Windows ?? ProgramData ??,????????
// ---------------------------------------------------------------------------
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn mac_log_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    #[cfg(target_os = "macos")]
    let dir = std::path::PathBuf::from(home)
        .join("Library")
        .join("Logs")
        .join("BangXin");
    #[cfg(target_os = "linux")]
    let dir = std::path::PathBuf::from(home)
        .join(".local")
        .join("state")
        .join("BangXin");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("update.log"))
}

/// ??????????(??????,??????????????)
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn snooze_file() -> Option<std::path::PathBuf> {
    mac_log_path().and_then(|p| p.parent().map(|d| d.join("update-snooze.txt")))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn load_snooze() {
    let Some(p) = snooze_file() else { return };
    let Ok(txt) = std::fs::read_to_string(&p) else {
        return;
    };
    // ??:<version>|<unix_secs>
    let mut it = txt.trim().splitn(2, '|');
    let (Some(v), Some(t)) = (it.next(), it.next()) else {
        return;
    };
    let Ok(until) = t.trim().parse::<i64>() else {
        return;
    };
    if until > now_secs() {
        let ver = v.trim().to_string();
        st_set(|s| {
            s.snooze_ver = ver;
            s.snooze_until = until;
        });
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn save_snooze(ver: &str, until: i64) {
    let Some(p) = snooze_file() else { return };
    let _ = std::fs::write(&p, format!("{ver}|{until}"));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn mac_log(msg: &str) {
    use std::io::Write;
    let line = format!("[{}] {msg}\n", now_secs());
    if let Some(p) = mac_log_path() {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
            let _ = f.write_all(line.as_bytes());
        }
    }
    eprintln!("{line}");
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn mac_log(_msg: &str) {}

// ---------------------------------------------------------------------------
// ??:????(x8-upd-ask)+ ??(x8-upd-stage,???? Windows ??)
// ---------------------------------------------------------------------------
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn emit_ask(app: &tauri::AppHandle, ver: &str, cur: &str) {
    use tauri::Emitter;
    let _ = app.emit(
        "x8-upd-ask",
        serde_json::json!({ "ver": ver, "cur": cur }),
    );
    mac_log(&format!("[upd] ???? v{ver}(?? v{cur}),??????"));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn emit_stage(app: &tauri::AppHandle, stage: &str, got: u64, total: u64, err: &str) {
    use tauri::Emitter;
    let mut payload = serde_json::json!({ "stage": stage, "got": got, "total": total });
    if !err.is_empty() {
        payload["err"] = serde_json::Value::String(err.to_string());
    }
    let _ = app.emit("x8-upd-stage", payload);
}

// ---------------------------------------------------------------------------
// ???:???,???
// ---------------------------------------------------------------------------

/// 构造升级器：禁用系统代理（Linux AppImage 通道；macOS 2026-12-23 起已改 curl + mac.sh，
/// 完全绕开 reqwest，见下方 mac_latest_ver / mac_run_install）。
/// 2026-12-21：开着系统代理/代理软件时，reqwest 的 check/download 会卡在代理上
/// 且无超时，导致 BUSY 永久占用、升级无任何反应；升级直连我们自己的服务器即可。
#[cfg(target_os = "linux")]
fn build_updater(app: &tauri::AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    use tauri_plugin_updater::UpdaterExt;
    let manifest = crate::server_config::get().latest_json();

/// ?? `true` = ??????? `available`(? emit `x8-upd-ask`)?
/// ?????:???????
/// 2026-12-21:macOS ???????/?????,reqwest ? check/download ??????
/// ????,?? BUSY ????????????;???????????????
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn build_updater(app: &tauri::AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    use tauri_plugin_updater::UpdaterExt;
    app.updater_builder()
        .no_proxy()
        .build()
        .map_err(|e| format!("?????????: {e}"))
}

/// 带硬超时的 check：底层 reqwest 若卡在同步阻塞调用里，tokio timeout 无法打断，
/// 因此在独立线程里跑 check，调用方最多等 secs+5 秒一定返回。
#[cfg(target_os = "linux")]

/// ????? check:?? reqwest ??????????,tokio timeout ????,
/// ????????? check,?????? secs+5 ??????
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn check_with_timeout(
    app: &tauri::AppHandle,
    secs: u64,
) -> Result<Option<tauri_plugin_updater::Update>, String> {
    let updater = build_updater(app)?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let r = tauri::async_runtime::block_on(tokio::time::timeout(
            std::time::Duration::from_secs(secs),
            updater.check(),
        ));
        let _ = tx.send(r);
    });
    match rx.recv_timeout(std::time::Duration::from_secs(secs + 5)) {
        Ok(Ok(Ok(v))) => Ok(v),
        Ok(Ok(Err(e))) => Err(format!("??????: {e}")),
        Ok(Err(_)) => Err(format!("??????({secs} ????)")),
        Err(_) => Err(format!("??????({secs} ????)")),
    }
}

/// 用 /usr/bin/curl 直连升级清单拿 mac 版本号（--noproxy '*' 绕开系统代理）。
/// 2026-12-23：reqwest 在 macOS 上被系统代理/网络栈卡住时会秒报「检查更新超时（20 秒无响应）」，
/// 用户点「立即更新」反复失败且老客户端自己升不上去；curl 是系统自带二进制，与 mac.sh 同源。
#[cfg(target_os = "macos")]
fn mac_latest_ver() -> Result<String, String> {
    let url = crate::server_config::get().mac_latest_json();
    let out = std::process::Command::new("/usr/bin/curl")
        .args([
            "-fsSL",
            "--noproxy",
            "*",
            "--connect-timeout",
            "8",
            "--max-time",
            "20",
            &url,
        ])
        .output()
        .map_err(|e| format!("检查更新启动失败: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!(
            "检查更新失败: {}",
            if stderr.is_empty() {
                format!("curl 退出码 {:?}", out.status.code())
            } else {
                stderr
            }
        ));
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let j: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("升级清单解析失败: {e}"))?;
    let ver = j
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if ver.is_empty() {
        return Err("升级清单缺少 version 字段".to_string());
    }
    Ok(ver)
}

/// 拿到远端版本号后的公共裁决：同版/旧版一律忽略，稍后提醒期内不打扰，否则进入 available。
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn probe_ver(app: &tauri::AppHandle, ver: &str, cur: &str) -> Result<bool, String> {
    // 2026-12-17：兜底拦截「不高于当前版本」的新版（同版/旧版绝不能再提示升级）
    if !ver_ge(ver, cur) {

/// mac ?? probe:curl ? latest-mac.json ???(?? reqwest)?
#[cfg(target_os = "macos")]
fn probe(app: &tauri::AppHandle) -> Result<bool, String> {
    let out = std::process::Command::new("/usr/bin/curl")
        .arg("-fsS")
        .arg("--max-time")
        .arg("15")
        .arg("https://im.x8fde.com/app/latest-mac.json")
        .output();
    let cur = app.package_info().version.to_string();
    let txt = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        Ok(o) => return Err(format!("??????: http {}", o.status)),
        Err(e) => return Err(format!("??????: {e}")),
    };
    // ????? version
    let ver = txt.split("\"version\"").nth(1).and_then(|s| {
        s.trim_start_matches(':')
            .trim()
            .trim_matches('"')
            .split('"')
            .next()
            .map(|x| x.to_string())
    }).unwrap_or_default();
    if ver.is_empty() {
        return Err("??? version ??".to_string());
    }
    if ver_ge(&cur, &ver) {
        st_set(|s| if s.stage == "available" { s.stage = "idle".to_string(); s.ver.clear(); });
        mac_log(&format!("[upd] curl ???? v{cur}"));
        return Ok(false);
    }
    let s = st_get();
    if s.snooze_until > now_secs() && s.snooze_ver == ver { return Ok(false); }
    let already = s.stage == "available" && s.ver == ver;
    st_set(|t| {
        t.stage = "available".to_string();
        t.ver = ver.clone();
        t.cur = cur.clone();
        t.got = 0; t.total = 0; t.err.clear();
    });
    if !already { emit_ask(app, &ver, &cur); }
    Ok(true)
}

#[cfg(target_os = "linux")]
fn probe(app: &tauri::AppHandle) -> Result<bool, String> {
    let found = check_with_timeout(app, 20)?;
    let cur = app.package_info().version.to_string();
    let Some(update) = found else {
        // ?? idle:?????????????(??????),?????????
        st_set(|s| {
            if s.stage == "available" || s.stage == "idle" {
                s.stage = "idle".to_string();
                s.ver.clear();
                s.got = 0;
                s.total = 0;
            }
        });
        mac_log("[mac-upd] ??????");
        return Ok(false);
    };
    let ver = update.version.clone();
    // 2026-12-17:????????????????(??/??????????)
    if ver_ge(&cur, &ver) {
        st_set(|s| {
            if s.stage == "available" || s.stage == "idle" {
                s.stage = "idle".to_string();
                s.ver.clear();
                s.got = 0;
                s.total = 0;
            }
        });
        mac_log(&format!("[upd] ???????????? v{ver}(?? v{cur})"));
        return Ok(false);
    }
    // ???????????????????? ?????????
    let s = st_get();
    if s.snooze_until > now_secs() && s.snooze_ver == ver {
        mac_log(&format!("[upd] v{ver} ???????,??"));
        return Ok(false);
    }
    let already = s.stage == "available" && s.ver == ver;
    st_set(|t| {
        t.stage = "available".to_string();
        t.ver = ver.to_string();
        t.cur = cur.to_string();
        t.got = 0;
        t.total = 0;
        t.err.clear();
    });
    if !already {
        emit_ask(app, ver, cur);
    }
    Ok(true)
}

/// 返回 `true` = 发现新版并进入 `available`（已 emit `x8-upd-ask`）。Linux AppImage 通道。
#[cfg(target_os = "linux")]
fn probe(app: &tauri::AppHandle) -> Result<bool, String> {
    let found = check_with_timeout(app, 20)?;
    let cur = app.package_info().version.to_string();
    let Some(update) = found else {
        // 回到 idle：之前提示过的版本已经装上了（或服务器收回），前端据此收起确认条
        st_set(|s| {
            if s.stage == "available" || s.stage == "idle" {
                s.stage = "idle".to_string();
                s.ver.clear();
                s.got = 0;
                s.total = 0;
            }
        });
        mac_log("[mac-upd] 已是最新版本");
        return Ok(false);
    };
    probe_ver(app, &update.version, &cur)
}

/// macOS 版：curl 直连 latest-mac.json，只检查、不安装。
#[cfg(target_os = "macos")]
fn probe(app: &tauri::AppHandle) -> Result<bool, String> {
    let ver = mac_latest_ver()?;
    let cur = app.package_info().version.to_string();
    probe_ver(app, &ver, &cur)
}

// ---------------------------------------------------------------------------
// ???:????? ? ?? ? ?? ? ????
// ---------------------------------------------------------------------------

/// 返回安装成功的版本号；`"no-update"` = 复查时已无新版（服务器刚对齐）。Linux AppImage 通道。

/// macOS:2026-12-23 ?? curl + mac.sh ?? reqwest ???
/// reqwest ??? mac ? check/download ????(???????,? reqwest ???),
/// ??? curl 0.05s ??mac.sh ??????+????? spawn mac.sh,app ????,
/// mac.sh detached ?????ditto ???open ???
#[cfg(target_os = "macos")]
fn run_install(app: &tauri::AppHandle) -> Result<String, String> {
    st_set(|s| {
        s.stage = "downloading".to_string();
        s.err.clear();
    });
    emit_stage(app, "downloading", 0, 0, "");
    mac_log("[upd] ? curl + mac.sh ??(?? reqwest ??)");

    use std::process::Stdio;
    // nohup + & ?? app ???:app ?? exit ?,mac.sh ??????????open ??
    let child = std::process::Command::new("/bin/bash")
        .arg("-c")
        .arg("nohup bash -c 'curl -fsSL --max-time 600 https://im.x8fde.com/app/mac.sh | bash' >/dev/null 2>&1 &")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    match child {
        Ok(_) => {
            st_set(|s| s.stage = "installing".to_string());
            emit_stage(app, "installing", 0, 0, "");
            mac_log("[upd] mac.sh ???,app ?????????????");
            Ok("macsh-started".to_string())
        }
        Err(e) => {
            let msg = format!("????????: {e}");
            st_set(|s| {
                s.stage = "failed".to_string();
                s.err = msg.clone();
            });
            emit_stage(app, "failed", 0, 0, &msg);
            mac_log(&format!("[upd] {msg}"));
            Err(msg)
        }
    }
}

/// Linux:??? reqwest ??(AppImage ???,?????)?
/// ??????????;`"no-update"` = ???????(??????)?
#[cfg(target_os = "linux")]
fn run_install(app: &tauri::AppHandle) -> Result<String, String> {
    let cur = app.package_info().version.to_string();
    let found = match check_with_timeout(app, 20) {
        Ok(v) => v,
        Err(msg) => {
            // 2026-12-21:????????? failed + emit + ??,???? return
            st_set(|s| {
                s.stage = "failed".to_string();
                s.err = msg.clone();
            });
            emit_stage(app, "failed", 0, 0, &msg);
            mac_log(&format!("[upd] {msg}"));
            return Err(msg);
        }
    };
    let Some(update) = found else {
        st_set(|s| {
            s.stage = "idle".to_string();
            s.ver.clear();
        });
        mac_log("[upd] ??????,????");
        return Ok("no-update".to_string());
    };
    let ver = update.version.clone();
    if ver_ge(&cur, &ver) {
        st_set(|s| {
            s.stage = "idle".to_string();
            s.ver.clear();
        });
        mac_log(&format!("[upd] ??????(v{ver} ????? v{cur})"));
        return Ok("no-update".to_string());
    }
    mac_log(&format!("[upd] ???? v{ver}({})", update.download_url));

    st_set(|s| {
        s.stage = "downloading".to_string();
        s.ver = ver.clone();
        s.got = 0;
        s.total = 0;
        s.err.clear();
    });
    emit_stage(app, "downloading", 0, 0, "");

    let a_chunk = app.clone();
    let a_done = app.clone();
    let mut got: u64 = 0;
    let mut total: u64 = 0;
    let mut last_emit: u64 = 0;
    let mut last_logged: u64 = 0;

    // ????? minisign ??(pubkey ?? tauri.conf.json ? plugins.updater.pubkey),
    // ?????????????? app;??? APFS ? renamex_np ????,
    // ????????????? AppleScript ???????(**????????**,
    // ??????????????????)?
    // 2026-12-21:??????? 15 ?????(???????,?????????
    // ?????BUSY ????,??????????????? busy)???????
    // ?????????????,?????
    let dl = tauri::async_runtime::block_on(tokio::time::timeout(
        std::time::Duration::from_secs(900),
        update.download(
            move |chunk, len| {
                got += chunk as u64;
                if let Some(l) = len {
                    total = l;
                }
                // ??:400ms ??,??? chunk ?????(???/?)
                let now = now_millis();
                if now.saturating_sub(last_emit) >= 400 || (total > 0 && got >= total) {
                    last_emit = now;
                    st_set(|s| {
                        s.got = got;
                        s.total = total;
                    });
                    emit_stage(&a_chunk, "downloading", got, total, "");
                    if now.saturating_sub(last_logged) >= 4000 {
                        last_logged = now;
                        mac_log(&format!("[upd] ???? {got}/{total}"));
                    }
                }
            },
            move || {
                // ???? ? ????(???????????,??????????)
                st_set(|s| s.stage = "installing".to_string());
                emit_stage(&a_done, "downloaded", 0, 0, "");
                mac_log("[upd] ????,????");
            },
        ),
    ));
    let res: Result<(), String> = match dl {
        Err(_) => Err("????(15 ?????)".to_string()),
        Ok(Err(e)) => Err(format!("????: {e}")),
        Ok(Ok(bytes)) => update.install(bytes).map_err(|e| format!("????: {e}")),
    };

    match res {
        Ok(()) => {
            st_set(|s| s.stage = "started".to_string());
            emit_stage(app, "started", 0, 0, "");
            mac_log(&format!("[upd] ???? v{ver}"));
            Ok(ver)
        }
        Err(e) => {
            let msg = format!("??/????: {e}");
            st_set(|s| {
                s.stage = "failed".to_string();
                s.err = msg.clone();
            });
            emit_stage(app, "failed", 0, 0, &msg);
            mac_log(&format!("[upd] {msg}"));
            Err(msg)
        }
    }
}

/// macOS 版：curl + mac.sh 后台替换（2026-12-23 起与线上 CI 1.7.73 对齐）。
/// 完全绕开 reqwest / tauri-plugin-updater 的下载与验签（系统代理下会卡死），
/// 由 mac.sh 下载 dmg、校验版本、替换 .app、拉起新版；详细日志落
/// ~/Library/Logs/BangXin/mac-sh.log。正常路径直接 exit(0)，由 mac.sh 负责重启新版。
#[cfg(target_os = "macos")]
fn run_install(app: &tauri::AppHandle) -> Result<String, String> {
    use std::process::Stdio;
    let cur = app.package_info().version.to_string();
    let ver = match mac_latest_ver() {
        Ok(v) => v,
        Err(msg) => {
            st_set(|s| {
                s.stage = "failed".to_string();
                s.err = msg.clone();
            });
            emit_stage(app, "failed", 0, 0, &msg);
            mac_log(&format!("[upd] {msg}"));
            return Err(msg);
        }
    };
    if !ver_ge(&ver, &cur) {
        st_set(|s| {
            s.stage = "idle".to_string();
            s.ver.clear();
        });
        mac_log("[upd] 复查已无新版，本轮结束");
        return Ok("no-update".to_string());
    }
    mac_log(&format!("[upd] 切换 curl + mac.sh 后台升级 v{ver}（当前 v{cur}）"));
    st_set(|s| {
        s.stage = "installing".to_string();
        s.ver = ver.clone();
        s.cur = cur.clone();
        s.got = 0;
        s.total = 0;
        s.err.clear();
    });
    emit_stage(app, "installing", 0, 0, "");

    let server = crate::server_config::get().server.trim_end_matches('/').to_string();
    let sh_url = format!("{server}/app/mac.sh");
    let script = format!(
        "nohup bash -c \"curl -fsSL --noproxy '*' --max-time 600 '{sh_url}' \
         | X8_SERVER='{server}' bash\" >/dev/null 2>&1 &"
    );
    let spawned = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(&script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(_) => {
            mac_log(&format!("[upd] 已触发后台升级：{script}"));
            // 让旧进程立刻退出，避免 mac.sh 等待旧进程退出，也避免替换时文件占用
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::process::exit(0);
        }
        Err(e) => {
            let msg = format!("启动后台升级失败: {e}");
            st_set(|s| {
                s.stage = "failed".to_string();
                s.err = msg.clone();
            });
            emit_stage(app, "failed", 0, 0, &msg);
            mac_log(&format!("[upd] {msg}"));
            Err(msg)
        }
    }
}

// ---------------------------------------------------------------------------
// ??:macOS ??? open ?? .app,?? exec ????? LaunchServices ???
// (dock ??????Bundle identifier ????);Linux ????? `setsid` ??
// APPIMAGE(??? exe)??,???????????
// ---------------------------------------------------------------------------
#[cfg(target_os = "macos")]
#[allow(dead_code)]
fn restart_app() {
    use std::process::Stdio;
    // /Applications/BangXin.app/Contents/MacOS/BangXin ? ?????? .app ?
    let app_path = std::env::current_exe().ok().and_then(|p| {
        p.parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .map(|p| p.to_string_lossy().to_string())
    });
    if let Some(ap) = app_path {
        let quoted = ap.replace('\'', "'\\''");
        // ?????:??? exit(0) ??????(? Linux ? setsid/nohup ??)
        let _ = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(format!("sleep 2; /usr/bin/open '{quoted}'"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        mac_log(&format!("[upd] ?????:open '{ap}'"));
    } else {
        mac_log("[upd] ??????????,??????,????????");
    }
    std::process::exit(0);
}

#[cfg(target_os = "linux")]
fn restart_app() {
    use std::process::Stdio;
    // AppImage ????? APPIMAGE ???????(?? /tmp/.mount_* ????)
    let exe = std::env::var("APPIMAGE")
        .ok()
        .filter(|p| std::path::Path::new(p).is_file())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "x8im".to_string());
    let quoted = exe.replace('\'', "'\\''");
    let _ = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(format!(
            "sleep 3; (command -v setsid >/dev/null && setsid '{quoted}' || nohup '{quoted}') \
             >/dev/null 2>&1 &"
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    mac_log(&format!("[linux-upd] ?????:{exe}"));
    std::process::exit(0);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[allow(dead_code)]
fn restart_app() {}

// ---------------------------------------------------------------------------
// ????(?? fn -- ???? async ??? IPC ??? pending)
// ---------------------------------------------------------------------------

/// ????? ???????????;??????????
/// Linux ??? AppImage ??????(???? `not-appimage`,????
/// `linux_self_update` ? pkexec ? deb/rpm)?
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tauri::command]
pub fn mac_self_update(app: tauri::AppHandle) -> Result<String, String> {
    if crate::server_config::is_stage() {
        return Err("预发（stage）客户端不参与自动升级".to_string());
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("APPIMAGE").is_none() {
        return Ok("not-appimage".to_string());
    }
    if BUSY.swap(true, Ordering::SeqCst) {
        return Ok("busy".to_string());
    }
    // ??????? ? ????????,??????????????
    st_set(|s| {
        s.snooze_ver.clear();
        s.snooze_until = 0;
    });
    save_snooze("", 0);
    mac_log("[??] mac_self_update(?????)");
    let handle = app.clone();
    // ?? ?????????? ():???? exit ??(?? !),Rust 2024 ? never-type
    //    fallback ????? (),????? dependency_on_unit_never_type_fallback?
    std::thread::spawn::<_, ()>(move || {
        // 2026-12-21:? catch_unwind ??,???? panic ????? BUSY,
        // ?????????????????? busy ?????
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_install(&handle)));
        match r {
            Ok(Ok(ver)) if ver == "macsh-started" => {
                // mac:curl+mac.sh ???,app ????? mac.sh ???????
                std::process::exit(0);
            }
            Ok(Ok(ver)) if ver != "no-update" => {
                // ?????? ? ??(??????,busy ????)
                restart_app();
            }
            Ok(Ok(_)) => {
                BUSY.store(false, Ordering::SeqCst);
            }
            Ok(Err(_e)) => {
                // ?????????? emit,?? updFloatShow('failed') ???;
                // ?????? BUSY,???????
                BUSY.store(false, Ordering::SeqCst);
            }
            Err(_) => {
                let msg = "????????".to_string();
                st_set(|s| {
                    s.stage = "failed".to_string();
                    s.err = msg.clone();
                });
                emit_stage(&handle, "failed", 0, 0, &msg);
                mac_log("[upd] ???? panic,??? BUSY");
                BUSY.store(false, Ordering::SeqCst);
            }
        }
    });
    Ok("accepted".to_string())
}

/// ? mac/linux ??:?????????,? generate_handler! ?????????
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[tauri::command]
pub fn mac_self_update(_app: tauri::AppHandle) -> Result<String, String> {
    Ok("mac_self_update: not supported on this platform".to_string())
}

/// ????(JSON ???)???? 800ms ????,**???????**:
/// ???? event/async IPC ?????,??????????????
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tauri::command]
pub fn mac_upd_status(app: tauri::AppHandle) -> String {
    let s = st_get();
    let cur = if s.cur.is_empty() {
        app.package_info().version.to_string()
    } else {
        s.cur.clone()
    };
    let stage = if s.stage.is_empty() {
        "idle".to_string()
    } else {
        s.stage.clone()
    };
    serde_json::json!({
        "stage": stage,
        "ver": s.ver,
        "cur": cur,
        "got": s.got,
        "total": s.total,
        "err": s.err,
        "busy": BUSY.load(Ordering::SeqCst),
        // ??????????:????(< CONFIRM_SINCE)???? UI,??????
        "needConfirm": ver_ge(&cur, CONFIRM_SINCE),
        "snoozeUntil": s.snooze_until,
    })
    .to_string()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[tauri::command]
pub fn mac_upd_status(_app: tauri::AppHandle) -> String {
    "{\"stage\":\"idle\",\"unsupported\":true}".to_string()
}

/// ??????????hours ?? 2 ??,???? 2 ????????
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tauri::command]
pub fn mac_upd_snooze(app: tauri::AppHandle, hours: Option<u32>) {
    let h = hours.unwrap_or(2).clamp(1, 24) as i64;
    let until = now_secs() + h * 3600;
    let ver = st_get().ver;
    st_set(|s| {
        s.snooze_ver = ver.clone();
        s.snooze_until = until;
        if s.stage == "available" {
            s.stage = "idle".to_string();
        }
    });
    let _ = save_snooze(&ver, until);
    mac_log(&format!("[??] mac_upd_snooze v{ver} {h}h(? unix {until})"));
    emit_stage(&app, "snoozed", 0, 0, "");
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[tauri::command]
pub fn mac_upd_snooze(_app: tauri::AppHandle, _hours: Option<u32>) {}

// ---------------------------------------------------------------------------
// ???:???? + ????(???????;?????????)
// ---------------------------------------------------------------------------

/// ??????????????? + ??????
/// false = ????(< 1.6.54):???????/?? UI,??????????????,
/// ????????????(????);true = ???????
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn needs_confirm(app: &tauri::AppHandle) -> bool {
    ver_ge(&app.package_info().version.to_string(), CONFIRM_SINCE)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn spawn_scheduler(app: tauri::AppHandle) {
    use std::time::Duration;
    // Linux:?? AppImage ?????;deb/rpm ??????(?? /usr/bin/x8im ? root,
    // ? 15 ???????????),???????????? pkexec?
    #[cfg(target_os = "linux")]
    if std::env::var_os("APPIMAGE").is_none() {
        mac_log("[linux-upd] ? AppImage ??,??????????");
        return;
    }
    load_snooze();
    std::thread::spawn::<_, ()>(move || {
        std::thread::sleep(Duration::from_secs(FIRST_CHECK_SECS));
        loop {
            if !BUSY.load(Ordering::SeqCst) {
                if needs_confirm(&app) {
                    // ???:???????,?????????? mac_self_update
                    if let Err(e) = probe(&app) {
                        mac_log(&format!("[upd] ????:{e}"));
                    }
                } else {
                    // ????:?????(???),??? < 1.6.54 ???
                    mac_log("[upd] ????(< 1.6.54):????????");
                    let _ = mac_self_update(app.clone());
                }
            }
            std::thread::sleep(Duration::from_secs(RECHECK_SECS));
        }
    });
    mac_log(&format!(
        "[upd] ??????:{FIRST_CHECK_SECS}s ??,??? {RECHECK_SECS}s ??(???)"
    ));
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn spawn_scheduler(_app: tauri::AppHandle) {}
