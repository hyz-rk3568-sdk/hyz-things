use hyz_things::{
    adapters::{
        inbound::http::{
            app_with_admin_camera_control_and_flashcards_and_analysis_with_allowed_origins,
            bind_fixed_lan_with_retry, bind_ipv6_listener, with_ai_practice,
            with_ai_practice_agent, with_favorite_flashcards, with_question_bank,
            with_question_bank_ai, with_shenlun_ai, with_training_time, PortalTls, TlsListener,
            DEFAULT_BIND_ATTEMPTS, DEFAULT_HTTP_PORT,
        },
        outbound::{
            admin::AdminFileAdapter,
            ai_attachment_receiver::load_attachment_relay,
            ai_practice::SqliteAiPracticeFavorites,
            ai_practice_agent::SqliteAiPracticeAgent,
            camera::CameraUnixAdapter,
            data_analysis::{load_codex_env, DataAnalysisService},
            favorite_flashcard_source::FilesystemFavoriteFlashcardWriter,
            flashcard_source::FilesystemFlashcardSource,
            flashcard_sqlite::SqliteFlashcardRepository,
            logic_judgment::LogicJudgmentService,
            portal_config::load_public_config,
            quantitative_relations::QuantitativeRelationsService,
            question_bank_ai::QuestionBankAiService,
            question_bank_source::FilesystemQuestionBankSource,
            question_bank_sqlite::SqliteQuestionBankRepository,
            registry::RegistryAdapter,
            router::RouterControlClient,
            shenlun_ai::ShenlunAiService,
            tailscale::{fetch_tailscale_status, PortalListenerApp, TailscaleListenerManager},
            training_time::TrainingTimeService,
        },
    },
    application::{
        admin::AdminApplication,
        ai_practice::{AiPracticeAgent, AiPracticeFavorites},
        camera::CameraApplication,
        favorite_flashcards::FavoriteFlashcardApplication,
        flashcards::FlashcardApplication,
        logic_judgment::LogicJudgmentPort,
        ports::{ClockPort, PlatformError, PortalControlHandler},
        quantitative_relations::QuantitativeRelationsPort,
        question_bank::{
            practice::{AiAttachmentRelay, AiReviewBackend},
            QuestionBankApplication,
        },
        status::PortalStatus,
        training_time::TrainingTimePort,
    },
    logging::{self, Level},
};
use std::{error::Error, os::unix::fs::MetadataExt, sync::Arc, time::Duration};

const ROUTER_READY_MARKER: &str = "/run/hyz-router/ready";
const PORTAL_READY_DIRECTORY: &str = "/run/hyz-things";
const PORTAL_READY_MARKER: &str = "/run/hyz-things/ready";
const ROUTER_READY_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const ROUTER_READY_POLL: Duration = Duration::from_secs(1);
const FLASHCARD_DB_PATH: &str = "/userdata/hyz-things/flashcards.db";
const TAILSCALE_RECONCILE_INTERVAL: Duration = Duration::from_secs(2);

fn main() -> Result<(), Box<dyn Error>> {
    logging::init()?;
    let mut arguments = std::env::args();
    let _program = arguments.next();
    if arguments.next().as_deref() != Some("daemon") || arguments.next().is_some() {
        return Err("Usage: hyz-things daemon".into());
    }
    if unsafe { libc::geteuid() } != 0 {
        return Err("hyz-things must run as root".into());
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(run_daemon())?;
    Ok(())
}

struct SystemClock;

impl ClockPort for SystemClock {
    fn unix_time_millis(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0)
    }
}

async fn wait_for_router_ready() -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + ROUTER_READY_TIMEOUT;
    loop {
        match std::fs::symlink_metadata(ROUTER_READY_MARKER) {
            Ok(metadata)
                if metadata.uid() == 0
                    && !metadata.file_type().is_symlink()
                    && metadata.file_type().is_file() =>
            {
                return Ok(());
            }
            _ if tokio::time::Instant::now() >= deadline => {
                return Err(format!(
                    "router core did not confirm management readiness within {ROUTER_READY_TIMEOUT:?}"
                ));
            }
            _ => tokio::time::sleep(ROUTER_READY_POLL).await,
        }
    }
}

fn csrf_token() -> Result<String, PlatformError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|_| PlatformError::Io("secure random source is unavailable".to_owned()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

async fn run_daemon() -> Result<(), Box<dyn Error>> {
    wait_for_router_ready().await?;

    // The portal owns the administrator credential store (same root-only path
    // as before the headless split so OTA preserves the credential).
    let admin_adapter = Arc::new(AdminFileAdapter::default());
    let clock = Arc::new(SystemClock);
    let admin = Arc::new(AdminApplication::initialize(
        admin_adapter.clone(),
        admin_adapter,
        clock.clone(),
    )?);
    let camera = Arc::new(CameraApplication::new(Arc::new(
        CameraUnixAdapter::default(),
    )));
    let (
        flashcards,
        flashcard_source,
        data_analysis,
        logic_judgment,
        quantitative_relations,
        training_time,
        ai_practice,
        ai_practice_agent,
    ) = match SqliteFlashcardRepository::connect(FLASHCARD_DB_PATH).await {
        Ok(repository) => {
            let ai_practice = Arc::new(AiPracticeFavorites::new(Arc::new(
                SqliteAiPracticeFavorites::new(repository.pool().clone()),
            )));
            let training_time = Arc::new(TrainingTimeService::new(repository.pool().clone()))
                as Arc<dyn TrainingTimePort>;
            let source = Arc::new(FilesystemFlashcardSource::default());
            let ai_config = load_codex_env().unwrap_or(None);
            let agent_backend = ai_config
                .clone()
                .map(|config| Arc::new(config) as Arc<dyn AiReviewBackend>);
            let attachment_relay = load_attachment_relay()
                .unwrap_or(None)
                .map(|relay| Arc::new(relay) as Arc<dyn AiAttachmentRelay>);
            let attachment_upload_root = ai_config
                .as_ref()
                .map(|config| format!("{}/tmp/hyz-ai-uploads", config.cwd()));
            let agent = Arc::new(
                SqliteAiPracticeAgent::new(repository.pool().clone(), agent_backend)
                    .with_attachment_relay(
                        attachment_relay.clone(),
                        attachment_upload_root.clone(),
                    ),
            );
            let ai_practice_agent = match agent.recover_interrupted().await {
                Ok(()) => Some(Arc::new(AiPracticeAgent::new(agent))),
                Err(_) => {
                    tracing::warn!("AI practice agent recovery failed");
                    None
                }
            };
            let data_analysis =
                DataAnalysisService::new(repository.pool().clone(), ai_config.clone())
                    .ok()
                    .map(Arc::new);
            let logic_judgment =
                match LogicJudgmentService::new(repository.pool().clone(), ai_config.clone()) {
                    Ok(service) => service
                        .recover_interrupted()
                        .await
                        .ok()
                        .map(|()| Arc::new(service) as Arc<dyn LogicJudgmentPort>),
                    Err(_) => None,
                };
            let quantitative_relations =
                QuantitativeRelationsService::new(repository.pool().clone(), ai_config)
                    .ok()
                    .map(Arc::new);
            if let Some(service) = &quantitative_relations {
                let _ = service.recover_interrupted().await;
            }
            let quantitative_relations =
                quantitative_relations.map(|service| service as Arc<dyn QuantitativeRelationsPort>);
            let application = Arc::new(FlashcardApplication::new(
                source.clone(),
                Arc::new(repository),
                clock.clone(),
            ));
            (
                Some(application),
                Some(source),
                data_analysis,
                logic_judgment,
                quantitative_relations,
                Some(training_time),
                Some(ai_practice),
                ai_practice_agent,
            )
        }
        Err(_error) => {
            logging::event(
                Level::Error,
                "flashcards",
                "storage",
                "initialization_failed",
                Some("study_storage_unavailable"),
                None,
                None,
                None,
            );
            (None, None, None, None, None, None, None, None)
        }
    };
    let control: Arc<dyn PortalControlHandler> = Arc::new(RouterControlClient);
    let status = PortalStatus::new(control.clone());
    let csrf_token = csrf_token()?;
    let port = std::env::var("HYZ_THINGS_HTTP_PORT")
        .map(|value| value.parse::<u16>())
        .unwrap_or(Ok(DEFAULT_HTTP_PORT))?;
    let public_config = load_public_config(port).map_err(std::io::Error::other)?;

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let mut shutdown_rx = shutdown_rx;
    let mut signals = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;

    // The portal serves HTTPS with a per-device self-signed certificate so
    // browsers treat the LAN origin as a secure context (getUserMedia-based
    // camera talk only exists on secure contexts). The init script waits on
    // PORTAL_READY_MARKER instead of probing HTTP, because the device has no
    // TLS-capable wget/curl for self-signed health checks.
    let public_ipv6 = status
        .execute()
        .await
        .router
        .data
        .as_ref()
        .and_then(|router| router.public_ipv6_address);
    let tls = PortalTls::load_or_generate(public_ipv6, public_config.hostname.as_deref())?;
    let tls_acceptor = tls.acceptor();
    // 全新开机时 /run/hyz-things 不存在（热部署工具会创建它，掩盖了裸机启动
    // 路径）；守护进程自己建立运行时目录再写就绪标记。
    std::fs::create_dir_all(PORTAL_READY_DIRECTORY)?;
    let _ = std::fs::remove_file(PORTAL_READY_MARKER);

    let (question_bank, question_bank_ai, shenlun_ai) = match SqliteQuestionBankRepository::connect(
        "/userdata/hyz-things/question-bank.db",
    )
    .await
    {
        Ok(repository) => {
            let pool = repository.pool().clone();
            let bank = Arc::new(QuestionBankApplication::new(
                Arc::new(FilesystemQuestionBankSource::default()),
                Arc::new(repository),
            ));
            let codex = load_codex_env().unwrap_or(None);
            let relay = load_attachment_relay()
                .unwrap_or(None)
                .map(|relay| Arc::new(relay) as Arc<dyn AiAttachmentRelay>);
            let upload_root = codex
                .as_ref()
                .map(|config| format!("{}/tmp/hyz-ai-uploads", config.cwd()));
            let ai = Arc::new(
                QuestionBankAiService::new(bank.clone(), pool.clone(), codex.clone())
                    .with_attachment_relay(relay, upload_root),
            );
            if let Err(error) = ai.recover_interrupted().await {
                tracing::warn!(?error, "question bank AI recovery failed");
            }
            let shenlun_ai = Arc::new(ShenlunAiService::new(bank.clone(), codex, Some(ai.clone())));
            (Some(bank), Some(ai), Some(shenlun_ai))
        }
        Err(_) => {
            tracing::warn!("question bank index unavailable");
            (None, None, None)
        }
    };
    let tailscale = TailscaleListenerManager::new();
    let tailscale_app = PortalListenerApp {
        status: status.clone(),
        control: control.clone(),
        admin: admin.clone(),
        camera: camera.clone(),
        csrf_token: csrf_token.clone(),
        runtime: tokio::runtime::Handle::current(),
        clock: clock.clone(),
        tls: tls_acceptor.clone(),
        question_bank: question_bank.clone(),
        question_bank_ai: question_bank_ai.clone(),
        ai_practice: ai_practice.clone(),
        ai_practice_agent: ai_practice_agent.clone(),
        shenlun_ai: shenlun_ai.clone(),
        flashcards: flashcards.clone(),
        flashcard_source: flashcard_source.clone(),
        data_analysis: data_analysis.clone(),
        logic_judgment: logic_judgment.clone(),
        quantitative_relations: quantitative_relations.clone(),
    };
    let tailscale_manager = tailscale.clone();
    let tailscale_control = control.clone();
    let mut tailscale_shutdown = shutdown_rx.clone();
    let tailscale_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(TAILSCALE_RECONCILE_INTERVAL);
        interval.tick().await;
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    match fetch_tailscale_status(tailscale_control.as_ref()).await {
                        Ok(status) => {
                            if let Err(_error) =
                                tailscale_manager.reconcile(&status, tailscale_app.clone())
                            {
                                logging::event(
                                    Level::Error,
                                    "tailscale_listener",
                                    "reconcile",
                                    "reconcile_failed",
                                    Some("tailscale_reconcile_failed"),
                                    None,
                                    None,
                                    None,
                                );
                            }
                        }
                        Err(_error) => {
                            logging::event(
                                Level::Warn,
                                "tailscale_listener",
                                "status",
                                "dependency_unavailable",
                                Some("tailscale_status_unavailable"),
                                None,
                                None,
                                None,
                            );
                        }
                    }
                }
                changed = tailscale_shutdown.changed() => {
                    let _ = changed;
                    break;
                }
            }
        }
    });

    // Binding the fixed LAN address is the externally visible management
    // readiness boundary, gated on the router's confirmed readiness above.
    let bind = bind_fixed_lan_with_retry(port, DEFAULT_BIND_ATTEMPTS, Duration::from_secs(1));
    let listener = tokio::select! {
        result = bind => result?,
        _ = signals.recv() => return Ok(()),
        _ = interrupt.recv() => return Ok(()),
    };
    let ipv6_listener = match bind_ipv6_listener(port) {
        Ok(listener) => Some(listener),
        Err(_error) => {
            logging::event(
                Level::Warn,
                "http",
                "listen_https_ipv6",
                "dependency_unavailable",
                Some("ipv6_listener_unavailable"),
                None,
                None,
                None,
            );
            None
        }
    };
    let logic_judgment_shutdown = logic_judgment.clone();
    let quantitative_relations_shutdown = quantitative_relations.clone();
    let favorite_flashcards = match (&question_bank, &flashcards) {
        (Some(bank), Some(cards)) => Some(Arc::new(FavoriteFlashcardApplication::new(
            bank.clone(),
            cards.clone(),
            Arc::new(FilesystemFavoriteFlashcardWriter::default()),
        ))),
        _ => None,
    };
    let app = app_with_admin_camera_control_and_flashcards_and_analysis_with_allowed_origins(
        status,
        control,
        admin,
        camera,
        csrf_token,
        port,
        Some(Arc::new(RegistryAdapter::default())),
        true,
        flashcards,
        flashcard_source,
        data_analysis,
        logic_judgment,
        quantitative_relations,
        public_config.allowed_origins,
    );
    let app = with_ai_practice_agent(app, ai_practice_agent);
    let app = with_ai_practice(app, ai_practice);
    let app = with_question_bank(app, question_bank);
    let app = with_favorite_flashcards(app, favorite_flashcards);
    let app = with_question_bank_ai(app, question_bank_ai);
    let app = with_shenlun_ai(app, shenlun_ai);
    let app = with_training_time(app, training_time);
    let ipv6_task = ipv6_listener.map(|listener| {
        let app = app.clone();
        let tls_acceptor = tls_acceptor.clone();
        let mut ipv6_shutdown_rx = shutdown_rx.clone();
        tokio::spawn(async move {
            let serve = axum::serve(TlsListener::new(listener, tls_acceptor), app)
                .with_graceful_shutdown(async move {
                    while !*ipv6_shutdown_rx.borrow() && ipv6_shutdown_rx.changed().await.is_ok() {}
                });
            if serve.await.is_err() {
                logging::event(
                    Level::Error,
                    "http",
                    "listen_https_ipv6",
                    "listener_failed",
                    Some("ipv6_listener_failed"),
                    None,
                    None,
                    None,
                );
            }
        })
    });
    std::fs::write(PORTAL_READY_MARKER, format!("{port}\n"))?;
    logging::event(
        Level::Info,
        "http",
        "listen_https",
        "service_ready",
        None,
        None,
        None,
        None,
    );

    let serve = axum::serve(TlsListener::new(listener, tls_acceptor.clone()), app)
        .with_graceful_shutdown(async move {
            while !*shutdown_rx.borrow() && shutdown_rx.changed().await.is_ok() {}
        });
    tokio::select! {
        result = serve => {
            result?;
        }
        _ = signals.recv() => {}
        _ = interrupt.recv() => {}
    }

    if let Some(service) = logic_judgment_shutdown {
        service.shutdown();
    }
    if let Some(service) = quantitative_relations_shutdown {
        service.shutdown();
    }
    let _ = std::fs::remove_file(PORTAL_READY_MARKER);
    let _ = shutdown_tx.send(true);
    let _ = tailscale_task.await;
    if let Some(task) = ipv6_task {
        let _ = task.await;
    }
    match tailscale.stop_all() {
        Ok(()) => Ok(()),
        Err(error) => {
            logging::event(
                Level::Error,
                "tailscale_listener",
                "shutdown",
                "shutdown_failed",
                Some("tailscale_listener_shutdown_failed"),
                None,
                None,
                None,
            );
            Err(format!("Tailscale management listener cleanup failed: {error}").into())
        }
    }
}
