use std::{
    collections::HashMap,
    io::{self, Cursor, Read},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    extract::{rejection::JsonRejection, DefaultBodyLimit, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, on, MethodFilter},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use socket2::{Domain, Protocol, Socket, Type};

use hyz_contract::{
    router::{ControlOperation, ControlResult},
    status::{Component, RouterStatus},
};

use crate::{
    application::{
        admin::{AdminApplication, AdminError, SESSION_RETENTION_SECONDS},
        camera::{CameraApplication, CameraError},
        flashcards::FlashcardApplication,
        ports::{InstalledAppsPort, PortalControlError, PortalControlHandler},
        status::PortalStatus,
    },
    domain::{
        admin::{AdminAuthorization, AdminLoginRequest, AdminPasswordChangeRequest, SecretString},
        camera::{
            CameraAccessScope, CameraRotation, CameraStatus, CameraStreamPreset,
            CAMERA_MAX_SDP_BYTES,
        },
        device_policy::DevicePolicyUpdateRequest,
        network_config::{NetworkConfigSummary, PendingNetworkConfigSummary},
        panel::{
            DisplayRequest, PanelBootstrap, ProxyDelayRefreshRequest, ProxyDelayRequest,
            ProxySelectionRequest,
        },
        status::TailscaleStatus,
        subscription::SubscriptionSummary,
        tailscale::{TailscaleMode, TailscalePeerSnapshot},
        wifi::{ApPrepareRequest, StaCandidateRequest, WifiScanEntry},
    },
    logging::{self, Level},
};

mod ai_practice;
mod data_analysis;
mod favorite_flashcards;
mod flashcards;
mod generation_events;
pub use ai_practice::{with_ai_practice, with_ai_practice_agent};
pub use favorite_flashcards::with_favorite_flashcards;
mod question_bank;
pub use question_bank::{with_question_bank, with_question_bank_ai};
mod shenlun;
pub use shenlun::with_shenlun_ai;
mod logic_judgment;
mod quantitative_relations;
mod tls;
mod training_time;
mod watch;
pub use training_time::with_training_time;

pub use tls::{PortalTls, TlsListener};

const EMBEDDED_FRONTEND: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/frontend.tar"));
const CSP: &str = "default-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; form-action 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:; font-src 'self'; connect-src 'self'";
pub const LAN_ADDRESS: Ipv4Addr = Ipv4Addr::new(192, 168, 8, 1);
pub const DEFAULT_HTTP_PORT: u16 = 8080;
pub const DEFAULT_BIND_ATTEMPTS: usize = 15;
pub const ADMIN_SESSION_COOKIE: &str = "hyz_admin_session";
const MAX_HTTP_JSON_BODY_BYTES: usize = 4 * 1024;
const MAX_CAMERA_HTTP_JSON_BODY_BYTES: usize = CAMERA_MAX_SDP_BYTES + 4 * 1024;
const REQUEST_ID_HEADER: &str = "x-hyz-request-id";
static FALLBACK_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct ResponseErrorCode(String);

const INDEX_CACHE_CONTROL: &str = "no-cache, must-revalidate";
const IMMUTABLE_ASSET_CACHE_CONTROL: &str = "public, max-age=31536000, immutable";
const DEFAULT_ASSET_CACHE_CONTROL: &str = "public, max-age=3600";
const UNVERSIONED_BOOTSTRAP_CACHE_CONTROL: &str = "no-store";

#[derive(Clone)]
struct AppState {
    read_status: PortalStatus,
    control: Option<Arc<dyn PortalControlHandler>>,
    admin: Option<Arc<AdminApplication>>,
    camera: Option<Arc<CameraApplication>>,
    flashcards: Option<Arc<FlashcardApplication>>,
    flashcard_source:
        Option<Arc<crate::adapters::outbound::flashcard_source::FilesystemFlashcardSource>>,
    data_analysis: Option<Arc<crate::adapters::outbound::data_analysis::DataAnalysisService>>,
    logic_judgment: Option<Arc<dyn crate::application::logic_judgment::LogicJudgmentPort>>,
    quantitative_relations:
        Option<Arc<dyn crate::application::quantitative_relations::QuantitativeRelationsPort>>,
    camera_scope: Option<CameraAccessScope>,
    csrf_token: Arc<str>,
    allowed_origin: Arc<str>,
    additional_allowed_origins: Arc<[String]>,
    /// Serves the portal over TLS: session cookies carry `Secure` and the
    /// allowed origin uses the `https` scheme. The host e2e harness and unit
    /// tests keep plain HTTP on loopback and set this to `false`.
    tls: bool,
    accept_public_ipv6_origin: bool,
    allowed_ipv6_address: Arc<Mutex<Option<Ipv6Addr>>>,
    allow_tailscale_self_stop: bool,
    assets: AssetStore,
    installed_apps: Option<Arc<dyn InstalledAppsPort>>,
}

#[derive(Clone)]
struct AssetStore {
    files: Arc<HashMap<String, Arc<AssetFile>>>,
}

#[derive(Clone)]
struct AssetFile {
    contents: Arc<[u8]>,
    etag: Arc<str>,
}

fn quoted_hex_digest(contents: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(contents);
    let mut etag = String::with_capacity(digest.len() * 2 + 2);
    etag.push('"');
    for byte in digest {
        etag.push(HEX[(byte >> 4) as usize] as char);
        etag.push(HEX[(byte & 0x0f) as usize] as char);
    }
    etag.push('"');
    etag
}

impl AssetStore {
    fn embedded() -> io::Result<Self> {
        Self::from_tar(EMBEDDED_FRONTEND)
    }

    fn from_tar(bytes: &[u8]) -> io::Result<Self> {
        let mut files = HashMap::new();
        for item in tar::Archive::new(Cursor::new(bytes)).entries()? {
            let mut item = item?;
            if !item.header().entry_type().is_file() {
                continue;
            }
            let path = item.path()?.to_string_lossy().replace('\\', "/");
            let path = path.trim_start_matches("./").to_owned();
            if !safe_asset_path(&path) {
                continue;
            }
            let mut contents = Vec::new();
            item.read_to_end(&mut contents)?;
            let etag = quoted_hex_digest(&contents);
            files.insert(
                path,
                Arc::new(AssetFile {
                    contents: Arc::from(contents),
                    etag: Arc::from(etag),
                }),
            );
        }
        if !files.contains_key("index.html") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "embedded frontend has no index.html",
            ));
        }
        Ok(Self {
            files: Arc::new(files),
        })
    }

    fn get(&self, path: &str) -> Option<Arc<AssetFile>> {
        self.files.get(path).cloned()
    }
}

pub fn app(read_status: PortalStatus) -> Router {
    let assets = AssetStore::embedded().expect("build script must embed a valid frontend archive");
    app_with_assets(
        read_status,
        AppConfiguration {
            control: None,
            admin: None,
            camera: None,
            flashcards: None,
            flashcard_source: None,
            data_analysis: None,
            logic_judgment: None,
            quantitative_relations: None,
            camera_scope: None,
            csrf_token: String::new(),
            allowed_origin: format!("http://{LAN_ADDRESS}:{DEFAULT_HTTP_PORT}"),
            additional_allowed_origins: Vec::new(),
            tls: false,
            accept_public_ipv6_origin: false,
            allow_tailscale_self_stop: true,
            installed_apps: None,
        },
        assets,
    )
}

pub fn app_with_control(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    csrf_token: String,
    port: u16,
) -> Router {
    app_with_control_and_allowed_origins(read_status, control, csrf_token, port, Vec::new())
}

pub fn app_with_control_and_allowed_origins(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    csrf_token: String,
    port: u16,
    additional_allowed_origins: Vec<String>,
) -> Router {
    let assets = AssetStore::embedded().expect("build script must embed a valid frontend archive");
    app_with_assets(
        read_status,
        AppConfiguration {
            control: Some(control),
            admin: None,
            camera: None,
            flashcards: None,
            flashcard_source: None,
            data_analysis: None,
            logic_judgment: None,
            quantitative_relations: None,
            camera_scope: None,
            csrf_token,
            allowed_origin: format!("http://{LAN_ADDRESS}:{port}"),
            additional_allowed_origins,
            tls: false,
            accept_public_ipv6_origin: false,
            allow_tailscale_self_stop: true,
            installed_apps: None,
        },
        assets,
    )
}

pub fn app_with_admin_control(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    csrf_token: String,
    port: u16,
) -> Router {
    app_with_admin_control_and_logic_judgment(read_status, control, admin, csrf_token, port, None)
}

pub fn app_with_admin_control_and_logic_judgment(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    csrf_token: String,
    port: u16,
    logic_judgment: Option<Arc<dyn crate::application::logic_judgment::LogicJudgmentPort>>,
) -> Router {
    let assets = AssetStore::embedded().expect("build script must embed a valid frontend archive");
    app_with_assets(
        read_status,
        AppConfiguration {
            control: Some(control),
            admin: Some(admin),
            camera: None,
            flashcards: None,
            flashcard_source: None,
            data_analysis: None,
            logic_judgment,
            quantitative_relations: None,
            camera_scope: None,
            csrf_token,
            allowed_origin: format!("http://{LAN_ADDRESS}:{port}"),
            additional_allowed_origins: Vec::new(),
            tls: false,
            accept_public_ipv6_origin: false,
            allow_tailscale_self_stop: true,
            installed_apps: None,
        },
        assets,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "fixed production composition-root wiring"
)]
pub fn app_with_admin_camera_control(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    csrf_token: String,
    port: u16,
    installed_apps: Option<Arc<dyn InstalledAppsPort>>,
    tls: bool,
) -> Router {
    app_with_admin_camera_control_and_flashcards(
        read_status,
        control,
        admin,
        camera,
        csrf_token,
        port,
        installed_apps,
        tls,
        None,
        None,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "fixed production composition-root wiring"
)]
pub fn app_with_admin_camera_control_and_flashcards(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    csrf_token: String,
    port: u16,
    installed_apps: Option<Arc<dyn InstalledAppsPort>>,
    tls: bool,
    flashcards: Option<Arc<FlashcardApplication>>,
    flashcard_source: Option<
        Arc<crate::adapters::outbound::flashcard_source::FilesystemFlashcardSource>,
    >,
) -> Router {
    app_with_admin_camera_control_and_flashcards_and_analysis(
        read_status,
        control,
        admin,
        camera,
        csrf_token,
        port,
        installed_apps,
        tls,
        flashcards,
        flashcard_source,
        None,
        None,
    )
}

#[expect(clippy::too_many_arguments, reason = "production wiring")]
pub fn app_with_admin_camera_control_and_flashcards_and_analysis(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    csrf_token: String,
    port: u16,
    installed_apps: Option<Arc<dyn InstalledAppsPort>>,
    tls: bool,
    flashcards: Option<Arc<FlashcardApplication>>,
    flashcard_source: Option<
        Arc<crate::adapters::outbound::flashcard_source::FilesystemFlashcardSource>,
    >,
    data_analysis: Option<Arc<crate::adapters::outbound::data_analysis::DataAnalysisService>>,
    logic_judgment: Option<Arc<dyn crate::application::logic_judgment::LogicJudgmentPort>>,
) -> Router {
    app_with_admin_camera_control_and_flashcards_and_analysis_with_allowed_origins(
        read_status,
        control,
        admin,
        camera,
        csrf_token,
        port,
        installed_apps,
        tls,
        flashcards,
        flashcard_source,
        data_analysis,
        logic_judgment,
        None,
        Vec::new(),
    )
}

#[expect(clippy::too_many_arguments, reason = "production wiring")]
pub fn app_with_admin_camera_control_and_flashcards_and_analysis_with_allowed_origins(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    csrf_token: String,
    port: u16,
    installed_apps: Option<Arc<dyn InstalledAppsPort>>,
    tls: bool,
    flashcards: Option<Arc<FlashcardApplication>>,
    flashcard_source: Option<
        Arc<crate::adapters::outbound::flashcard_source::FilesystemFlashcardSource>,
    >,
    data_analysis: Option<Arc<crate::adapters::outbound::data_analysis::DataAnalysisService>>,
    logic_judgment: Option<Arc<dyn crate::application::logic_judgment::LogicJudgmentPort>>,
    quantitative_relations: Option<
        Arc<dyn crate::application::quantitative_relations::QuantitativeRelationsPort>,
    >,
    additional_allowed_origins: Vec<String>,
) -> Router {
    let assets = AssetStore::embedded().expect("build script must embed a valid frontend archive");
    app_with_assets(
        read_status,
        AppConfiguration {
            control: Some(control),
            admin: Some(admin),
            camera: Some(camera),
            flashcards,
            flashcard_source,
            data_analysis,
            logic_judgment,
            quantitative_relations,
            camera_scope: Some(CameraAccessScope::Lan),
            csrf_token,
            allowed_origin: format!(
                "{}://{LAN_ADDRESS}:{port}",
                if tls { "https" } else { "http" }
            ),
            additional_allowed_origins,
            tls,
            accept_public_ipv6_origin: tls,
            allow_tailscale_self_stop: true,
            installed_apps,
        },
        assets,
    )
}

pub fn app_with_admin_control_at_address(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    csrf_token: String,
    address: Ipv4Addr,
    port: u16,
) -> Router {
    let assets = AssetStore::embedded().expect("build script must embed a valid frontend archive");
    app_with_assets(
        read_status,
        AppConfiguration {
            control: Some(control),
            admin: Some(admin),
            camera: None,
            flashcards: None,
            flashcard_source: None,
            data_analysis: None,
            logic_judgment: None,
            quantitative_relations: None,
            camera_scope: None,
            csrf_token,
            allowed_origin: format!("http://{address}:{port}"),
            additional_allowed_origins: Vec::new(),
            tls: false,
            accept_public_ipv6_origin: false,
            allow_tailscale_self_stop: false,
            installed_apps: None,
        },
        assets,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "fixed production composition-root wiring"
)]
pub fn app_with_admin_camera_control_at_address(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    csrf_token: String,
    address: Ipv4Addr,
    port: u16,
    tls: bool,
) -> Router {
    app_with_admin_camera_control_at_address_and_flashcards(
        read_status,
        control,
        admin,
        camera,
        csrf_token,
        address,
        port,
        tls,
        None,
        None,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "fixed Tailscale management composition-root wiring"
)]
pub fn app_with_admin_camera_control_at_address_and_flashcards(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    csrf_token: String,
    address: Ipv4Addr,
    port: u16,
    tls: bool,
    flashcards: Option<Arc<FlashcardApplication>>,
    flashcard_source: Option<
        Arc<crate::adapters::outbound::flashcard_source::FilesystemFlashcardSource>,
    >,
) -> Router {
    app_with_admin_camera_control_at_address_and_flashcards_and_analysis(
        read_status,
        control,
        admin,
        camera,
        csrf_token,
        address,
        port,
        tls,
        flashcards,
        flashcard_source,
        None,
        None,
        None,
    )
}

#[expect(clippy::too_many_arguments, reason = "production wiring")]
pub fn app_with_admin_camera_control_at_address_and_flashcards_and_analysis(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    csrf_token: String,
    address: Ipv4Addr,
    port: u16,
    tls: bool,
    flashcards: Option<Arc<FlashcardApplication>>,
    flashcard_source: Option<
        Arc<crate::adapters::outbound::flashcard_source::FilesystemFlashcardSource>,
    >,
    data_analysis: Option<Arc<crate::adapters::outbound::data_analysis::DataAnalysisService>>,
    logic_judgment: Option<Arc<dyn crate::application::logic_judgment::LogicJudgmentPort>>,
    quantitative_relations: Option<
        Arc<dyn crate::application::quantitative_relations::QuantitativeRelationsPort>,
    >,
) -> Router {
    let assets = AssetStore::embedded().expect("build script must embed a valid frontend archive");
    app_with_assets(
        read_status,
        AppConfiguration {
            control: Some(control),
            admin: Some(admin),
            camera: Some(camera),
            flashcards,
            flashcard_source,
            data_analysis,
            logic_judgment,
            quantitative_relations,
            camera_scope: Some(CameraAccessScope::Tailscale { address }),
            csrf_token,
            allowed_origin: format!("{}://{address}:{port}", if tls { "https" } else { "http" }),
            additional_allowed_origins: Vec::new(),
            tls,
            accept_public_ipv6_origin: false,
            allow_tailscale_self_stop: false,
            installed_apps: None,
        },
        assets,
    )
}

#[cfg(feature = "e2e")]
#[expect(
    clippy::too_many_arguments,
    reason = "one-shot e2e composition root wiring the fixed adapter set"
)]
pub fn app_with_loopback_runtime_frontend(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    csrf_token: String,
    exact_loopback_origin: String,
    frontend_tar: &[u8],
    installed_apps: Option<Arc<dyn InstalledAppsPort>>,
) -> io::Result<Router> {
    app_with_loopback_runtime_frontend_and_flashcards(
        read_status,
        control,
        admin,
        camera,
        csrf_token,
        exact_loopback_origin,
        frontend_tar,
        installed_apps,
        None,
        None,
        None,
        None,
        None,
    )
}

#[cfg(feature = "e2e")]
#[expect(
    clippy::too_many_arguments,
    reason = "one-shot e2e composition root wiring the fixed adapter set"
)]
pub fn app_with_loopback_runtime_frontend_and_flashcards(
    read_status: PortalStatus,
    control: Arc<dyn PortalControlHandler>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    csrf_token: String,
    exact_loopback_origin: String,
    frontend_tar: &[u8],
    installed_apps: Option<Arc<dyn InstalledAppsPort>>,
    flashcards: Option<Arc<FlashcardApplication>>,
    flashcard_source: Option<
        Arc<crate::adapters::outbound::flashcard_source::FilesystemFlashcardSource>,
    >,
    logic_judgment: Option<Arc<dyn crate::application::logic_judgment::LogicJudgmentPort>>,
    data_analysis: Option<Arc<crate::adapters::outbound::data_analysis::DataAnalysisService>>,
    quantitative_relations: Option<
        Arc<dyn crate::application::quantitative_relations::QuantitativeRelationsPort>,
    >,
) -> io::Result<Router> {
    validate_exact_loopback_origin(&exact_loopback_origin)?;
    let assets = AssetStore::from_tar(frontend_tar)?;
    Ok(app_with_assets(
        read_status,
        AppConfiguration {
            control: Some(control),
            admin: Some(admin),
            camera: Some(camera),
            flashcards,
            flashcard_source,
            data_analysis,
            logic_judgment,
            quantitative_relations,
            camera_scope: Some(CameraAccessScope::Lan),
            csrf_token,
            allowed_origin: exact_loopback_origin,
            additional_allowed_origins: Vec::new(),
            tls: false,
            accept_public_ipv6_origin: false,
            allow_tailscale_self_stop: true,
            installed_apps,
        },
        assets,
    ))
}

#[cfg(feature = "e2e")]
fn validate_exact_loopback_origin(origin: &str) -> io::Result<()> {
    let parsed = url::Url::parse(origin).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "e2e HTTP origin must be an exact loopback origin",
        )
    })?;
    let valid = parsed.scheme() == "http"
        && parsed.host_str() == Some("127.0.0.1")
        && parsed.port().is_some_and(|port| port != 0)
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.path() == "/"
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && origin == format!("http://127.0.0.1:{}", parsed.port().unwrap());
    if valid {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "e2e HTTP origin must be exactly http://127.0.0.1:<non-zero-port>",
        ))
    }
}

struct AppConfiguration {
    control: Option<Arc<dyn PortalControlHandler>>,
    admin: Option<Arc<AdminApplication>>,
    camera: Option<Arc<CameraApplication>>,
    flashcards: Option<Arc<FlashcardApplication>>,
    flashcard_source:
        Option<Arc<crate::adapters::outbound::flashcard_source::FilesystemFlashcardSource>>,
    data_analysis: Option<Arc<crate::adapters::outbound::data_analysis::DataAnalysisService>>,
    logic_judgment: Option<Arc<dyn crate::application::logic_judgment::LogicJudgmentPort>>,
    quantitative_relations:
        Option<Arc<dyn crate::application::quantitative_relations::QuantitativeRelationsPort>>,
    camera_scope: Option<CameraAccessScope>,
    csrf_token: String,
    allowed_origin: String,
    additional_allowed_origins: Vec<String>,
    tls: bool,
    accept_public_ipv6_origin: bool,
    allow_tailscale_self_stop: bool,
    installed_apps: Option<Arc<dyn InstalledAppsPort>>,
}

fn app_with_assets(
    read_status: PortalStatus,
    configuration: AppConfiguration,
    assets: AssetStore,
) -> Router {
    let AppConfiguration {
        control,
        admin,
        camera,
        flashcards,
        flashcard_source,
        data_analysis,
        logic_judgment,
        quantitative_relations,
        camera_scope,
        csrf_token,
        allowed_origin,
        additional_allowed_origins,
        tls,
        accept_public_ipv6_origin,
        allow_tailscale_self_stop,
        installed_apps,
    } = configuration;
    Router::new()
        .route("/watch", get(watch::entry))
        .route("/watch/style.css", get(watch::style))
        .route("/watch/katex.css", get(watch::katex_style))
        .route("/watch/katex.js", get(watch::katex_script))
        .route("/watch/math.js", get(watch::math_script))
        .route("/watch/ai.js", get(watch::ai_script))
        .route("/watch/question-ai.js", get(watch::question_ai_script))
        .route("/watch/fonts/{font}", get(watch::font))
        .route("/watch/{module}", get(watch::module))
        .route("/watch/{module}/{view}", get(watch::list))
        .route("/watch/{module}/question/{id}", get(watch::question))
        .route(
            "/watch/{module}/question/{id}/ai/events",
            get(watch::question_ai_events),
        )
        .route(
            "/watch/{module}/question/{id}/ai/state",
            get(watch::question_ai_state),
        )
        .route("/watch/{module}/record/{id}", get(watch::record))
        .route("/watch/{module}/item/{id}/{index}", get(watch::ai_item))
        .route(
            "/watch/{module}/item/{id}/{index}/events",
            get(watch::ai_events),
        )
        .route("/watch/login", on(MethodFilter::POST, watch::login))
        .route(
            "/api/v1/question-bank/data-version",
            on(MethodFilter::GET, question_bank::data_version),
        )
        .route(
            "/api/v1/question-bank/papers",
            on(MethodFilter::GET, question_bank::papers),
        )
        .route(
            "/api/v1/question-bank/papers/{id}",
            on(MethodFilter::GET, question_bank::paper),
        )
        .route(
            "/api/v1/question-bank/shenlun/papers",
            on(MethodFilter::GET, question_bank::shenlun_papers),
        )
        .route(
            "/api/v1/question-bank/shenlun/papers/{id}",
            on(MethodFilter::GET, question_bank::shenlun_paper),
        )
        .route(
            "/api/v1/question-bank/shenlun/questions/{id}/ocr",
            on(MethodFilter::POST, shenlun::ocr).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/v1/question-bank/shenlun/questions/{id}/ocr/{run_id}/events",
            on(MethodFilter::GET, shenlun::ocr_events),
        )
        .route(
            "/api/v1/question-bank/shenlun/questions/{id}/source-answer",
            on(MethodFilter::GET, shenlun::reference),
        )
        .route(
            "/api/v1/question-bank/shenlun/favorites",
            on(MethodFilter::GET, question_bank::shenlun_favorites),
        )
        .route(
            "/api/v1/question-bank/papers/{id}/modules",
            on(MethodFilter::GET, question_bank::modules),
        )
        .route(
            "/api/v1/question-bank/practice/catalog",
            on(MethodFilter::GET, question_bank::practice_catalog),
        )
        .route(
            "/api/v1/question-bank/collections",
            on(MethodFilter::GET, question_bank::drill_collections),
        )
        .route(
            "/api/v1/question-bank/practice/questions",
            on(MethodFilter::GET, question_bank::practice_browse),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}",
            on(MethodFilter::GET, question_bank::practice_question_detail),
        )
        .route(
            "/api/v1/question-bank/practice/history",
            on(MethodFilter::GET, question_bank::practice_history),
        )
        .route(
            "/api/v1/question-bank/practice/sessions",
            on(MethodFilter::POST, question_bank::practice_create),
        )
        .route(
            "/api/v1/question-bank/practice/sessions/{id}",
            on(MethodFilter::GET, question_bank::practice_session),
        )
        .route(
            "/api/v1/question-bank/practice/sessions/{id}/answers/{question_id}",
            on(MethodFilter::POST, question_bank::practice_answer),
        )
        .route(
            "/api/v1/question-bank/practice/sessions/{id}/pause",
            on(MethodFilter::POST, question_bank::practice_pause),
        )
        .route(
            "/api/v1/question-bank/practice/sessions/{id}/submit",
            on(MethodFilter::POST, question_bank::practice_submit),
        )
        .route(
            "/api/v1/question-bank/practice/sessions/{id}/repeat",
            on(MethodFilter::POST, question_bank::practice_repeat),
        )
        .route(
            "/api/v1/question-bank/practice/sessions/{id}/review",
            on(MethodFilter::GET, question_bank::practice_review),
        )
        .route(
            "/api/v1/question-bank/practice/favorites/{id}",
            on(MethodFilter::GET, question_bank::favorite_get)
                .on(MethodFilter::POST, question_bank::favorite_set),
        )
        // Shared by every indexed original-question review, not only favorites.
        .route(
            "/api/v1/question-bank/practice/questions/{id}/flashcard-preview",
            on(MethodFilter::GET, favorite_flashcards::preview),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/flashcard",
            on(MethodFilter::POST, favorite_flashcards::create)
                .layer(DefaultBodyLimit::max(40 * 1024)),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/flashcard/{card_id}",
            on(MethodFilter::PUT, favorite_flashcards::update)
                .on(MethodFilter::DELETE, favorite_flashcards::delete)
                .layer(DefaultBodyLimit::max(40 * 1024)),
        )
        .route(
            "/api/v1/question-bank/practice/favorites/{id}/flashcard-preview",
            on(MethodFilter::GET, favorite_flashcards::preview),
        )
        .route(
            "/api/v1/question-bank/practice/favorites/{id}/flashcard",
            on(MethodFilter::POST, favorite_flashcards::create)
                .layer(DefaultBodyLimit::max(40 * 1024)),
        )
        .route(
            "/api/v1/question-bank/ai/rate-limits",
            on(MethodFilter::GET, question_bank::ai_rate_limits),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/ai",
            on(MethodFilter::GET, question_bank::ai_read)
                .on(MethodFilter::POST, question_bank::ai_start)
                .on(MethodFilter::DELETE, question_bank::ai_delete)
                .layer(DefaultBodyLimit::max(200 * 1024)),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/ai/events",
            on(MethodFilter::GET, question_bank::ai_events),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/ai/runs",
            on(MethodFilter::GET, question_bank::ai_history_runs),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/ai/runs/{run_id}/events",
            on(MethodFilter::GET, question_bank::ai_history_events),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/ai/messages",
            on(MethodFilter::POST, question_bank::ai_follow_up)
                .layer(DefaultBodyLimit::max(200 * 1024)),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/ai/requests/{request_id}",
            on(MethodFilter::GET, question_bank::ai_request_status),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/ai/requests/{request_id}/retry",
            on(MethodFilter::POST, question_bank::ai_retry)
                .layer(DefaultBodyLimit::max(200 * 1024)),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/ai/stop",
            on(MethodFilter::POST, question_bank::ai_stop).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/v1/question-bank/practice/questions/{id}/ai/attachments",
            on(MethodFilter::POST, question_bank::ai_attachment)
                .layer(DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .route(
            "/api/v1/question-bank/assets/{name}",
            on(MethodFilter::GET, question_bank::asset),
        )
        .route(
            "/api/v1/question-bank/sync/status",
            on(MethodFilter::GET, question_bank::sync_status),
        )
        .route(
            "/api/v1/control/question-bank/sync",
            on(MethodFilter::POST, question_bank::sync),
        )
        .route(
            "/api/v1/study/training-time/current",
            on(MethodFilter::GET, training_time::current),
        )
        .route(
            "/api/v1/study/training-time/events",
            on(MethodFilter::POST, training_time::events),
        )
        .route(
            "/api/v1/study/training-time/stats",
            on(MethodFilter::GET, training_time::stats),
        )
        .route(
            "/api/v1/study/training-time/goals",
            get(training_time::goals).post(training_time::save_goals),
        )
        .route(
            "/api/v1/question-bank/module-settings",
            get(question_bank::module_settings)
                .post(question_bank::save_module_settings)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/v1/study/plan",
            get(question_bank::study_plan)
                .post(question_bank::save_study_plan)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/v1/study/plan/forecast",
            on(MethodFilter::GET, question_bank::study_plan_forecast),
        )
        .route(
            "/api/v1/study/{module}/prepare/{id}/events",
            on(MethodFilter::GET, generation_events::events),
        )
        .route(
            "/api/v1/study/logic-judgment/status",
            on(MethodFilter::GET, logic_judgment::status),
        )
        .route(
            "/api/v1/study/logic-judgment/prepare",
            on(MethodFilter::POST, logic_judgment::prepare),
        )
        .route(
            "/api/v1/study/logic-judgment/prepare/{id}",
            on(MethodFilter::GET, logic_judgment::progress),
        )
        .route(
            "/api/v1/study/logic-judgment/runs/{id}",
            on(MethodFilter::GET, logic_judgment::run),
        )
        .route(
            "/api/v1/study/logic-judgment/runs/{id}/start",
            on(MethodFilter::POST, logic_judgment::start),
        )
        .route(
            "/api/v1/study/logic-judgment/runs/{id}/pause",
            on(MethodFilter::POST, logic_judgment::pause),
        )
        .route(
            "/api/v1/study/logic-judgment/runs/{id}/answers",
            on(MethodFilter::POST, logic_judgment::answer),
        )
        .route(
            "/api/v1/study/logic-judgment/runs/{id}/submit",
            on(MethodFilter::POST, logic_judgment::submit),
        )
        .route(
            "/api/v1/study/logic-judgment/runs/{id}/result",
            on(MethodFilter::GET, logic_judgment::result),
        )
        .route(
            "/api/v1/study/logic-judgment/runs/{id}/retry",
            on(MethodFilter::POST, logic_judgment::retry),
        )
        .route(
            "/api/v1/study/logic-judgment/unfinished",
            on(MethodFilter::GET, logic_judgment::unfinished),
        )
        .route(
            "/api/v1/study/logic-judgment/history",
            on(MethodFilter::GET, logic_judgment::history),
        )
        .route(
            "/api/v1/study/logic-judgment/card-performance",
            on(MethodFilter::GET, logic_judgment::card_performance),
        )
        .route(
            "/api/v1/study/logic-judgment/user-prompt",
            on(MethodFilter::GET, logic_judgment::user_prompt)
                .on(MethodFilter::POST, logic_judgment::save_user_prompt)
                .layer(DefaultBodyLimit::max(
                    logic_judgment::MAX_USER_PROMPT_BODY_BYTES,
                )),
        )
        .route(
            "/api/v1/study/quantitative-relations/status",
            on(MethodFilter::GET, quantitative_relations::status),
        )
        .route(
            "/api/v1/study/quantitative-relations/prepare",
            on(MethodFilter::POST, quantitative_relations::prepare),
        )
        .route(
            "/api/v1/study/quantitative-relations/prepare/{id}",
            on(MethodFilter::GET, quantitative_relations::progress),
        )
        .route(
            "/api/v1/study/quantitative-relations/runs/{id}",
            on(MethodFilter::GET, quantitative_relations::run),
        )
        .route(
            "/api/v1/study/quantitative-relations/runs/{id}/start",
            on(MethodFilter::POST, quantitative_relations::start),
        )
        .route(
            "/api/v1/study/quantitative-relations/runs/{id}/pause",
            on(MethodFilter::POST, quantitative_relations::pause),
        )
        .route(
            "/api/v1/study/quantitative-relations/runs/{id}/answers",
            on(MethodFilter::POST, quantitative_relations::answer),
        )
        .route(
            "/api/v1/study/quantitative-relations/runs/{id}/submit",
            on(MethodFilter::POST, quantitative_relations::submit),
        )
        .route(
            "/api/v1/study/quantitative-relations/runs/{id}/result",
            on(MethodFilter::GET, quantitative_relations::result),
        )
        .route(
            "/api/v1/study/quantitative-relations/runs/{id}/retry",
            on(MethodFilter::POST, quantitative_relations::retry),
        )
        .route(
            "/api/v1/study/quantitative-relations/unfinished",
            on(MethodFilter::GET, quantitative_relations::unfinished),
        )
        .route(
            "/api/v1/study/quantitative-relations/history",
            on(MethodFilter::GET, quantitative_relations::history),
        )
        .route(
            "/api/v1/study/quantitative-relations/card-performance",
            on(MethodFilter::GET, quantitative_relations::card_performance),
        )
        .route(
            "/api/v1/study/quantitative-relations/user-prompt",
            on(MethodFilter::GET, quantitative_relations::user_prompt)
                .on(MethodFilter::POST, quantitative_relations::save_user_prompt)
                .layer(DefaultBodyLimit::max(
                    quantitative_relations::MAX_USER_PROMPT_BODY_BYTES,
                )),
        )
        .route("/api/v1/health", on(MethodFilter::GET, health))
        .route("/api/v1/status", on(MethodFilter::GET, status))
        .route("/api/v1/panel", on(MethodFilter::GET, panel))
        .route("/api/v1/auth/login", on(MethodFilter::POST, admin_login))
        .route("/api/v1/auth/logout", on(MethodFilter::POST, admin_logout))
        .route(
            "/api/v1/auth/password",
            on(MethodFilter::POST, admin_password),
        )
        .route("/api/v1/auth/session", on(MethodFilter::GET, admin_session))
        .route("/api/v1/apps", on(MethodFilter::GET, apps_list))
        .route(
            "/api/v1/camera/status",
            on(MethodFilter::GET, camera_status),
        )
        .route(
            "/api/v1/control/camera/session/create",
            on(MethodFilter::POST, camera_session_create)
                .layer(DefaultBodyLimit::max(MAX_CAMERA_HTTP_JSON_BODY_BYTES)),
        )
        .route(
            "/api/v1/control/camera/session/close",
            on(MethodFilter::POST, camera_session_close),
        )
        .route(
            "/api/v1/control/camera/profile",
            on(MethodFilter::POST, camera_profile_update)
                .layer(DefaultBodyLimit::max(MAX_CAMERA_HTTP_JSON_BODY_BYTES)),
        )
        .route(
            "/api/v1/control/camera/rotation",
            on(MethodFilter::POST, camera_rotation_update)
                .layer(DefaultBodyLimit::max(MAX_CAMERA_HTTP_JSON_BODY_BYTES)),
        )
        .route(
            "/api/v1/control/camera/volume",
            on(MethodFilter::POST, camera_volume_update)
                .layer(DefaultBodyLimit::max(MAX_HTTP_JSON_BODY_BYTES)),
        )
        .route(
            "/api/v1/network/config",
            on(MethodFilter::GET, network_config),
        )
        .route(
            "/api/v1/network/pending",
            on(MethodFilter::GET, network_pending),
        )
        .route(
            "/api/v1/control/network/sta/scan",
            on(MethodFilter::POST, network_sta_scan),
        )
        .route(
            "/api/v1/control/network/sta/apply",
            on(MethodFilter::POST, network_sta_apply),
        )
        .route(
            "/api/v1/control/network/ap/prepare",
            on(MethodFilter::POST, network_ap_prepare),
        )
        .route(
            "/api/v1/control/network/ap/apply",
            on(MethodFilter::POST, network_ap_apply),
        )
        .route(
            "/api/v1/control/network/ap/confirm",
            on(MethodFilter::POST, network_ap_confirm),
        )
        .route(
            "/api/v1/control/network/ap/cancel",
            on(MethodFilter::POST, network_ap_cancel),
        )
        .route(
            "/api/v1/proxy/device-policies",
            on(MethodFilter::GET, proxy_device_policies),
        )
        .route(
            "/api/v1/control/proxy/device-policies",
            on(MethodFilter::POST, proxy_device_policies_update),
        )
        .route(
            "/api/v1/proxy/subscription",
            on(MethodFilter::GET, proxy_subscription),
        )
        .route("/api/v1/tailscale", on(MethodFilter::GET, tailscale_status))
        .route(
            "/api/v1/tailscale/peers",
            on(MethodFilter::GET, tailscale_peers),
        )
        .route(
            "/api/v1/control/tailscale/mode",
            on(MethodFilter::POST, tailscale_mode),
        )
        .route(
            "/api/v1/control/tailscale/login",
            on(MethodFilter::POST, tailscale_login),
        )
        .route(
            "/api/v1/control/tailscale/logout",
            on(MethodFilter::POST, tailscale_logout),
        )
        .route(
            "/api/v1/control/proxy/subscription/source",
            on(MethodFilter::POST, proxy_subscription_source),
        )
        .route(
            "/api/v1/control/proxy/subscription/refresh",
            on(MethodFilter::POST, proxy_subscription_refresh),
        )
        .route(
            "/api/v1/control/display",
            on(MethodFilter::POST, control_display),
        )
        .route(
            "/api/v1/control/proxy/lan-tun",
            on(MethodFilter::POST, control_proxy_lan_tun),
        )
        .route(
            "/api/v1/control/proxy/local-system",
            on(MethodFilter::POST, control_proxy_local_system),
        )
        .route(
            "/api/v1/control/proxy/selection",
            on(MethodFilter::POST, control_proxy_selection),
        )
        .route(
            "/api/v1/control/proxy/delay",
            on(MethodFilter::POST, control_proxy_delay),
        )
        .route(
            "/api/v1/control/proxy/delays",
            on(MethodFilter::POST, control_proxy_delay_refresh),
        )
        .route(
            "/api/v1/study/ai-practice/agent",
            on(MethodFilter::GET, ai_practice::agent_state)
                .on(MethodFilter::DELETE, ai_practice::agent_delete),
        )
        .route(
            "/api/v1/study/ai-practice/agent/events",
            on(MethodFilter::GET, ai_practice::agent_events),
        )
        .route(
            "/api/v1/study/ai-practice/agent/messages",
            on(MethodFilter::POST, ai_practice::agent_message)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/v1/study/ai-practice/agent/attachments",
            on(MethodFilter::POST, ai_practice::agent_attachment)
                .layer(DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .route(
            "/api/v1/study/ai-practice/agent/stop",
            on(MethodFilter::POST, ai_practice::agent_stop),
        )
        .route(
            "/api/v1/study/ai-practice/favorites",
            on(MethodFilter::GET, ai_practice::favorites)
                .on(MethodFilter::POST, ai_practice::set_favorite),
        )
        .route(
            "/api/v1/study/cards",
            on(MethodFilter::GET, flashcards::cards),
        )
        .route(
            "/api/v1/study/cards/{id}/current",
            on(MethodFilter::GET, flashcards::current_card),
        )
        // AI practice reviews carry the source card UUID and no question UUID,
        // so the shared flashcard editor edits/deletes that exact card.
        .route(
            "/api/v1/study/cards/{id}/flashcard-preview",
            on(MethodFilter::GET, favorite_flashcards::preview_card),
        )
        .route(
            "/api/v1/study/cards/{id}",
            on(MethodFilter::PUT, favorite_flashcards::update_card)
                .on(MethodFilter::DELETE, favorite_flashcards::delete_card)
                .layer(DefaultBodyLimit::max(40 * 1024)),
        )
        .route(
            "/api/v1/study/decks",
            on(MethodFilter::GET, flashcards::decks),
        )
        .route(
            "/api/v1/study/tags",
            on(MethodFilter::GET, flashcards::tags),
        )
        .route(
            "/api/v1/study/review",
            on(MethodFilter::GET, flashcards::review_queue),
        )
        .route(
            "/api/v1/study/summary",
            on(MethodFilter::GET, flashcards::summary),
        )
        .route(
            "/api/v1/study/review",
            on(MethodFilter::POST, flashcards::review),
        )
        .route(
            "/api/v1/control/study/sync",
            on(MethodFilter::POST, flashcards::sync),
        )
        .route(
            "/api/v1/study/data-analysis/status",
            on(MethodFilter::GET, data_analysis::status),
        )
        .route(
            "/api/v1/study/data-analysis/user-prompt",
            on(MethodFilter::GET, data_analysis::user_prompt),
        )
        .route(
            "/api/v1/study/data-analysis/user-prompt",
            on(MethodFilter::POST, data_analysis::update_user_prompt),
        )
        .route(
            "/api/v1/study/data-analysis/prepare",
            on(MethodFilter::POST, data_analysis::prepare),
        )
        .route(
            "/api/v1/study/data-analysis/prepare/{id}",
            on(MethodFilter::GET, data_analysis::progress),
        )
        .route(
            "/api/v1/study/data-analysis/runs/{id}",
            on(MethodFilter::GET, data_analysis::run),
        )
        .route(
            "/api/v1/study/data-analysis/unfinished",
            on(MethodFilter::GET, data_analysis::unfinished),
        )
        .route(
            "/api/v1/study/data-analysis/runs/{id}/claim",
            on(MethodFilter::POST, data_analysis::claim),
        )
        .route(
            "/api/v1/study/data-analysis/runs/{id}/position",
            on(MethodFilter::POST, data_analysis::position),
        )
        .route(
            "/api/v1/study/data-analysis/history",
            on(MethodFilter::GET, data_analysis::comprehensive_history),
        )
        .route(
            "/api/v1/study/data-analysis/runs/{id}/result",
            on(MethodFilter::GET, data_analysis::comprehensive_result),
        )
        .route(
            "/api/v1/study/data-analysis/runs/{id}/retry",
            on(MethodFilter::POST, data_analysis::retry),
        )
        .route(
            "/api/v1/study/data-analysis/runs/{id}/pause",
            on(MethodFilter::POST, data_analysis::pause_toggle),
        )
        .route(
            "/api/v1/study/data-analysis/runs/{id}/answers/{number}",
            on(MethodFilter::POST, data_analysis::answer),
        )
        .route(
            "/api/v1/study/data-analysis/runs/{id}/submit",
            on(MethodFilter::POST, data_analysis::submit),
        )
        .route(
            "/api/v1/study/assets/{*path}",
            on(MethodFilter::GET, flashcards::asset),
        )
        .route("/", get(frontend_root))
        .route("/{*path}", get(frontend_asset))
        .fallback(api_or_method_not_found)
        .layer(DefaultBodyLimit::max(MAX_HTTP_JSON_BODY_BYTES))
        .layer(middleware::from_fn(security_headers))
        .layer(middleware::from_fn(request_context))
        .with_state(AppState {
            read_status,
            control,
            admin,
            camera,
            camera_scope,
            flashcards,
            flashcard_source,
            data_analysis,
            logic_judgment,
            quantitative_relations,
            csrf_token: Arc::from(csrf_token),
            allowed_origin: Arc::from(allowed_origin),
            additional_allowed_origins: Arc::from(additional_allowed_origins),
            tls,
            accept_public_ipv6_origin,
            allowed_ipv6_address: Arc::new(Mutex::new(None)),
            allow_tailscale_self_stop,
            assets,
            installed_apps,
        })
}

pub fn fixed_lan_address(port: u16) -> io::Result<SocketAddr> {
    if port == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "HTTP port must be non-zero",
        ));
    }
    Ok(SocketAddr::from((LAN_ADDRESS, port)))
}

pub fn bind_ipv6_listener(port: u16) -> io::Result<tokio::net::TcpListener> {
    bind_ipv6_only(Ipv6Addr::UNSPECIFIED, port)
}

fn bind_ipv6_only(address: Ipv6Addr, port: u16) -> io::Result<tokio::net::TcpListener> {
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_only_v6(true)?;
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::V6(SocketAddrV6::new(address, port, 0, 0)).into())?;
    socket.listen(128)?;
    tokio::net::TcpListener::from_std(socket.into())
}

pub async fn bind_fixed_lan_with_retry(
    port: u16,
    attempts: usize,
    retry_delay: Duration,
) -> io::Result<tokio::net::TcpListener> {
    if attempts == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bind attempts must be non-zero",
        ));
    }
    let address = fixed_lan_address(port)?;
    let mut last_error = None;
    for attempt in 1..=attempts {
        match tokio::net::TcpListener::bind(address).await {
            Ok(listener) => return Ok(listener),
            Err(error) if error.kind() == io::ErrorKind::AddrNotAvailable => {
                last_error = Some(error);
                if attempt < attempts {
                    tokio::time::sleep(retry_delay).await;
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "LAN address is unavailable",
        )
    }))
}

#[derive(Serialize)]
struct Health<'a> {
    status: &'a str,
    check: &'a str,
    readiness_assessed: bool,
    service: &'a str,
    version: &'a str,
}

fn request_id() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_ok() {
        return bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    }
    let fallback = FALLBACK_REQUEST_ID.fetch_add(1, Ordering::Relaxed);
    format!("fallback{fallback:016x}")
}

async fn request_context(request: Request, next: Next) -> Response {
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    let request_id = request_id();
    let started = Instant::now();
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        REQUEST_ID_HEADER,
        HeaderValue::from_str(&request_id)
            .unwrap_or_else(|_| HeaderValue::from_static("request-id-unavailable")),
    );
    if response.status().is_client_error() || response.status().is_server_error() {
        let status = response.status().as_u16();
        let code = response
            .extensions()
            .get::<ResponseErrorCode>()
            .map(|code| code.0.as_str())
            .unwrap_or("http_error");
        let level = if response.status().is_server_error() {
            Level::Error
        } else {
            Level::Warn
        };
        logging::event(
            level,
            "http",
            &format!("{method} {path}"),
            "request_rejected",
            Some(code),
            Some(&request_id),
            Some(status),
            Some(started.elapsed().as_millis()),
        );
    }
    response
}

async fn health() -> Json<Health<'static>> {
    Json(Health {
        status: "alive",
        check: "liveness",
        readiness_assessed: false,
        service: "hyz-things",
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn status(State(state): State<AppState>) -> impl IntoResponse {
    let snapshot = state.read_status.execute().await;
    if state.accept_public_ipv6_origin {
        let address = snapshot
            .router
            .data
            .as_ref()
            .and_then(|router| router.public_ipv6_address);
        if let Ok(mut current) = state.allowed_ipv6_address.lock() {
            *current = address;
        }
    }
    Json(snapshot)
}

async fn panel(State(state): State<AppState>) -> Response {
    let Some(control) = &state.control else {
        return service_unavailable_json();
    };
    match control.handle(ControlOperation::PanelStatus {}).await {
        Ok(ControlResult::PanelStatus { snapshot }) => Json(PanelBootstrap {
            csrf_token: state.csrf_token.to_string(),
            panel: *snapshot,
        })
        .into_response(),
        Ok(_) => service_unavailable_json(),
        Err(error) => control_error_json(&error),
    }
}

#[derive(Serialize)]
struct AdminSessionResponse {
    authenticated: bool,
    must_change: bool,
}

pub enum AdminRequirement {
    Normal,
    PasswordChangeSession,
}

async fn admin_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<AdminLoginRequest>, JsonRejection>,
) -> Response {
    if !authorize_same_origin_csrf(&state, &headers) {
        return authentication_error_json(StatusCode::FORBIDDEN);
    }
    let Ok(Json(request)) = payload else {
        return authentication_error_json(StatusCode::BAD_REQUEST);
    };
    let Some(admin) = state.admin.clone() else {
        return authentication_error_json(StatusCode::SERVICE_UNAVAILABLE);
    };
    let result = tokio::task::spawn_blocking(move || admin.login(&request)).await;
    let login = match result {
        Ok(Ok(login)) => login,
        Ok(Err(error)) => return admin_error_json(error),
        Err(_) => return authentication_error_json(StatusCode::SERVICE_UNAVAILABLE),
    };
    let cookie = match session_cookie(login.token.expose(), state.tls) {
        Some(cookie) => cookie,
        None => return authentication_error_json(StatusCode::SERVICE_UNAVAILABLE),
    };
    let mut response = Json(AdminSessionResponse {
        authenticated: true,
        must_change: login.must_change_password,
    })
    .into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    response
}

async fn admin_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !authorize_same_origin_csrf(&state, &headers) {
        return authentication_error_json(StatusCode::FORBIDDEN);
    }
    let token = match require_admin(&state, &headers, AdminRequirement::PasswordChangeSession).await
    {
        Ok((token, _)) => token,
        Err(response) => return response,
    };
    close_owned_camera_session(&state, &token).await;
    let Some(admin) = state.admin.clone() else {
        return authentication_error_json(StatusCode::SERVICE_UNAVAILABLE);
    };
    let result = tokio::task::spawn_blocking(move || admin.logout(&token)).await;
    match result {
        Ok(Ok(())) => {
            let mut response = Json(AdminSessionResponse {
                authenticated: false,
                must_change: false,
            })
            .into_response();
            response
                .headers_mut()
                .insert(header::SET_COOKIE, expired_session_cookie());
            response
        }
        Ok(Err(error)) => admin_error_json(error),
        Err(_) => authentication_error_json(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn admin_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<AdminPasswordChangeRequest>, JsonRejection>,
) -> Response {
    if !authorize_same_origin_csrf(&state, &headers) {
        return authentication_error_json(StatusCode::FORBIDDEN);
    }
    let Ok(Json(request)) = payload else {
        return authentication_error_json(StatusCode::BAD_REQUEST);
    };
    let token = match require_admin(&state, &headers, AdminRequirement::PasswordChangeSession).await
    {
        Ok((token, _)) => token,
        Err(response) => return response,
    };
    let Some(admin) = state.admin.clone() else {
        return authentication_error_json(StatusCode::SERVICE_UNAVAILABLE);
    };
    let result = tokio::task::spawn_blocking(move || admin.change_password(&token, &request)).await;
    match result {
        Ok(Ok(())) => {
            close_all_camera_sessions(&state).await;
            Json(AdminSessionResponse {
                authenticated: true,
                must_change: false,
            })
            .into_response()
        }
        Ok(Err(error)) => admin_error_json(error),
        Err(_) => authentication_error_json(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn admin_session(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if state.admin.is_none() {
        return authentication_error_json(StatusCode::SERVICE_UNAVAILABLE);
    }
    let Some(token) = admin_session_token(&headers) else {
        return Json(AdminSessionResponse {
            authenticated: false,
            must_change: false,
        })
        .into_response();
    };
    let Some(admin) = state.admin.clone() else {
        return authentication_error_json(StatusCode::SERVICE_UNAVAILABLE);
    };
    let result = tokio::task::spawn_blocking(move || admin.session(&token)).await;
    match result {
        Ok(Ok(authorization)) => Json(AdminSessionResponse {
            authenticated: true,
            must_change: authorization.must_change_password,
        })
        .into_response(),
        Ok(Err(AdminError::InvalidSession)) => Json(AdminSessionResponse {
            authenticated: false,
            must_change: false,
        })
        .into_response(),
        Ok(Err(error)) => admin_error_json(error),
        Err(_) => authentication_error_json(StatusCode::SERVICE_UNAVAILABLE),
    }
}

#[derive(Serialize)]
struct CameraStatusResponse {
    camera: CameraStatus,
    available_presets: Vec<CameraStreamPreset>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraProfileUpdateRequest {
    preset: CameraStreamPreset,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraRotationUpdateRequest {
    rotation: CameraRotation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraVolumeUpdateRequest {
    volume_percent: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraSessionCreateRequest {
    offer_sdp: String,
}

#[derive(Serialize)]
struct CameraSessionCreateResponse {
    session_id: String,
    answer_sdp: String,
    negotiation_timeout_seconds: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraSessionCloseRequest {
    session_id: String,
}

#[derive(Serialize)]
struct AppsResponse {
    apps: Vec<crate::domain::apps::InstalledApp>,
}

async fn apps_list(State(state): State<AppState>) -> Response {
    let Some(installed_apps) = state.installed_apps.clone() else {
        return Json(AppsResponse { apps: Vec::new() }).into_response();
    };
    match installed_apps.installed_apps() {
        Ok(apps) => Json(AppsResponse { apps }).into_response(),
        Err(_) => service_unavailable_json(),
    }
}

async fn camera_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(response) = authorize_sensitive_read(&state, &headers).await {
        return response;
    }
    let (Some(camera), Some(scope)) = (state.camera.clone(), state.camera_scope) else {
        return service_unavailable_json();
    };
    match camera.status(scope).await {
        Ok(camera) => Json(CameraStatusResponse {
            camera,
            available_presets: CameraStreamPreset::ALL.to_vec(),
        })
        .into_response(),
        Err(error) => camera_error_json(error),
    }
}

fn camera_ipv6_candidate(
    scope: CameraAccessScope,
    accept_public_ipv6_origin: bool,
    router: &Component<RouterStatus>,
) -> Option<Ipv6Addr> {
    if !accept_public_ipv6_origin
        || !matches!(scope, CameraAccessScope::Lan)
        || !router.is_available()
    {
        return None;
    }
    router
        .data
        .as_ref()
        .and_then(|status| status.public_ipv6_address)
}

async fn camera_session_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CameraSessionCreateRequest>, JsonRejection>,
) -> Response {
    let (token, _) = match authorize_sensitive_control_admin(&state, &headers).await {
        Ok(token) => token,
        Err(response) => return response,
    };
    let Ok(Json(request)) = payload else {
        return invalid_request_json();
    };
    let (Some(camera), Some(scope)) = (state.camera.clone(), state.camera_scope) else {
        return service_unavailable_json();
    };
    let owner = camera_session_owner(&token);
    let ipv6_candidate =
        if state.accept_public_ipv6_origin && matches!(scope, CameraAccessScope::Lan) {
            let snapshot = state.read_status.execute().await;
            camera_ipv6_candidate(scope, state.accept_public_ipv6_origin, &snapshot.router)
        } else {
            None
        };
    match camera
        .create_owned_session_with_ipv6(owner, scope, ipv6_candidate, request.offer_sdp)
        .await
    {
        Ok(session) => Json(CameraSessionCreateResponse {
            session_id: session.session_id,
            answer_sdp: session.answer_sdp,
            negotiation_timeout_seconds: session.negotiation_timeout_seconds,
        })
        .into_response(),
        Err(error) => camera_error_json(error),
    }
}

async fn camera_session_close(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CameraSessionCloseRequest>, JsonRejection>,
) -> Response {
    let (token, _) = match authorize_sensitive_control_admin(&state, &headers).await {
        Ok(token) => token,
        Err(response) => return response,
    };
    let Ok(Json(request)) = payload else {
        return invalid_request_json();
    };
    let Some(camera) = state.camera.clone() else {
        return service_unavailable_json();
    };
    let owner = camera_session_owner(&token);
    match camera.close_owned_session(owner, &request.session_id).await {
        Ok(()) => Json(serde_json::json!({ "closed": true })).into_response(),
        Err(error) => camera_error_json(error),
    }
}

async fn camera_profile_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CameraProfileUpdateRequest>, JsonRejection>,
) -> Response {
    let (_, _) = match authorize_sensitive_control_admin(&state, &headers).await {
        Ok(result) => result,
        Err(response) => return response,
    };
    let Ok(Json(request)) = payload else {
        return invalid_request_json();
    };
    let Some(camera) = state.camera.clone() else {
        return service_unavailable_json();
    };
    match camera.set_profile(request.preset).await {
        Ok(()) => Json(serde_json::json!({ "applied": true })).into_response(),
        Err(error) => camera_error_json(error),
    }
}

async fn camera_rotation_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CameraRotationUpdateRequest>, JsonRejection>,
) -> Response {
    let (_, _) = match authorize_sensitive_control_admin(&state, &headers).await {
        Ok(result) => result,
        Err(response) => return response,
    };
    let Ok(Json(request)) = payload else {
        return invalid_request_json();
    };
    let Some(camera) = state.camera.clone() else {
        return service_unavailable_json();
    };
    match camera.set_rotation(request.rotation).await {
        Ok(()) => Json(serde_json::json!({ "applied": true })).into_response(),
        Err(error) => camera_error_json(error),
    }
}

async fn camera_volume_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<CameraVolumeUpdateRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = authorize_sensitive_control_admin(&state, &headers).await {
        return response;
    }
    let request = match decode_control_json(payload) {
        Ok(request) => request,
        Err(error) => return error.response(),
    };
    let Some(camera) = state.camera.clone() else {
        return service_unavailable_json();
    };
    match camera.set_volume(request.volume_percent).await {
        Ok(()) => Json(serde_json::json!({ "applied": true })).into_response(),
        Err(error) => camera_error_json(error),
    }
}

fn camera_session_owner(token: &SecretString) -> [u8; 32] {
    Sha256::digest(token.expose().as_bytes()).into()
}

async fn close_owned_camera_session(state: &AppState, token: &SecretString) {
    if let Some(camera) = state.camera.clone() {
        camera.close_owner(camera_session_owner(token)).await;
    }
}

async fn close_all_camera_sessions(state: &AppState) {
    if let Some(camera) = state.camera.clone() {
        camera.close_all().await;
    }
}

fn camera_error_json(error: CameraError) -> Response {
    let (status, code) = match error {
        CameraError::InvalidRequest => (StatusCode::BAD_REQUEST, "camera_invalid_request"),
        CameraError::NotReady => (StatusCode::CONFLICT, "camera_not_ready"),
        CameraError::Busy => (StatusCode::CONFLICT, "camera_busy"),
        CameraError::UnsupportedOffer => {
            (StatusCode::UNPROCESSABLE_ENTITY, "camera_offer_unsupported")
        }
        CameraError::ResourceExhausted => {
            (StatusCode::SERVICE_UNAVAILABLE, "camera_resource_exhausted")
        }
        CameraError::UnknownSession => (StatusCode::NOT_FOUND, "camera_session_not_found"),
        CameraError::Forbidden => (StatusCode::FORBIDDEN, "camera_session_forbidden"),
        CameraError::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "camera_unavailable"),
    };
    error_json(status, code, "Camera request failed")
}

/// Shared authorization boundary for future sensitive administrator routes. Normal routes reject a
/// bootstrap session; only password-change and logout flows may request `PasswordChangeSession`.
async fn require_admin(
    state: &AppState,
    headers: &HeaderMap,
    requirement: AdminRequirement,
) -> Result<(SecretString, AdminAuthorization), Response> {
    let token = admin_session_token(headers)
        .ok_or_else(|| authentication_error_json(StatusCode::UNAUTHORIZED))?;
    let admin = state
        .admin
        .clone()
        .ok_or_else(|| authentication_error_json(StatusCode::SERVICE_UNAVAILABLE))?;
    let token_for_worker = SecretString::new(token.expose());
    let result = tokio::task::spawn_blocking(move || match requirement {
        AdminRequirement::Normal => admin.authorize(&token_for_worker),
        AdminRequirement::PasswordChangeSession => admin.session(&token_for_worker),
    })
    .await;
    match result {
        Ok(Ok(authorization)) => Ok((token, authorization)),
        Ok(Err(error)) => Err(admin_error_json(error)),
        Err(_) => Err(authentication_error_json(StatusCode::SERVICE_UNAVAILABLE)),
    }
}

fn admin_session_token(headers: &HeaderMap) -> Option<SecretString> {
    let mut found = None;
    for value in headers.get_all(header::COOKIE).iter() {
        let value = value.to_str().ok()?;
        for cookie in value.split(';') {
            let Some((name, value)) = cookie.trim().split_once('=') else {
                continue;
            };
            if name != ADMIN_SESSION_COOKIE {
                continue;
            }
            if found.is_some()
                || value.len() != 64
                || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return None;
            }
            found = Some(SecretString::new(value));
        }
    }
    found
}

fn session_cookie(token: &str, secure: bool) -> Option<HeaderValue> {
    let secure_attribute = if secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{ADMIN_SESSION_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_RETENTION_SECONDS}{secure_attribute}"
    ))
    .ok()
}

fn expired_session_cookie() -> HeaderValue {
    HeaderValue::from_str(&format!(
        "{ADMIN_SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"
    ))
    .expect("fixed administrator cookie attributes must be a valid header")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyJsonRequest {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubscriptionSourceRequest {
    url: SecretString,
}

#[derive(Serialize)]
struct NetworkConfigResponse {
    config: NetworkConfigSummary,
}

#[derive(Serialize)]
struct NetworkPendingResponse {
    pending: Option<PendingNetworkConfigSummary>,
    applied: bool,
    remaining_seconds: Option<u64>,
}

#[derive(Serialize)]
struct NetworkScanResponse {
    entries: Vec<WifiScanEntry>,
}

#[derive(Serialize)]
struct SubscriptionResponse {
    subscription: SubscriptionSummary,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProxyFeatureRequest {
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TailscaleModeRequest {
    mode: TailscaleMode,
}

#[derive(Serialize)]
struct TailscaleResponse {
    tailscale: TailscaleStatus,
}

#[derive(Serialize)]
struct TailscalePeersResponse {
    peers: TailscalePeerSnapshot,
}

#[derive(Serialize)]
struct TailscaleMutationResponse {
    tailscale: TailscaleStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    login_url: Option<String>,
}

#[derive(Clone, Copy)]
enum SensitiveResult {
    NetworkConfig,
    NetworkPending,
    NetworkPendingStatus,
    NetworkScan,
    DevicePolicies,
    Subscription,
    Tailscale,
    TailscalePeers,
}

async fn network_config(State(state): State<AppState>, headers: HeaderMap) -> Response {
    invoke_sensitive_control(
        &state,
        &headers,
        ControlOperation::WifiStatus {},
        SensitiveResult::NetworkConfig,
    )
    .await
}

async fn network_pending(State(state): State<AppState>, headers: HeaderMap) -> Response {
    invoke_sensitive_control(
        &state,
        &headers,
        ControlOperation::WifiPending {},
        SensitiveResult::NetworkPendingStatus,
    )
    .await
}

async fn network_sta_scan(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<EmptyJsonRequest>, JsonRejection>,
) -> Response {
    invoke_empty_sensitive_control(
        &state,
        &headers,
        payload,
        ControlOperation::WifiScan {},
        SensitiveResult::NetworkScan,
    )
    .await
}

async fn network_sta_apply(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<StaCandidateRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = authorize_sensitive_control(&state, &headers).await {
        return response;
    }
    let Ok(Json(request)) = payload else {
        return invalid_request_json();
    };
    invoke_sensitive_control_authorized(
        &state,
        ControlOperation::WifiStaApply { request },
        SensitiveResult::NetworkConfig,
    )
    .await
}

async fn network_ap_prepare(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<ApPrepareRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = authorize_sensitive_control(&state, &headers).await {
        return response;
    }
    let Ok(Json(request)) = payload else {
        return invalid_request_json();
    };
    invoke_sensitive_control_authorized(
        &state,
        ControlOperation::WifiApPrepare { request },
        SensitiveResult::NetworkPending,
    )
    .await
}

async fn network_ap_apply(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<EmptyJsonRequest>, JsonRejection>,
) -> Response {
    invoke_empty_sensitive_control(
        &state,
        &headers,
        payload,
        ControlOperation::WifiApApply {},
        SensitiveResult::NetworkPending,
    )
    .await
}

async fn network_ap_confirm(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<EmptyJsonRequest>, JsonRejection>,
) -> Response {
    invoke_empty_sensitive_control(
        &state,
        &headers,
        payload,
        ControlOperation::WifiApConfirm {},
        SensitiveResult::NetworkConfig,
    )
    .await
}

async fn network_ap_cancel(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<EmptyJsonRequest>, JsonRejection>,
) -> Response {
    invoke_empty_sensitive_control(
        &state,
        &headers,
        payload,
        ControlOperation::WifiApCancel {},
        SensitiveResult::NetworkConfig,
    )
    .await
}

async fn proxy_device_policies(State(state): State<AppState>, headers: HeaderMap) -> Response {
    invoke_sensitive_control(
        &state,
        &headers,
        ControlOperation::DevicePoliciesGet {},
        SensitiveResult::DevicePolicies,
    )
    .await
}

async fn proxy_device_policies_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<DevicePolicyUpdateRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = authorize_sensitive_control(&state, &headers).await {
        return response;
    }
    let Ok(Json(request)) = payload else {
        return invalid_request_json();
    };
    invoke_sensitive_control_authorized(
        &state,
        ControlOperation::DevicePoliciesSet { request },
        SensitiveResult::DevicePolicies,
    )
    .await
}

async fn proxy_subscription(State(state): State<AppState>, headers: HeaderMap) -> Response {
    invoke_sensitive_control(
        &state,
        &headers,
        ControlOperation::SubscriptionGet {},
        SensitiveResult::Subscription,
    )
    .await
}

async fn tailscale_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    invoke_sensitive_control(
        &state,
        &headers,
        ControlOperation::TailscaleGet {},
        SensitiveResult::Tailscale,
    )
    .await
}

async fn tailscale_peers(State(state): State<AppState>, headers: HeaderMap) -> Response {
    invoke_sensitive_control(
        &state,
        &headers,
        ControlOperation::TailscalePeersGet {},
        SensitiveResult::TailscalePeers,
    )
    .await
}

async fn tailscale_mode(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<TailscaleModeRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = authorize_sensitive_control(&state, &headers).await {
        return response;
    }
    let Ok(Json(request)) = payload else {
        return invalid_request_json();
    };
    if !state.allow_tailscale_self_stop && request.mode == TailscaleMode::Disabled {
        return tailscale_self_stop_conflict_json();
    }
    invoke_tailscale_mutation_authorized(
        &state,
        ControlOperation::TailscaleMode { mode: request.mode },
    )
    .await
}

async fn tailscale_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<EmptyJsonRequest>, JsonRejection>,
) -> Response {
    invoke_empty_tailscale_mutation(
        &state,
        &headers,
        payload,
        ControlOperation::TailscaleLogin {},
    )
    .await
}

async fn tailscale_logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<EmptyJsonRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = authorize_sensitive_control(&state, &headers).await {
        return response;
    }
    if payload.is_err() {
        return invalid_request_json();
    }
    if !state.allow_tailscale_self_stop {
        return tailscale_self_stop_conflict_json();
    }
    invoke_tailscale_mutation_authorized(&state, ControlOperation::TailscaleLogout {}).await
}

async fn invoke_empty_tailscale_mutation(
    state: &AppState,
    headers: &HeaderMap,
    payload: Result<Json<EmptyJsonRequest>, JsonRejection>,
    operation: ControlOperation,
) -> Response {
    if let Err(response) = authorize_sensitive_control(state, headers).await {
        return response;
    }
    if payload.is_err() {
        return invalid_request_json();
    }
    invoke_tailscale_mutation_authorized(state, operation).await
}

async fn invoke_tailscale_mutation_authorized(
    state: &AppState,
    operation: ControlOperation,
) -> Response {
    if operation.validate().is_err() {
        return invalid_request_json();
    }
    let Some(control) = &state.control else {
        return service_unavailable_json();
    };
    match control.handle(operation).await {
        Ok(ControlResult::TailscaleMutation { status, login_url }) => {
            Json(TailscaleMutationResponse {
                tailscale: status,
                login_url: login_url.map(|url| url.as_str().to_owned()),
            })
            .into_response()
        }
        Ok(_) => service_unavailable_json(),
        Err(error) => control_error_json(&error),
    }
}

async fn proxy_subscription_source(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<SubscriptionSourceRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = authorize_sensitive_control(&state, &headers).await {
        return response;
    }
    let Ok(Json(request)) = payload else {
        return invalid_request_json();
    };
    invoke_sensitive_control_authorized(
        &state,
        ControlOperation::SubscriptionSet { url: request.url },
        SensitiveResult::Subscription,
    )
    .await
}

async fn proxy_subscription_refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<EmptyJsonRequest>, JsonRejection>,
) -> Response {
    invoke_empty_sensitive_control(
        &state,
        &headers,
        payload,
        ControlOperation::SubscriptionRefresh {},
        SensitiveResult::Subscription,
    )
    .await
}

async fn invoke_empty_sensitive_control(
    state: &AppState,
    headers: &HeaderMap,
    payload: Result<Json<EmptyJsonRequest>, JsonRejection>,
    operation: ControlOperation,
    expected: SensitiveResult,
) -> Response {
    if let Err(response) = authorize_sensitive_control(state, headers).await {
        return response;
    }
    if payload.is_err() {
        return invalid_request_json();
    }
    invoke_sensitive_control_authorized(state, operation, expected).await
}

async fn invoke_sensitive_control(
    state: &AppState,
    headers: &HeaderMap,
    operation: ControlOperation,
    expected: SensitiveResult,
) -> Response {
    if let Err(response) = authorize_sensitive_read(state, headers).await {
        return response;
    }
    invoke_sensitive_control_authorized(state, operation, expected).await
}

async fn authorize_sensitive_read(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    if fetch_site.is_some_and(|value| value != "same-origin") {
        return Err(forbidden_json());
    }
    require_admin(state, headers, AdminRequirement::Normal)
        .await
        .map(|_| ())
}

async fn authorize_sensitive_control(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(), Response> {
    authorize_sensitive_control_admin(state, headers)
        .await
        .map(|_| ())
}

async fn authorize_sensitive_control_admin(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(SecretString, AdminAuthorization), Response> {
    if !authorize_same_origin_csrf(state, headers) {
        return Err(forbidden_json());
    }
    require_admin(state, headers, AdminRequirement::Normal).await
}

/// The binary image endpoint carries `image/png` or `image/jpeg` instead of
/// JSON, but keeps the same same-origin, CSRF and administrator checks.
async fn authorize_sensitive_image_admin(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(SecretString, AdminAuthorization), Response> {
    if !authorize_upload_origin_csrf(state, headers) {
        return Err(forbidden_json());
    }
    require_admin(state, headers, AdminRequirement::Normal).await
}

async fn invoke_sensitive_control_authorized(
    state: &AppState,
    operation: ControlOperation,
    expected: SensitiveResult,
) -> Response {
    if operation.validate().is_err() {
        return invalid_request_json();
    }
    let Some(control) = &state.control else {
        return service_unavailable_json();
    };
    match (expected, control.handle(operation).await) {
        (SensitiveResult::NetworkConfig, Ok(ControlResult::WifiConfig { config })) => {
            Json(NetworkConfigResponse { config }).into_response()
        }
        (SensitiveResult::NetworkPending, Ok(ControlResult::WifiPending { pending })) => {
            Json(NetworkPendingResponse {
                pending: Some(pending),
                applied: false,
                remaining_seconds: None,
            })
            .into_response()
        }
        (
            SensitiveResult::NetworkPendingStatus,
            Ok(ControlResult::WifiPendingStatus {
                pending,
                applied,
                remaining_seconds,
            }),
        ) => Json(NetworkPendingResponse {
            pending,
            applied,
            remaining_seconds,
        })
        .into_response(),
        (SensitiveResult::NetworkScan, Ok(ControlResult::WifiScan { entries })) => {
            Json(NetworkScanResponse { entries }).into_response()
        }
        (SensitiveResult::DevicePolicies, Ok(ControlResult::DevicePolicies { snapshot })) => {
            Json(snapshot).into_response()
        }
        (SensitiveResult::Subscription, Ok(ControlResult::Subscription { summary })) => {
            Json(SubscriptionResponse {
                subscription: summary,
            })
            .into_response()
        }
        (SensitiveResult::Tailscale, Ok(ControlResult::Tailscale { status })) => {
            Json(TailscaleResponse { tailscale: status }).into_response()
        }
        (SensitiveResult::TailscalePeers, Ok(ControlResult::TailscalePeers { snapshot })) => {
            Json(TailscalePeersResponse { peers: snapshot }).into_response()
        }
        (_, Ok(_)) => service_unavailable_json(),
        (_, Err(error)) => control_error_json(&error),
    }
}

enum ControlJsonError {
    PayloadTooLarge,
    InvalidRequest,
}

impl ControlJsonError {
    fn response(self) -> Response {
        match self {
            Self::PayloadTooLarge => payload_too_large_json(),
            Self::InvalidRequest => invalid_request_json(),
        }
    }
}

fn decode_control_json<T>(payload: Result<Json<T>, JsonRejection>) -> Result<T, ControlJsonError> {
    match payload {
        Ok(Json(request)) => Ok(request),
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            Err(ControlJsonError::PayloadTooLarge)
        }
        Err(_) => Err(ControlJsonError::InvalidRequest),
    }
}

async fn control_display(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<DisplayRequest>, JsonRejection>,
) -> Response {
    if !authorize_control(&state, &headers) {
        return forbidden_json();
    }
    let request = match decode_control_json(payload) {
        Ok(request) => request,
        Err(error) => return error.response(),
    };
    invoke_control_authorized(&state, ControlOperation::Display { request }).await
}

async fn control_proxy_lan_tun(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<ProxyFeatureRequest>, JsonRejection>,
) -> Response {
    control_proxy_feature(&state, &headers, payload, |enabled| {
        ControlOperation::ProxyLanTun { enabled }
    })
    .await
}

async fn control_proxy_local_system(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<ProxyFeatureRequest>, JsonRejection>,
) -> Response {
    control_proxy_feature(&state, &headers, payload, |enabled| {
        ControlOperation::ProxyLocalSystem { enabled }
    })
    .await
}

async fn control_proxy_feature(
    state: &AppState,
    headers: &HeaderMap,
    payload: Result<Json<ProxyFeatureRequest>, JsonRejection>,
    operation: impl FnOnce(bool) -> ControlOperation,
) -> Response {
    if let Err(response) = authorize_sensitive_control(state, headers).await {
        return response;
    }
    let request = match payload {
        Ok(Json(request)) => request,
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return payload_too_large_json();
        }
        Err(_) => return invalid_request_json(),
    };
    if !state.allow_tailscale_self_stop {
        return tailscale_self_stop_conflict_json();
    }
    invoke_control_authorized(state, operation(request.enabled)).await
}

async fn control_proxy_selection(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<ProxySelectionRequest>, JsonRejection>,
) -> Response {
    if let Err(response) = authorize_sensitive_control(&state, &headers).await {
        return response;
    }
    let request = match decode_control_json(payload) {
        Ok(request) => request,
        Err(error) => return error.response(),
    };
    invoke_control_authorized(&state, ControlOperation::ProxySelection { request }).await
}

async fn control_proxy_delay(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<ProxyDelayRequest>, JsonRejection>,
) -> Response {
    if !authorize_control(&state, &headers) {
        return forbidden_json();
    }
    let request = match decode_control_json(payload) {
        Ok(request) => request,
        Err(error) => return error.response(),
    };
    invoke_control_authorized(&state, ControlOperation::ProxyDelay { request }).await
}

async fn control_proxy_delay_refresh(
    State(state): State<AppState>,
    headers: HeaderMap,
    payload: Result<Json<ProxyDelayRefreshRequest>, JsonRejection>,
) -> Response {
    if !authorize_control(&state, &headers) {
        return forbidden_json();
    }
    let request = match decode_control_json(payload) {
        Ok(request) => request,
        Err(error) => return error.response(),
    };
    invoke_control_authorized(&state, ControlOperation::ProxyDelayRefresh { request }).await
}

async fn invoke_control_authorized(state: &AppState, operation: ControlOperation) -> Response {
    if operation.validate().is_err() {
        return invalid_request_json();
    }
    let Some(control) = &state.control else {
        return service_unavailable_json();
    };
    match control.handle(operation).await {
        Ok(result @ ControlResult::Completed { .. })
        | Ok(result @ ControlResult::ProxyDelay { .. })
        | Ok(result @ ControlResult::ProxyDelays { .. }) => Json(result).into_response(),
        Ok(_) => service_unavailable_json(),
        Err(error) => control_error_json(&error),
    }
}

fn authorize_control(state: &AppState, headers: &HeaderMap) -> bool {
    authorize_same_origin_csrf(state, headers)
}

fn csrf_token_matches(state: &AppState, headers: &HeaderMap) -> bool {
    let token = headers
        .get("x-hyz-csrf")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    constant_time_equal(token.as_bytes(), state.csrf_token.as_bytes())
}

fn authorize_same_origin_csrf(state: &AppState, headers: &HeaderMap) -> bool {
    authorize_json_origin(state, headers) && csrf_token_matches(state, headers)
}

fn authorize_upload_origin_csrf(state: &AppState, headers: &HeaderMap) -> bool {
    // The caller validates the media type after authentication. The custom
    // CSRF header still forces a preflight for every cross-origin write.
    authorize_control_origin(state, headers, |_| true) && csrf_token_matches(state, headers)
}

fn ipv6_origin(address: Ipv6Addr, base_origin: &str) -> Option<String> {
    let base_origin = url::Url::parse(base_origin).ok()?;
    if base_origin.scheme() != "https" {
        return None;
    }
    let port = base_origin.port()?;
    Some(format!("https://[{address}]:{port}"))
}

fn origin_is_allowed(
    origin: &str,
    primary_origin: &str,
    additional_origins: &[String],
    ipv6_origin: Option<&str>,
) -> bool {
    origin == primary_origin
        || additional_origins.iter().any(|allowed| allowed == origin)
        || ipv6_origin == Some(origin)
}

fn authorize_json_origin(state: &AppState, headers: &HeaderMap) -> bool {
    authorize_control_origin(state, headers, |value| value == "application/json")
}

fn authorize_control_origin(
    state: &AppState,
    headers: &HeaderMap,
    content_type_allowed: impl Fn(&str) -> bool,
) -> bool {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    let ipv6_origin = if state.accept_public_ipv6_origin {
        state
            .allowed_ipv6_address
            .lock()
            .ok()
            .and_then(|address| *address)
            .and_then(|address| ipv6_origin(address, &state.allowed_origin))
    } else {
        None
    };
    content_type
        .split(';')
        .next()
        .is_some_and(|value| content_type_allowed(value.trim()))
        && origin_is_allowed(
            origin,
            state.allowed_origin.as_ref(),
            &state.additional_allowed_origins,
            ipv6_origin.as_deref(),
        )
        && fetch_site.is_none_or(|value| value == "same-origin")
}

fn constant_time_equal(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |difference, (left, right)| difference | (left ^ right))
        == 0
}

async fn frontend_root(State(state): State<AppState>, headers: HeaderMap) -> Response {
    asset_response(&state.assets, "index.html", &headers, INDEX_CACHE_CONTROL)
}

async fn frontend_asset(
    State(state): State<AppState>,
    Path(path): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if path == "api" || path.starts_with("api/") {
        return not_found_json();
    }
    if path == "watch" || path.starts_with("watch/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !safe_asset_path(&path) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if state.assets.get(&path).is_some() {
        let cache_control = asset_cache_control(&path, uri.query());
        asset_response(&state.assets, &path, &headers, cache_control)
    } else if static_asset_path(&path) {
        StatusCode::NOT_FOUND.into_response()
    } else {
        asset_response(&state.assets, "index.html", &headers, INDEX_CACHE_CONTROL)
    }
}

async fn api_or_method_not_found(request: Request) -> Response {
    if request.uri().path().starts_with("/api/") {
        if request.method() == Method::GET {
            not_found_json()
        } else {
            method_not_allowed_json()
        }
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

fn error_json(status: StatusCode, code: &str, message: &str) -> Response {
    let mut response = (
        status,
        Json(serde_json::json!({
            "error": {
                "code": code,
                "message": message,
            }
        })),
    )
        .into_response();
    response
        .extensions_mut()
        .insert(ResponseErrorCode(code.to_owned()));
    response
}

fn admin_error_json(error: AdminError) -> Response {
    let (status, code, message) = match error {
        AdminError::RateLimited => (
            StatusCode::TOO_MANY_REQUESTS,
            "auth_rate_limited",
            "Authentication requests are temporarily rate limited",
        ),
        AdminError::InvalidNewPassword => (
            StatusCode::BAD_REQUEST,
            "auth_invalid_new_password",
            "New administrator password does not meet policy",
        ),
        AdminError::PasswordChangeRequired => (
            StatusCode::FORBIDDEN,
            "auth_password_change_required",
            "Administrator password change is required",
        ),
        AdminError::InvalidCredentials => (
            StatusCode::UNAUTHORIZED,
            "auth_invalid_credentials",
            "Administrator credentials were rejected",
        ),
        AdminError::InvalidSession => (
            StatusCode::UNAUTHORIZED,
            "auth_invalid_session",
            "Administrator session is invalid or expired",
        ),
        AdminError::Unavailable(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "auth_unavailable",
            "Administrator authentication is unavailable",
        ),
    };
    error_json(status, code, message)
}

fn authentication_error_json(status: StatusCode) -> Response {
    let (code, message) = match status {
        StatusCode::BAD_REQUEST => ("auth_invalid_request", "Authentication request is invalid"),
        StatusCode::UNAUTHORIZED => (
            "auth_invalid_session",
            "Administrator session is invalid or expired",
        ),
        StatusCode::FORBIDDEN => ("auth_forbidden", "Authentication request is forbidden"),
        _ => (
            "auth_unavailable",
            "Administrator authentication is unavailable",
        ),
    };
    error_json(status, code, message)
}

fn forbidden_json() -> Response {
    error_json(
        StatusCode::FORBIDDEN,
        "forbidden",
        "Control request rejected",
    )
}

fn payload_too_large_json() -> Response {
    error_json(
        StatusCode::PAYLOAD_TOO_LARGE,
        "payload_too_large",
        "Control request exceeds the body limit",
    )
}

fn invalid_request_json() -> Response {
    error_json(
        StatusCode::BAD_REQUEST,
        "invalid_request",
        "Control request is invalid",
    )
}

fn tailscale_self_stop_conflict_json() -> Response {
    error_json(
        StatusCode::CONFLICT,
        "tailscale_self_stop_forbidden",
        "Operations that can restart or stop Tailscale must be requested from LAN management or the Unix control socket",
    )
}

fn valid_error_code(code: &str) -> bool {
    !code.is_empty()
        && code.len() <= 96
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn control_error_parts(error: &PortalControlError) -> (StatusCode, &str, &'static str) {
    let raw_code = error.code();
    let code = if valid_error_code(raw_code) {
        raw_code
    } else {
        "router_remote_error"
    };
    let status = match error {
        PortalControlError::Transport(_) | PortalControlError::Protocol(_) => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        PortalControlError::Remote(_) if code == "proxy_delay_rate_limited" => {
            StatusCode::TOO_MANY_REQUESTS
        }
        PortalControlError::Remote(_)
            if code.ends_with("_busy")
                || code.ends_with("_conflict")
                || code.ends_with("_invalid_state")
                || code.ends_with("_unsafe_to_cut_over") =>
        {
            StatusCode::CONFLICT
        }
        PortalControlError::Remote(_) if code.ends_with("_not_found") => StatusCode::NOT_FOUND,
        PortalControlError::Remote(_) if code.ends_with("_forbidden") => StatusCode::FORBIDDEN,
        PortalControlError::Remote(_) if code.ends_with("_invalid_request") => {
            StatusCode::BAD_REQUEST
        }
        PortalControlError::Remote(_) if code.ends_with("_not_implemented") => {
            StatusCode::NOT_IMPLEMENTED
        }
        PortalControlError::Remote(_) => StatusCode::SERVICE_UNAVAILABLE,
    };
    let message = match status {
        StatusCode::BAD_REQUEST => "Router control request is invalid",
        StatusCode::FORBIDDEN => "Router control request is forbidden",
        StatusCode::NOT_FOUND => "Router control resource was not found",
        StatusCode::CONFLICT => "Router control request conflicts with current state",
        StatusCode::TOO_MANY_REQUESTS => "Router control request is rate limited",
        StatusCode::NOT_IMPLEMENTED => "Router control operation is not implemented",
        _ => "Router control service is unavailable",
    };
    (status, code, message)
}

fn control_error_json(error: &PortalControlError) -> Response {
    let (status, code, message) = control_error_parts(error);
    error_json(status, code, message)
}

fn service_unavailable_json() -> Response {
    error_json(
        StatusCode::SERVICE_UNAVAILABLE,
        "service_unavailable",
        "Control service is unavailable",
    )
}

fn not_found_json() -> Response {
    error_json(StatusCode::NOT_FOUND, "not_found", "Resource not found")
}

fn method_not_allowed_json() -> Response {
    let mut response = error_json(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "Method is not allowed",
    );
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("GET, POST"));
    response
}

fn asset_response(
    assets: &AssetStore,
    path: &str,
    request_headers: &HeaderMap,
    cache_control: &'static str,
) -> Response {
    let Some(asset) = assets.get(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let etag = HeaderValue::from_str(&asset.etag).expect("asset etag must be a valid header value");
    if if_none_match_matches(request_headers, &asset.etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static(cache_control),
        );
        response.headers_mut().insert(header::ETAG, etag);
        return response;
    }

    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let mut response = Response::new(Body::from(asset.contents.to_vec()));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(mime.as_ref())
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(cache_control),
    );
    response.headers_mut().insert(header::ETAG, etag);
    response
}

fn asset_cache_control(path: &str, query: Option<&str>) -> &'static str {
    if path == "router-bootstrap.js" {
        return if has_version_query(query) {
            IMMUTABLE_ASSET_CACHE_CONTROL
        } else {
            UNVERSIONED_BOOTSTRAP_CACHE_CONTROL
        };
    }
    if is_fingerprinted_asset(path) {
        IMMUTABLE_ASSET_CACHE_CONTROL
    } else {
        DEFAULT_ASSET_CACHE_CONTROL
    }
}

fn has_version_query(query: Option<&str>) -> bool {
    query.is_some_and(|query| {
        query.split('&').any(|parameter| {
            let Some((name, value)) = parameter.split_once('=') else {
                return false;
            };
            name == "v"
                && value.len() == 16
                && value.chars().all(|character| character.is_ascii_hexdigit())
        })
    })
}

fn is_fingerprinted_asset(path: &str) -> bool {
    path.split('/').any(|component| {
        component.split(['-', '_', '.']).any(|segment| {
            segment.len() >= 12
                && segment
                    .chars()
                    .all(|character| character.is_ascii_hexdigit())
        })
    })
}

fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.split(',').any(|candidate| {
                let candidate = candidate.trim();
                candidate == "*" || candidate == etag || candidate.strip_prefix("W/") == Some(etag)
            })
        })
}

fn safe_asset_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn static_asset_path(path: &str) -> bool {
    matches!(
        path.rsplit_once('.').map(|(_, extension)| extension),
        Some(
            "css"
                | "gif"
                | "ico"
                | "jpeg"
                | "jpg"
                | "js"
                | "json"
                | "map"
                | "png"
                | "svg"
                | "wasm"
                | "webmanifest"
                | "webp"
                | "woff"
                | "woff2"
        )
    )
}

fn is_post_path(path: &str) -> bool {
    matches!(
        path,
        "/api/v1/auth/login"
            | "/api/v1/auth/logout"
            | "/api/v1/auth/password"
            | "/api/v1/control/camera/session/create"
            | "/api/v1/control/camera/session/close"
            | "/api/v1/control/camera/profile"
            | "/api/v1/control/camera/rotation"
            | "/api/v1/control/camera/volume"
            | "/api/v1/control/network/sta/scan"
            | "/api/v1/control/network/sta/apply"
            | "/api/v1/control/network/ap/prepare"
            | "/api/v1/control/network/ap/apply"
            | "/api/v1/control/network/ap/confirm"
            | "/api/v1/control/network/ap/cancel"
            | "/api/v1/control/proxy/device-policies"
            | "/api/v1/control/proxy/subscription/source"
            | "/api/v1/control/proxy/subscription/refresh"
            | "/api/v1/control/tailscale/mode"
            | "/api/v1/control/tailscale/login"
            | "/api/v1/control/tailscale/logout"
            | "/api/v1/control/display"
            | "/api/v1/control/proxy/lan-tun"
            | "/api/v1/control/proxy/local-system"
            | "/api/v1/control/proxy/selection"
            | "/api/v1/control/proxy/delay"
            | "/api/v1/control/proxy/delays"
            | "/api/v1/study/ai-practice/favorites"
            | "/api/v1/study/ai-practice/agent/messages"
            | "/api/v1/study/ai-practice/agent/attachments"
            | "/api/v1/study/ai-practice/agent/stop"
            | "/api/v1/study/review"
            | "/api/v1/study/training-time/events"
            | "/api/v1/study/training-time/goals"
            | "/api/v1/question-bank/module-settings"
            | "/api/v1/study/plan"
            | "/api/v1/control/study/sync"
            | "/api/v1/control/question-bank/sync"
            | "/api/v1/question-bank/practice/sessions"
            | "/api/v1/study/data-analysis/prepare"
            | "/api/v1/study/data-analysis/user-prompt"
            | "/api/v1/study/logic-judgment/prepare"
            | "/api/v1/study/logic-judgment/user-prompt"
            | "/api/v1/study/quantitative-relations/prepare"
            | "/api/v1/study/quantitative-relations/user-prompt"
    ) || is_data_analysis_run_post_path(path)
        || is_logic_judgment_run_post_path(path)
        || is_quantitative_relations_run_post_path(path)
        || is_question_bank_practice_post_path(path)
        || is_shenlun_ocr_post_path(path)
}
/// AI practice edits/deletes one exact source card by UUID. Keep it out of
/// the generic API fallback so arbitrary paths stay 405.
fn is_study_source_card_path(path: &str) -> bool {
    let Some(id) = path.strip_prefix("/api/v1/study/cards/") else {
        return false;
    };
    !id.contains('/') && uuid::Uuid::parse_str(id).is_ok()
}

fn is_shenlun_ocr_post_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    parts.len() == 8
        && parts[..6] == ["", "api", "v1", "question-bank", "shenlun", "questions"]
        && crate::application::question_bank::document::valid_id(parts[6])
        && parts[7] == "ocr"
}

fn is_question_bank_practice_post_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    // /api/v1/question-bank/practice/sessions/{id}/{action}
    // /api/v1/question-bank/practice/sessions/{id}/answers/{question_id}
    if parts.len() >= 8
        && parts[..6] == ["", "api", "v1", "question-bank", "practice", "sessions"]
        && crate::application::question_bank::document::valid_id(parts[6])
    {
        return parts.len() == 8 && matches!(parts[7], "submit" | "pause" | "repeat")
            || parts.len() == 9
                && parts[7] == "answers"
                && crate::application::question_bank::document::valid_id(parts[8]);
    }
    if is_question_bank_ai_path(path, true) {
        return true;
    }
    ((parts.len() == 7 || parts.len() == 8 && parts[7] == "flashcard")
        && parts[..6] == ["", "api", "v1", "question-bank", "practice", "favorites"]
        || parts.len() == 8
            && parts[..6] == ["", "api", "v1", "question-bank", "practice", "questions"]
            && parts[7] == "flashcard")
        && crate::application::question_bank::document::valid_id(parts[6])
}

fn is_question_bank_flashcard_card_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    parts.len() == 9
        && parts[..6] == ["", "api", "v1", "question-bank", "practice", "questions"]
        && crate::application::question_bank::document::valid_id(parts[6])
        && parts[7] == "flashcard"
        && crate::application::question_bank::document::valid_id(parts[8])
}

fn is_question_bank_ai_path(path: &str, allow_action: bool) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    (parts.len() == 8
        || allow_action
            && parts.len() == 9
            && matches!(parts[8], "messages" | "stop" | "attachments")
        || allow_action
            && parts.len() == 11
            && parts[8] == "requests"
            && crate::application::question_bank::document::valid_id(parts[9])
            && parts[10] == "retry")
        && parts[..6] == ["", "api", "v1", "question-bank", "practice", "questions"]
        && crate::application::question_bank::document::valid_id(parts[6])
        && parts[7] == "ai"
}

fn is_logic_judgment_run_post_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/v1/study/logic-judgment/runs/") else {
        return false;
    };
    let mut segments = rest.split('/');
    let Some(id) = segments.next() else {
        return false;
    };
    uuid::Uuid::parse_str(id).is_ok()
        && matches!(
            segments.next(),
            Some("start" | "pause" | "answers" | "submit" | "retry")
        )
        && segments.next().is_none()
}

fn is_quantitative_relations_run_post_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/v1/study/quantitative-relations/runs/") else {
        return false;
    };
    let mut segments = rest.split('/');
    let Some(id) = segments.next() else {
        return false;
    };
    uuid::Uuid::parse_str(id).is_ok()
        && matches!(
            segments.next(),
            Some("start" | "pause" | "answers" | "submit" | "retry")
        )
        && segments.next().is_none()
}

fn is_data_analysis_run_post_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/v1/study/data-analysis/runs/") else {
        return false;
    };
    let mut segments = rest.split('/');
    let Some(run_id) = segments.next() else {
        return false;
    };
    if uuid::Uuid::parse_str(run_id).is_err() {
        return false;
    }
    match (segments.next(), segments.next(), segments.next()) {
        (Some("answers"), Some(number), None) => number.parse::<usize>().is_ok(),
        (Some("submit"), None, None)
        | (Some("pause"), None, None)
        | (Some("claim"), None, None)
        | (Some("position"), None, None)
        | (Some("retry"), None, None) => true,
        _ => false,
    }
}

async fn security_headers(request: Request, next: Next) -> Response {
    // GET remains globally allowed so exact routes and the API fallback can distinguish 404 from
    // 405. Sensitive GET handlers still enforce normal administrator session and JSON Origin/CSRF.
    // Only exact mutation paths are allowed; each handler enforces its own policy.
    let path = request.uri().path();
    let watch_path = path == "/watch" || path.starts_with("/watch/");
    let allowed = request.method() == Method::GET
        || request.method() == Method::POST && is_post_path(path)
        || request.method() == Method::DELETE
            && (is_question_bank_ai_path(path, false)
                || is_question_bank_flashcard_card_path(path)
                || is_study_source_card_path(path)
                || path == "/api/v1/study/ai-practice/agent")
        || request.method() == Method::PUT
            && (is_question_bank_flashcard_card_path(path) || is_study_source_card_path(path));
    let reject_api_method = !allowed && path.starts_with("/api/");
    let mut response = if reject_api_method {
        method_not_allowed_json()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static(if watch_path {
            "same-origin"
        } else {
            "no-referrer"
        }),
    );
    headers.insert("content-security-policy", HeaderValue::from_static(if watch_path { "default-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; form-action 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'" } else { CSP }));
    headers.insert(
        "permissions-policy",
        // 摄像头对讲（全双工）需要浏览器麦克风：`microphone` 仅对本源开放，
        // 仍拒绝 camera/geolocation/payment/usb。
        HeaderValue::from_static(
            "camera=(), microphone=(self), geolocation=(), payment=(), usb=()",
        ),
    );
    headers.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        "x-permitted-cross-domain-policies",
        HeaderValue::from_static("none"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyz_contract::status::Issue;

    #[test]
    fn shenlun_ocr_post_is_allowed_only_for_exact_question_route() {
        let base = "/api/v1/question-bank/shenlun/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210";
        assert!(is_post_path(&format!("{base}/ocr")));
        assert!(!is_shenlun_ocr_post_path(&format!("{base}/source-answer")));
        assert!(!is_shenlun_ocr_post_path(&format!("{base}/ocr/extra")));
        assert!(!is_shenlun_ocr_post_path(
            "/api/v1/question-bank/shenlun/questions/not-an-id/ocr"
        ));
    }

    #[test]
    fn ipv6_ice_candidate_comes_only_from_available_router_status_for_lan() {
        let address: Ipv6Addr = "240e:380:4308:da10:6605:3dff:fe02:430d".parse().unwrap();
        let router = Component::available(RouterStatus {
            public_ipv6_address: Some(address),
            ..RouterStatus::default()
        });
        assert_eq!(
            camera_ipv6_candidate(CameraAccessScope::Lan, true, &router),
            Some(address)
        );
        assert_eq!(
            camera_ipv6_candidate(CameraAccessScope::Lan, false, &router),
            None
        );
        assert_eq!(
            camera_ipv6_candidate(
                CameraAccessScope::Tailscale {
                    address: Ipv4Addr::new(100, 64, 1, 2),
                },
                true,
                &router,
            ),
            None
        );
        let unavailable = Component::unavailable(Issue::new("router_unavailable", "offline"));
        assert_eq!(
            camera_ipv6_candidate(CameraAccessScope::Lan, true, &unavailable),
            None
        );
    }

    #[test]
    fn ai_retry_post_allows_only_exact_question_and_request_ids() {
        let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
        let request = "019a3d8e-1b32-7a60-9c83-f34217a6e211";
        let base = format!("/api/v1/question-bank/practice/questions/{question}/ai");
        let retry = format!("{base}/requests/{request}/retry");
        assert!(is_post_path(&retry));
        assert!(!is_question_bank_ai_path(&retry, false));
        assert!(!is_post_path(&format!("{base}/requests/{request}")));
        assert!(!is_post_path(&format!(
            "{base}/requests/{request}/retry/extra"
        )));
        assert!(!is_post_path(&format!("{base}/requests/not-a-uuid/retry")));
        assert!(!is_post_path(&format!("{base}/requests/{request}/delete")));
    }

    #[test]
    fn camera_http_handlers_preserve_sensitive_read_and_control_boundaries() {
        let source = include_str!("mod.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("production HTTP source");
        let handlers = source
            .split_once("async fn camera_status(")
            .expect("camera status handler")
            .1
            .split_once("async fn close_all_camera_sessions(")
            .expect("camera handler boundary")
            .0;
        // 摄像头所有状态/媒体访问与控制都复用现有管理员 Session。
        assert!(handlers.contains("authorize_sensitive_read(&state, &headers).await"));
        assert!(!handlers.contains("viewer_tokens"));
        assert!(!handlers.contains("authorize_camera_viewer"));
        assert_eq!(
            handlers
                .matches("authorize_sensitive_control_admin(&state, &headers).await")
                .count(),
            5
        );
        assert!(handlers.contains(
            "camera_ipv6_candidate(scope, state.accept_public_ipv6_origin, &snapshot.router)"
        ));
        assert!(handlers.contains(
            "create_owned_session_with_ipv6(owner, scope, ipv6_candidate, request.offer_sdp)"
        ));
        assert!(handlers.contains("close_owned_session(owner, &request.session_id)"));
        assert!(handlers.contains("camera.set_profile(request.preset).await"));
        assert!(handlers.contains("camera.set_rotation(request.rotation).await"));
        assert!(handlers.contains("camera.set_volume(request.volume_percent).await"));
        assert!(!handlers.contains("token.expose().to_owned()"));
    }

    #[test]
    fn camera_mutations_are_exact_post_routes() {
        assert!(is_post_path("/api/v1/control/camera/session/create"));
        assert!(is_post_path("/api/v1/control/camera/session/close"));
        assert!(is_post_path("/api/v1/control/camera/profile"));
        assert!(is_post_path("/api/v1/control/camera/rotation"));
        assert!(is_post_path("/api/v1/control/camera/volume"));
        assert!(!is_post_path("/api/v1/control/camera/session/create/extra"));
        assert!(!is_post_path("/api/v1/control/camera/rotation/extra"));
    }

    #[test]
    fn question_bank_practice_mutations_have_exact_post_allowlist() {
        let id = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
        // Retired 申论 attempt/job prototypes must stay unregistered: there is no
        // success path left for stale drafts or transcription confirmation.
        for retired in [
            "/api/v1/question-bank/shenlun/attempts",
            "/api/v1/question-bank/shenlun/attempts/11111111-1111-4111-8111-111111111111/draft",
            "/api/v1/question-bank/shenlun/attempts/11111111-1111-4111-8111-111111111111/submit",
            "/api/v1/question-bank/shenlun/attempts/11111111-1111-4111-8111-111111111111/jobs",
            "/api/v1/question-bank/shenlun/attempts/11111111-1111-4111-8111-111111111111/transcription/confirm",
            "/api/v1/question-bank/shenlun/jobs/11111111-1111-4111-8111-111111111111/stop",
        ] {
            assert!(!is_post_path(retired), "retired route stayed writable: {retired}");
        }
        assert!(is_post_path("/api/v1/question-bank/practice/sessions"));
        assert!(is_post_path(&format!(
            "/api/v1/question-bank/practice/sessions/{id}/submit"
        )));
        assert!(is_post_path(&format!(
            "/api/v1/question-bank/practice/sessions/{id}/pause"
        )));
        assert!(is_post_path(&format!(
            "/api/v1/question-bank/practice/sessions/{id}/repeat"
        )));
        assert!(is_post_path(&format!(
            "/api/v1/question-bank/practice/sessions/{id}/answers/{id}"
        )));
        assert!(is_post_path(&format!(
            "/api/v1/question-bank/practice/favorites/{id}"
        )));
        assert!(!is_post_path(
            "/api/v1/question-bank/practice/favorites/bad"
        ));
        assert!(!is_post_path(
            "/api/v1/question-bank/practice/sessions/bad/submit"
        ));
        assert!(!is_post_path(&format!(
            "/api/v1/question-bank/practice/sessions/{id}/extra/submit"
        )));
    }

    #[test]
    fn camera_session_ownership_uses_a_one_way_token_digest() {
        let first = SecretString::new("a".repeat(64));
        let second = SecretString::new("b".repeat(64));
        assert_ne!(camera_session_owner(&first), camera_session_owner(&second));
        assert_eq!(camera_session_owner(&first), camera_session_owner(&first));
    }

    #[test]
    fn control_failure_keeps_code_and_does_not_expose_remote_detail() {
        let error = PortalControlError::remote(
            "device_policy_generation_conflict",
            "private platform detail must stay server-side",
        );
        let (status, code, message) = control_error_parts(&error);
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(code, "device_policy_generation_conflict");
        assert!(!message.contains("private platform detail"));
    }

    #[test]
    fn ipv6_origin_is_exact_and_keeps_the_configured_scheme_and_port() {
        let address = "240e:380:4308:da10:7c0d:6ff:fec7:143"
            .parse::<Ipv6Addr>()
            .unwrap();
        let ipv6_origin = ipv6_origin(address, "https://192.168.8.1:8080")
            .expect("configured HTTPS origin has a port");
        assert_eq!(
            ipv6_origin,
            "https://[240e:380:4308:da10:7c0d:6ff:fec7:143]:8080"
        );
        assert!(origin_is_allowed(
            &ipv6_origin,
            "https://192.168.8.1:8080",
            &[],
            Some(&ipv6_origin)
        ));
        assert!(origin_is_allowed(
            "https://192.168.8.1:8080",
            "https://192.168.8.1:8080",
            &[],
            None
        ));
        assert!(!origin_is_allowed(
            "https://[240e:380:4308:da10:7c0d:6ff:fec7:144]:8080",
            "https://192.168.8.1:8080",
            &[],
            Some(&ipv6_origin)
        ));
        assert!(!origin_is_allowed(
            "http://[240e:380:4308:da10:7c0d:6ff:fec7:143]:8080",
            "https://192.168.8.1:8080",
            &[],
            Some(&ipv6_origin)
        ));
        assert!(!origin_is_allowed(
            "https://[240e:380:4308:da10:7c0d:6ff:fec7:143]:8443",
            "https://192.168.8.1:8080",
            &[],
            Some(&ipv6_origin)
        ));
    }

    #[tokio::test]
    async fn ipv6_listener_is_v6_only_and_preserves_ipv4_binding() {
        let listener = bind_ipv6_only(Ipv6Addr::UNSPECIFIED, 0)
            .expect("bind IPv6 listener on an available host");
        let port = listener.local_addr().expect("listener address").port();
        let socket = socket2::Socket::from(listener.into_std().expect("standard listener"));
        assert!(socket.only_v6().expect("read IPv6-only socket option"));
        let ipv4_listener = std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))
            .expect("IPv6 listener must not claim the IPv4 port");

        drop(ipv4_listener);
    }

    #[test]
    fn fixed_binding_never_uses_a_wildcard_address() {
        assert_eq!(
            fixed_lan_address(DEFAULT_HTTP_PORT).unwrap(),
            SocketAddr::from((LAN_ADDRESS, DEFAULT_HTTP_PORT))
        );
        assert!(fixed_lan_address(0).is_err());
    }

    #[test]
    fn rejects_unsafe_asset_paths_and_identifies_missing_static_assets() {
        assert!(safe_asset_path("assets/app.js"));
        assert!(!safe_asset_path("../secret"));
        assert!(!safe_asset_path("assets//app.js"));
        assert!(!safe_asset_path("/absolute"));
        assert!(static_asset_path("router-old.js"));
        assert!(static_asset_path("router-old_bg.wasm"));
        assert!(static_asset_path("styles-old.css"));
        assert!(!static_asset_path("dashboard/route"));
    }

    #[test]
    fn fingerprinted_assets_use_immutable_cache_policy() {
        assert!(is_fingerprinted_asset("hyz-things-web-e8fa7bf98704dde.js"));
        assert!(is_fingerprinted_asset(
            "hyz-things-web-e8fa7bf98704dde_bg.wasm"
        ));
        assert!(is_fingerprinted_asset(
            "snippets/hyz-things-6205990f64405306/inline0.js"
        ));
        assert!(!is_fingerprinted_asset("manifest.webmanifest"));
        assert_eq!(
            asset_cache_control("router-bootstrap.js", Some("v=ec5f1858296beff6")),
            IMMUTABLE_ASSET_CACHE_CONTROL
        );
        assert_eq!(
            asset_cache_control("router-bootstrap.js", None),
            UNVERSIONED_BOOTSTRAP_CACHE_CONTROL
        );
        assert_eq!(
            asset_cache_control("manifest.webmanifest", None),
            DEFAULT_ASSET_CACHE_CONTROL
        );
    }

    #[test]
    fn if_none_match_accepts_weak_list_and_wildcard_tags() {
        let etag = "\"asset-etag\"";
        let mut headers = HeaderMap::new();

        headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_static("\"other\", W/\"asset-etag\""),
        );
        assert!(if_none_match_matches(&headers, etag));

        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("*"));
        assert!(if_none_match_matches(&headers, etag));

        headers.insert(header::IF_NONE_MATCH, HeaderValue::from_static("\"other\""));
        assert!(!if_none_match_matches(&headers, etag));
    }

    #[test]
    fn administrator_cookie_attributes_depend_on_tls_and_parse_strictly() {
        let token = "a".repeat(64);
        let plain = session_cookie(&token, false)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(plain.starts_with(&format!("{ADMIN_SESSION_COOKIE}=")));
        assert!(plain.contains("; HttpOnly"));
        assert!(plain.contains("; SameSite=Strict"));
        assert!(plain.contains("; Path=/"));
        assert!(plain.contains(&format!("; Max-Age={SESSION_RETENTION_SECONDS}")));
        assert!(!plain.contains("; Secure"));

        let secured = session_cookie(&token, true)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(secured.contains(&format!("; Max-Age={SESSION_RETENTION_SECONDS}")));
        assert!(secured.contains("; Secure"));

        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(&plain).unwrap());
        assert_eq!(admin_session_token(&headers).unwrap().expose(), token);
        headers.append(
            header::COOKIE,
            HeaderValue::from_str(&format!("{ADMIN_SESSION_COOKIE}={token}")).unwrap(),
        );
        assert!(admin_session_token(&headers).is_none());
    }

    #[test]
    fn sensitive_json_dtos_reject_unknown_fields_and_redact_subscription_urls() {
        assert!(serde_json::from_str::<EmptyJsonRequest>(r#"{"unexpected":true}"#).is_err());
        assert!(serde_json::from_str::<DevicePolicyUpdateRequest>(
            r#"{"expected_generation":0,"entries":[],"command":"iptables"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<SubscriptionSourceRequest>(
            r#"{"url":"https://example.com/sub","unexpected":true}"#
        )
        .is_err());

        assert!(serde_json::from_str::<ProxyFeatureRequest>(r#"{"enabled":true}"#).is_ok());
        for forbidden in [
            "proxy_url",
            "port",
            "environment",
            "provider",
            "controller",
            "config",
        ] {
            let body = format!(r#"{{"enabled":true,"{forbidden}":"forbidden"}}"#);
            assert!(serde_json::from_str::<ProxyFeatureRequest>(&body).is_err());
        }
        assert!(serde_json::from_str::<ProxyFeatureRequest>(
            r#"{"enabled":true,"unexpected":false}"#
        )
        .is_err());

        assert!(serde_json::from_str::<TailscaleModeRequest>(
            r#"{"mode":"lan_subnet_access","login_url":"https://example.com"}"#
        )
        .is_err());
        assert!(
            serde_json::from_str::<TailscaleModeRequest>(r#"{"mode":"lan_subnet_access"}"#).is_ok()
        );
        assert!(serde_json::from_str::<EmptyJsonRequest>(r#"{"auth_key":"secret"}"#).is_err());

        let secret_url = "https://example.com/private-subscription-token";
        let request = serde_json::from_str::<SubscriptionSourceRequest>(&format!(
            r#"{{"url":"{secret_url}"}}"#
        ))
        .unwrap();
        let operation = ControlOperation::SubscriptionSet { url: request.url };
        assert!(!format!("{operation:?}").contains(secret_url));
        assert_eq!(MAX_HTTP_JSON_BODY_BYTES, 4 * 1024);
    }

    #[cfg(feature = "e2e")]
    #[test]
    fn e2e_origin_is_exact_loopback_and_runtime_tar_requires_index() {
        assert!(validate_exact_loopback_origin("http://127.0.0.1:18080").is_ok());
        assert!(validate_exact_loopback_origin("http://127.0.0.1:18080/").is_err());
        assert!(validate_exact_loopback_origin("http://localhost:18080").is_err());
        assert!(validate_exact_loopback_origin("http://0.0.0.0:18080").is_err());
        assert!(validate_exact_loopback_origin("https://127.0.0.1:18080").is_err());
        assert!(validate_exact_loopback_origin("http://127.0.0.1:0").is_err());

        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        let index = b"<!doctype html><title>runtime e2e</title>";
        header.set_size(index.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "index.html", index.as_slice())
            .unwrap();
        let archive = builder.into_inner().unwrap();
        let assets = AssetStore::from_tar(&archive).unwrap();
        assert_eq!(
            assets.get("index.html").unwrap().contents.as_ref(),
            &index[..]
        );

        let empty_archive = tar::Builder::new(Vec::new()).into_inner().unwrap();
        assert!(AssetStore::from_tar(&empty_archive).is_err());
    }

    #[test]
    fn proxy_features_and_selection_require_normal_administrator_authorization() {
        let source = include_str!("mod.rs")
            .split("#[cfg(test)]")
            .next()
            .expect("production HTTP source");
        let feature_body = source
            .split_once("async fn control_proxy_feature(")
            .expect("proxy feature control handler")
            .1
            .split_once("async fn control_proxy_selection(")
            .expect("end of proxy feature control handler")
            .0;
        assert!(feature_body.contains("authorize_sensitive_control(state, headers).await"));
        assert!(feature_body.contains("!state.allow_tailscale_self_stop"));
        assert!(feature_body.contains("tailscale_self_stop_conflict_json()"));
        assert!(feature_body.contains("invoke_control_authorized"));
        assert!(!feature_body.contains("invoke_control(state, headers"));

        let selection_body = source
            .split_once("async fn control_proxy_selection(")
            .expect("proxy selection control handler")
            .1
            .split_once("async fn control_proxy_delay(")
            .expect("end of proxy selection control handler")
            .0;
        assert!(selection_body.contains("authorize_sensitive_control(&state, &headers).await"));
        assert!(selection_body.contains("invoke_control_authorized"));
        assert!(!selection_body.contains("invoke_control(&state, &headers"));
    }

    #[test]
    fn post_allowlist_keeps_auth_sensitive_and_lan_control_boundaries_exact() {
        assert!(is_post_path("/api/v1/study/training-time/goals"));
        assert!(!is_post_path("/api/v1/study/training-time/goals/extra"));
        assert!(!is_post_path("/api/v1/study/training-time/stats"));
        assert!(is_post_path("/api/v1/study/plan"));
        assert!(!is_post_path("/api/v1/study/plan/forecast"));
        assert!(!is_post_path("/api/v1/study/plan/extra"));
        assert!(is_study_source_card_path(
            "/api/v1/study/cards/550e8400-e29b-41d4-a716-446655440000"
        ));
        assert!(!is_study_source_card_path(
            "/api/v1/study/cards/550e8400-e29b-41d4-a716-446655440000/current"
        ));
        assert!(!is_study_source_card_path(
            "/api/v1/study/cards/550e8400-e29b-41d4-a716-446655440000/extra"
        ));
        assert!(!is_study_source_card_path("/api/v1/study/cards/not-a-uuid"));
        assert!(is_post_path("/api/v1/auth/login"));
        assert!(is_post_path("/api/v1/auth/logout"));
        assert!(is_post_path("/api/v1/auth/password"));
        assert!(!is_post_path("/api/v1/camera/viewer-token"));
        assert!(is_post_path("/api/v1/control/camera/session/create"));
        assert!(is_post_path("/api/v1/control/camera/session/close"));
        assert!(is_post_path("/api/v1/control/camera/rotation"));
        assert!(is_post_path("/api/v1/control/network/sta/scan"));
        assert!(is_post_path("/api/v1/control/network/sta/apply"));
        assert!(is_post_path("/api/v1/control/network/ap/prepare"));
        assert!(is_post_path("/api/v1/control/network/ap/apply"));
        assert!(is_post_path("/api/v1/control/network/ap/confirm"));
        assert!(is_post_path("/api/v1/control/network/ap/cancel"));
        assert!(is_post_path("/api/v1/control/proxy/device-policies"));
        assert!(is_post_path("/api/v1/control/proxy/subscription/source"));
        assert!(is_post_path("/api/v1/control/proxy/subscription/refresh"));
        assert!(is_post_path("/api/v1/control/tailscale/mode"));
        assert!(is_post_path("/api/v1/control/tailscale/login"));
        assert!(is_post_path("/api/v1/control/tailscale/logout"));
        assert!(is_post_path("/api/v1/control/display"));
        assert!(is_post_path("/api/v1/control/proxy/lan-tun"));
        assert!(is_post_path("/api/v1/control/proxy/local-system"));
        assert!(!is_post_path("/api/v1/control/proxy/tailscale"));
        assert!(!is_post_path("/api/v1/control/proxy/mode"));
        assert!(!is_post_path("/api/v1/auth/session"));
        assert!(!is_post_path("/api/v1/admin/login"));
        assert!(!is_post_path("/api/v1/network/config"));
        assert!(!is_post_path("/api/v1/proxy/device-policies"));
        assert!(!is_post_path("/api/v1/proxy/subscription"));
        assert!(!is_post_path("/api/v1/tailscale"));
        assert!(!is_post_path("/api/v1/control/tailscale"));
        assert!(!is_post_path("/api/v1/control/network/sta"));
        assert!(!is_post_path("/api/v1/control"));
        assert!(is_post_path("/api/v1/study/data-analysis/prepare"));
        assert!(is_post_path(
            "/api/v1/study/data-analysis/runs/550e8400-e29b-41d4-a716-446655440000/answers/20"
        ));
        assert!(is_post_path(
            "/api/v1/study/data-analysis/runs/550e8400-e29b-41d4-a716-446655440000/submit"
        ));
        assert!(is_post_path(
            "/api/v1/study/data-analysis/runs/550e8400-e29b-41d4-a716-446655440000/retry"
        ));
        assert!(is_post_path(
            "/api/v1/study/data-analysis/runs/550e8400-e29b-41d4-a716-446655440000/claim"
        ));
        assert!(is_post_path(
            "/api/v1/study/data-analysis/runs/550e8400-e29b-41d4-a716-446655440000/position"
        ));
        // Logic pause must pass the exact-path POST middleware, not just the Axum route.
        assert!(is_post_path(
            "/api/v1/study/logic-judgment/runs/550e8400-e29b-41d4-a716-446655440000/pause"
        ));
        assert!(!is_post_path(
            "/api/v1/study/logic-judgment/runs/not-a-uuid/pause"
        ));
        assert!(!is_post_path(
            "/api/v1/study/logic-judgment/runs/550e8400-e29b-41d4-a716-446655440000/pause/extra"
        ));
        assert!(!is_post_path(
            "/api/v1/study/data-analysis/runs/not-a-uuid/claim"
        ));
        assert!(!is_post_path(
            "/api/v1/study/data-analysis/runs/550e8400-e29b-41d4-a716-446655440000/claim/extra"
        ));
        assert!(!is_post_path(
            "/api/v1/study/data-analysis/runs/not-a-uuid/retry"
        ));
        assert!(!is_post_path(
            "/api/v1/study/data-analysis/runs/550e8400-e29b-41d4-a716-446655440000/retry/extra"
        ));
        assert!(!is_post_path("/api/v1/study/data-analysis/prepare/extra"));
        assert!(!is_post_path(
            "/api/v1/study/data-analysis/runs/not-a-uuid/submit"
        ));
        assert!(!is_post_path(
            "/api/v1/study/data-analysis/runs/550e8400-e29b-41d4-a716-446655440000/answers/nope"
        ));
        assert!(!is_post_path(
            "/api/v1/study/data-analysis/runs/550e8400-e29b-41d4-a716-446655440000/submit/extra"
        ));
    }
}
