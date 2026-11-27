#![cfg(feature = "native")]

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use async_trait::async_trait;
use hyz_contract::router::{ControlOperation, ControlResult};
use hyz_things::{
    adapters::{
        inbound::http::{app, app_with_control, app_with_control_and_allowed_origins},
        outbound::portal_config::parse_public_config,
    },
    application::{
        ports::{PortalControlError, PortalControlHandler},
        status::PortalStatus,
    },
    domain::{
        panel::{DisplayStatus, PanelSnapshot},
        status::{
            Component, Issue, LanTunEffective, LanTunStatus, LocalSystemProxyEffective,
            LocalSystemProxyStatus, MihomoCoreStatus, ProxyResourceState, ProxyStatus,
            RouterStatus, SnapshotState, StatusSnapshot, SystemStats,
        },
    },
};

#[derive(Default)]
struct FakeControl {
    display_mutations: AtomicUsize,
    fail_display: bool,
}

#[async_trait]
impl PortalControlHandler for FakeControl {
    async fn handle(
        &self,
        operation: ControlOperation,
    ) -> Result<ControlResult, PortalControlError> {
        match operation {
            ControlOperation::Status {} => Ok(ControlResult::Status {
                snapshot: Box::new(StatusSnapshot {
                    state: SnapshotState::Degraded,
                    observed_at_unix_ms: 123,
                    router: Component::available(RouterStatus::default()),
                    proxy: Component::unavailable(Issue::new(
                        "proxy_unavailable",
                        "Proxy status is unavailable",
                    )),
                    tailscale: Component::unavailable(Issue::new(
                        "tailscale_unavailable",
                        "Tailscale status is unavailable",
                    )),
                    system: Component::degraded(
                        SystemStats::default(),
                        Issue::new("stats_partial", "Some system statistics are unavailable"),
                    ),
                }),
            }),
            ControlOperation::PanelStatus { .. } => Ok(ControlResult::PanelStatus {
                snapshot: Box::new(PanelSnapshot {
                    display: Component::available(DisplayStatus {
                        enabled: false,
                        brightness: 0,
                        actual_brightness: 0,
                        max_brightness: 255,
                    }),
                    proxy_groups: Component::available(Vec::new()),
                }),
            }),
            ControlOperation::Display { .. } => {
                self.display_mutations.fetch_add(1, Ordering::SeqCst);
                if self.fail_display {
                    Err(PortalControlError::remote(
                        "display_conflict",
                        "internal sensitive detail: /userdata/credentials",
                    ))
                } else {
                    Ok(ControlResult::Completed {
                        message: "display applied".to_owned(),
                    })
                }
            }
            ControlOperation::ProxyDelayRefresh { .. } => {
                Ok(ControlResult::ProxyDelays { groups: Vec::new() })
            }
            _ => Err(PortalControlError::remote(
                "test_unsupported_operation",
                "unsupported fake operation",
            )),
        }
    }
}

fn read_status(control: Arc<dyn PortalControlHandler>) -> PortalStatus {
    PortalStatus::new(control)
}

fn http_request(address: SocketAddr, method: &str, path: &str) -> String {
    http_request_with_headers(address, method, path, &[])
}

fn http_request_with_headers(
    address: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> String {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .expect("connect to test server");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set read timeout");
    let extra_headers = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect::<String>();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nAccept: application/json\r\n{extra_headers}\r\n"
    )
    .expect("write request");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("read response");
    response
}

fn response_header(response: &str, name: &str) -> Option<String> {
    response
        .split("\r\n\r\n")
        .next()
        .into_iter()
        .flat_map(str::lines)
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
}

fn http_json_request(
    address: SocketAddr,
    path: &str,
    origin: &str,
    csrf: Option<&str>,
    body: &str,
) -> String {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .expect("connect to test server");
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set read timeout");
    let csrf = csrf
        .map(|value| format!("X-HYZ-CSRF: {value}\r\n"))
        .unwrap_or_default();
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: 192.168.8.1\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{csrf}Connection: close\r\n\r\n{body}",
        body.len(),
    )
    .expect("write JSON request");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("read response");
    response
}

#[tokio::test]
async fn serves_partial_degraded_status_with_strict_http_policy() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("read test address");
    let control: Arc<dyn PortalControlHandler> = Arc::new(FakeControl::default());
    let server = tokio::spawn(async move {
        axum::serve(listener, app(read_status(control)))
            .await
            .expect("serve test app");
    });

    let status =
        tokio::task::spawn_blocking(move || http_request(address, "GET", "/api/v1/status"))
            .await
            .expect("join test client");
    assert!(status.starts_with("HTTP/1.1 200 OK\r\n"));
    let status_lower = status.to_ascii_lowercase();
    assert!(status_lower.contains("content-security-policy:"));
    assert!(status_lower.contains("script-src 'self' 'wasm-unsafe-eval'"));
    assert!(!status_lower.contains("'unsafe-inline'"));
    assert!(!status_lower.contains("script-src 'self' 'unsafe-eval'"));
    assert!(status_lower.contains("x-frame-options: deny"));
    assert!(status_lower.contains("x-hyz-request-id:"));
    assert!(status_lower.contains(
        "permissions-policy: camera=(), microphone=(self), geolocation=(), payment=(), usb=()"
    ));
    assert!(!status_lower.contains("access-control-allow-origin:"));
    assert!(status.contains("\"state\":\"degraded\""));
    assert!(status.contains("\"observed_at_unix_ms\":123"));
    assert!(status.contains("\"proxy\":{\"state\":\"unavailable\""));
    assert!(status.contains("\"tailscale\":{\"state\":\"unavailable\""));
    assert!(!status.contains("login_url"));
    assert!(!status.contains("auth_key"));
    assert!(status.contains("\"system\":{\"state\":\"degraded\""));

    let api_address = server_address(&server, address);
    let unknown = tokio::task::spawn_blocking(move || {
        http_request(api_address, "GET", "/api/v1/does-not-exist")
    })
    .await
    .expect("join unknown API client");
    assert!(unknown.starts_with("HTTP/1.1 404 Not Found\r\n"));
    assert!(unknown
        .to_ascii_lowercase()
        .contains("content-type: application/json"));
    assert!(!unknown.contains("Frontend bundle is not installed"));

    let method_address = server_address(&server, address);
    let head =
        tokio::task::spawn_blocking(move || http_request(method_address, "HEAD", "/api/v1/health"))
            .await
            .expect("join method client");
    assert!(head.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));

    let health_address = server_address(&server, address);
    let health =
        tokio::task::spawn_blocking(move || http_request(health_address, "GET", "/api/v1/health"))
            .await
            .expect("join health client");
    assert!(health.contains("\"status\":\"alive\""));
    assert!(health.contains("\"check\":\"liveness\""));
    assert!(health.contains("\"readiness_assessed\":false"));

    let old_auth_address = server_address(&server, address);
    let old_auth = tokio::task::spawn_blocking(move || {
        http_request(old_auth_address, "GET", "/api/v1/admin/session")
    })
    .await
    .expect("join removed administrator alias client");
    assert!(old_auth.starts_with("HTTP/1.1 404 Not Found\r\n"));

    let auth_address = server_address(&server, address);
    let auth = tokio::task::spawn_blocking(move || {
        http_request(auth_address, "GET", "/api/v1/auth/session")
    })
    .await
    .expect("join approved authentication path client");
    assert!(auth.starts_with("HTTP/1.1 503 Service Unavailable\r\n"));
    assert!(auth.contains("\"code\":\"auth_unavailable\""));
    assert!(auth.to_ascii_lowercase().contains("x-hyz-request-id:"));

    let root_address = server_address(&server, address);
    let root = tokio::task::spawn_blocking(move || http_request(root_address, "GET", "/"))
        .await
        .expect("join frontend root client");
    assert!(root.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(root.contains("cache-control: no-cache, must-revalidate"));
    let root_etag = response_header(&root, "etag").expect("frontend root etag");
    let root_not_modified_address = server_address(&server, address);
    let root_not_modified_etag = root_etag.clone();
    let root_not_modified = tokio::task::spawn_blocking(move || {
        http_request_with_headers(
            root_not_modified_address,
            "GET",
            "/",
            &[("If-None-Match", root_not_modified_etag.as_str())],
        )
    })
    .await
    .expect("join frontend root conditional client");
    assert!(root_not_modified.starts_with("HTTP/1.1 304 Not Modified\r\n"));
    assert!(root_not_modified.contains("cache-control: no-cache, must-revalidate"));
    assert!(root_not_modified.contains(&format!("etag: {root_etag}")));
    let bootstrap_path = root
        .split("src=\"")
        .skip(1)
        .filter_map(|value| value.split('"').next())
        .find(|path| path.starts_with("/router-bootstrap.js?v="))
        .expect("versioned bootstrap src");
    assert_eq!(bootstrap_path.len(), "/router-bootstrap.js?v=".len() + 16);

    let bootstrap_address = server_address(&server, address);
    let bootstrap_path = bootstrap_path.to_owned();
    let bootstrap = tokio::task::spawn_blocking(move || {
        http_request(bootstrap_address, "GET", &bootstrap_path)
    })
    .await
    .expect("join bootstrap client");
    assert!(bootstrap.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(bootstrap.contains("content-type: text/javascript"));
    assert!(bootstrap.contains("cache-control: public, max-age=31536000, immutable"));
    assert!(response_header(&bootstrap, "etag").is_some());
    assert!(bootstrap.contains("import init"));

    let stylesheet_path = root
        .split("rel=\"stylesheet\" href=\"")
        .nth(1)
        .and_then(|value| value.split('"').next())
        .expect("fingerprinted stylesheet path");
    let stylesheet_address = server_address(&server, address);
    let stylesheet_path = stylesheet_path.to_owned();
    let stylesheet = tokio::task::spawn_blocking(move || {
        http_request(stylesheet_address, "GET", &stylesheet_path)
    })
    .await
    .expect("join stylesheet client");
    assert!(stylesheet.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(stylesheet.contains("cache-control: public, max-age=31536000, immutable"));
    assert!(response_header(&stylesheet, "etag").is_some());

    let manifest_address = server_address(&server, address);
    let manifest = tokio::task::spawn_blocking(move || {
        http_request(manifest_address, "GET", "/manifest.webmanifest")
    })
    .await
    .expect("join manifest client");
    assert!(manifest.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(manifest.contains("cache-control: public, max-age=3600"));
    assert!(response_header(&manifest, "etag").is_some());

    let unversioned_bootstrap_address = server_address(&server, address);
    let unversioned_bootstrap = tokio::task::spawn_blocking(move || {
        http_request(unversioned_bootstrap_address, "GET", "/router-bootstrap.js")
    })
    .await
    .expect("join unversioned bootstrap client");
    assert!(unversioned_bootstrap.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(unversioned_bootstrap.contains("cache-control: no-store"));

    let stale_address = server_address(&server, address);
    let stale = tokio::task::spawn_blocking(move || {
        http_request(stale_address, "GET", "/router-web-stale.js")
    })
    .await
    .expect("join stale asset client");
    assert!(stale.starts_with("HTTP/1.1 404 Not Found\r\n"));
    assert!(!stale.contains("<!doctype html>"));

    let route_address = server_address(&server, address);
    let route =
        tokio::task::spawn_blocking(move || http_request(route_address, "GET", "/dashboard"))
            .await
            .expect("join SPA route client");
    assert!(route.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(route.contains("<!doctype html>"));

    server.abort();
}

#[tokio::test]
async fn remote_control_code_survives_http_mapping_without_leaking_remote_detail() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind remote error test listener");
    let address = listener
        .local_addr()
        .expect("read remote error test address");
    let control = Arc::new(FakeControl {
        fail_display: true,
        ..FakeControl::default()
    });
    let server_control: Arc<dyn PortalControlHandler> = control;
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app_with_control(
                read_status(server_control.clone()),
                server_control,
                "csrf-test".to_owned(),
                address.port(),
            ),
        )
        .await
        .expect("serve remote error test app");
    });

    let origin = format!("http://192.168.8.1:{}", address.port());
    let response = tokio::task::spawn_blocking(move || {
        http_json_request(
            address,
            "/api/v1/control/display",
            &origin,
            Some("csrf-test"),
            r#"{"enabled":true,"brightness":128}"#,
        )
    })
    .await
    .expect("join remote error client");

    assert!(response.starts_with("HTTP/1.1 409 Conflict\r\n"));
    assert!(response.contains(r#""code":"display_conflict""#));
    assert!(response.contains("Router control request conflicts with current state"));
    assert!(!response.contains("/userdata/credentials"));
    assert!(!response.contains("internal sensitive detail"));
    assert!(response.to_ascii_lowercase().contains("x-hyz-request-id:"));

    server.abort();
}

#[tokio::test]
async fn configured_https_origin_allows_mutation_and_keeps_port_exact() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind configured-origin test listener");
    let address = listener
        .local_addr()
        .expect("read configured-origin address");
    let control = Arc::new(FakeControl::default());
    let server_control: Arc<dyn PortalControlHandler> = control.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app_with_control_and_allowed_origins(
                read_status(server_control.clone()),
                server_control,
                "csrf-test".to_owned(),
                address.port(),
                parse_public_config("ALIYUN_DOMAIN=example.invalid\nALIYUN_RR=things\n", 8080)
                    .expect("derive configured public origin")
                    .allowed_origins,
            ),
        )
        .await
        .expect("serve configured-origin test app");
    });

    let allowed = tokio::task::spawn_blocking({
        let origin = "https://things.example.invalid:8080".to_owned();
        move || {
            http_json_request(
                address,
                "/api/v1/control/display",
                &origin,
                Some("csrf-test"),
                r#"{"enabled":true,"brightness":128}"#,
            )
        }
    })
    .await
    .expect("join configured-origin request");
    assert!(allowed.starts_with("HTTP/1.1 200 OK\r\n"));

    let wrong_port = tokio::task::spawn_blocking(move || {
        http_json_request(
            address,
            "/api/v1/control/display",
            "https://things.example.invalid:8081",
            Some("csrf-test"),
            r#"{"enabled":false,"brightness":64}"#,
        )
    })
    .await
    .expect("join wrong-port request");
    assert!(wrong_port.starts_with("HTTP/1.1 403 Forbidden\r\n"));
    assert_eq!(control.display_mutations.load(Ordering::SeqCst), 1);

    server.abort();
}

#[tokio::test]
async fn control_posts_require_exact_origin_token_and_typed_json() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind control test listener");
    let address = listener.local_addr().expect("read control test address");
    let control = Arc::new(FakeControl::default());
    let server_control: Arc<dyn PortalControlHandler> = control.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            app_with_control(
                read_status(server_control.clone()),
                server_control,
                "csrf-test".to_owned(),
                address.port(),
            ),
        )
        .await
        .expect("serve control test app");
    });

    let panel_address = server_address(&server, address);
    let panel =
        tokio::task::spawn_blocking(move || http_request(panel_address, "GET", "/api/v1/panel"))
            .await
            .expect("join panel client");
    assert!(panel.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(panel.contains("\"csrf_token\":\"csrf-test\""));
    assert!(panel.contains("\"max_brightness\":255"));
    assert!(!panel.contains("controller.secret"));

    let tailscale_get_address = server_address(&server, address);
    let tailscale_get = tokio::task::spawn_blocking(move || {
        http_request(tailscale_get_address, "GET", "/api/v1/tailscale")
    })
    .await
    .expect("join anonymous Tailscale GET client");
    assert!(tailscale_get.starts_with("HTTP/1.1 401 Unauthorized\r\n"));

    let tailscale_peers_address = server_address(&server, address);
    let tailscale_peers = tokio::task::spawn_blocking(move || {
        http_request(tailscale_peers_address, "GET", "/api/v1/tailscale/peers")
    })
    .await
    .expect("join anonymous Tailscale peers GET client");
    assert!(tailscale_peers.starts_with("HTTP/1.1 401 Unauthorized\r\n"));

    let origin = format!("http://192.168.8.1:{}", address.port());

    let login_without_token_address = server_address(&server, address);
    let login_without_token_origin = origin.clone();
    let login_without_token = tokio::task::spawn_blocking(move || {
        http_json_request(
            login_without_token_address,
            "/api/v1/auth/login",
            &login_without_token_origin,
            None,
            r#"{"password":"admin"}"#,
        )
    })
    .await
    .expect("join login missing-token client");
    assert!(login_without_token.starts_with("HTTP/1.1 403 Forbidden\r\n"));

    let login_wrong_token_address = server_address(&server, address);
    let login_wrong_token_origin = origin.clone();
    let login_wrong_token = tokio::task::spawn_blocking(move || {
        http_json_request(
            login_wrong_token_address,
            "/api/v1/auth/login",
            &login_wrong_token_origin,
            Some("wrong-token"),
            r#"{"password":"admin"}"#,
        )
    })
    .await
    .expect("join login wrong-token client");
    assert!(login_wrong_token.starts_with("HTTP/1.1 403 Forbidden\r\n"));

    let login_valid_token_address = server_address(&server, address);
    let login_valid_token_origin = origin.clone();
    let login_valid_token = tokio::task::spawn_blocking(move || {
        http_json_request(
            login_valid_token_address,
            "/api/v1/auth/login",
            &login_valid_token_origin,
            Some("csrf-test"),
            r#"{"password":"admin"}"#,
        )
    })
    .await
    .expect("join login valid-token client");
    assert!(login_valid_token.starts_with("HTTP/1.1 503 Service Unavailable\r\n"));

    let missing_token_address = server_address(&server, address);
    let missing_token_origin = origin.clone();
    let missing_token = tokio::task::spawn_blocking(move || {
        http_json_request(
            missing_token_address,
            "/api/v1/control/display",
            &missing_token_origin,
            None,
            r#"{"enabled":true,"brightness":128}"#,
        )
    })
    .await
    .expect("join missing-token client");
    assert!(missing_token.starts_with("HTTP/1.1 403 Forbidden\r\n"));

    let foreign_address = server_address(&server, address);
    let foreign = tokio::task::spawn_blocking(move || {
        http_json_request(
            foreign_address,
            "/api/v1/control/display",
            "http://attacker.invalid",
            Some("csrf-test"),
            r#"{"enabled":true,"brightness":128}"#,
        )
    })
    .await
    .expect("join foreign-origin client");
    assert!(foreign.starts_with("HTTP/1.1 403 Forbidden\r\n"));

    let valid_address = server_address(&server, address);
    let valid_origin = origin.clone();
    let valid = tokio::task::spawn_blocking(move || {
        http_json_request(
            valid_address,
            "/api/v1/control/display",
            &valid_origin,
            Some("csrf-test"),
            r#"{"enabled":true,"brightness":128}"#,
        )
    })
    .await
    .expect("join valid control client");
    assert!(valid.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(valid.contains("display applied"));
    assert_eq!(control.display_mutations.load(Ordering::SeqCst), 1);

    let delays_address = server_address(&server, address);
    let delays_origin = origin.clone();
    let delays = tokio::task::spawn_blocking(move || {
        http_json_request(
            delays_address,
            "/api/v1/control/proxy/delays",
            &delays_origin,
            Some("csrf-test"),
            r#"{}"#,
        )
    })
    .await
    .expect("join proxy delay refresh client");
    assert!(delays.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(delays.contains(r#""kind":"proxy_delays""#));
    assert!(delays.contains(r#""groups":[]"#));

    let tailscale_mode_address = server_address(&server, address);
    let tailscale_mode_origin = origin.clone();
    let tailscale_mode = tokio::task::spawn_blocking(move || {
        http_json_request(
            tailscale_mode_address,
            "/api/v1/control/tailscale/mode",
            &tailscale_mode_origin,
            Some("csrf-test"),
            r#"{"mode":"lan_subnet_access"}"#,
        )
    })
    .await
    .expect("join anonymous Tailscale mode client");
    assert!(tailscale_mode.starts_with("HTTP/1.1 401 Unauthorized\r\n"));

    let unknown_address = server_address(&server, address);
    let unknown = tokio::task::spawn_blocking(move || {
        http_json_request(
            unknown_address,
            "/api/v1/control/display",
            &origin,
            Some("csrf-test"),
            r#"{"enabled":true,"brightness":128,"path":"/sys"}"#,
        )
    })
    .await
    .expect("join unknown-field client");
    assert!(unknown.starts_with("HTTP/1.1 400 Bad Request\r\n"));
    assert!(unknown.contains(r#""code":"invalid_request""#));
    assert!(unknown.to_ascii_lowercase().contains("x-hyz-request-id:"));
    assert_eq!(control.display_mutations.load(Ordering::SeqCst), 1);

    server.abort();
}

fn server_address<T>(_server: &tokio::task::JoinHandle<T>, address: SocketAddr) -> SocketAddr {
    address
}

#[test]
fn typed_proxy_dto_keeps_layered_wire_values_stable() {
    let value = serde_json::to_value(ProxyStatus {
        configured: true,
        mihomo: MihomoCoreStatus {
            configured_required: Some(true),
            process: ProxyResourceState::Ready,
            runtime_config: ProxyResourceState::Ready,
            mixed_port: ProxyResourceState::Ready,
        },
        lan_tun: LanTunStatus {
            desired: Some(true),
            effective: LanTunEffective::Ready,
            ordinary_nat_fallback: Some(false),
        },
        local_system_proxy: LocalSystemProxyStatus {
            desired: Some(false),
            effective: LocalSystemProxyEffective::Disabled,
        },
    })
    .expect("serialize proxy DTO");
    assert_eq!(value["mihomo"]["process"], "ready");
    assert_eq!(value["lan_tun"]["effective"], "ready");
    assert_eq!(value["local_system_proxy"]["effective"], "disabled");
}

#[test]
fn error_contract_keeps_machine_readable_failure_semantics() {
    let http = include_str!("../src/adapters/inbound/http/mod.rs");
    let router_client = include_str!("../src/adapters/outbound/router.rs");
    let ports = include_str!("../src/application/ports.rs");

    assert!(
        http.contains("\"auth_invalid_credentials\""),
        "authentication errors need stable machine-readable codes"
    );
    assert!(
        http.contains("\"auth_invalid_session\""),
        "session expiry must be distinguishable from bad credentials"
    );
    assert!(
        !http.contains("\"authentication_failed\""),
        "known authentication failures must not collapse into one generic code"
    );
    assert!(
        !router_client.contains("map_err(|error| error.to_string())"),
        "router remote errors must keep their typed code instead of becoming strings"
    );
    assert!(
        !ports.contains("Result<ControlResult, String>"),
        "PortalControlHandler must preserve typed transport/remote failures"
    );
}

#[tokio::test]
async fn logic_judgment_reads_require_an_administrator_session() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().unwrap();
    let control: Arc<dyn PortalControlHandler> = Arc::new(FakeControl::default());
    let server = tokio::spawn(async move {
        axum::serve(listener, app(read_status(control)))
            .await
            .unwrap();
    });
    let response = tokio::task::spawn_blocking(move || {
        http_request(address, "GET", "/api/v1/study/logic-judgment/status")
    })
    .await
    .unwrap();
    server.abort();
    assert!(
        response.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
        "{response}"
    );
    assert!(response
        .to_ascii_lowercase()
        .contains("cache-control: no-store"));
    assert!(!response.contains("answer_index"));
    assert!(!response.contains("correct_index"));
}

#[derive(Default)]
struct LogicAdminPlatform {
    credential: std::sync::Mutex<Option<hyz_things::domain::admin::AdminCredential>>,
    sequence: AtomicUsize,
}
impl hyz_things::application::ports::AdminCredentialStorePort for LogicAdminPlatform {
    fn load_admin_credential(
        &self,
    ) -> Result<
        Option<hyz_things::domain::admin::AdminCredential>,
        hyz_things::application::ports::PlatformError,
    > {
        Ok(self.credential.lock().unwrap().clone())
    }
    fn save_admin_credential(
        &self,
        credential: &hyz_things::domain::admin::AdminCredential,
    ) -> Result<(), hyz_things::application::ports::PlatformError> {
        *self.credential.lock().unwrap() = Some(credential.clone());
        Ok(())
    }
}
impl hyz_things::application::ports::AdminRandomPort for LogicAdminPlatform {
    fn fill_random(
        &self,
        bytes: &mut [u8],
    ) -> Result<(), hyz_things::application::ports::PlatformError> {
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = sequence.wrapping_add(index) as u8;
        }
        Ok(())
    }
}
impl hyz_things::application::ports::ClockPort for LogicAdminPlatform {
    fn unix_time_millis(&self) -> u64 {
        123
    }
}
#[derive(Default)]
struct LogicPort {
    calls: AtomicUsize,
}
#[async_trait]
impl hyz_things::application::logic_judgment::LogicJudgmentPort for LogicPort {
    async fn execute(
        &self,
        operation: hyz_things::application::logic_judgment::LogicJudgmentOperation,
    ) -> Result<serde_json::Value, hyz_things::application::logic_judgment::LogicJudgmentError>
    {
        use hyz_things::application::logic_judgment::{LogicJudgmentError, LogicJudgmentOperation};
        self.calls.fetch_add(1, Ordering::Relaxed);
        match operation {
            LogicJudgmentOperation::Status => Ok(
                serde_json::json!({"configured":false,"eligible_cards":0,"preparing_job_id":null}),
            ),
            LogicJudgmentOperation::Answer {
                question: 0,
                choice: 1,
                ..
            } => Ok(serde_json::json!({"saved":true})),
            LogicJudgmentOperation::SaveUserPrompt(Some(prompt)) => {
                Ok(serde_json::json!({"user_prompt":prompt,"customized":true}))
            }
            LogicJudgmentOperation::Prepare => Err(LogicJudgmentError::Busy),
            _ => Err(LogicJudgmentError::Unavailable),
        }
    }
}

#[tokio::test]
async fn logic_judgment_authorization_typed_mutations_and_exact_routes() {
    use hyz_things::{
        adapters::inbound::http::app_with_admin_control_and_logic_judgment,
        application::admin::AdminApplication,
        domain::admin::{
            AdminLoginRequest, AdminPasswordChangeRequest, SecretString,
            DEFAULT_ADMIN_BOOTSTRAP_PASSWORD,
        },
    };
    let platform = Arc::new(LogicAdminPlatform::default());
    let admin = Arc::new(
        AdminApplication::initialize(platform.clone(), platform.clone(), platform).unwrap(),
    );
    let session = admin
        .login(&AdminLoginRequest {
            password: SecretString::new(DEFAULT_ADMIN_BOOTSTRAP_PASSWORD),
        })
        .unwrap()
        .token;
    admin
        .change_password(
            &session,
            &AdminPasswordChangeRequest {
                current_password: SecretString::new(DEFAULT_ADMIN_BOOTSTRAP_PASSWORD),
                new_password: SecretString::new("Logic-test-password-2026"),
            },
        )
        .unwrap();
    let service = Arc::new(LogicPort::default());
    let control: Arc<dyn PortalControlHandler> = Arc::new(FakeControl::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = app_with_admin_control_and_logic_judgment(
        read_status(control.clone()),
        control,
        admin,
        "logic-csrf".into(),
        8080,
        Some(service.clone()),
    );
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let client = reqwest::Client::new();
    let root = format!("http://{address}/api/v1/study/logic-judgment");
    let cookie = format!("hyz_admin_session={}", session.expose());
    let id = "019a31b7-8c42-7c16-a6d1-0c1f0f34c821";
    for path in [
        "status",
        "history",
        "unfinished",
        "card-performance",
        "user-prompt",
        &format!("prepare/{id}"),
        &format!("runs/{id}"),
        &format!("runs/{id}/result"),
    ] {
        let response = client.get(format!("{root}/{path}")).send().await.unwrap();
        assert_eq!(response.status(), 401, "{path}");
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    assert_eq!(service.calls.load(Ordering::Relaxed), 0);
    let response = client
        .get(format!("{root}/status"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(!response.text().await.unwrap().contains("correct_index"));
    let response = client
        .get(format!("{root}/status"))
        .header("cookie", &cookie)
        .header("sec-fetch-site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    for suffix in ["start", "answers", "submit", "retry"] {
        let response = client
            .post(format!("{root}/runs/{id}/{suffix}"))
            .json(&serde_json::json!({"question":0,"choice":1}))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403, "{suffix}");
    }
    let answer = format!("{root}/runs/{id}/answers");
    let authorized = |url: String| {
        client
            .post(url)
            .header("cookie", &cookie)
            .header("origin", "http://192.168.8.1:8080")
            .header("x-hyz-csrf", "logic-csrf")
    };
    for (origin, csrf) in [
        ("http://192.168.8.1:8081", "logic-csrf"),
        ("https://foreign.example", "logic-csrf"),
        ("http://192.168.8.1:8080", "wrong-token"),
    ] {
        let response = client
            .post(answer.clone())
            .header("cookie", &cookie)
            .header("origin", origin)
            .header("x-hyz-csrf", csrf)
            .json(&serde_json::json!({"question":0,"choice":1}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403);
    }
    let response = client
        .post(answer.clone())
        .header("origin", "http://192.168.8.1:8080")
        .header("x-hyz-csrf", "logic-csrf")
        .json(&serde_json::json!({"question":0,"choice":1}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
    let response = authorized(answer.clone())
        .json(&serde_json::json!({"question":"private-token-value","choice":1}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    assert!(!response
        .text()
        .await
        .unwrap()
        .contains("private-token-value"));
    let response = authorized(answer.clone())
        .json(&serde_json::json!({"question":0,"choice":1}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.json::<serde_json::Value>().await.unwrap()["saved"],
        true
    );
    for body in [
        serde_json::json!({"question":10,"choice":1}),
        serde_json::json!({"question":0,"choice":4}),
        serde_json::json!({"question":0,"choice":1,"command":"secret"}),
    ] {
        let response = authorized(answer.clone()).json(&body).send().await.unwrap();
        assert_eq!(response.status(), 400);
    }
    let response = authorized(answer.clone())
        .header("content-type", "application/json")
        .body(" ".repeat(4097))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 413);
    for suffix in ["start", "submit", "retry"] {
        let response = authorized(format!("{root}/runs/{id}/{suffix}"))
            .json(&serde_json::json!({"command":"do-not-execute"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400);
        let response = authorized(format!("{root}/runs/{id}/{suffix}"))
            .header("content-type", "application/json")
            .body(" ".repeat(4097))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 413);
    }
    let response = authorized(format!("{root}/user-prompt"))
        .json(&serde_json::json!({"user_prompt":"a".repeat(5000)}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    for prompt in [String::new(), "a".repeat(8001)] {
        let response = authorized(format!("{root}/user-prompt"))
            .json(&serde_json::json!({"user_prompt":prompt}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400);
    }
    let response = authorized(format!("{root}/user-prompt"))
        .header("content-type", "application/json")
        .body(" ".repeat(16385))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 413);
    let response = authorized(format!("{root}/prepare"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    let response = authorized(format!("{root}/runs/{id}/submit"))
        .json(&serde_json::json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    assert_eq!(
        response.json::<serde_json::Value>().await.unwrap()["error"]["message"],
        "逻辑判断训练暂不可用"
    );
    for (method, path, expected) in [
        (reqwest::Method::POST, format!("runs/{id}/answers/0"), 405),
        (reqwest::Method::POST, format!("runs/{id}/start/extra"), 405),
        (reqwest::Method::PUT, "user-prompt".into(), 405),
        (reqwest::Method::GET, "status/extra".into(), 404),
        (reqwest::Method::GET, "prepare".into(), 405),
    ] {
        let response = client
            .request(method, format!("{root}/{path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{path}");
    }
    assert_eq!(service.calls.load(Ordering::Relaxed), 5);
    server.abort();
}

#[tokio::test]
async fn watch_entry_serves_the_react_application() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let control: Arc<dyn PortalControlHandler> = Arc::new(FakeControl::default());
    let server = tokio::spawn(async move {
        axum::serve(listener, app(read_status(control)))
            .await
            .unwrap();
    });
    let response = tokio::task::spawn_blocking(move || http_request(address, "GET", "/watch"))
        .await
        .unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(response.contains("手表登录"));
    assert!(response.contains("id=\"watch-react-root\""));
    assert!(response.contains("/watch-app.js"));
    assert!(response.contains("data-theme=\"dracula\""));
    assert!(response.contains("/watch-theme.css"));
    assert_eq!(
        response_header(&response, "referrer-policy").as_deref(),
        Some("same-origin")
    );
    assert!(response.contains("<script"));
    server.abort();
}

struct WatchLogicPort;
#[async_trait]
impl hyz_things::application::logic_judgment::LogicJudgmentPort for WatchLogicPort {
    async fn execute(
        &self,
        operation: hyz_things::application::logic_judgment::LogicJudgmentOperation,
    ) -> Result<serde_json::Value, hyz_things::application::logic_judgment::LogicJudgmentError>
    {
        use hyz_things::application::logic_judgment::{LogicJudgmentError, LogicJudgmentOperation};
        let id = "019a31b7-8c42-7c16-a6d1-0c1f0f34c821";
        match operation {
            LogicJudgmentOperation::History => {
                Ok(serde_json::json!([{ "id": id, "correct": 1, "total": 1 }]))
            }
            LogicJudgmentOperation::Result(value) if value == id => Ok(
                serde_json::json!({"id":id,"materials":[{"topic":"材料","text":"共享练习材料"}],"questions":[{"related_card":{"front":"关联卡片正面","back":"关联卡片背面"},"question":"逻辑题干","options":["甲","乙"],"correct_index":1,"explanation":"逻辑解析","card_path":"资料分析/cards.md","front":"卡片正面 ![卡图](images/a.png)","back":"卡片背面"},{"question":"第二题","options":["甲","乙"],"correct_index":0,"explanation":"第二题解析"}]}),
            ),
            _ => Err(LogicJudgmentError::Unavailable),
        }
    }
}

#[tokio::test]
async fn watch_logic_history_and_question_use_the_real_application_port() {
    use hyz_things::{
        adapters::inbound::http::app_with_admin_control_and_logic_judgment,
        application::admin::AdminApplication,
        domain::admin::{AdminLoginRequest, AdminPasswordChangeRequest, SecretString},
    };
    let platform = Arc::new(LogicAdminPlatform::default());
    let admin = Arc::new(
        AdminApplication::initialize(platform.clone(), platform.clone(), platform).unwrap(),
    );
    let session = admin
        .login(&AdminLoginRequest {
            password: SecretString::new("admin"),
        })
        .unwrap()
        .token;
    admin
        .change_password(
            &session,
            &AdminPasswordChangeRequest {
                current_password: SecretString::new("admin"),
                new_password: SecretString::new("Logic-test-password-2026"),
            },
        )
        .unwrap();
    let control: Arc<dyn PortalControlHandler> = Arc::new(FakeControl::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = app_with_admin_control_and_logic_judgment(
        read_status(control.clone()),
        control,
        admin,
        "csrf".into(),
        8080,
        Some(Arc::new(WatchLogicPort)),
    );
    let router = hyz_things::adapters::inbound::http::with_ai_practice(
        router,
        Some(Arc::new(
            hyz_things::application::ai_practice::AiPracticeFavorites::new(Arc::new(
                WatchFavorites,
            )),
        )),
    );
    let router = hyz_things::adapters::inbound::http::with_ai_practice_agent(
        router,
        Some(Arc::new(
            hyz_things::application::ai_practice::AiPracticeAgent::new(Arc::new(WatchAgent)),
        )),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let base = format!("http://{address}/watch/logic");
    let cookie = format!("hyz_admin_session={}", session.expose());
    let client = reqwest::Client::new();
    let favorites = client
        .get(format!(
            "http://{address}/api/v1/study/ai-practice/favorites"
        ))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(favorites.contains("019a31b7-8c42-7c16-a6d1-0c1f0f34c821"));
    let history = client
        .get(format!(
            "http://{address}/api/v1/study/logic-judgment/history"
        ))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let id = "019a31b7-8c42-7c16-a6d1-0c1f0f34c821";
    assert!(history.contains(id));
    let record = client
        .get(format!(
            "http://{address}/api/v1/study/logic-judgment/runs/{id}/result"
        ))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(record.contains("逻辑题干"));
    let question = client
        .get(format!("{base}/item/{id}/0"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(question.contains("id=\"watch-react-root\""));
    for text in [
        "逻辑题干",
        "乙",
        "逻辑解析",
        "卡片正面",
        "卡片背面",
        "共享练习材料",
        "关联卡片正面",
    ] {
        assert!(record.contains(text), "missing {text}");
    }
    let agent = client.get(format!("http://{address}/api/v1/study/ai-practice/agent?module=logic_judgment&session_id={id}&question=0"))
        .header("cookie", &cookie).send().await.unwrap().text().await.unwrap();
    assert!(agent.contains("**保存的 AI 解析**"));
    server.abort();
}

struct WatchFavorites;
#[async_trait]
impl hyz_things::application::ai_practice::AiPracticeFavoritesPort for WatchFavorites {
    async fn set(
        &self,
        _: &hyz_things::domain::ai_practice::AiPracticeQuestionId,
        _: bool,
    ) -> Result<(), hyz_things::application::ai_practice::AiPracticeError> {
        panic!("watch must not write favorites")
    }
    async fn list(
        &self,
    ) -> Result<
        Vec<hyz_things::domain::ai_practice::AiPracticeQuestionId>,
        hyz_things::application::ai_practice::AiPracticeError,
    > {
        use hyz_things::domain::ai_practice::{AiPracticeModule, AiPracticeQuestionId};
        Ok(vec![AiPracticeQuestionId {
            module: AiPracticeModule::LogicJudgment,
            session_id: "019a31b7-8c42-7c16-a6d1-0c1f0f34c821".into(),
            question: 0,
        }])
    }
}

struct WatchAgent;
#[async_trait]
impl hyz_things::application::ai_practice::AiPracticeAgentPort for WatchAgent {
    async fn state(
        &self,
        _: &hyz_things::domain::ai_practice::AiPracticeQuestionId,
    ) -> Result<
        hyz_things::domain::ai_practice::AiPracticeAgentState,
        hyz_things::application::ai_practice::AiPracticeError,
    > {
        use hyz_things::domain::ai_practice::{AiPracticeAgentState, AiPracticeMessage};
        Ok(AiPracticeAgentState {
            status: "complete".into(),
            messages: vec![AiPracticeMessage {
                role: "assistant".into(),
                content: "**保存的 AI 解析**".into(),
                tool: None,
            }],
            partial: String::new(),
            error: None,
        })
    }
    async fn attach(
        &self,
        _: &hyz_things::domain::ai_practice::AiPracticeQuestionId,
        _: &str,
        _: &[u8],
    ) -> Result<String, hyz_things::application::ai_practice::AiPracticeError> {
        panic!("read only")
    }
    async fn send(
        &self,
        _: &hyz_things::domain::ai_practice::AiPracticeQuestionId,
        _: &str,
        _: &[String],
        _: &str,
        _: bool,
    ) -> Result<(), hyz_things::application::ai_practice::AiPracticeError> {
        panic!("read only")
    }
    async fn stop(
        &self,
        _: &hyz_things::domain::ai_practice::AiPracticeQuestionId,
    ) -> Result<(), hyz_things::application::ai_practice::AiPracticeError> {
        panic!("read only")
    }
    async fn delete(
        &self,
        _: &hyz_things::domain::ai_practice::AiPracticeQuestionId,
    ) -> Result<(), hyz_things::application::ai_practice::AiPracticeError> {
        panic!("read only")
    }
    fn subscribe(
        &self,
    ) -> tokio::sync::broadcast::Receiver<hyz_things::domain::ai_practice::AiPracticeQuestionId>
    {
        tokio::sync::broadcast::channel(1).1
    }
}

#[tokio::test]
async fn watch_math_assets_are_served_same_origin() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let control: Arc<dyn PortalControlHandler> = Arc::new(FakeControl::default());
    let server = tokio::spawn(async move {
        axum::serve(listener, app(read_status(control)))
            .await
            .unwrap()
    });
    for (path, marker) in [
        ("/watch/katex.css", ".katex"),
        ("/watch/style.css", ".watch-fold"),
    ] {
        let response = tokio::task::spawn_blocking(move || http_request(address, "GET", path))
            .await
            .unwrap();
        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "{path}: {response}"
        );
        assert!(response.contains(marker), "{path} is missing {marker}");
    }
    let missing = tokio::task::spawn_blocking(move || {
        http_request(address, "GET", "/watch/fonts/not-a-font.woff2")
    })
    .await
    .unwrap();
    assert!(missing.starts_with("HTTP/1.1 404 Not Found"));
    let page = tokio::task::spawn_blocking(move || http_request(address, "GET", "/watch"))
        .await
        .unwrap()
        .to_ascii_lowercase();
    assert!(page.contains("script-src 'self'"));
    assert!(page.contains("style-src 'self'"));
    assert!(!page.contains("script-src 'none'"));
    assert!(!page.contains("unsafe-inline"));
    server.abort();
}

#[tokio::test]
async fn unknown_watch_paths_do_not_fall_back_to_the_spa() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let control: Arc<dyn PortalControlHandler> = Arc::new(FakeControl::default());
    let server = tokio::spawn(async move {
        axum::serve(listener, app(read_status(control)))
            .await
            .unwrap()
    });
    let response =
        tokio::task::spawn_blocking(move || http_request(address, "GET", "/watch/unknown/a/b/c"))
            .await
            .unwrap();
    assert!(response.starts_with("HTTP/1.1 404 Not Found\r\n"));
    server.abort();
}
