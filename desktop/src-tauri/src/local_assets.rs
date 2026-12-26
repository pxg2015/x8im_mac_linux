// 邦信 · 本地前端资源托管（Windows / WebView2）
//
// 目标：主窗仍加载 https://im.x8fde.com/app/（origin 不变），/app/* 下的前端静态文件改由
//      本地目录直接响应，做到「平时只传数据」；网络不可用时界面仍能起（数据请求由前端提示）。
//
// 为什么保持 origin 不变：
//  - token 存在 localStorage（绑定 https://im.x8fde.com），换 origin 等于全员重登；
//  - /api 相对路径、SSO 回跳、Cookie、capabilities/remote.json 的 80+ 命令白名单全部不受影响；
//  - 无需后端放开 CORS，无需 IM 长连接代理。
//
// 本地目录：
//  1) X8_LOCAL_ASSETS_DIR=<含 index.html 的绝对目录>（调试/真机验证用，优先级最高）
//  2) %LOCALAPPDATA%\<identifier>\fe\<ver>\（由 fe_update.rs 后台热更落盘，active.txt 指向生效版本）
//
// 命中规则：本地存在同名文件才响应，否则一律放行网络。
//  - vite 产物带 hash，服务器换版后 index.html 引用新 hash，本地旧文件不会误命中；
//  - version.json / latest*.json / 安装包类文件强制走网络，保证升级检测与下载不受本地影响。
//
// kill switch：两个目录都不存在时整个模块 return，行为与改造前逐字节一致；
//              回滚 = 删掉 %LOCALAPPDATA%\<identifier>\fe 目录，或设置 X8_FE_LOCAL=0。

use std::path::PathBuf;
use tauri::{Manager, Runtime};
use webview2_com::{
    take_pwstr, Microsoft::Web::WebView2::Win32::*, WebResourceRequestedEventHandler,
};
use windows::{
    core::{HSTRING, PWSTR},
    Win32::UI::Shell::SHCreateMemStream,
};

fn app_base() -> String {
    format!("{}/", crate::server_config::get().app.trim_end_matches('/'))
}
const MAX_BYTES: usize = 8 * 1024 * 1024;

/// 本地根目录：环境变量 > 热更生效目录；都不存在返回 None（不激活）。
fn active_root<R: Runtime>(app: &tauri::AppHandle<R>) -> Option<PathBuf> {
    if std::env::var("X8_FE_LOCAL").map(|v| v == "0").unwrap_or(false) {
        return None;
    }
    if let Ok(p) = std::env::var("X8_LOCAL_ASSETS_DIR") {
        let d = PathBuf::from(p);
        if d.join("index.html").is_file() {
            return Some(d);
        }
    }
    let fe = app.path().app_local_data_dir().ok()?.join("fe");
    let ver = std::fs::read_to_string(fe.join("active.txt")).ok()?;
    let ver = ver.trim();
    if ver.is_empty()
        || ver.len() > 40
        || !ver
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_')
    {
        return None;
    }
    let d = fe.join(ver);
    if d.join("index.html").is_file() {
        Some(d)
    } else {
        None
    }
}

fn mime_of(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "map" => "application/json; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wasm" => "application/wasm",
        _ => return None,
    })
}

/// 升级检测 / 安装包类文件永不走本地，避免本地旧副本吃掉升级入口。
fn force_network(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    if matches!(lower.as_str(), "version.json" | "latest.json" | "latest-mac.json") {
        return true;
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    matches!(
        ext,
        "zip" | "gz" | "exe" | "msi" | "dmg" | "deb" | "rpm" | "appimage" | "sig"
    )
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 2 >= b.len() {
                return None;
            }
            let h = std::str::from_utf8(&b[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// URI 路径 → 本地相对路径。任何可疑输入返回 None（放行网络）。
fn rel_path(uri: &str) -> Option<String> {
    let base = app_base();
    let rest = uri.strip_prefix(&base)?;
    let rest = rest.split(['?', '#']).next()?;
    let rest = percent_decode(rest)?;
    let mut segs: Vec<&str> = Vec::new();
    for seg in rest.trim_matches('/').split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".."
            || seg.contains('\\')
            || seg.contains(':')
            || !seg.bytes().all(|b| {
                b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-' || b == b'@'
            })
        {
            return None;
        }
        segs.push(seg);
    }
    if segs.is_empty() || !segs.last()?.contains('.') {
        // 目录请求（/app/）→ index.html
        if segs.iter().any(|s| s.contains('.')) {
            return None;
        }
        segs.push("index.html");
    }
    let rel = segs.join("/");
    if force_network(&rel) {
        return None;
    }
    mime_of(&rel)?;
    Some(rel)
}

pub fn install<R: Runtime>(app: &tauri::AppHandle<R>) {
    let Some(win) = app.get_webview_window("main") else {
        crate::fe_update::log("[x8][local-fe] main 窗口未找到，跳过（走网络）");
        return;
    };
    install_win(app, &win);
}

/// 对指定窗口挂本地热更资源托管（2026-12-25 独立会议子窗口复用同一版界面）
pub fn install_win<R: Runtime>(app: &tauri::AppHandle<R>, win: &tauri::WebviewWindow<R>) {
    if active_root(app).is_none() {
        crate::fe_update::log("[x8][local-fe] 未启用本地资源（走网络）");
        return;
    }
    let root_log = active_root(app);
    let app_for_handler = app.clone();
    let ret = win.with_webview(move |w| unsafe {
        let controller = w.controller();
        let core = match controller.CoreWebView2() {
            Ok(c) => c,
            Err(e) => {
                crate::fe_update::log(&format!("[x8][local-fe] CoreWebView2 取不到: {e}（走网络）"));
                return;
            }
        };
        let env = w.environment();

        let filter = HSTRING::from(format!("{}*", app_base()));
        if let Err(e) = core.AddWebResourceRequestedFilter(
            &filter,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        ) {
            crate::fe_update::log(&format!("[x8][local-fe] 注册 filter 失败: {e}（走网络）"));
            return;
        }

        let mut token: i64 = 0;
        let r = core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()); };
                let req = args.Request()?;
                let mut raw = PWSTR::null();
                req.Uri(&mut raw)?;
                let uri = take_pwstr(raw);
                let Some(rel) = rel_path(&uri) else { return Ok(()); };
                let Some(root) = active_root(&app_for_handler) else {
                    return Ok(());
                };
                let path = root.join(&rel);
                let Ok(bytes) = std::fs::read(&path) else {
                    return Ok(()); // 本地没有该文件 → 放行网络
                };
                if bytes.len() > MAX_BYTES {
                    return Ok(());
                }
                let mime = mime_of(&rel).unwrap_or("application/octet-stream");
                // index.html 不缓存：热更后立即生效；带 hash 的静态资源长缓存
                let cache = if rel.ends_with("index.html") {
                    "no-cache, must-revalidate"
                } else {
                    "public, max-age=31536000, immutable"
                };
                let headers = HSTRING::from(format!(
                    "Content-Type: {mime}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\n",
                    bytes.len()
                ));
                let status = HSTRING::from("OK");
                let stream = SHCreateMemStream(Some(&bytes));
                let resp =
                    env.CreateWebResourceResponse(stream.as_ref(), 200, &status, &headers)?;
                args.SetResponse(&resp)?;
                crate::fe_update::log(&format!("[x8][local-fe] 命中 {rel} ({} B)", bytes.len()));
                Ok(())
            })),
            &mut token,
        );
        match r {
            Ok(()) => crate::fe_update::log(&format!("[x8][local-fe] 已启用 root={root_log:?} token={token}")),
            Err(e) => crate::fe_update::log(&format!("[x8][local-fe] 注册 handler 失败: {e}（走网络）")),
        }
    });
    if let Err(e) = ret {
        crate::fe_update::log(&format!("[x8][local-fe] with_webview 失败: {e}（走网络）"));
    }
}
