use axum::{
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Multipart, Query, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Json, Router,
};
use axum::{middleware::{self, Next}, extract::Request};
use serde::{Deserialize, Serialize};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;
use uuid::Uuid;
use walkdir::WalkDir;

const SESSION_COOKIE: &str = "server_explorer_session";
const SESSION_TTL: Duration = Duration::from_secs(3 * 24 * 60 * 60);
const SIZE_TTL: Duration = Duration::from_secs(60 * 60);
const MAX_LOGIN_FAILURES: u32 = 8;
const LOGIN_LOCKOUT: Duration = Duration::from_secs(15 * 60);
const MAX_UPLOAD_BYTES: u64 = 10 * 1024 * 1024 * 1024;
const VIRTUAL_ROOTS: [&str; 4] = ["proc", "sys", "dev", "run"];

#[derive(Clone)]
struct AppState {
    root: PathBuf,
    users: Arc<HashMap<String, String>>,
    sessions: Arc<Mutex<HashMap<String, Session>>>,
    attempts: Arc<Mutex<HashMap<String, LoginAttempts>>>,
    folder_sizes: Arc<RwLock<HashMap<String, CachedSize>>>,
    dummy_hash: String,
}

#[derive(Clone)]
struct Session {
    username: String,
    expires: SystemTime,
}

#[derive(Clone, Copy)]
struct LoginAttempts {
    failures: u32,
    locked_until: Option<SystemTime>,
}

#[derive(Clone, Copy)]
struct CachedSize {
    folder_modified: Option<SystemTime>,
    size: u64,
    expires: SystemTime,
}

#[derive(Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct CreateFolderRequest {
    path: String,
    name: String,
}

#[derive(Deserialize)]
struct ClipboardRequest {
    operation: String,
    paths: Vec<String>,
    destination: String,
}

#[derive(Serialize)]
struct SessionReply {
    authenticated: bool,
    user: Option<String>,
}

#[derive(Serialize)]
struct Listing {
    path: String,
    items: Vec<FileItem>,
    count: usize,
}

#[derive(Serialize)]
struct FileItem {
    name: String,
    path: String,
    kind: &'static str,
    #[serde(rename = "type")]
    item_type: String,
    size: Option<u64>,
    modified: Option<u64>,
}

#[derive(Serialize)]
struct SizeReply {
    path: String,
    size: u64,
}

#[derive(Deserialize)]
struct QueryParams {
    action: Option<String>,
    path: Option<String>,
}

#[derive(Serialize)]
struct ErrorReply {
    error: String,
}

#[tokio::main]
async fn main() {
    let root = PathBuf::from(std::env::var("EXPLORER_ROOT").unwrap_or_else(|_| "/srv/server".into()));
    let root = std::fs::canonicalize(root).expect("EXPLORER_ROOT must be a readable directory");
    let auth_file = std::env::var("EXPLORER_AUTH_FILE").unwrap_or_else(|_| "/run/filerise/users.txt".into());
    let users = load_users(Path::new(&auth_file));
    assert!(!users.is_empty(), "no supported bcrypt users found in EXPLORER_AUTH_FILE");
    let dummy_hash = bcrypt::hash("server-explorer-invalid-login", 10).expect("create dummy login hash");
    let state = AppState {
        root,
        users: Arc::new(users),
        sessions: Arc::default(),
        attempts: Arc::default(),
        folder_sizes: Arc::default(),
        dummy_hash,
    };

    let app = Router::new()
        .route("/", get(get_root).post(post_root).layer(DefaultBodyLimit::max(8192)))
        .route("/upload", axum::routing::post(upload).layer(DefaultBodyLimit::disable()))
        .route("/app.css", get(css))
        .route("/app.js", get(js))
        .route("/manifest.webmanifest", get(manifest))
        .route("/app-icon.svg", get(app_icon))
        .route("/app-icon-192.png", get(app_icon_192))
        .route("/app-icon-512.png", get(app_icon_512))
        .route("/sw.js", get(service_worker))
        .fallback(not_found)
        .layer(middleware::from_fn(security_headers))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await.expect("bind port 8080");
    eprintln!("Server Explorer (Rust) listening on 0.0.0.0:8080");
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .await
        .expect("serve HTTP requests");
}

fn load_users(path: &Path) -> HashMap<String, String> {
    let contents = std::fs::read_to_string(path).expect("read FileRise account data");
    contents.lines().filter_map(|line| {
        let mut parts = line.trim().split(':');
        let username = parts.next()?.to_owned();
        let hash = parts.next()?.to_owned();
        if username.is_empty() || !(hash.starts_with("$2y$") || hash.starts_with("$2b$") || hash.starts_with("$2a$")) {
            return None;
        }
        Some((username, hash))
    }).collect()
}

async fn get_root(
    State(state): State<AppState>,
    Query(params): Query<QueryParams>,
    headers: HeaderMap,
) -> Response {
    match params.action.as_deref() {
        None | Some("") => Html(include_str!("../web/index.html")).into_response(),
        Some("session") => {
            let user = session_user(&state, &headers).await;
            Json(SessionReply { authenticated: user.is_some(), user }).into_response()
        }
        Some("list") => {
            if session_user(&state, &headers).await.is_none() { return error(StatusCode::UNAUTHORIZED, "Sign in required"); }
            let relative = params.path.unwrap_or_default();
            match list_folder(&state.root, &relative).await {
                Ok(items) => Json(Listing { path: relative.trim_matches('/').to_owned(), count: items.len(), items }).into_response(),
                Err((status, message)) => error(status, message),
            }
        }
        Some("folder-size") => {
            if session_user(&state, &headers).await.is_none() { return error(StatusCode::UNAUTHORIZED, "Sign in required"); }
            let relative = params.path.unwrap_or_default();
            match folder_size(&state, &relative).await {
                Ok(size) => Json(SizeReply { path: relative.trim_matches('/').to_owned(), size }).into_response(),
                Err((status, message)) => error(status, message),
            }
        }
        Some("preview") | Some("download") => {
            if session_user(&state, &headers).await.is_none() { return error(StatusCode::UNAUTHORIZED, "Sign in required"); }
            serve_file(&state.root, params.path.as_deref().unwrap_or(""), params.action.as_deref() == Some("download")).await
        }
        Some(_) => error(StatusCode::NOT_FOUND, "Unknown action"),
    }
}

async fn post_root(
    State(state): State<AppState>,
    Query(params): Query<QueryParams>,
    headers: HeaderMap,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    method: Method,
    body: axum::body::Bytes,
) -> Response {
    if method != Method::POST { return error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"); }
    match params.action.as_deref() {
        Some("login") => login(&state, &headers, addr, &body).await,
        Some("logout") => logout(&state, &headers).await,
        Some("create-folder") => create_folder(&state, &headers, &body).await,
        Some("clipboard") => clipboard_operation(&state, &headers, &body).await,
        _ => error(StatusCode::NOT_FOUND, "Unknown action"),
    }
}

async fn clipboard_operation(state: &AppState, headers: &HeaderMap, body: &[u8]) -> Response {
    if session_user(state, headers).await.is_none() { return error(StatusCode::UNAUTHORIZED, "Sign in required"); }
    if !valid_write_origin(headers) { return error(StatusCode::FORBIDDEN, "Request origin is not allowed"); }
    let request: ClipboardRequest = match serde_json::from_slice::<ClipboardRequest>(body) {
        Ok(request) if request.paths.len() > 0 && request.paths.len() <= 100 && (request.operation == "copy" || request.operation == "cut") => request,
        _ => return error(StatusCode::BAD_REQUEST, "Invalid clipboard request"),
    };
    let destination = match resolve_path(&state.root, &request.destination).await { Ok(path) => path, Err((status, message)) => return error(status, message) };
    if !tokio::fs::metadata(&destination).await.is_ok_and(|m| m.is_dir()) { return error(StatusCode::BAD_REQUEST, "Paste destination is not a folder"); }
    let mut sources = Vec::with_capacity(request.paths.len());
    for relative in &request.paths {
        let source = match resolve_path(&state.root, relative).await { Ok(path) => path, Err((status, message)) => return error(status, message) };
        if source == state.root { return error(StatusCode::FORBIDDEN, "The server root cannot be moved or copied"); }
        if destination == source || destination.starts_with(&source) { return error(StatusCode::BAD_REQUEST, "A folder cannot be pasted inside itself"); }
        let name = match source.file_name().and_then(|n| n.to_str()) { Some(name) if valid_entry_name(name) => name.to_owned(), _ => return error(StatusCode::BAD_REQUEST, "Invalid source name") };
        let target = destination.join(name);
        if tokio::fs::try_exists(&target).await.unwrap_or(true) { return error(StatusCode::CONFLICT, "An item with that name already exists in this folder"); }
        sources.push((source, target));
    }
    let operation = request.operation.clone();
    let result = tokio::task::spawn_blocking(move || -> Result<(), String> {
        for (source, target) in sources {
            if operation == "copy" { copy_entry(&source, &target)?; }
            else if std::fs::rename(&source, &target).is_err() {
                copy_entry(&source, &target)?;
                if source.is_dir() { std::fs::remove_dir_all(&source).map_err(|e| format!("Copied, but could not remove the original: {e}"))?; }
                else { std::fs::remove_file(&source).map_err(|e| format!("Copied, but could not remove the original: {e}"))?; }
            }
        }
        Ok(())
    }).await;
    match result {
        Ok(Ok(())) => {
            invalidate_size_cache(state, &request.destination).await;
            for source in &request.paths { if let Some(parent) = Path::new(source).parent() { invalidate_size_cache(state, &parent.to_string_lossy()).await; } }
            Json(serde_json::json!({"ok": true})).into_response()
        }
        Ok(Err(message)) => error_response(StatusCode::CONFLICT, &message),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Clipboard operation failed"),
    }
}

fn copy_entry(source: &Path, target: &Path) -> Result<(), String> {
    let metadata = std::fs::symlink_metadata(source).map_err(|e| e.to_string())?;
    if metadata.file_type().is_symlink() { return Err("Symbolic links cannot be copied or moved".into()); }
    if metadata.is_file() { std::fs::copy(source, target).map_err(|e| e.to_string())?; return Ok(()); }
    if !metadata.is_dir() { return Err("This item type cannot be copied or moved".into()); }
    std::fs::create_dir(target).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        copy_entry(&entry.path(), &target.join(entry.file_name()))?;
    }
    Ok(())
}

async fn login(state: &AppState, headers: &HeaderMap, addr: SocketAddr, body: &[u8]) -> Response {
    if !valid_write_origin(headers) { return error(StatusCode::FORBIDDEN, "Request origin is not allowed"); }
    let ip = headers.get("x-real-ip").and_then(|v| v.to_str().ok()).map(str::to_owned).unwrap_or_else(|| addr.ip().to_string());
    if login_locked(state, &ip).await { return error(StatusCode::TOO_MANY_REQUESTS, "Too many sign-in attempts. Try again in 15 minutes."); }
    if body.len() > 8192 { return error(StatusCode::PAYLOAD_TOO_LARGE, "Request is too large"); }
    let input: LoginRequest = match serde_json::from_slice(body) {
        Ok(input) => input,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid sign-in request"),
    };
    let stored_hash = state.users.get(&input.username).unwrap_or(&state.dummy_hash).clone();
    let password = input.password;
    let valid = tokio::task::spawn_blocking(move || {
        let compatible_hash = stored_hash.replacen("$2y$", "$2b$", 1);
        bcrypt::verify(password, &compatible_hash).unwrap_or(false)
    }).await.unwrap_or(false);
    if !valid {
        record_failure(state, &ip).await;
        tokio::time::sleep(Duration::from_millis(250)).await;
        return error(StatusCode::UNAUTHORIZED, "Username or password is incorrect");
    }
    let token = Uuid::new_v4().simple().to_string();
    state.sessions.lock().expect("session lock").insert(token.clone(), Session { username: input.username.clone(), expires: SystemTime::now() + SESSION_TTL });
    let mut response = Json(serde_json::json!({ "ok": true, "user": input.username })).into_response();
    let cookie = format!("{SESSION_COOKIE}={token}; Path=/files/; HttpOnly; Secure; SameSite=Strict; Max-Age={}", SESSION_TTL.as_secs());
    if let Ok(value) = HeaderValue::from_str(&cookie) { response.headers_mut().insert(header::SET_COOKIE, value); }
    response
}

async fn logout(state: &AppState, headers: &HeaderMap) -> Response {
    if !valid_write_origin(headers) { return error(StatusCode::FORBIDDEN, "Request origin is not allowed"); }
    if let Some(token) = cookie_value(headers, SESSION_COOKIE) {
        state.sessions.lock().expect("session lock").remove(&token);
    }
    let mut response = Json(serde_json::json!({ "ok": true })).into_response();
    response.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_static("server_explorer_session=; Path=/files/; HttpOnly; Secure; SameSite=Strict; Max-Age=0"));
    response
}

fn valid_write_origin(headers: &HeaderMap) -> bool {
    let expected = std::env::var("EXPLORER_PUBLIC_ORIGIN").unwrap_or_else(|_| "https://samyak-burnure.duckdns.org".into());
    headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()).is_some_and(|origin| origin == expected)
}

fn valid_entry_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && name.len() <= 255
        && !name.chars().any(|c| matches!(c, '/' | '\\' | '\0') || c.is_control())
        && !name.starts_with(".explorer-upload-")
}

async fn create_folder(state: &AppState, headers: &HeaderMap, body: &[u8]) -> Response {
    if session_user(state, headers).await.is_none() { return error(StatusCode::UNAUTHORIZED, "Sign in required"); }
    if !valid_write_origin(headers) { return error(StatusCode::FORBIDDEN, "Request origin is not allowed"); }
    let request: CreateFolderRequest = match serde_json::from_slice(body) {
        Ok(request) => request,
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid folder request"),
    };
    if !valid_entry_name(&request.name) { return error(StatusCode::BAD_REQUEST, "Invalid folder name"); }
    let parent = match resolve_path(&state.root, &request.path).await { Ok(path) => path, Err((status, message)) => return error(status, message) };
    match tokio::fs::create_dir(parent.join(&request.name)).await {
        Ok(()) => {
            invalidate_size_cache(state, &request.path).await;
            Json(serde_json::json!({"ok": true, "name": request.name})).into_response()
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => error_response(StatusCode::CONFLICT, "An item with that name already exists"),
        Err(_) => error_response(StatusCode::FORBIDDEN, "Folder could not be created in this location"),
    }
}

async fn upload(
    State(state): State<AppState>,
    Query(params): Query<QueryParams>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Response {
    if session_user(&state, &headers).await.is_none() { return error(StatusCode::UNAUTHORIZED, "Sign in required"); }
    if !valid_write_origin(&headers) { return error(StatusCode::FORBIDDEN, "Request origin is not allowed"); }
    let relative = params.path.unwrap_or_default();
    let parent = match resolve_path(&state.root, &relative).await { Ok(path) => path, Err((status, message)) => return error(status, message) };
    match tokio::fs::metadata(&parent).await {
        Ok(metadata) if metadata.is_dir() => {},
        _ => return error(StatusCode::BAD_REQUEST, "Upload destination is not a folder"),
    }
    let mut field = match multipart.next_field().await {
        Ok(Some(field)) => field,
        Ok(None) => return error(StatusCode::BAD_REQUEST, "No file was sent"),
        Err(_) => return error(StatusCode::BAD_REQUEST, "Invalid upload request"),
    };
    let name = match field.file_name() { Some(name) if valid_entry_name(name) => name.to_owned(), _ => return error(StatusCode::BAD_REQUEST, "Invalid file name") };
    if field.name() != Some("file") { return error(StatusCode::BAD_REQUEST, "Invalid upload field"); }
    let destination = parent.join(&name);
    if tokio::fs::try_exists(&destination).await.unwrap_or(true) { return error(StatusCode::CONFLICT, "An item with that name already exists"); }
    let temporary = parent.join(format!(".explorer-upload-{}", Uuid::new_v4().simple()));
    let mut output = match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&temporary).await {
        Ok(file) => file,
        Err(_) => return error(StatusCode::FORBIDDEN, "Upload destination is not writable"),
    };
    let mut size = 0u64;
    loop {
        let chunk = match field.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(_) => {
                drop(output);
                let _ = tokio::fs::remove_file(&temporary).await;
                return error(StatusCode::BAD_REQUEST, "Upload stream failed");
            }
        };
        size += chunk.len() as u64;
        if size > MAX_UPLOAD_BYTES {
            drop(output);
            let _ = tokio::fs::remove_file(&temporary).await;
            return error(StatusCode::PAYLOAD_TOO_LARGE, "Files must be 10 GB or smaller");
        }
        if output.write_all(&chunk).await.is_err() {
            drop(output);
            let _ = tokio::fs::remove_file(&temporary).await;
            return error(StatusCode::INSUFFICIENT_STORAGE, "Could not write uploaded file");
        }
    }
    if output.sync_all().await.is_err() {
        drop(output);
        let _ = tokio::fs::remove_file(&temporary).await;
        return error(StatusCode::INSUFFICIENT_STORAGE, "Could not finish uploaded file");
    }
    drop(output);
    if tokio::fs::hard_link(&temporary, &destination).await.is_err() {
        let _ = tokio::fs::remove_file(&temporary).await;
        return error(StatusCode::CONFLICT, "An item with that name already exists or the destination cannot accept files");
    }
    let _ = tokio::fs::remove_file(&temporary).await;
    invalidate_size_cache(&state, &relative).await;
    Json(serde_json::json!({"ok": true, "name": name, "size": size})).into_response()
}

async fn invalidate_size_cache(state: &AppState, relative: &str) {
    let mut cache = state.folder_sizes.write().expect("size cache lock");
    let mut path = relative.trim_matches('/').to_owned();
    loop {
        cache.remove(&path);
        if path.is_empty() { break; }
        path = path.rsplit_once('/').map(|(parent, _)| parent.to_owned()).unwrap_or_default();
    }
}

async fn session_user(state: &AppState, headers: &HeaderMap) -> Option<String> {
    let token = cookie_value(headers, SESSION_COOKIE)?;
    let mut sessions = state.sessions.lock().ok()?;
    sessions.retain(|_, session| session.expires > SystemTime::now());
    sessions.get(&token).map(|session| session.username.clone())
}

fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(header::COOKIE)?.to_str().ok()?.split(';').find_map(|part| {
        let (key, value) = part.trim().split_once('=')?;
        (key == name).then(|| value.to_owned())
    })
}

async fn login_locked(state: &AppState, ip: &str) -> bool {
    let attempts = state.attempts.lock().expect("attempt lock");
    attempts.get(ip).and_then(|a| a.locked_until).is_some_and(|until| until > SystemTime::now())
}

async fn record_failure(state: &AppState, ip: &str) {
    let mut attempts = state.attempts.lock().expect("attempt lock");
    let entry = attempts.entry(ip.to_owned()).or_insert(LoginAttempts { failures: 0, locked_until: None });
    entry.failures += 1;
    if entry.failures >= MAX_LOGIN_FAILURES {
        entry.failures = 0;
        entry.locked_until = Some(SystemTime::now() + LOGIN_LOCKOUT);
    }
}

async fn list_folder(root: &Path, relative: &str) -> Result<Vec<FileItem>, (StatusCode, String)> {
    let folder = resolve_path(root, relative).await?;
    let metadata = tokio::fs::metadata(&folder).await.map_err(|_| (StatusCode::FORBIDDEN, "Folder is not readable".into()))?;
    if !metadata.is_dir() { return Err((StatusCode::BAD_REQUEST, "Not a folder".into())); }
    let mut reader = tokio::fs::read_dir(&folder).await.map_err(|_| (StatusCode::FORBIDDEN, "Folder is not readable".into()))?;
    let mut items = Vec::new();
    while let Some(entry) = reader.next_entry().await.map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Could not read folder".into()))? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if relative.trim_matches('/').is_empty() && VIRTUAL_ROOTS.contains(&name.as_str()) { continue; }
        if name.starts_with(".explorer-upload-") { continue; }
        let metadata = match tokio::fs::symlink_metadata(entry.path()).await { Ok(m) => m, Err(_) => continue };
        let is_link = metadata.file_type().is_symlink();
        let is_dir = metadata.is_dir() && !is_link;
        let kind = if is_link { "link" } else if is_dir { "folder" } else { "file" };
        let path = if relative.trim_matches('/').is_empty() { name.clone() } else { format!("{}/{}", relative.trim_matches('/'), name) };
        let item_type = if is_link { "Symbolic link".into() } else if is_dir { "Folder".into() } else {
            mime_guess::from_path(&name).first().map(|m| m.to_string()).unwrap_or_else(|| "File".into())
        };
        let modified = metadata.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs());
        items.push(FileItem { name, path, kind, item_type, size: if is_dir || is_link { None } else { Some(metadata.len()) }, modified });
    }
    items.sort_by(|a, b| (a.kind != "folder").cmp(&(b.kind != "folder")).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(items)
}

async fn folder_size(state: &AppState, relative: &str) -> Result<u64, (StatusCode, String)> {
    let folder = resolve_path(&state.root, relative).await?;
    let metadata = tokio::fs::metadata(&folder).await.map_err(|_| (StatusCode::FORBIDDEN, "Folder is not readable".into()))?;
    if !metadata.is_dir() { return Err((StatusCode::BAD_REQUEST, "Not a folder".into())); }
    let modified = metadata.modified().ok();
    let key = relative.trim_matches('/').to_owned();
    if let Some(cached) = state.folder_sizes.read().expect("size cache lock").get(&key).copied() {
        if cached.folder_modified == modified && cached.expires > SystemTime::now() { return Ok(cached.size); }
    }
    let scan_path = folder.clone();
    let size = tokio::task::spawn_blocking(move || {
        WalkDir::new(scan_path).follow_links(false).into_iter().filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file()).filter_map(|entry| entry.metadata().ok())
            .map(|metadata| metadata.len()).sum::<u64>()
    }).await.map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Folder size scan failed".into()))?;
    state.folder_sizes.write().expect("size cache lock").insert(key, CachedSize { folder_modified: modified, size, expires: SystemTime::now() + SIZE_TTL });
    Ok(size)
}

async fn resolve_path(root: &Path, relative: &str) -> Result<PathBuf, (StatusCode, String)> {
    let trimmed = relative.trim_matches('/');
    if trimmed.is_empty() { return Ok(root.to_path_buf()); }
    let mut path = root.to_path_buf();
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains('\\') || p.contains('\0')) {
        return Err((StatusCode::BAD_REQUEST, "Invalid path".into()));
    }
    if VIRTUAL_ROOTS.contains(&parts[0]) { return Err((StatusCode::FORBIDDEN, "Virtual operating-system paths are not browsable".into())); }
    for part in parts {
        path.push(part);
        let meta = tokio::fs::symlink_metadata(&path).await.map_err(|_| (StatusCode::NOT_FOUND, "Path not found".into()))?;
        if meta.file_type().is_symlink() { return Err((StatusCode::FORBIDDEN, "Symbolic links are not followed".into())); }
    }
    let canonical = tokio::fs::canonicalize(&path).await.map_err(|_| (StatusCode::NOT_FOUND, "Path not found".into()))?;
    if !canonical.starts_with(root) { return Err((StatusCode::FORBIDDEN, "Path outside server root".into())); }
    Ok(canonical)
}

async fn serve_file(root: &Path, relative: &str, download: bool) -> Response {
    let path = match resolve_path(root, relative).await { Ok(p) => p, Err((status, message)) => return error(status, message) };
    let metadata = match tokio::fs::metadata(&path).await { Ok(m) => m, Err(_) => return error(StatusCode::NOT_FOUND, "File not found") };
    if !metadata.is_file() { return error(StatusCode::BAD_REQUEST, "Not a file"); }
    let name = path.file_name().unwrap_or_default().to_string_lossy().to_string();
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let is_image_or_pdf = mime.type_().as_str() == "image" || mime.essence_str() == "application/pdf";
    let text_ext = ["txt","md","log","csv","json","xml","html","htm","css","js","ts","jsx","tsx","py","php","sh","yml","yaml","ini","conf","toml","sql","java","c","h","cpp","go","rs","properties","env"];
    let inline = is_image_or_pdf || text_ext.contains(&extension.as_str());
    if !download && !inline { return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Preview is unavailable for this file type. Download to view it."); }
    let file = match tokio::fs::File::open(&path).await { Ok(file) => file, Err(_) => return error(StatusCode::FORBIDDEN, "File is not readable") };
    let disposition = if download { "attachment" } else { "inline" };
    let safe_name = name.replace(['"', '\r', '\n'], "");
    let ascii_name: String = safe_name.chars().map(|c| if c.is_ascii_alphanumeric() || " ._-()".contains(c) { c } else { '_' }).collect();
    let encoded_name = utf8_percent_encode(&safe_name, NON_ALPHANUMERIC).to_string();
    let content_type = if is_image_or_pdf { mime.to_string() } else if inline { "text/plain; charset=utf-8".into() } else { "application/octet-stream".into() };
    let stream = ReaderStream::new(file);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, metadata.len().to_string())
        .header(header::CONTENT_DISPOSITION, format!("{disposition}; filename=\"{ascii_name}\"; filename*=UTF-8''{encoded_name}"))
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Could not stream file"))
}

async fn css() -> Response {
    Response::builder().header(header::CONTENT_TYPE, "text/css; charset=utf-8").header(header::CACHE_CONTROL, "no-cache").body(Body::from(include_str!("../web/app.css"))).expect("valid CSS response")
}

async fn js() -> Response {
    Response::builder().header(header::CONTENT_TYPE, "application/javascript; charset=utf-8").header(header::CACHE_CONTROL, "no-cache").body(Body::from(include_str!("../web/app.js"))).expect("valid JS response")
}

async fn manifest() -> Response {
    Response::builder().header(header::CONTENT_TYPE, "application/manifest+json; charset=utf-8").body(Body::from(include_str!("../web/manifest.webmanifest"))).expect("valid PWA manifest response")
}

async fn app_icon() -> Response {
    Response::builder().header(header::CONTENT_TYPE, "image/svg+xml").body(Body::from(include_str!("../web/app-icon.svg"))).expect("valid PWA icon response")
}

async fn app_icon_192() -> Response {
    Response::builder().header(header::CONTENT_TYPE, "image/png").body(Body::from(&include_bytes!("../web/app-icon-192.png")[..])).expect("valid 192px PWA icon response")
}

async fn app_icon_512() -> Response {
    Response::builder().header(header::CONTENT_TYPE, "image/png").body(Body::from(&include_bytes!("../web/app-icon-512.png")[..])).expect("valid 512px PWA icon response")
}

async fn service_worker() -> Response {
    Response::builder().header(header::CONTENT_TYPE, "application/javascript; charset=utf-8").header("Service-Worker-Allowed", "/files/").body(Body::from(include_str!("../web/sw.js"))).expect("valid service worker response")
}

async fn not_found() -> Response { error(StatusCode::NOT_FOUND, "Not found") }

async fn security_headers(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response.headers_mut().insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response.headers_mut().insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'self'; style-src 'self'; script-src 'self'; img-src 'self' data: blob:; frame-src 'self' blob:; object-src 'self' blob:; base-uri 'none'; frame-ancestors 'none'"));
    response
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(ErrorReply { error: message.into() })).into_response()
}

fn error_response(status: StatusCode, message: &str) -> Response { error(status, message) }
