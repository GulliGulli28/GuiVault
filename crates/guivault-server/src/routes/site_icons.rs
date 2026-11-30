//! Le relais des icônes de sites (`web/src/lib/siteIcon.ts`) : l'interface
//! web ne peut pas lire un autre site (CORS), le serveur le fait pour elle.
//! Il voit donc l'adresse du site demandé, et le site voit l'adresse du
//! serveur.
//!
//! Le risque est qu'un membre se serve du serveur pour lire ce qu'il ne
//! voit pas (son réseau interne). D'où :
//!
//! - le serveur cherche l'icône **lui-même** (page d'accueil, `<link
//!   rel="icon">`, `/favicon.ico`) et ne rend **que des octets d'image**
//!   reconnus à leur signature (PNG, ICO, GIF, JPEG, WebP) — jamais une page ;
//! - les adresses privées, locales, de lien, réservées sont refusées
//!   (`GUIVAULT_SITE_ICONS_PRIVATE=true` les permet, pour des sites
//!   internes) ; la vérification porte sur les adresses résolues, et la
//!   connexion est épinglée à l'adresse vérifiée, à chaque redirection
//!   (suivies à la main, 5 au plus) ;
//! - `GET` sans cookies, 8 s et 512 Kio par réponse, 8 recherches à la fois.
//!
//! `GUIVAULT_SITE_ICONS=false` : aucune requête, `404 site_icons_disabled`.
use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::state::AppState;
use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use reqwest::Url;
use std::net::{IpAddr, SocketAddr};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::sync::Semaphore;

const MAX_BYTES: usize = 512 * 1024;
const MAX_REDIRECTS: usize = 5;
const TIMEOUT: Duration = Duration::from_secs(8);
/// La taille visée par le client (`ICON_SIZE`) : la plus proche par au-dessus.
const TARGET: u32 = 64;

static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(8));

#[derive(serde::Deserialize)]
pub struct SiteIconQuery {
    url: String,
}

fn disabled() -> AppError {
    AppError::new(
        StatusCode::NOT_FOUND,
        "site_icons_disabled",
        "la récupération des icônes de sites est désactivée sur ce serveur",
    )
}

fn not_found() -> AppError {
    AppError::new(
        StatusCode::NOT_FOUND,
        "icon_not_found",
        "pas d'icône lisible sur ce site",
    )
}

/// `GET /lookups/site-icon?url=…` : l'icône du site de cette adresse, en
/// octets d'image (son type dans `Content-Type`).
pub async fn site_icon(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(q): Query<SiteIconQuery>,
) -> ApiResult<Response> {
    if !state.config.site_icons {
        return Err(disabled());
    }
    let site = Url::parse(q.url.trim())
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
        .ok_or_else(|| AppError::bad_request("invalid_url", "adresse http(s) attendue"))?;
    let private = state.config.site_icons_private;
    let _slot = SLOTS.acquire().await.map_err(|_| not_found())?;

    // La page d'accueil (ou celle donnée), pour ses `<link rel="icon">`.
    let mut base = site.clone();
    let mut html = String::new();
    match get(&site, private).await {
        Ok(page) => {
            base = page.url;
            if page.content_type.is_empty() || page.content_type.contains("html") {
                html = String::from_utf8_lossy(&page.body).into_owned();
            }
        }
        Err(Fetch::Private) => {
            return Err(AppError::bad_request(
                "private_address",
                "adresse privée ou locale : refusée par ce serveur",
            ));
        }
        Err(Fetch::Other) => {}
    }
    for candidate in icon_candidates(&html, &base).into_iter().take(5) {
        let Ok(got) = get(&candidate, private).await else {
            continue;
        };
        if let Some(kind) = image_kind(&got.body) {
            return Ok((
                [
                    (header::CONTENT_TYPE, HeaderValue::from_static(kind)),
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                ],
                got.body,
            )
                .into_response());
        }
    }
    Err(not_found())
}

struct Got {
    url: Url,
    content_type: String,
    body: Vec<u8>,
}

enum Fetch {
    /// Une adresse privée ou locale, refusée.
    Private,
    Other,
}

/// Une adresse qu'on n'atteint pas depuis Internet : boucle, réseau privé,
/// lien local, partagée (CGNAT), réservée, multidiffusion.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                || o[0] >= 240
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private(IpAddr::V4(v4));
            }
            let s = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || s[0] == 0x2001 && s[1] == 0x0db8
        }
    }
}

/// Une adresse vérifiée (résolue, publique sauf permission), sur laquelle
/// la connexion est épinglée — la résolution ne peut pas changer entre la
/// vérification et la requête.
async fn checked_addr(url: &Url, private: bool) -> Result<SocketAddr, Fetch> {
    let host = url.host_str().ok_or(Fetch::Other)?;
    let port = url.port_or_known_default().ok_or(Fetch::Other)?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addrs: Vec<SocketAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::time::timeout(TIMEOUT, tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| Fetch::Other)?
            .map_err(|_| Fetch::Other)?
            .collect(),
    };
    if addrs.is_empty() {
        return Err(Fetch::Other);
    }
    // Une seule adresse privée parmi les réponses suffit à refuser : sinon
    // un DNS qui alterne passerait.
    if !private && addrs.iter().any(|a| is_private(a.ip())) {
        return Err(Fetch::Private);
    }
    Ok(addrs[0])
}

async fn get(start: &Url, private: bool) -> Result<Got, Fetch> {
    let mut url = start.clone();
    for _ in 0..=MAX_REDIRECTS {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(Fetch::Other);
        }
        let addr = checked_addr(&url, private).await?;
        let host = url.host_str().ok_or(Fetch::Other)?.to_string();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .resolve(&host, addr)
            .user_agent(concat!(
                "Mozilla/5.0 (compatible; GuiVault/",
                env!("CARGO_PKG_VERSION"),
                ")"
            ))
            .build()
            .map_err(|_| Fetch::Other)?;
        let mut res = client.get(url.clone()).send().await.map_err(|_| Fetch::Other)?;
        if res.status().is_redirection() {
            let next = res
                .headers()
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|l| url.join(l).ok())
                .ok_or(Fetch::Other)?;
            url = next;
            continue;
        }
        if !res.status().is_success() || res.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
            return Err(Fetch::Other);
        }
        let content_type = res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(|_| Fetch::Other)? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_BYTES {
                return Err(Fetch::Other);
            }
        }
        return Ok(Got {
            url,
            content_type,
            body,
        });
    }
    Err(Fetch::Other)
}

/// Le type d'une image d'après sa signature ; `None` pour tout le reste
/// (une page, un SVG, du texte) — rien d'autre ne sort du relais.
pub fn image_kind(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(&[0, 0, 1, 0]) && b.len() > 6 {
        Some("image/x-icon")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let b = tag.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && !(b[i].is_ascii_alphabetic() || b[i] == b'_' || b[i] == b':') {
            i += 1;
        }
        let start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'-' | b'_' | b':' | b'.')) {
            i += 1;
        }
        let name = tag[start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            continue;
        }
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
            let q = b[i];
            i += 1;
            let s = i;
            while i < b.len() && b[i] != q {
                i += 1;
            }
            let v = &tag[s..i.min(b.len())];
            i += 1;
            v
        } else {
            let s = i;
            while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                i += 1;
            }
            &tag[s..i]
        };
        out.push((name, value.replace("&amp;", "&").trim().to_string()));
    }
    out
}

/// Les balises `<name …>` d'un texte, sans tenir compte de la casse.
fn tags<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{name}");
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(p) = lower[at..].find(&open) {
        let s = at + p;
        let after = lower.as_bytes().get(s + open.len()).copied().unwrap_or(b'>');
        let Some(end) = lower[s..].find('>') else { break };
        if after.is_ascii_whitespace() || after == b'>' || after == b'/' {
            out.push(&html[s..s + end + 1]);
        }
        at = s + end + 1;
    }
    out
}

/// Les icônes qu'une page annonce, la plus proche de 64 px par au-dessus
/// d'abord, puis les plus petites, puis `/favicon.ico` — l'ordre de
/// `iconCandidates` côté client.
pub fn icon_candidates(html: &str, page: &Url) -> Vec<Url> {
    let head = &html[..html.len().min(200_000)];
    let head = &head[..(0..=head.len()).rev().find(|&i| head.is_char_boundary(i)).unwrap_or(0)];
    let base = tags(head, "base")
        .first()
        .and_then(|t| attributes(t).into_iter().find(|(k, _)| k == "href"))
        .and_then(|(_, v)| page.join(&v).ok())
        .unwrap_or_else(|| page.clone());
    let mut found: Vec<(Url, u32)> = Vec::new();
    for tag in tags(head, "link") {
        let attrs = attributes(tag);
        let get = |k: &str| {
            attrs
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_str())
                .unwrap_or("")
        };
        let rel = get("rel").to_ascii_lowercase();
        let rel: Vec<&str> = rel.split_whitespace().collect();
        let touch = rel.contains(&"apple-touch-icon") || rel.contains(&"apple-touch-icon-precomposed");
        if !rel.contains(&"icon") && !touch {
            continue;
        }
        let Ok(url) = base.join(get("href")) else { continue };
        if !matches!(url.scheme(), "http" | "https") || get("href").is_empty() {
            continue;
        }
        let sizes = get("sizes").to_ascii_lowercase();
        let listed = sizes
            .split_whitespace()
            .filter_map(|s| s.split_once('x'))
            .filter_map(|(w, h)| Some(w.parse::<u32>().ok()?.max(h.parse::<u32>().ok()?)))
            .max();
        let svg = get("type").contains("svg") || url.path().ends_with(".svg");
        let size = listed.unwrap_or(if sizes == "any" || svg {
            512
        } else if touch {
            180
        } else {
            32
        });
        found.push((url, size));
    }
    let mut big: Vec<_> = found.iter().filter(|(_, s)| *s >= TARGET).cloned().collect();
    big.sort_by_key(|(_, s)| *s);
    let mut small: Vec<_> = found.iter().filter(|(_, s)| *s < TARGET).cloned().collect();
    small.sort_by_key(|(_, s)| std::cmp::Reverse(*s));
    let mut out: Vec<Url> = Vec::new();
    for (u, _) in big.into_iter().chain(small) {
        if !out.contains(&u) {
            out.push(u);
        }
    }
    if let Ok(ico) = page.join("/favicon.ico")
        && !out.contains(&ico)
    {
        out.push(ico);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_in_the_client_order() {
        let html = r#"<html><head>
          <link rel="icon" href="/f16.png" sizes="16x16">
          <link rel="shortcut icon" href='/f32.png' sizes="32x32">
          <LINK REL="apple-touch-icon" HREF="https://cdn.example.com/touch.png">
          <link rel="icon" type="image/png" sizes="96x96" href="f96.png?v=1&amp;x=2">
          <link rel="mask-icon" href="/mask.svg">
          <link rel="stylesheet" href="/s.css">
          <link rel="icon" href="javascript:alert(1)">
        </head>"#;
        let page = Url::parse("https://example.com/app/").unwrap();
        let got: Vec<String> = icon_candidates(html, &page).iter().map(|u| u.to_string()).collect();
        assert_eq!(
            got,
            [
                "https://example.com/app/f96.png?v=1&x=2",
                "https://cdn.example.com/touch.png",
                "https://example.com/f32.png",
                "https://example.com/f16.png",
                "https://example.com/favicon.ico",
            ]
        );
        let based = icon_candidates(
            r#"<base href="https://static.example.com/"><link rel=icon href=i.png>"#,
            &page,
        );
        assert_eq!(based[0].as_str(), "https://static.example.com/i.png");
    }

    #[test]
    fn only_image_bytes_leave_the_relay() {
        assert_eq!(image_kind(b"\x89PNG\r\n\x1a\nxxxx"), Some("image/png"));
        assert_eq!(image_kind(&[0, 0, 1, 0, 1, 0, 16, 16]), Some("image/x-icon"));
        assert_eq!(image_kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_kind(b"<html>secret intranet</html>"), None);
        assert_eq!(image_kind(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), None);
    }

    #[test]
    fn private_addresses_are_refused() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.20.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(is_private(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "93.184.216.34", "2606:4700::1111"] {
            assert!(!is_private(ip.parse().unwrap()), "{ip}");
        }
    }
}
