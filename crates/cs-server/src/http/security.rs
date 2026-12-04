//! Console transport security.
//!
//! The session cookie only works over HTTPS. Two misconfigurations are worth
//! reporting instead of leaving the operator with "login succeeded, then every
//! request says 请先登录":
//!
//! - `CS_ENV=production` with `CS_COOKIE_SECURE=false`: the cookie travels over
//!   plaintext HTTP and anybody on the path can take over the session.
//! - `CS_COOKIE_SECURE=true` served over plaintext HTTP: the browser drops the
//!   `Secure` cookie, so the session never sticks.
//!
//! The first is allowed (an intranet deployment without TLS is a legitimate
//! choice) and surfaces as a permanent warning in the web console and as a
//! WARN in the server log; the second makes login impossible, so `/auth/login`
//! is rejected with an explanation that the login page shows, and the same
//! explanation is written to the server console.

use axum::extract::{Request, State};
use axum::http::{header, uri::Authority, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use axum::Json;
use serde::Serialize;

use crate::error::ApiError;
use crate::Config;

/// How the console is served, as far as this process can tell.
#[derive(Debug, Clone, Copy)]
pub struct SecurityPosture {
    /// Console login is enabled (`production`).
    production: bool,
    /// The session cookie carries `Secure`.
    cookie_secure: bool,
}

impl SecurityPosture {
    pub fn new(config: &Config) -> Self {
        Self {
            production: !config.env.is_dev(),
            cookie_secure: config.cookie_secure,
        }
    }
}

/// `GET /api/v1/security` — how this console is served and what to fix.
///
/// Public on purpose: the login page has to be able to explain why signing in
/// cannot work, and it is not secret whether the cookie is marked `Secure`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleSecurity {
    /// `production` or `dev`.
    env: &'static str,
    /// Session cookie carries `Secure`.
    cookie_secure: bool,
    /// This request arrived over HTTPS (directly or through a proxy that sets
    /// `X-Forwarded-Proto`), or from a loopback host, which browsers treat as a
    /// secure context.
    secure_request: bool,
    /// Actionable, always-shown messages; empty when nothing is wrong.
    warnings: Vec<&'static str>,
}

const INSECURE_COOKIE: &str = "生产环境未启用 CS_COOKIE_SECURE：登录态 Cookie 会以明文 HTTP 传输，\
同一网络里任何人都能抓取并复用会话。请在前面加 HTTPS 反向代理并把 CS_COOKIE_SECURE 设为 true；\
只有本机调试才应保持 false。";

const HTTPS_REQUIRED: &str =
    "当前请求不是 HTTPS，而会话 Cookie 标记了 Secure：浏览器会直接丢弃它，\
登录看似成功，随后每个请求都会提示未登录。请通过 HTTPS 访问（反向代理需发送 \
X-Forwarded-Proto: https），或把 CS_COOKIE_SECURE 设为 false。";

impl ConsoleSecurity {
    fn describe(posture: &SecurityPosture, headers: &HeaderMap) -> Self {
        let secure_request = request_is_secure(headers);
        let mut warnings = Vec::new();
        // Dev mode has no session at all, so neither warning applies there.
        if posture.production {
            if !posture.cookie_secure {
                warnings.push(INSECURE_COOKIE);
            } else if !secure_request {
                warnings.push(HTTPS_REQUIRED);
            }
        }
        Self {
            env: if posture.production {
                "production"
            } else {
                "dev"
            },
            cookie_secure: posture.cookie_secure,
            secure_request,
            warnings,
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/security",
    tag = "Console",
    responses((status = 200, description = "Console transport security", body = ConsoleSecurity))
)]
pub async fn status(
    State(posture): State<SecurityPosture>,
    headers: HeaderMap,
) -> Json<ConsoleSecurity> {
    Json(ConsoleSecurity::describe(&posture, &headers))
}

/// Reject login when the session cookie cannot work over this transport, with
/// a message that says what to change.
///
/// This is attached only to `/auth/login`. Other console endpoints keep their
/// normal `401 请先登录` semantics (which the existing clients and tests rely
/// on), `/health` keeps speaking plain HTTP for the container healthcheck,
/// agent endpoints use a bearer token instead of a cookie, and `/security`
/// stays reachable so the login page can explain the problem.
pub async fn require_secure_login(
    State(posture): State<SecurityPosture>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    if posture.production && posture.cookie_secure && !request_is_secure(request.headers()) {
        tracing::error!(
            method = %request.method(),
            path = %request.uri().path(),
            host = ?request.headers().get(header::HOST).and_then(|value| value.to_str().ok()),
            "HTTPS required: the session cookie is Secure but the login request arrived over plaintext HTTP; returning 426 https_required"
        );
        return Err(ApiError::new(
            StatusCode::UPGRADE_REQUIRED,
            "https_required",
            HTTPS_REQUIRED,
        ));
    }
    Ok(next.run(request).await)
}

/// True when the request arrived over TLS: the proxy said so, or the request
/// targets loopback, which browsers treat as a secure context (a `Secure` cookie
/// is accepted there, which is what makes `ssh -L 8080:127.0.0.1:8080` work).
fn request_is_secure(headers: &HeaderMap) -> bool {
    if let Some(proto) = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
    {
        // Proxies may append; the first entry is the client-facing scheme.
        return proto
            .split(',')
            .next()
            .is_some_and(|scheme| scheme.trim().eq_ignore_ascii_case("https"));
    }
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .is_some_and(host_is_loopback)
}

fn host_is_loopback(host: &str) -> bool {
    let Ok(authority) = host.parse::<Authority>() else {
        return false;
    };
    let name = authority.host();
    let ip = name
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(name);
    match ip.parse::<std::net::IpAddr>() {
        Ok(addr) => addr.is_loopback(),
        Err(_) => name.eq_ignore_ascii_case("localhost"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(entries: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in entries {
            map.insert(*name, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    fn posture(production: bool, cookie_secure: bool) -> SecurityPosture {
        SecurityPosture {
            production,
            cookie_secure,
        }
    }

    #[test]
    fn plaintext_cookie_in_production_warns() {
        let described = ConsoleSecurity::describe(
            &posture(true, false),
            &headers(&[("host", "10.0.0.5:8080")]),
        );
        assert_eq!(described.env, "production");
        assert_eq!(described.warnings, vec![INSECURE_COOKIE]);
    }

    #[test]
    fn secure_cookie_over_plain_http_is_an_error_case() {
        let described =
            ConsoleSecurity::describe(&posture(true, true), &headers(&[("host", "10.0.0.5:8080")]));
        assert!(!described.secure_request);
        assert_eq!(described.warnings, vec![HTTPS_REQUIRED]);
    }

    #[test]
    fn https_proxy_header_satisfies_the_secure_cookie() {
        let described = ConsoleSecurity::describe(
            &posture(true, true),
            &headers(&[
                ("host", "crabscheduler.example.com"),
                ("x-forwarded-proto", "https"),
            ]),
        );
        assert!(described.secure_request);
        assert!(described.warnings.is_empty());
    }

    #[test]
    fn loopback_counts_as_a_secure_context() {
        for host in ["localhost:8080", "127.0.0.1:8080", "[::1]:8080"] {
            let described =
                ConsoleSecurity::describe(&posture(true, true), &headers(&[("host", host)]));
            assert!(described.secure_request, "{host}");
            assert!(described.warnings.is_empty(), "{host}");
        }
        assert!(!host_is_loopback("10.0.0.5:8080"));
        assert!(!host_is_loopback("crabscheduler.example.com"));
    }

    #[test]
    fn dev_mode_reports_no_warnings() {
        for secure in [true, false] {
            let described = ConsoleSecurity::describe(&posture(false, secure), &HeaderMap::new());
            assert_eq!(described.env, "dev");
            assert!(described.warnings.is_empty());
        }
    }

    #[test]
    fn proxy_scheme_list_uses_the_first_entry() {
        let described = ConsoleSecurity::describe(
            &posture(true, true),
            &headers(&[
                ("host", "crabscheduler.example.com"),
                ("x-forwarded-proto", "https, http"),
            ]),
        );
        assert!(described.secure_request);

        let described = ConsoleSecurity::describe(
            &posture(true, true),
            &headers(&[
                ("host", "crabscheduler.example.com"),
                ("x-forwarded-proto", "http"),
            ]),
        );
        assert!(!described.secure_request);
    }
}
