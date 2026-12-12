//! Static asset hosting for `apps/village-web/dist` directly from `pao-host` at `/village/`.
//!
//! Lets both desktop browsers and the native iOS `pao-mobile` WKWebView load the 3D Agent Village
//! directly from `pao-host` without running a separate Vite dev server.

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use std::path::{Component, PathBuf};

fn resolve_village_dist_dir() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("PAO_VILLAGE_DIR") {
        let p = PathBuf::from(custom);
        if p.join("index.html").is_file() {
            return Some(p);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let candidate = cwd.join("apps/village-web/dist");
        if candidate.join("index.html").is_file() {
            return Some(candidate);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        // target/release/pao-host -> repo root -> apps/village-web/dist
        if let Some(root) = exe.parent().and_then(|p| p.parent()).and_then(|p| p.parent()) {
            let candidate = root.join("apps/village-web/dist");
            if candidate.join("index.html").is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn content_type_for(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "glb" => "model/gltf-binary",
        "gltf" => "model/gltf+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn safe_relative_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim_start_matches('/');
    if trimmed.is_empty() {
        return Some(PathBuf::from("index.html"));
    }
    let mut out = PathBuf::new();
    for comp in std::path::Path::new(trimmed).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if out.as_os_str().is_empty() { Some(PathBuf::from("index.html")) } else { Some(out) }
}

async fn serve_relative(rel_raw: &str) -> Response {
    let Some(root) = resolve_village_dist_dir() else {
        return (
            StatusCode::NOT_FOUND,
            "village-web build not found (run `npm run build` in apps/village-web or set PAO_VILLAGE_DIR)",
        )
            .into_response();
    };
    let Some(rel) = safe_relative_path(rel_raw) else {
        return (StatusCode::BAD_REQUEST, "invalid path").into_response();
    };
    let target = root.join(&rel);
    let file_path = if target.is_file() {
        target
    } else if rel.extension().is_none() {
        root.join("index.html")
    } else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };

    match tokio::fs::read(&file_path).await {
        Ok(bytes) => {
            let mime = content_type_for(&file_path);
            let mut resp = (StatusCode::OK, bytes).into_response();
            resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
            resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            resp
        }
        Err(_) => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

pub(super) async fn redirect_to_slash() -> Redirect {
    Redirect::permanent("/village/")
}

pub(super) async fn serve_index() -> Response {
    serve_relative("index.html").await
}

pub(super) async fn serve_asset(Path(path): Path<String>) -> Response {
    serve_relative(&path).await
}

#[cfg(test)]
mod tests {
    use super::{content_type_for, safe_relative_path};
    use std::path::Path;

    #[test]
    fn blocks_path_traversal_and_maps_glb_mime() {
        assert!(safe_relative_path("../secret").is_none());
        assert!(safe_relative_path("models/../../etc/passwd").is_none());
        assert_eq!(safe_relative_path("").as_deref(), Some(Path::new("index.html")));
        assert_eq!(
            safe_relative_path("models/characters/owl.glb").as_deref(),
            Some(Path::new("models/characters/owl.glb"))
        );
        assert_eq!(content_type_for(Path::new("owl.glb")), "model/gltf-binary");
        assert_eq!(content_type_for(Path::new("manifest.webmanifest")), "application/manifest+json; charset=utf-8");
    }
}
