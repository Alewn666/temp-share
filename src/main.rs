//! 临时文件分享 —— 上传得链接，限时/限次，到期自动销毁。
//!
//! 路由（BASE_PATH 默认为空，线上部署可设 /share）：
//!   GET  /                  首页
//!   GET  /s/{id}            查看页
//!   POST /api/upload        multipart: file, expires(秒), max_downloads(0=不限), password(可选)
//!   GET  /api/info/{id}     文件信息（有密码时需 ?pwd=）
//!   GET  /d/{id}            下载（有密码时需 ?pwd=）， downloaded 次数用尽即销毁
//!   DELETE /api/file/{id}   凭 X-Delete-Token 提前删除
//!   GET  /health

use axum::{
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Multipart, Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    env,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

const HTML: &str = include_str!("../static/index.html");
const PBKDF2_ROUNDS: u32 = 100_000;
const ID_LEN: usize = 10;
const ALNUM: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";

struct Cfg {
    base_path: String,
    public_base: String,
    upload_token: String,
    max_file_bytes: u64,
    max_total_bytes: u64,
    max_expire_secs: i64,
    rate_upload: u32,
}

struct App {
    files_dir: PathBuf,
    tmp_dir: PathBuf,
    db_path: PathBuf,
    app_apk: PathBuf,
    cfg: Cfg,
    rates: Mutex<HashMap<String, RateRec>>,
}

struct RateRec {
    start: f64,
    count: u32,
}

type St = Arc<App>;

// ---------- 错误 ----------

struct E {
    code: StatusCode,
    msg: String,
}

impl E {
    fn new(code: u16, msg: impl Into<String>) -> Self {
        E {
            code: StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            msg: msg.into(),
        }
    }
}

impl IntoResponse for E {
    fn into_response(self) -> Response {
        (self.code, Json(json!({ "error": self.msg }))).into_response()
    }
}

// ---------- 小工具 ----------

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn now_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn random_bytes(n: usize) -> Vec<u8> {
    let mut rng = rand::thread_rng();
    (0..n).map(|_| rng.gen::<u8>()).collect()
}

fn gen_id() -> String {
    let mut rng = rand::thread_rng();
    (0..ID_LEN)
        .map(|_| ALNUM[rng.gen_range(0..ALNUM.len())] as char)
        .collect()
}

fn sha256_hex(s: &str) -> String {
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}

fn ct_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.as_bytes().ct_eq(b.as_bytes()).unwrap_u8() == 1
}

fn hash_pw(password: &str) -> (String, String) {
    use pbkdf2::pbkdf2_hmac;
    use sha2::Sha256 as S2;
    let salt = random_bytes(16);
    let mut out = [0u8; 32];
    pbkdf2_hmac::<S2>(password.as_bytes(), &salt, PBKDF2_ROUNDS, &mut out);
    (hex::encode(out), hex::encode(&salt))
}

fn check_pw(password: &str, salt_hex: &str, expected_hash: &str) -> bool {
    use pbkdf2::pbkdf2_hmac;
    use sha2::Sha256 as S2;
    if expected_hash.is_empty() || salt_hex.is_empty() {
        return false;
    }
    let salt = match hex::decode(salt_hex) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let mut out = [0u8; 32];
    pbkdf2_hmac::<S2>(password.as_bytes(), &salt, PBKDF2_ROUNDS, &mut out);
    let got = hex::encode(out);
    ct_eq(&got, expected_hash)
}

fn clean_name(s: &str) -> String {
    let base = s.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let out: String = if trimmed.is_empty() {
        "file".into()
    } else {
        trimmed.chars().take(120).collect()
    };
    if out.is_empty() {
        "file".into()
    } else {
        out
    }
}

/// RFC 5987 百分号编码（Content-Disposition filename*）
fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn is_trusted_proxy(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback() || v.is_private(),
        IpAddr::V6(v) => v.is_loopback(),
    }
}

fn client_ip(headers: &HeaderMap, peer: SocketAddr) -> String {
    if is_trusted_proxy(peer.ip()) {
        if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(first) = xff.split(',').next() {
                let ip = first.trim();
                if !ip.is_empty() {
                    return ip.to_string();
                }
            }
        }
    }
    peer.ip().to_string()
}

fn base_url(st: &St, headers: &HeaderMap) -> String {
    if !st.cfg.public_base.is_empty() {
        return st.cfg.public_base.trim_end_matches('/').to_string();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "localhost".to_string());
    let mut proto = "http";
    if let Some(v) = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) {
        if v.starts_with("https") {
            proto = "https";
        }
    }
    format!("{}://{}{}", proto, host, st.cfg.base_path)
}

// ---------- 存储 ----------

fn db(st: &St) -> Result<Connection, E> {
    let c = Connection::open(&st.db_path).map_err(|_| E::new(500, "数据库打不开"))?;
    let _ = c.busy_timeout(Duration::from_secs(15));
    let _ = c.execute_batch("PRAGMA synchronous=NORMAL;");
    Ok(c)
}

struct FileRow {
    id: String,
    name: String,
    size: i64,
    created_at: i64,
    expires_at: i64,
    max_downloads: i64,
    downloads: i64,
    pwd_hash: String,
    pwd_salt: String,
}

const ROW_COLS: &str = "id, name, size, created_at, expires_at, max_downloads, downloads, pwd_hash, pwd_salt";

fn row_from(r: &rusqlite::Row) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: r.get(0)?,
        name: r.get(1)?,
        size: r.get(2)?,
        created_at: r.get(3)?,
        expires_at: r.get(4)?,
        max_downloads: r.get(5)?,
        downloads: r.get(6)?,
        pwd_hash: r.get(7)?,
        pwd_salt: r.get(8)?,
    })
}

fn load_row(conn: &Connection, id: &str) -> Result<Option<FileRow>, E> {
    let sql = format!("SELECT {} FROM files WHERE id = ?1", ROW_COLS);
    conn.query_row(&sql, params![id], row_from)
        .optional()
        .map_err(|_| E::new(500, "数据库出错"))
}

fn drop_file(st: &St, conn: &Connection, id: &str) {
    let _ = conn.execute("DELETE FROM files WHERE id = ?1", params![id]);
    let _ = std::fs::remove_file(st.files_dir.join(id));
}

/// 校验存在性、过期、次数、密码；不合法返回对应错误
fn authorize(st: &St, conn: &Connection, id: &str, pwd: &str) -> Result<FileRow, E> {
    let row = match load_row(conn, id)? {
        Some(r) => r,
        None => return Err(E::new(404, "文件不存在或已被清理")),
    };
    if row.expires_at <= now_secs() {
        drop_file(st, conn, id);
        return Err(E::new(410, "链接已过期"));
    }
    if row.max_downloads > 0 && row.downloads >= row.max_downloads {
        drop_file(st, conn, id);
        return Err(E::new(410, "文件已被下载完"));
    }
    if !row.pwd_hash.is_empty() {
        if pwd.is_empty() {
            return Err(E::new(401, "需要密码"));
        }
        if !check_pw(pwd, &row.pwd_salt, &row.pwd_hash) {
            return Err(E::new(403, "密码不对"));
        }
    }
    Ok(row)
}

fn cleanup_expired(st: &St) -> usize {
    let conn = match db(st) {
        Ok(c) => c,
        Err(_) => return 0,
    };
    let now = now_secs();
    let mut ids: Vec<String> = Vec::new();
    {
        let sql = "SELECT id FROM files WHERE expires_at <= ?1 OR (max_downloads > 0 AND downloads >= max_downloads)";
        if let Ok(mut stmt) = conn.prepare(sql) {
            if let Ok(rows) = stmt.query_map(params![now], |r| r.get::<_, String>(0)) {
                ids = rows.filter_map(|r| r.ok()).collect();
            }
        }
    }
    for id in &ids {
        drop_file(st, &conn, id);
    }
    ids.len()
}

/// 启动时清理孤儿文件与残留临时文件
fn startup_cleanup(st: &St) {
    let conn = match db(st) {
        Ok(c) => c,
        Err(_) => return,
    };
    let mut known: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Ok(mut stmt) = conn.prepare("SELECT id FROM files") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            for id in rows.flatten() {
                known.insert(id);
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(&st.files_dir) {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            if !known.contains(&name) {
                let _ = std::fs::remove_file(ent.path());
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(&st.tmp_dir) {
        let cutoff = std::time::SystemTime::now() - Duration::from_secs(3600);
        for ent in rd.flatten() {
            if let Ok(md) = ent.metadata() {
                if md.modified().map(|m| m < cutoff).unwrap_or(false) {
                    let _ = std::fs::remove_file(ent.path());
                }
            }
        }
    }
}

// ---------- 限流 ----------

fn rate_ok(st: &St, ip: &str) -> bool {
    let mut m = st.rates.lock().unwrap();
    let now = now_f64();
    if m.len() > 20_000 {
        m.retain(|_, v| now - v.start < 3600.0);
    }
    let e = m.entry(ip.to_string()).or_insert(RateRec {
        start: now,
        count: 0,
    });
    if now - e.start > 3600.0 {
        e.start = now;
        e.count = 0;
    }
    if e.count >= st.cfg.rate_upload {
        return false;
    }
    e.count += 1;
    true
}

// ---------- 上传令牌 ----------

/// 上传与管理接口只接受带正确 X-Upload-Token 的请求（安卓 App 使用）
fn require_upload_token(st: &St, headers: &HeaderMap) -> Result<(), E> {
    if st.cfg.upload_token.is_empty() {
        return Err(E::new(403, "上传功能未启用（服务端未配置 UPLOAD_TOKEN）"));
    }
    let got = headers
        .get("x-upload-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if got.is_empty() || !ct_eq(got, &st.cfg.upload_token) {
        return Err(E::new(403, "上传令牌不对"));
    }
    Ok(())
}

// ---------- 页面 ----------

async fn page(State(st): State<St>) -> Response {
    let html = HTML.replace("__BASE__", &st.cfg.base_path);
    let mut resp = Html(html).into_response();
    let h = resp.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert(
        "content-security-policy",
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'",
        ),
    );
    resp
}

async fn health(State(st): State<St>) -> Json<Value> {
    let conn = db(&st).ok();
    let (count, bytes): (i64, i64) = match conn {
        Some(c) => c
            .query_row("SELECT COUNT(*), COALESCE(SUM(size),0) FROM files", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap_or((0, 0)),
        None => (0, 0),
    };
    Json(json!({
        "ok": true,
        "files": count,
        "bytes": bytes,
        "max_file_mb": st.cfg.max_file_bytes / 1_048_576,
        "has_app": st.app_apk.exists(),
        "upload_enabled": !st.cfg.upload_token.is_empty(),
        "time": now_secs()
    }))
}

async fn fallback() -> E {
    E::new(404, "not found")
}

// ---------- 上传 ----------

async fn upload(
    State(st): State<St>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    mut mp: Multipart,
) -> Result<Response, E> {
    require_upload_token(&st, &headers)?;
    let ip = client_ip(&headers, peer);
    if !rate_ok(&st, &ip) {
        return Err(E::new(429, "上传太频繁，过一会儿再试"));
    }

    // 容量检查
    {
        let conn = db(&st)?;
        let used: i64 = conn
            .query_row("SELECT COALESCE(SUM(size),0) FROM files", [], |r| r.get(0))
            .unwrap_or(0);
        if used as u64 >= st.cfg.max_total_bytes {
            return Err(E::new(507, "空间已满，等旧文件过期后再传"));
        }
    }

    let id = gen_id();
    let tmp_path = st.tmp_dir.join(format!("{}.part", id));
    let max_file = st.cfg.max_file_bytes;
    let max_expire = st.cfg.max_expire_secs;

    let parsed: Result<(String, u64, i64, i64, String), E> = async {
        let mut f = tokio::fs::File::create(&tmp_path)
            .await
            .map_err(|_| E::new(500, "写文件失败"))?;
        let mut name = String::new();
        let mut size: u64 = 0;
        let mut expires_in: i64 = 86400;
        let mut max_dl: i64 = 1;
        let mut pwd = String::new();
        let mut got_file = false;

        while let Some(mut field) = mp
            .next_field()
            .await
            .map_err(|_| E::new(400, "表单格式不对"))?
        {
            let fname = field.name().unwrap_or("").to_string();
            match fname.as_str() {
                "file" => {
                    if let Some(n) = field.file_name() {
                        name = clean_name(n);
                    }
                    got_file = true;
                    let mut too_big = false;
                    loop {
                        match field.chunk().await {
                            Ok(None) => break,
                            Ok(Some(chunk)) => {
                                size += chunk.len() as u64;
                                if size > max_file {
                                    too_big = true;
                                    break;
                                }
                                f.write_all(&chunk)
                                    .await
                                    .map_err(|_| E::new(500, "写文件失败"))?;
                            }
                            Err(_) => return Err(E::new(400, "表单格式不对")),
                        }
                    }
                    if too_big {
                        return Err(E::new(
                            413,
                            format!("文件太大（上限 {} MB）", max_file / 1_048_576),
                        ));
                    }
                }
                "expires" => {
                    if let Ok(v) = field.text().await {
                        if let Ok(n) = v.trim().parse::<i64>() {
                            expires_in = n;
                        }
                    }
                }
                "max_downloads" => {
                    if let Ok(v) = field.text().await {
                        if let Ok(n) = v.trim().parse::<i64>() {
                            max_dl = n;
                        }
                    }
                }
                "password" => {
                    if let Ok(v) = field.text().await {
                        pwd = v.trim().chars().take(64).collect();
                    }
                }
                _ => {
                    let _ = field.bytes().await;
                }
            }
        }

        if !got_file {
            return Err(E::new(400, "没看到要上传的文件"));
        }
        if size == 0 {
            return Err(E::new(400, "文件是空的"));
        }
        let _ = f.flush().await;
        drop(f);
        if expires_in < 60 {
            expires_in = 60;
        }
        if expires_in > max_expire {
            expires_in = max_expire;
        }
        if max_dl < 0 {
            max_dl = 1;
        }
        if max_dl > 1000 {
            max_dl = 1000;
        }
        if name.is_empty() {
            name = "file".into();
        }
        Ok((name, size, expires_in, max_dl, pwd))
    }
    .await;

    let (name, size, expires_in, max_dl, pwd) = match parsed {
        Ok(v) => v,
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(e);
        }
    };

    // 落盘
    let final_path = st.files_dir.join(&id);
    if tokio::fs::rename(&tmp_path, &final_path).await.is_err() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(E::new(500, "写文件失败"));
    }

    let now = now_secs();
    let expires_at = now + expires_in;
    let (pwd_hash, pwd_salt) = if pwd.is_empty() {
        (String::new(), String::new())
    } else {
        hash_pw(&pwd)
    };
    // 管理口令已统一走 X-Upload-Token，不再单独发一次性删除令牌
    let del_hash = String::new();

    let inserted = {
        let conn = db(&st)?;
        conn.execute(
            "INSERT INTO files (id, name, size, created_at, expires_at, max_downloads, downloads, pwd_hash, pwd_salt, del_hash) VALUES (?1,?2,?3,?4,?5,?6,0,?7,?8,?9)",
            params![id, name, size as i64, now, expires_at, max_dl, pwd_hash, pwd_salt, del_hash],
        )
        .is_ok()
    };
    if !inserted {
        let _ = tokio::fs::remove_file(&final_path).await;
        return Err(E::new(500, "保存记录失败"));
    }

    let base = base_url(&st, &headers);
    Ok(Json(json!({
        "id": id,
        "name": name,
        "size": size,
        "expires_at": expires_at,
        "max_downloads": max_dl,
        "url": format!("{}/s/{}", base, id),
        "download_url": format!("{}/d/{}", base, id),
    }))
    .into_response())
}

// ---------- 查看 / 下载 / 删除 ----------

async fn info(
    State(st): State<St>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, E> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric()) || id.len() > 32 {
        return Err(E::new(404, "文件不存在或已被清理"));
    }
    let conn = db(&st)?;
    let pwd = q.get("pwd").map(|s| s.as_str()).unwrap_or("");
    let row = authorize(&st, &conn, &id, pwd)?;
    let remaining = if row.max_downloads == 0 {
        Value::Null
    } else {
        json!(row.max_downloads - row.downloads)
    };
    Ok(Json(json!({
        "id": row.id,
        "name": row.name,
        "size": row.size,
        "created_at": row.created_at,
        "expires_at": row.expires_at,
        "max_downloads": row.max_downloads,
        "downloads": row.downloads,
        "remaining": remaining,
        "has_password": !row.pwd_hash.is_empty(),
    })))
}

async fn download(
    State(st): State<St>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, E> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric()) || id.len() > 32 {
        return Err(E::new(404, "文件不存在或已被清理"));
    }
    let conn = db(&st)?;
    let pwd = q.get("pwd").map(|s| s.as_str()).unwrap_or("");
    let row = authorize(&st, &conn, &id, pwd)?;

    let changed = conn
        .execute(
            "UPDATE files SET downloads = downloads + 1 WHERE id = ?1 AND (max_downloads = 0 OR downloads < max_downloads)",
            params![id],
        )
        .map_err(|_| E::new(500, "数据库出错"))?;
    if changed == 0 {
        return Err(E::new(410, "文件已被下载完"));
    }

    let new_dl = row.downloads + 1;
    let exhausted = row.max_downloads > 0 && new_dl >= row.max_downloads;
    let fpath = st.files_dir.join(&id);
    let file = match tokio::fs::File::open(&fpath).await {
        Ok(f) => f,
        Err(_) => {
            let _ = conn.execute("DELETE FROM files WHERE id = ?1", params![id]);
            return Err(E::new(404, "文件不存在或已被清理"));
        }
    };
    // 已拿到文件句柄，立即删记录与目录项，Linux 上正在进行的流不受影响
    if exhausted {
        let _ = conn.execute("DELETE FROM files WHERE id = ?1", params![id]);
        let _ = tokio::fs::remove_file(&fpath).await;
    }

    let stream = ReaderStream::new(file);
    let mut resp = Response::new(Body::from_stream(stream));
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&row.size.to_string()).unwrap(),
    );
    let cd = format!("attachment; filename*=UTF-8''{}", urlencode(&row.name));
    if let Ok(v) = HeaderValue::from_str(&cd) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    Ok(resp)
}

async fn remove_file(
    State(st): State<St>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, E> {
    let upload_token = headers
        .get("x-upload-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let via_upload_token =
        !st.cfg.upload_token.is_empty() && !upload_token.is_empty() && ct_eq(upload_token, &st.cfg.upload_token);
    let del_token = headers
        .get("x-delete-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !via_upload_token && del_token.is_empty() {
        return Err(E::new(403, "缺少管理令牌"));
    }
    let conn = db(&st)?;
    let stored: Option<String> = conn
        .query_row("SELECT del_hash FROM files WHERE id = ?1", params![id], |r| r.get(0))
        .optional()
        .map_err(|_| E::new(500, "数据库出错"))?;
    let stored = match stored {
        Some(v) => v,
        None => return Err(E::new(404, "文件不存在（可能已过期或被下载完）")),
    };
    if !via_upload_token {
        if stored.is_empty() || !ct_eq(&sha256_hex(del_token), &stored) {
            return Err(E::new(403, "管理令牌不对"));
        }
    }
    drop_file(&st, &conn, &id);
    Ok(Json(json!({ "ok": true })))
}

// ---------- 管理端：文件列表（安卓 App） ----------

async fn list_files(State(st): State<St>, headers: HeaderMap) -> Result<Json<Value>, E> {
    require_upload_token(&st, &headers)?;
    let base = base_url(&st, &headers);
    let now = now_secs();
    let conn = db(&st)?;
    let mut files: Vec<Value> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, size, created_at, expires_at, max_downloads, downloads \
                 FROM files WHERE expires_at > ?1 ORDER BY created_at DESC",
            )
            .map_err(|_| E::new(500, "数据库出错"))?;
        let rows = stmt
            .query_map(params![now], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .map_err(|_| E::new(500, "数据库出错"))?;
        for row in rows.flatten() {
            let (id, name, size, created_at, expires_at, max_downloads, downloads) = row;
            if max_downloads > 0 && downloads >= max_downloads {
                continue;
            }
            let remaining = if max_downloads == 0 {
                Value::Null
            } else {
                json!(max_downloads - downloads)
            };
            files.push(json!({
                "id": id,
                "name": name,
                "size": size,
                "created_at": created_at,
                "expires_at": expires_at,
                "max_downloads": max_downloads,
                "downloads": downloads,
                "remaining": remaining,
                "url": format!("{}/s/{}", base, id),
            }));
        }
    }
    let count = files.len();
    Ok(Json(json!({ "files": files, "count": count })))
}

// ---------- 安卓安装包下载 ----------

async fn download_app(State(st): State<St>) -> Result<Response, E> {
    let data = tokio::fs::read(&st.app_apk)
        .await
        .map_err(|_| E::new(404, "暂无安卓安装包"))?;
    let mut resp = Response::new(Body::from(data));
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/vnd.android.package-archive"),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"temp-share.apk\""),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    Ok(resp)
}

// ---------- 启动 ----------

fn normalize_base(s: &str) -> String {
    let s = s.trim().trim_end_matches('/');
    if s.is_empty() || s == "/" {
        String::new()
    } else if s.starts_with('/') {
        s.to_string()
    } else {
        format!("/{}", s)
    }
}

fn env_u64(name: &str, default: u64) -> u64 {
    env::var(name)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

#[tokio::main]
async fn main() {
    let port: u16 = env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8765);
    let bind_host = env::var("BIND").unwrap_or_else(|_| "127.0.0.1".into());
    let data_dir = PathBuf::from(env::var("DATA_DIR").unwrap_or_else(|_| "data".into()));
    let files_dir = data_dir.join("files");
    let tmp_dir = data_dir.join("tmp");
    let db_path = data_dir.join("share.db");
    let _ = std::fs::create_dir_all(&files_dir);
    let _ = std::fs::create_dir_all(&tmp_dir);

    let cfg = Cfg {
        base_path: normalize_base(&env::var("BASE_PATH").unwrap_or_default()),
        public_base: env::var("PUBLIC_BASE").unwrap_or_default(),
        max_file_bytes: env_u64("MAX_FILE_MB", 200) * 1_048_576,
        max_total_bytes: env_u64("MAX_TOTAL_MB", 5120) * 1_048_576,
        upload_token: env::var("UPLOAD_TOKEN").unwrap_or_default().trim().to_string(),
        max_expire_secs: env_u64("MAX_EXPIRE_HOURS", 168) as i64 * 3600,
        rate_upload: env_u64("RATE_UPLOAD_PER_HOUR", 30) as u32,
    };

    // 初始化数据库
    {
        let conn = Connection::open(&db_path).expect("打不开数据库");
        let _ = conn.busy_timeout(Duration::from_secs(15));
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS files (
               id TEXT PRIMARY KEY,
               name TEXT NOT NULL,
               size INTEGER NOT NULL,
               created_at INTEGER NOT NULL,
               expires_at INTEGER NOT NULL,
               max_downloads INTEGER NOT NULL DEFAULT 1,
               downloads INTEGER NOT NULL DEFAULT 0,
               pwd_hash TEXT NOT NULL DEFAULT '',
               pwd_salt TEXT NOT NULL DEFAULT '',
               del_hash TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_files_expires ON files(expires_at);",
        )
        .expect("初始化数据库失败");
    }

    let app_apk = data_dir.join("app.apk");
    let st: St = Arc::new(App {
        files_dir,
        tmp_dir,
        db_path,
        app_apk,
        cfg,
        rates: Mutex::new(HashMap::new()),
    });
    startup_cleanup(&st);

    // 后台清理任务
    {
        let st2 = st.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            loop {
                tick.tick().await;
                let st3 = st2.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let n = cleanup_expired(&st3);
                    if n > 0 {
                        println!("[clean] 清理过期/用尽文件 {} 个", n);
                    }
                })
                .await;
            }
        });
    }

    let b = &st.cfg.base_path;
    let rp = |p: &str| format!("{}{}", b, p);
    let body_limit = (st.cfg.max_file_bytes + 2 * 1_048_576) as usize;
    let app = Router::new()
        .route(&rp("/"), get(page))
        .route(&rp("/s/{id}"), get(page))
        .route(&rp("/api/upload"), post(upload))
        .route(&rp("/api/list"), get(list_files))
        .route(&rp("/app.apk"), get(download_app))
        .route(&rp("/api/info/{id}"), get(info))
        .route(&rp("/d/{id}"), get(download))
        .route(&rp("/api/file/{id}"), axum::routing::delete(remove_file))
        .route(&rp("/health"), get(health))
        .fallback(fallback)
        .layer(DefaultBodyLimit::max(body_limit))
        .with_state(st.clone());

    let addr: SocketAddr = format!("{}:{}", bind_host, port)
        .parse()
        .expect("BIND/PORT 配置不对");
    println!(
        "[start] 临时分享已启动 http://{}  base={} max_file={}MB max_total={}MB",
        addr,
        if st.cfg.base_path.is_empty() { "/" } else { &st.cfg.base_path },
        st.cfg.max_file_bytes / 1_048_576,
        st.cfg.max_total_bytes / 1_048_576
    );

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("端口监听失败");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .unwrap();
}
