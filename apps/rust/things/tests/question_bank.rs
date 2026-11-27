#![cfg(feature = "native")]
use hyz_things::application::question_bank::document::parse;

const PAPER: &str = r#"---
schema: hyz-paper/v1
title: 示例卷
year: 2001
exam: 国考
region: 国考
variant: 统考
status: unverified
---
<!-- hyz-paper-id: 019a3d8c-7f23-7b6e-927d-3c951851d3a2 -->
# 示例卷
## Material M1
<!-- hyz-material-id: 019a3d8d-4a21-739a-8b15-7c54e259b610 -->
共享材料。
## Question 26
<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e210 -->
```yaml
module: 资料分析
category: 比重
topics: [现期比重]
materials: [M1]
```
### Stem
题干。
### Options
- A. 甲
- B. 乙
- C. 丙
- D. 丁
### Answer
B
### Explanation
秘密解析。
"#;

#[test]
fn whole_paper_load_preserves_number_and_material_without_answers() {
    let paper = parse(PAPER).unwrap();
    let view = paper.view();
    assert_eq!(view.questions[0].number, 26);
    assert_eq!(
        view.questions[0].materials,
        vec![view.materials[0].id.clone()]
    );
    assert_eq!(view.materials[0].markdown, "共享材料。");
    let json = serde_json::to_string(&view).unwrap();
    assert!(!json.contains("秘密解析"));
    assert!(!json.contains("correct_answer"));
    assert!(!json.contains("reference_answer"));
    assert_eq!(view.year, 2001);
}

#[test]
fn first_sync_adds_three_ids_and_second_sync_is_unchanged() {
    let without = PAPER
        .lines()
        .filter(|line| !line.starts_with("<!-- hyz-"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let mut sequence = 0;
    let (written, count) =
        hyz_things::application::question_bank::document::complete_ids(&without, || {
            sequence += 1;
            format!("019a3d8c-7f23-7b6e-927d-{sequence:012x}")
        })
        .unwrap();
    assert_eq!(count, 3);
    assert_eq!(parse(&written).unwrap().ids().len(), 3);
    let (again, count) =
        hyz_things::application::question_bank::document::complete_ids(&written, || {
            panic!("no new UUID allowed")
        })
        .unwrap();
    assert_eq!(again, written);
    assert_eq!(count, 0);
}

use async_trait::async_trait;
use hyz_things::application::question_bank::document::Document;
use hyz_things::application::question_bank::{
    BankAsset, BankError, BankSnapshot, IndexedPaper, QuestionBankApplication,
    QuestionBankRepositoryPort, QuestionBankSourcePort,
};
use std::sync::{Arc, Mutex};
#[derive(Default)]
struct MemoryBank {
    settings: Mutex<hyz_things::domain::question_bank::ModulePracticeFilters>,
    papers: Mutex<Vec<IndexedPaper>>,
    fail_source: std::sync::atomic::AtomicBool,
    loads: std::sync::atomic::AtomicUsize,
    content_error: Mutex<Option<BankError>>,
    list_error: Mutex<Option<BankError>>,
}
#[async_trait]
impl QuestionBankSourcePort for MemoryBank {
    async fn scan(&self, _known: Vec<IndexedPaper>) -> Result<BankSnapshot, BankError> {
        if self.fail_source.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(BankError::Unavailable);
        }
        Ok(BankSnapshot {
            papers: vec![IndexedPaper::new(
                "papers/a.md".into(),
                "hash".into(),
                parse(PAPER).unwrap(),
            )],
            generated_ids: 0,
        })
    }
    async fn load(&self, _paper: IndexedPaper) -> Result<Document, BankError> {
        self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(parse(PAPER).unwrap())
    }
    async fn asset(&self, _name: String) -> Result<BankAsset, BankError> {
        Err(BankError::NotFound)
    }
}
#[async_trait]
impl QuestionBankRepositoryPort for MemoryBank {
    async fn data_revision(&self) -> Result<i64, BankError> {
        Ok(0)
    }

    async fn module_settings(
        &self,
    ) -> Result<hyz_things::domain::question_bank::ModulePracticeFilters, BankError> {
        Ok(self.settings.lock().unwrap().clone())
    }
    async fn save_module_settings(
        &self,
        filters: &hyz_things::domain::question_bank::ModulePracticeFilters,
    ) -> Result<(), BankError> {
        *self.settings.lock().unwrap() = filters.clone();
        Ok(())
    }
    async fn list(&self) -> Result<Vec<IndexedPaper>, BankError> {
        if let Some(error) = self.list_error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(self.papers.lock().unwrap().clone())
    }
    async fn paper_summaries(
        &self,
    ) -> Result<Vec<hyz_things::domain::question_bank::PaperSummary>, BankError> {
        Ok(self
            .papers
            .lock()
            .unwrap()
            .iter()
            .filter(|paper| paper.summary.role == "primary")
            .map(|paper| paper.summary.clone())
            .collect())
    }
    async fn indexed_paper(&self, id: &str) -> Result<IndexedPaper, BankError> {
        self.papers
            .lock()
            .unwrap()
            .iter()
            .find(|paper| paper.summary.id == id)
            .cloned()
            .ok_or(BankError::NotFound)
    }
    async fn apply(&self, papers: Vec<IndexedPaper>) -> Result<(), BankError> {
        *self.papers.lock().unwrap() = papers;
        Ok(())
    }
    async fn paper_content(
        &self,
        paper_id: &str,
    ) -> Result<hyz_things::application::question_bank::PaperContent, BankError> {
        if let Some(error) = self.content_error.lock().unwrap().clone() {
            return Err(error);
        }
        self.papers
            .lock()
            .unwrap()
            .iter()
            .find(|paper| paper.summary.id == paper_id)
            .map(|paper| paper.content.clone())
            .ok_or(BankError::NotFound)
    }
}
#[tokio::test]
async fn failed_scan_preserves_last_synced_index() {
    let ports = Arc::new(MemoryBank::default());
    let app = QuestionBankApplication::new(ports.clone(), ports.clone());
    assert_eq!(app.sync().await.unwrap().questions, 1);
    ports
        .fail_source
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(app.sync().await, Err(BankError::Unavailable));
    assert_eq!(app.papers().await.unwrap().len(), 1);
    let paper = app
        .paper("019a3d8c-7f23-7b6e-927d-3c951851d3a2")
        .await
        .unwrap();
    assert_eq!(paper.questions[0].number, 26);
}

#[test]
fn lost_recorded_uuid_rejects_entire_write_plan() {
    use hyz_things::application::question_bank::{prepare_sync, SourceFile};
    let indexed = IndexedPaper::new("papers/a.md".into(), "hash".into(), parse(PAPER).unwrap());
    let lost = PAPER.replace(
        "<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e210 -->",
        "",
    );
    assert!(matches!(
        prepare_sync(
            vec![SourceFile {
                path: "papers/a.md".into(),
                text: lost
            }],
            vec![indexed],
            || "019a3d8e-1b32-7a60-9c83-f34217a6e211".into()
        ),
        Err(BankError::Conflict)
    ));
}

const SPLIT_A: &str = "019a3d8c-7f23-7b6e-927d-3c951851d3b0";
const SPLIT_B: &str = "019a3d8c-7f23-7b6e-927d-3c951851d3b1";
const SPLIT_C: &str = "019a3d8c-7f23-7b6e-927d-3c951851d3b2";
const SPLIT_Q1: &str = "019a3d8e-1b32-7a60-9c83-f34217a6e230";
const SPLIT_Q2: &str = "019a3d8e-1b32-7a60-9c83-f34217a6e231";

fn split_paper(paper_id: &str, title: &str, questions: &str) -> String {
    format!(
        r#"---
schema: hyz-paper/v1
title: {title}
year: 2026
region: 专项
variant: 数量关系
role: primary
kind: drill
collection_id: test-split
collection_title: 测试拆分
---
<!-- hyz-paper-id: {paper_id} -->
# {title}
{questions}"#
    )
}

fn split_question(number: u32, id: &str, stem: &str) -> String {
    format!(
        r#"## Question {number}
<!-- hyz-question-id: {id} -->
```yaml
module: 数量关系
category: 方程关系
```
### Stem
{stem}
### Options
- A. 甲
- B. 乙
- C. 丙
- D. 丁
### Answer
B
### Explanation
解析。
"#
    )
}

#[test]
fn moved_question_is_accepted_when_another_paper_claims_it() {
    use hyz_things::application::question_bank::{prepare_sync, SourceFile};
    let a_after = split_paper(SPLIT_A, "行程卷", &split_question(1, SPLIT_Q1, "第一题。"));
    let old = format!("{a_after}{}", split_question(2, SPLIT_Q2, "第二题。"));
    let b = split_paper(SPLIT_B, "溶液卷", &split_question(2, SPLIT_Q2, "第二题。"));
    let indexed = IndexedPaper::new(
        "collections/test-split/a.md".into(),
        "hash".into(),
        parse(&old).unwrap(),
    );
    let plan = prepare_sync(
        vec![
            SourceFile {
                path: "collections/test-split/a.md".into(),
                text: a_after,
            },
            SourceFile {
                path: "collections/test-split/b.md".into(),
                text: b,
            },
        ],
        vec![indexed],
        || panic!("all ids exist"),
    )
    .unwrap();
    assert_eq!(plan.snapshot.papers.len(), 2);
    let moved = plan
        .snapshot
        .papers
        .iter()
        .find(|paper| paper.summary.id == SPLIT_B)
        .unwrap();
    assert_eq!(moved.question_ids, vec![SPLIT_Q2.to_string()]);
    assert!(plan.writes.is_empty());
}

#[tokio::test]
async fn apply_reassigns_identity_when_a_question_moves_between_papers() {
    use hyz_things::adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository;
    use hyz_things::application::question_bank::QuestionBankRepositoryPort;

    let repository = SqliteQuestionBankRepository::connect("sqlite::memory:")
        .await
        .unwrap();
    let a_after_text = split_paper(SPLIT_A, "行程卷", &split_question(1, SPLIT_Q1, "第一题。"));
    let old_text = format!("{a_after_text}{}", split_question(2, SPLIT_Q2, "第二题。"));
    let a_before = IndexedPaper::new(
        "collections/test-split/a.md".into(),
        "h1".into(),
        parse(&old_text).unwrap(),
    );
    repository.apply(vec![a_before]).await.unwrap();

    let a_after = IndexedPaper::new(
        "collections/test-split/a.md".into(),
        "h2".into(),
        parse(&a_after_text).unwrap(),
    );
    let b_text = split_paper(SPLIT_B, "溶液卷", &split_question(2, SPLIT_Q2, "第二题。"));
    let b = IndexedPaper::new(
        "collections/test-split/b.md".into(),
        "h2".into(),
        parse(&b_text).unwrap(),
    );
    repository.apply(vec![a_after.clone(), b]).await.unwrap();

    // The moved question now belongs to the second paper. A third paper may not
    // take it over while that owner is absent from the snapshot.
    let c_text = split_paper(SPLIT_C, "新卷", &split_question(2, SPLIT_Q2, "第二题。"));
    let c = IndexedPaper::new(
        "collections/test-split/c.md".into(),
        "h2".into(),
        parse(&c_text).unwrap(),
    );
    assert!(matches!(
        repository.apply(vec![a_after, c]).await,
        Err(BankError::Conflict)
    ));
}

use hyz_things::application::ports::{
    AdminCredentialStorePort, AdminRandomPort, ClockPort, PlatformError, PortalControlError,
    PortalControlHandler,
};
use hyz_things::domain::admin::{
    AdminCredential, AdminLoginRequest, AdminPasswordChangeRequest, SecretString,
};
#[derive(Default)]
struct AuthPorts {
    credential: Mutex<Option<AdminCredential>>,
    sequence: std::sync::atomic::AtomicUsize,
}
impl AdminCredentialStorePort for AuthPorts {
    fn load_admin_credential(&self) -> Result<Option<AdminCredential>, PlatformError> {
        Ok(self.credential.lock().unwrap().clone())
    }
    fn save_admin_credential(&self, c: &AdminCredential) -> Result<(), PlatformError> {
        *self.credential.lock().unwrap() = Some(c.clone());
        Ok(())
    }
}
impl AdminRandomPort for AuthPorts {
    fn fill_random(&self, b: &mut [u8]) -> Result<(), PlatformError> {
        let n = self
            .sequence
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        for (i, b) in b.iter_mut().enumerate() {
            *b = n.wrapping_add(i) as u8;
        }
        Ok(())
    }
}
impl ClockPort for AuthPorts {
    fn unix_time_millis(&self) -> u64 {
        100
    }
}
#[async_trait]
impl PortalControlHandler for AuthPorts {
    async fn handle(
        &self,
        _op: hyz_contract::router::ControlOperation,
    ) -> Result<hyz_contract::router::ControlResult, PortalControlError> {
        Err(PortalControlError::Transport("offline".into()))
    }
}
async fn bank_server() -> (tokio::task::JoinHandle<()>, String, String, Arc<MemoryBank>) {
    bank_server_with_sqlite(false).await
}

async fn bank_server_with_sqlite(
    sqlite: bool,
) -> (tokio::task::JoinHandle<()>, String, String, Arc<MemoryBank>) {
    let (server, base, cookie, ports, _, _) = bank_server_fixture(sqlite).await;
    (server, base, cookie, ports)
}

async fn bank_server_fixture(
    sqlite: bool,
) -> (
    tokio::task::JoinHandle<()>,
    String,
    String,
    Arc<MemoryBank>,
    Arc<QuestionBankApplication>,
    sqlx::SqlitePool,
) {
    bank_server_fixture_with_ai(sqlite, None).await
}

async fn bank_server_fixture_with_ai(
    sqlite: bool,
    generator: Option<Arc<dyn hyz_things::application::question_bank::practice::AiReviewBackend>>,
) -> (
    tokio::task::JoinHandle<()>,
    String,
    String,
    Arc<MemoryBank>,
    Arc<QuestionBankApplication>,
    sqlx::SqlitePool,
) {
    bank_server_fixture_with_ai_and_relay(sqlite, generator, None).await
}

async fn bank_server_fixture_with_ai_and_relay(
    sqlite: bool,
    generator: Option<Arc<dyn hyz_things::application::question_bank::practice::AiReviewBackend>>,
    relay: Option<Arc<dyn hyz_things::application::question_bank::practice::AiAttachmentRelay>>,
) -> (
    tokio::task::JoinHandle<()>,
    String,
    String,
    Arc<MemoryBank>,
    Arc<QuestionBankApplication>,
    sqlx::SqlitePool,
) {
    use hyz_things::{
        adapters::inbound::http::{
            app_with_admin_control_at_address, with_question_bank, with_question_bank_ai,
        },
        adapters::outbound::question_bank_ai::QuestionBankAiService,
        adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository,
        application::{admin::AdminApplication, status::PortalStatus},
    };
    let auth = Arc::new(AuthPorts::default());
    let admin =
        Arc::new(AdminApplication::initialize(auth.clone(), auth.clone(), auth.clone()).unwrap());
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
                new_password: SecretString::new("Question-bank-test-password-2026"),
            },
        )
        .unwrap();
    let ports = Arc::new(MemoryBank::default());
    let ai_repository = Arc::new(
        SqliteQuestionBankRepository::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let repository: Arc<dyn QuestionBankRepositoryPort> = if sqlite {
        ai_repository.clone()
    } else {
        ports.clone()
    };
    let app = Arc::new(QuestionBankApplication::new(ports.clone(), repository));
    let ai = Arc::new(
        QuestionBankAiService::with_backend(app.clone(), ai_repository.pool().clone(), generator)
            .with_attachment_relay(
                relay,
                Some("/home/hyz/hyz_things/tmp/hyz-ai-uploads".into()),
            ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = with_question_bank(
        app_with_admin_control_at_address(
            PortalStatus::new(auth.clone()),
            auth,
            admin,
            "qb-csrf".into(),
            addr.ip().to_string().parse().unwrap(),
            addr.port(),
        ),
        Some(app.clone()),
    );
    let router = with_question_bank_ai(router, Some(ai));
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (
        server,
        format!("http://{addr}"),
        format!("hyz_admin_session={}", session.expose()),
        ports,
        app,
        ai_repository.pool().clone(),
    )
}
#[tokio::test]
async fn question_bank_requires_admin_for_reads() {
    let (server, base, _cookie, _ports) = bank_server().await;
    let client = reqwest::Client::new();
    for path in [
        "papers",
        "assets/secret.png",
        "papers/019a3d8c-7f23-7b6e-927d-3c951851d3a2",
    ] {
        let response = client
            .get(format!("{base}/api/v1/question-bank/{path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
        assert_eq!(response.headers()["cache-control"], "no-store");
    }
    server.abort();
}

#[tokio::test]
async fn ai_review_routes_require_admin_origin_csrf_and_typed_bounded_bodies() {
    let (server, base, cookie, _ports) = bank_server().await;
    let client = reqwest::Client::new();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");

    let response = client.get(&endpoint).send().await.unwrap();
    assert_eq!(response.status(), 401);
    assert_eq!(response.headers()["cache-control"], "no-store");

    for (origin, csrf, body, expected) in [
        (Some(base.as_str()), Some("qb-csrf"), "{}", 401),
        (Some(base.as_str()), None, "{}", 403),
        (Some("https://other.example"), Some("qb-csrf"), "{}", 403),
        (Some("http://127.0.0.1"), Some("qb-csrf"), "{}", 403),
        (
            Some(base.as_str()),
            Some("qb-csrf"),
            "{\"unexpected\":true}",
            400,
        ),
        (Some(base.as_str()), Some("qb-csrf"), "{}", 503),
    ] {
        let mut request = client
            .post(&endpoint)
            .header("content-type", "application/json");
        if expected != 401 {
            request = request.header("cookie", &cookie);
        }
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        if let Some(csrf) = csrf {
            request = request.header("x-hyz-csrf", csrf);
        }
        assert_eq!(request.body(body).send().await.unwrap().status(), expected);
    }

    let response = client
        .post(format!("{endpoint}/messages"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .header("content-type", "application/json")
        .body(" ".repeat(9000) + "{\"message\":\"x\"}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 413);

    let response = client
        .get(&endpoint)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    server.abort();
}

#[tokio::test]
async fn sync_and_whole_paper_routes_preserve_typed_security_boundaries() {
    let (server, base, cookie, _ports) = bank_server().await;
    let client = reqwest::Client::new();
    let endpoint = format!("{base}/api/v1/control/question-bank/sync");
    for (origin, csrf, body, expected) in [
        (base.as_str(), None, "{}", 403),
        ("https://other.example", Some("qb-csrf"), "{}", 403),
        (
            base.as_str(),
            Some("qb-csrf"),
            "{\"path\":\"/etc/shadow\"}",
            400,
        ),
        (base.as_str(), Some("qb-csrf"), "{}", 202),
    ] {
        let mut request = client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", origin)
            .header("content-type", "application/json")
            .body(body);
        if let Some(csrf) = csrf {
            request = request.header("x-hyz-csrf", csrf);
        }
        assert_eq!(request.send().await.unwrap().status(), expected);
    }
    let response = client
        .post(&endpoint)
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .header("content-type", "application/json")
        .body(" ".repeat(5000) + "{}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 413);
    let status_url = format!("{base}/api/v1/question-bank/sync/status");
    for _ in 0..100 {
        let status: hyz_things::domain::question_bank::BankSyncStatus = client
            .get(&status_url)
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if !status.running {
            assert_eq!(status.stage, "completed");
            break;
        }
        tokio::task::yield_now().await;
    }
    let papers: Vec<hyz_things::domain::question_bank::PaperSummary> = client
        .get(format!("{base}/api/v1/question-bank/papers"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(papers.len(), 1);
    let response = client
        .get(format!(
            "{base}/api/v1/question-bank/papers/{}",
            papers[0].id
        ))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let text = response.text().await.unwrap();
    assert!(text.contains("共享材料"));
    assert!(!text.contains("秘密解析"));
    assert!(!text.contains("correct_answer"));
    assert!(!text.contains("reference_answer"));
    assert_eq!(
        client
            .get(&endpoint)
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    assert_eq!(
        client
            .get(format!("{base}/api/v1/question-bank/no-such-route"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    server.abort();
}

#[test]
fn html_and_markdown_images_use_only_bank_assets() {
    use hyz_things::application::question_bank::images::rewrite_assets;
    let name = format!("{}.png", "a".repeat(64));
    let markdown = format!(
        "<img width=\"20\" src=\"../../../assets/{name}\" />\n![图](../../../assets/{name})"
    );
    let (result, references) = rewrite_assets(&markdown, "papers/国考/2001/a.md").unwrap();
    assert_eq!(references, vec![name.clone(), name.clone()]);
    assert_eq!(result.matches(&format!("hyz-bank-asset:{name}")).count(), 2);
    assert!(rewrite_assets("![](../../../../etc/shadow)", "papers/国考/2001/a.md").is_err());
    assert!(rewrite_assets("![](https://example.com/a.png)", "papers/a.md").is_err());
}

#[test]
fn misplaced_extra_uuid_is_rejected_instead_of_ignored() {
    let extra =
        PAPER.to_owned() + "\n<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e211 -->\n";
    assert!(parse(&extra).is_err());
}

#[test]
fn stable_ids_cannot_be_reused_for_a_different_unit_kind() {
    use hyz_things::application::question_bank::{prepare_sync, SourceFile};
    let old = IndexedPaper::new("papers/a.md".into(), "hash".into(), parse(PAPER).unwrap());
    let material = "019a3d8d-4a21-739a-8b15-7c54e259b610";
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let swapped = PAPER
        .replace(material, "TEMP")
        .replace(question, material)
        .replace("TEMP", question);
    assert!(matches!(
        prepare_sync(
            vec![SourceFile {
                path: "papers/a.md".into(),
                text: swapped
            }],
            vec![old],
            || panic!("all ids exist")
        ),
        Err(BankError::Conflict)
    ));
}

#[test]
fn imported_bmp_images_remain_usable_without_transcoding() {
    let name = format!("{}.bmp", "b".repeat(64));
    let (markdown, refs) = hyz_things::application::question_bank::images::rewrite_assets(
        &format!("![](../../../assets/{name})"),
        "papers/国考/2001/a.md",
    )
    .unwrap();
    assert!(markdown.contains(&format!("hyz-bank-asset:{name}")));
    assert_eq!(refs, vec![name]);
}

#[derive(Default)]
struct SlowScan {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    starts: std::sync::atomic::AtomicUsize,
}
#[async_trait]
impl QuestionBankSourcePort for SlowScan {
    async fn scan(&self, _known: Vec<IndexedPaper>) -> Result<BankSnapshot, BankError> {
        self.starts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.entered.notify_one();
        self.release.notified().await;
        Ok(BankSnapshot {
            papers: vec![IndexedPaper::new(
                "papers/a.md".into(),
                "hash".into(),
                parse(PAPER).unwrap(),
            )],
            generated_ids: 0,
        })
    }
    async fn load(&self, _paper: IndexedPaper) -> Result<Document, BankError> {
        Ok(parse(PAPER).unwrap())
    }
    async fn asset(&self, _name: String) -> Result<BankAsset, BankError> {
        Err(BankError::NotFound)
    }
}

#[tokio::test]
async fn detached_sync_survives_caller_exit_and_deduplicates_concurrent_starts() {
    use std::sync::atomic::Ordering;
    let source = Arc::new(SlowScan::default());
    let repo = Arc::new(MemoryBank::default());
    let app = Arc::new(QuestionBankApplication::new(source.clone(), repo));
    let entered = source.entered.notified();
    let first = app.start_sync().unwrap();
    assert!(first.running);
    entered.await;
    // The first request is gone; no outstanding HTTP future owns the permit.
    let second = app.start_sync().unwrap();
    assert_eq!(first.task_id, second.task_id);
    assert_eq!(source.starts.load(Ordering::SeqCst), 1);
    source.release.notify_one();
    let status = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let status = app.sync_status();
            if !status.running {
                break status;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(status.stage, "completed");
    assert_eq!(status.summary.unwrap().papers, 1);
    assert_eq!(source.starts.load(Ordering::SeqCst), 1);
}

#[test]
fn answer_keys_stay_server_only_and_legacy_issue_metadata_is_ignored() {
    let doc = parse(PAPER).unwrap();
    let id = doc.view().questions[0].id.clone();
    let key = doc.key(&id).unwrap();
    assert_eq!(key.choices, vec!["B"]);
    assert_eq!(key.explanation, "秘密解析。");
    assert!(key.gradable);
    assert!(!serde_json::to_string(&doc.view())
        .unwrap()
        .contains("秘密解析"));

    // Older papers may still carry the removed `issues` metadata. It must be
    // ignored without changing parsing or grading.
    let legacy = PAPER.replace(
        "topics: [现期比重]",
        "issues: [order_unverified]\ntopics: [现期比重]",
    );
    let doc = parse(&legacy).unwrap();
    assert!(doc.key(&id).unwrap().gradable);
    let content = hyz_things::application::question_bank::PaperContent::from_document("hash", &doc);
    assert!(content.questions[0].gradable);
}

#[test]
fn one_paper_module_aliases_do_not_merge_political_theory_with_common_knowledge() {
    use hyz_things::domain::question_bank::primary_module;
    assert_eq!(primary_module(Some("图形推理")), Some("判断推理"));
    assert_eq!(primary_module(Some("逻辑判断")), Some("判断推理"));
    assert_eq!(primary_module(Some("政治理论")), Some("政治理论"));
    assert_eq!(primary_module(Some("常识判断")), Some("常识判断"));
    assert_eq!(primary_module(Some("未知一级模块")), None);
}

#[tokio::test]
async fn practice_from_original_paper_is_persistent_private_and_idempotent() {
    use hyz_things::adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository;
    use hyz_things::domain::question_bank::{CreatePracticeRequest, PracticeMode};
    let source = Arc::new(MemoryBank::default());
    let repository = Arc::new(
        SqliteQuestionBankRepository::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let app = QuestionBankApplication::new(source.clone(), repository);
    app.sync().await.unwrap();
    let paper_id = "019a3d8c-7f23-7b6e-927d-3c951851d3a2";
    let question_id = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let modules = app.modules(paper_id).await.unwrap();
    assert_eq!(modules.modules[0].name, "资料分析");
    assert_eq!(modules.modules[0].count, 1);
    assert_eq!(modules.modules[0].ungradable, 0);
    let session = app
        .create_practice(CreatePracticeRequest {
            mode: PracticeMode::PaperModule,
            paper_id: Some(paper_id.into()),
            module: Some("资料分析".into()),
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await
        .unwrap();
    assert_eq!(session.items.len(), 1);
    assert_eq!(session.items[0].number, 26);
    let workspace = app.practice_workspace(&session.id).await.unwrap();
    let before = serde_json::to_string(&workspace).unwrap();
    assert!(!before.contains("秘密解析"));
    assert!(!before.contains("correct_answer"));
    assert!(!before.contains(r#""choices""#));
    assert!(matches!(
        app.practice_review(&session.id).await,
        Err(BankError::Conflict)
    ));
    app.save_practice_answer(&session.id, question_id, vec!["A".into()])
        .await
        .unwrap();
    let saved = app.practice_workspace(&session.id).await.unwrap();
    assert_eq!(saved.session.items[0].answer, vec!["A"]);
    let result = app.submit_practice(&session.id).await.unwrap();
    assert_eq!(result.score.unwrap().wrong, 1);
    assert_eq!(
        app.submit_practice(&session.id).await.unwrap().revision,
        result.revision
    );
    let review = app.practice_review(&session.id).await.unwrap();
    assert_eq!(review.questions[0].correct_answer, vec!["B"]);
    assert!(review.questions[0].explanation.contains("秘密解析"));
    assert!(matches!(
        app.save_practice_answer(&session.id, question_id, vec!["B".into()])
            .await,
        Err(BankError::Conflict)
    ));
    let wrong = app
        .create_practice(CreatePracticeRequest {
            mode: PracticeMode::Wrong,
            paper_id: None,
            module: None,
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await
        .unwrap();
    assert_eq!(wrong.items[0].question_id, question_id);
    app.save_practice_answer(&wrong.id, question_id, vec!["B".into()])
        .await
        .unwrap();
    assert_eq!(
        app.submit_practice(&wrong.id)
            .await
            .unwrap()
            .score
            .unwrap()
            .correct,
        1
    );
    assert!(matches!(
        app.create_practice(CreatePracticeRequest {
            mode: PracticeMode::Wrong,
            paper_id: None,
            module: None,
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await,
        Err(BankError::NotFound)
    ));
    assert_eq!(app.practice_history().await.unwrap().len(), 2);
    app.set_favorite(question_id, true).await.unwrap();
    assert!(app.favorite(question_id).await.unwrap().favorite);
    let favorites = app
        .create_practice(CreatePracticeRequest {
            mode: PracticeMode::Favorite,
            paper_id: None,
            module: None,
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await
        .unwrap();
    assert_eq!(favorites.items[0].question_id, question_id);
    app.set_favorite(question_id, false).await.unwrap();
    assert!(!app.favorite(question_id).await.unwrap().favorite);
}

#[test]
fn module_aliases_are_deterministic_and_keep_politics_separate() {
    use hyz_things::domain::question_bank::primary_module;
    assert_eq!(primary_module(Some("图形推理")), Some("判断推理"));
    assert_eq!(primary_module(Some("政治理论")), Some("政治理论"));
    assert_eq!(primary_module(Some("常识判断")), Some("常识判断"));
    assert_eq!(primary_module(Some("未知模块")), None);
    assert_eq!(primary_module(None), None);
}

#[tokio::test]
async fn detached_sync_does_not_start_overlapping_scan() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct SlowSource {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        scans: AtomicUsize,
    }
    #[async_trait]
    impl QuestionBankSourcePort for SlowSource {
        async fn scan(&self, _known: Vec<IndexedPaper>) -> Result<BankSnapshot, BankError> {
            self.scans.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_one();
            self.release.notified().await;
            Ok(BankSnapshot {
                papers: vec![IndexedPaper::new(
                    "papers/a.md".into(),
                    "hash".into(),
                    parse(PAPER).unwrap(),
                )],
                generated_ids: 0,
            })
        }
        async fn load(&self, _paper: IndexedPaper) -> Result<Document, BankError> {
            Ok(parse(PAPER).unwrap())
        }
        async fn asset(&self, _name: String) -> Result<BankAsset, BankError> {
            Err(BankError::NotFound)
        }
    }
    let source = Arc::new(SlowSource {
        entered: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
        scans: AtomicUsize::new(0),
    });
    let repo = Arc::new(MemoryBank::default());
    let app = Arc::new(QuestionBankApplication::new(source.clone(), repo));
    let first = app.start_sync().unwrap();
    assert!(first.running);
    source.entered.notified().await;
    let second = app.start_sync().unwrap();
    assert_eq!(first.task_id, second.task_id);
    assert_eq!(source.scans.load(Ordering::SeqCst), 1);
    source.release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if !app.sync_status().running {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(app.sync_status().stage, "completed");
    assert_eq!(app.sync_status().summary.unwrap().questions, 1);
}

#[tokio::test]
async fn indexed_module_and_category_drills_keep_original_sources() {
    use hyz_things::adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository;
    use hyz_things::domain::question_bank::{CreatePracticeRequest, PracticeMode};

    let source = Arc::new(MemoryBank::default());
    let repo = Arc::new(
        SqliteQuestionBankRepository::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let app = QuestionBankApplication::new(source.clone(), repo);
    app.sync().await.unwrap();

    let catalog = app.practice_catalog(&Default::default()).await.unwrap();
    let module = catalog
        .modules
        .iter()
        .find(|m| m.name == "资料分析")
        .unwrap();
    assert_eq!(module.count, 1);
    assert_eq!(module.done, 0);
    assert_eq!(module.uncategorized, 0);
    assert_eq!(module.categories[0].name, "比重");
    assert_eq!(module.categories[0].count, 1);
    assert_eq!(module.categories[0].done, 0);
    let mut filtered = hyz_things::domain::question_bank::ModulePracticeFilters {
        year_min: Some(2000),
        year_max: Some(2002),
        regions: vec!["国考".into()],
        exclude_regions: false,
        count: Some(1),
    };
    assert_eq!(
        app.practice_catalog(&filtered).await.unwrap().modules[0].count,
        1
    );
    filtered.exclude_regions = true;
    assert!(app
        .practice_catalog(&filtered)
        .await
        .unwrap()
        .modules
        .is_empty());
    filtered.exclude_regions = false;
    filtered.year_min = Some(2020);
    filtered.year_max = Some(2020);
    assert!(app
        .practice_catalog(&filtered)
        .await
        .unwrap()
        .modules
        .is_empty());

    let session = app
        .create_practice(CreatePracticeRequest {
            mode: PracticeMode::Module,
            paper_id: None,
            module: Some("资料分析".into()),
            category: Some("比重".into()),
            collection_id: None,
            filters: Default::default(),
        })
        .await
        .unwrap();
    assert_eq!(session.items.len(), 1);
    assert_eq!(session.items[0].number, 26);
    assert_eq!(session.category.as_deref(), Some("比重"));
    // A draft answer does not advance progress; only a submitted answer counts.
    app.save_practice_answer(&session.id, &session.items[0].question_id, vec!["A".into()])
        .await
        .unwrap();
    app.save_practice_answer(&session.id, &session.items[0].question_id, vec!["B".into()])
        .await
        .unwrap();
    let draft = app.practice_catalog(&Default::default()).await.unwrap();
    assert_eq!(draft.modules[0].done, 0);
    app.submit_practice(&session.id).await.unwrap();
    let updated = app.practice_catalog(&Default::default()).await.unwrap();
    assert_eq!(updated.modules[0].done, 1);
    assert_eq!(updated.modules[0].categories[0].done, 1);
    assert_eq!(
        session.items[0].paper_id,
        "019a3d8c-7f23-7b6e-927d-3c951851d3a2"
    );
    assert_eq!(
        app.practice_workspace(&session.id)
            .await
            .unwrap()
            .questions
            .len(),
        1
    );

    assert!(matches!(
        app.create_practice(CreatePracticeRequest {
            mode: PracticeMode::PaperModule,
            paper_id: None,
            module: Some("资料分析".into()),
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await,
        Err(BankError::Invalid)
    ));
    assert!(matches!(
        app.create_practice(CreatePracticeRequest {
            mode: PracticeMode::Module,
            paper_id: None,
            module: Some("资料分析".into()),
            category: Some("不存在的题型".into()),
            collection_id: None,
            filters: Default::default(),
        })
        .await,
        Err(BankError::NotFound)
    ));
    assert!(matches!(
        app.create_practice(CreatePracticeRequest {
            mode: PracticeMode::Module,
            paper_id: Some("019a3d8c-7f23-7b6e-927d-3c951851d3a2".into()),
            module: Some("资料分析".into()),
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await,
        Err(BankError::Invalid)
    ));
}

#[derive(Default)]
struct CountingSource {
    loads: std::sync::atomic::AtomicUsize,
}
#[async_trait]
impl QuestionBankSourcePort for CountingSource {
    async fn scan(&self, _known: Vec<IndexedPaper>) -> Result<BankSnapshot, BankError> {
        Ok(BankSnapshot {
            papers: vec![IndexedPaper::new(
                "papers/a.md".into(),
                "hash".into(),
                parse(PAPER).unwrap(),
            )],
            generated_ids: 0,
        })
    }
    async fn load(&self, _paper: IndexedPaper) -> Result<Document, BankError> {
        self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(parse(PAPER).unwrap())
    }
    async fn asset(&self, _name: String) -> Result<BankAsset, BankError> {
        Err(BankError::NotFound)
    }
}

#[tokio::test]
async fn synced_question_content_is_served_from_sqlite_without_markdown_reloads() {
    use hyz_things::adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository;
    use hyz_things::domain::question_bank::{CreatePracticeRequest, PracticeMode};

    let source = Arc::new(CountingSource::default());
    let repository = Arc::new(
        SqliteQuestionBankRepository::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let app = QuestionBankApplication::new(source.clone(), repository);
    app.sync().await.unwrap();

    let session = app
        .create_practice(CreatePracticeRequest {
            mode: PracticeMode::Paper,
            paper_id: Some("019a3d8c-7f23-7b6e-927d-3c951851d3a2".into()),
            module: None,
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await
        .unwrap();
    let workspace = app.practice_workspace(&session.id).await.unwrap();
    let question = workspace.questions[0].question.as_ref().unwrap();
    assert_eq!(question.stem, "题干。");
    assert_eq!(
        question.options_markdown,
        "- A. 甲\n- B. 乙\n- C. 丙\n- D. 丁"
    );
    assert_eq!(workspace.questions[0].materials[0].markdown, "共享材料。");

    app.save_practice_answer(&session.id, &session.items[0].question_id, vec!["B".into()])
        .await
        .unwrap();
    app.submit_practice(&session.id).await.unwrap();
    let review = app.practice_review(&session.id).await.unwrap();
    assert_eq!(review.questions[0].explanation, "秘密解析。");
    assert_eq!(review.questions[0].correct_answer, vec!["B"]);
    assert_eq!(
        source.loads.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "practice must read synced content from SQLite"
    );
}

#[tokio::test]
async fn sqlite_content_failure_is_reported_without_opening_markdown() {
    let ports = Arc::new(MemoryBank::default());
    let app = QuestionBankApplication::new(ports.clone(), ports.clone());
    app.sync().await.unwrap();
    *ports.content_error.lock().unwrap() = Some(BankError::Storage);
    assert_eq!(
        app.modules("019a3d8c-7f23-7b6e-927d-3c951851d3a2").await,
        Err(BankError::Storage)
    );
    assert_eq!(ports.loads.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn whole_paper_reads_synced_content_without_opening_markdown() {
    let ports = Arc::new(MemoryBank::default());
    let app = QuestionBankApplication::new(ports.clone(), ports.clone());
    app.sync().await.unwrap();
    let paper = app
        .paper("019a3d8c-7f23-7b6e-927d-3c951851d3a2")
        .await
        .unwrap();
    assert_eq!(paper.questions[0].stem, "题干。");
    assert_eq!(paper.materials[0].markdown, "共享材料。");
    assert_eq!(ports.loads.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn reading_one_paper_does_not_load_the_entire_catalog() {
    let ports = Arc::new(MemoryBank::default());
    let app = QuestionBankApplication::new(ports.clone(), ports.clone());
    app.sync().await.unwrap();
    *ports.list_error.lock().unwrap() = Some(BankError::Storage);
    let paper = app
        .paper("019a3d8c-7f23-7b6e-927d-3c951851d3a2")
        .await
        .unwrap();
    assert_eq!(paper.questions.len(), 1);
}

#[tokio::test]
async fn incomplete_sqlite_content_requires_sync_without_a_source_reload() {
    let ports = Arc::new(MemoryBank::default());
    let app = QuestionBankApplication::new(ports.clone(), ports.clone());
    app.sync().await.unwrap();
    ports.papers.lock().unwrap()[0].content.questions.clear();
    assert_eq!(
        app.paper("019a3d8c-7f23-7b6e-927d-3c951851d3a2").await,
        Err(BankError::Unavailable)
    );
    assert_eq!(ports.loads.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn paper_list_uses_only_the_summary_projection() {
    let ports = Arc::new(MemoryBank::default());
    let app = QuestionBankApplication::new(ports.clone(), ports.clone());
    app.sync().await.unwrap();
    *ports.list_error.lock().unwrap() = Some(BankError::Storage);
    let summaries = app.papers().await.unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].title, "示例卷");
}

#[tokio::test]
async fn practice_question_detail_reviews_any_question_without_a_session() {
    use hyz_things::adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository;
    let source = Arc::new(MemoryBank::default());
    let repository = Arc::new(
        SqliteQuestionBankRepository::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let app = QuestionBankApplication::new(source, repository);
    app.sync().await.unwrap();
    let detail = app
        .practice_question_detail("019a3d8e-1b32-7a60-9c83-f34217a6e210")
        .await
        .unwrap();
    assert_eq!(detail.item.paper_title, "示例卷");
    assert_eq!(detail.item.year, 2001);
    assert_eq!(detail.item.region, "国考");
    assert_eq!(detail.item.number, 26);
    assert_eq!(detail.item.module.as_deref(), Some("资料分析"));
    assert_eq!(detail.question.stem, "题干。");
    assert_eq!(detail.correct_answer, vec!["B"]);
    assert_eq!(detail.explanation, "秘密解析。");
    assert_eq!(detail.materials[0].markdown, "共享材料。");
    assert!(detail.question.topics.contains(&"现期比重".to_string()));
}

#[tokio::test]
async fn practice_question_detail_rejects_invalid_and_unknown_ids() {
    use hyz_things::adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository;
    let source = Arc::new(MemoryBank::default());
    let repository = Arc::new(
        SqliteQuestionBankRepository::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let app = QuestionBankApplication::new(source, repository);
    app.sync().await.unwrap();
    assert_eq!(
        app.practice_question_detail("bad").await,
        Err(BankError::Invalid)
    );
    assert_eq!(
        app.practice_question_detail("019a3d8e-1b32-7a60-9c83-f34217a6e2ff")
            .await,
        Err(BankError::NotFound)
    );
}

#[tokio::test]
async fn module_settings_persist_and_reject_invalid_filters() {
    use hyz_things::adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository;
    use hyz_things::domain::question_bank::ModulePracticeFilters;

    let path =
        std::env::temp_dir().join(format!("hyz-module-settings-{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let url = format!("sqlite://{}", path.display());
    let source = Arc::new(MemoryBank::default());
    let repository = Arc::new(SqliteQuestionBankRepository::connect(&url).await.unwrap());
    let app = QuestionBankApplication::new(source.clone(), repository.clone());
    assert_eq!(
        app.module_settings().await.unwrap(),
        ModulePracticeFilters::default()
    );
    let settings = ModulePracticeFilters {
        year_min: Some(2020),
        regions: vec!["国考".into()],
        count: Some(10),
        ..Default::default()
    };
    assert_eq!(
        app.save_module_settings(settings.clone()).await.unwrap(),
        settings
    );
    drop(app);
    repository.pool().close().await;
    drop(repository);
    let repository = Arc::new(SqliteQuestionBankRepository::connect(&url).await.unwrap());
    let reopened = QuestionBankApplication::new(source, repository.clone());
    assert_eq!(reopened.module_settings().await.unwrap(), settings);
    let invalid = ModulePracticeFilters {
        count: Some(21),
        ..settings.clone()
    };
    assert_eq!(
        reopened.save_module_settings(invalid).await,
        Err(BankError::Invalid)
    );
    assert_eq!(reopened.module_settings().await.unwrap(), settings);
    drop(reopened);
    repository.pool().close().await;
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn module_settings_http_security_and_round_trip() {
    let (server, base, cookie, _) = bank_server().await;
    let client = reqwest::Client::new();
    let url = format!("{base}/api/v1/question-bank/module-settings");
    assert_eq!(client.get(&url).send().await.unwrap().status(), 401);
    for (authenticated, origin, csrf, body, expected) in [
        (false, base.as_str(), Some("qb-csrf"), "{}", 401),
        (true, base.as_str(), None, "{}", 403),
        (true, "https://other.example", Some("qb-csrf"), "{}", 403),
        (true, base.as_str(), Some("qb-csrf"), "{", 400),
        (true, base.as_str(), Some("qb-csrf"), "{\"count\":21}", 400),
        (
            true,
            base.as_str(),
            Some("qb-csrf"),
            "{\"count\":10,\"regions\":[\"国考\"]}",
            200,
        ),
    ] {
        let mut req = client
            .post(&url)
            .header("origin", origin)
            .header("content-type", "application/json")
            .body(body);
        if authenticated {
            req = req.header("cookie", &cookie);
        }
        if let Some(csrf) = csrf {
            req = req.header("x-hyz-csrf", csrf);
        }
        assert_eq!(req.send().await.unwrap().status(), expected);
    }
    let value: serde_json::Value = client
        .get(&url)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(value["count"], 10);
    assert_eq!(value["regions"][0], "国考");
    let response = client
        .post(&url)
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .header("content-type", "application/json")
        .body(" ".repeat(9000) + "{}")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 413);
    server.abort();
}

#[tokio::test]
async fn data_version_changes_after_sync_and_not_after_failed_sync() {
    use hyz_things::adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository;
    let source = Arc::new(MemoryBank::default());
    let repository = Arc::new(
        SqliteQuestionBankRepository::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let app = QuestionBankApplication::new(source.clone(), repository);
    let initial = app.data_version().await.unwrap();
    assert_eq!(initial, app.data_version().await.unwrap());
    app.sync().await.unwrap();
    let synced = app.data_version().await.unwrap();
    assert_ne!(initial, synced);
    source
        .fail_source
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(app.sync().await.is_err());
    assert_eq!(synced, app.data_version().await.unwrap());
}

#[tokio::test]
async fn data_version_http_requires_admin_and_same_origin() {
    let (server, base, cookie, _) = bank_server().await;
    let client = reqwest::Client::new();
    let url = format!("{base}/api/v1/question-bank/data-version");
    assert_eq!(client.get(&url).send().await.unwrap().status(), 401);
    assert_eq!(
        client
            .get(&url)
            .header("cookie", &cookie)
            .header("sec-fetch-site", "cross-site")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let response = client
        .get(&url)
        .header("cookie", &cookie)
        .header("sec-fetch-site", "same-origin")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let value: serde_json::Value = response.json().await.unwrap();
    assert!(!value["version"].as_str().unwrap().is_empty());
    assert_eq!(value.as_object().unwrap().len(), 1);
    server.abort();
}

#[tokio::test]
async fn data_version_tracks_training_writes_and_new_application_epoch() {
    use hyz_things::adapters::outbound::question_bank_sqlite::SqliteQuestionBankRepository;
    use hyz_things::domain::question_bank::{
        CreatePracticeRequest, ModulePracticeFilters, PracticeMode,
    };
    let source = Arc::new(MemoryBank::default());
    let repository = Arc::new(
        SqliteQuestionBankRepository::connect("sqlite::memory:")
            .await
            .unwrap(),
    );
    let app = QuestionBankApplication::new(source.clone(), repository.clone());
    app.sync().await.unwrap();
    let mut version = app.data_version().await.unwrap();
    let session = app
        .create_practice(CreatePracticeRequest {
            mode: PracticeMode::Paper,
            paper_id: Some("019a3d8c-7f23-7b6e-927d-3c951851d3a2".into()),
            module: None,
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await
        .unwrap();
    macro_rules! changed {
        () => {{
            let next = app.data_version().await.unwrap();
            assert_ne!(version, next);
            version = next;
        }};
    }
    changed!();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    app.save_practice_answer(&session.id, question, vec!["A".into()])
        .await
        .unwrap();
    changed!();
    app.pause_practice(&session.id, true, 12).await.unwrap();
    changed!();
    app.pause_practice(&session.id, false, 12).await.unwrap();
    changed!();
    app.submit_practice(&session.id).await.unwrap();
    changed!();
    app.repeat_practice(&session.id).await.unwrap();
    changed!();
    app.set_favorite(question, true).await.unwrap();
    changed!();
    app.save_module_settings(ModulePracticeFilters {
        count: Some(10),
        ..Default::default()
    })
    .await
    .unwrap();
    changed!();
    assert!(app
        .save_module_settings(ModulePracticeFilters {
            count: Some(21),
            ..Default::default()
        })
        .await
        .is_err());
    assert_eq!(version, app.data_version().await.unwrap());
    let restarted = QuestionBankApplication::new(source, repository);
    assert_ne!(version, restarted.data_version().await.unwrap());
}

#[tokio::test]
async fn data_version_http_is_shared_and_tracks_committed_writes() {
    let (server, base, cookie, _) = bank_server_with_sqlite(true).await;
    let a = reqwest::Client::new();
    let b = reqwest::Client::new();
    let url = format!("{base}/api/v1/question-bank/data-version");
    let read = |client: reqwest::Client| {
        let url = url.clone();
        let cookie = cookie.clone();
        async move {
            client
                .get(url)
                .header("cookie", cookie)
                .send()
                .await
                .unwrap()
                .json::<serde_json::Value>()
                .await
                .unwrap()["version"]
                .as_str()
                .unwrap()
                .to_string()
        }
    };
    let initial = read(a.clone()).await;
    assert_eq!(initial, read(b.clone()).await);
    let settings = format!("{base}/api/v1/question-bank/module-settings");
    let write = |body: &'static str| {
        a.post(&settings)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .header("content-type", "application/json")
            .body(body)
    };
    assert_eq!(write(r#"{"count":10}"#).send().await.unwrap().status(), 200);
    let updated = read(b.clone()).await;
    assert_ne!(initial, updated);
    assert_eq!(updated, read(a.clone()).await);
    assert_eq!(write(r#"{"count":21}"#).send().await.unwrap().status(), 400);
    assert_eq!(updated, read(b).await);
    server.abort();
}

#[tokio::test]
async fn question_ai_delete_is_authenticated_and_only_removes_current_stem() {
    let (server, base, cookie, _ports, bank, pool) = bank_server_fixture(true).await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let fingerprint = bank
        .question_ai_locator(question)
        .await
        .unwrap()
        .stem_fingerprint;
    for stem in [&fingerprint[..], "different-stem"] {
        sqlx::query("INSERT INTO question_ai_reviews(question_id,stem_fingerprint,status,updated_at) VALUES(?,?,'complete',1)")
            .bind(question).bind(stem).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO question_ai_messages(question_id,stem_fingerprint,role,content,created_at) VALUES(?,?,'assistant','解析',1)")
            .bind(question).bind(stem).execute(&pool).await.unwrap();
    }
    let client = reqwest::Client::new();
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let read = client
        .get(&endpoint)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(read.status(), 200);
    let value: serde_json::Value = read.json().await.unwrap();
    assert_eq!(value["status"], "complete");
    assert_eq!(value["messages"].as_array().unwrap().len(), 1);
    assert!(value.get("session_id").is_none());
    assert_eq!(
        client
            .delete(&endpoint)
            .header("content-type", "application/json")
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .delete(&endpoint)
            .header("content-type", "application/json")
            .header("cookie", &cookie)
            .header("origin", &base)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .delete(&endpoint)
            .header("content-type", "application/json")
            .header("cookie", &cookie)
            .header("origin", "https://other.example")
            .header("x-hyz-csrf", "qb-csrf")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .delete(&endpoint)
            .header("content-type", "application/json")
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({"unexpected": true}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let deleted = client
        .delete(&endpoint)
        .header("content-type", "application/json")
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .send()
        .await
        .unwrap();
    assert_eq!(deleted.status(), 200);
    let value: serde_json::Value = deleted.json().await.unwrap();
    assert_eq!(value["status"], "idle");
    assert!(value["messages"].as_array().unwrap().is_empty());
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM question_ai_reviews WHERE question_id=?")
            .bind(question)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    let old =
        format!("{base}/api/v1/question-bank/practice/sessions/{question}/questions/{question}/ai");
    assert_eq!(
        client
            .get(old)
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        client
            .delete(format!("{endpoint}/messages"))
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    server.abort();
}

struct StreamingAi {
    started: tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>,
}

#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewBackend for StreamingAi {
    async fn connect(
        &self,
        _: Option<&str>,
    ) -> Result<Box<dyn hyz_things::application::question_bank::practice::AiReviewTurn>, String>
    {
        Ok(Box::new(StreamingTurn {
            started: self.started.clone(),
        }))
    }
}

struct StreamingTurn {
    started: tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<()>>,
}

#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewTurn for StreamingTurn {
    fn thread_id(&self) -> &str {
        "stream-thread"
    }
    async fn turn(
        &mut self,
        _: &str,
        _: &[String],
        _: tokio::sync::watch::Sender<bool>,
    ) -> Result<String, String> {
        Err("stream method required".into())
    }
    async fn turn_stream(
        &mut self,
        _: &str,
        _: &[String],
        _: tokio::sync::watch::Sender<bool>,
        sink: hyz_things::application::question_bank::practice::AiReviewEventSink,
    ) -> Result<String, String> {
        use hyz_things::application::question_bank::practice::AiReviewProgress;
        sink(AiReviewProgress::ToolStarted {
            item_id: "command-1".into(),
            tool: "commandExecution".into(),
            details: serde_json::json!({"command":"pwd"}),
        })
        .await?;
        sink(AiReviewProgress::CommandOutputDelta {
            item_id: "command-1".into(),
            text: "actual output".into(),
        })
        .await?;
        sink(AiReviewProgress::ToolFinished {
            item_id: "command-1".into(),
            tool: "commandExecution".into(),
            status: "completed".into(),
            details: serde_json::json!({"exitCode":0}),
        })
        .await?;
        sink(AiReviewProgress::ToolOutputDelta {
            item_id: "file-1".into(),
            tool: "fileChange".into(),
            text: "patch output".into(),
        })
        .await?;
        sink(AiReviewProgress::ToolProgress {
            item_id: "mcp-1".into(),
            tool: "mcpToolCall".into(),
            message: "working".into(),
        })
        .await?;
        sink(AiReviewProgress::TextDelta {
            item_id: "item-1".into(),
            text: "部分正文".into(),
        })
        .await?;
        let (release, wait) = tokio::sync::oneshot::channel();
        self.started.send(release).map_err(|_| "test closed")?;
        wait.await.map_err(|_| "test closed")?;
        sink(AiReviewProgress::TextDelta {
            item_id: "item-1".into(),
            text: "后续正文".into(),
        })
        .await?;
        Ok("完整正文".into())
    }
}

async fn read_sse_through(response: &mut reqwest::Response, marker: &str) -> String {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut bytes = Vec::new();
        loop {
            let chunk = response.chunk().await.unwrap().expect("SSE closed");
            bytes.extend_from_slice(&chunk);
            let text = String::from_utf8_lossy(&bytes);
            if text.contains(marker) {
                return text.into_owned();
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn ai_events_authorize_and_recover_stream_snapshot() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, _) =
        bank_server_fixture_with_ai(true, Some(Arc::new(StreamingAi { started }))).await;
    bank.sync().await.unwrap();
    let endpoint = format!(
        "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210/ai"
    );
    let client = reqwest::Client::new();
    assert_eq!(
        client
            .get(format!("{endpoint}/events"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .get(format!("{endpoint}/events"))
            .header("cookie", &cookie)
            .header("sec-fetch-site", "cross-site")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    let release = turns.recv().await.unwrap();
    let mut response = client
        .get(format!("{endpoint}/events"))
        .header("cookie", &cookie)
        .header("last-event-id", "old-run:99")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(response.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/event-stream"));
    assert_eq!(response.headers()["cache-control"], "no-store");
    let snapshot = read_sse_through(&mut response, "部分正文").await;
    assert!(snapshot.contains("event: snapshot"), "{snapshot}");
    assert!(snapshot.contains("run_id"), "{snapshot}");
    release.send(()).unwrap();
    let terminal = read_sse_through(&mut response, "run_finished").await;
    assert!(terminal.contains("text_delta"), "{terminal}");
    assert!(terminal.contains("后续正文"), "{terminal}");
    assert!(terminal.contains("answer_final"), "{terminal}");
    assert!(terminal.contains("完整正文"), "{terminal}");
    let state: serde_json::Value = client
        .get(&endpoint)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(state["status"], "complete");
    assert_eq!(state["messages"][0]["content"], "完整正文");
    assert!(state["messages"][0]["id"].as_i64().is_some());
    server.abort();
}

#[tokio::test]
async fn ai_tool_history_is_authorized_paginated_and_deleted() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, pool) =
        bank_server_fixture_with_ai(true, Some(Arc::new(StreamingAi { started }))).await;
    bank.sync().await.unwrap();
    let endpoint = format!(
        "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210/ai"
    );
    let client = reqwest::Client::new();
    assert_eq!(
        client
            .get(format!("{endpoint}/runs"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    let release = turns.recv().await.unwrap();
    let runs: serde_json::Value = client
        .get(format!("{endpoint}/runs?limit=1"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let run = runs["items"][0]["run_id"].as_str().unwrap();
    let url = format!("{endpoint}/runs/{run}/events");
    let first: serde_json::Value = client
        .get(format!("{url}?limit=1"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(first["items"][0]["payload"]["details"]["command"], "pwd");
    assert_eq!(first["has_more"], true);
    let cursor = first["next_after"].as_i64().unwrap();
    let second: serde_json::Value = client
        .get(format!("{url}?limit=1&after={cursor}"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(second["items"][0]["kind"], "command_output_delta");
    assert_eq!(second["items"][0]["payload"]["text"], "actual output");
    let all: serde_json::Value = client
        .get(format!("{url}?limit=100"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(all["items"].as_array().unwrap().len(), 6);
    assert_eq!(all["items"][3]["kind"], "tool_output_delta");
    assert_eq!(all["items"][3]["payload"]["text"], "patch output");
    assert_eq!(all["items"][4]["kind"], "tool_progress");
    assert_eq!(all["items"][4]["payload"]["message"], "working");
    release.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let status: String =
                sqlx::query_scalar("SELECT status FROM question_ai_requests WHERE run_id=?")
                    .bind(run)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            if status != "running" {
                assert_eq!(status, "complete");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("AI stream completion timed out");
    assert_eq!(
        client
            .delete(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("content-type", "application/json")
            .header("x-hyz-csrf", "qb-csrf")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM question_ai_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(remaining, 0);
    server.abort();
}

#[tokio::test]
async fn ai_event_storage_failure_marks_the_run_failed() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, pool) =
        bank_server_fixture_with_ai(true, Some(Arc::new(StreamingAi { started }))).await;
    bank.sync().await.unwrap();
    sqlx::raw_sql("CREATE TRIGGER reject_ai_event BEFORE INSERT ON question_ai_events BEGIN SELECT RAISE(ABORT, 'disk full'); END;")
        .execute(&pool).await.unwrap();
    let endpoint = format!(
        "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210/ai"
    );
    let client = reqwest::Client::new();
    assert_eq!(
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    turns.recv().await.unwrap().send(()).unwrap();
    let state: serde_json::Value = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let state: serde_json::Value = client
                .get(&endpoint)
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if state["status"] != "running" {
                break state;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(state["status"], "failed");
    assert!(state["error"].as_str().unwrap().contains("存储失败"));
    server.abort();
}

#[tokio::test]
async fn closing_ai_events_does_not_cancel_the_owned_turn() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, _) =
        bank_server_fixture_with_ai(true, Some(Arc::new(StreamingAi { started }))).await;
    bank.sync().await.unwrap();
    let endpoint = format!(
        "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210/ai"
    );
    let client = reqwest::Client::new();
    assert_eq!(
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    let release = turns.recv().await.unwrap();
    let mut stream = client
        .get(format!("{endpoint}/events"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert!(read_sse_through(&mut stream, "部分正文")
        .await
        .contains("event: snapshot"));
    drop(stream);
    release.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let state: serde_json::Value = client
                .get(&endpoint)
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if state["status"] == "complete" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut resumed = client
        .get(format!("{endpoint}/events"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    let snapshot = read_sse_through(&mut resumed, "完整正文").await;
    assert!(snapshot.contains("event: snapshot"));
    assert!(snapshot.contains("\"status\":\"complete\""));
    server.abort();
}

#[tokio::test]
async fn ai_request_id_is_idempotent_and_conflicting_payload_is_rejected() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, _) =
        bank_server_fixture_with_ai(true, Some(Arc::new(BlockingAi { started }))).await;
    bank.sync().await.unwrap();
    let client = reqwest::Client::new();
    let endpoint = format!(
        "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210/ai"
    );
    let id = "019a3d8e-1b32-7a60-9c83-f34217a6e211";
    let post = |instruction: &str| {
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({"request_id":id,"instruction":instruction}))
    };
    let (first, second) = tokio::join!(post("解释").send(), post("解释").send());
    let first: serde_json::Value = first.unwrap().json().await.unwrap();
    let second: serde_json::Value = second.unwrap().json().await.unwrap();
    let finish = turns.recv().await.unwrap();
    assert_eq!(first["request"]["run_id"], second["request"]["run_id"]);
    assert_eq!(post("不同内容").send().await.unwrap().status(), 409);
    assert!(turns.try_recv().is_err());
    assert_eq!(
        client
            .get(format!("{endpoint}/requests/{id}"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let lookup: serde_json::Value = client
        .get(format!("{endpoint}/requests/{id}"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(lookup["run_id"], first["request"]["run_id"]);
    finish.send("解析完成".into()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let info: serde_json::Value = client
                .get(format!("{endpoint}/requests/{id}"))
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if info["status"] == "complete" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let replay: serde_json::Value = post("解释").send().await.unwrap().json().await.unwrap();
    assert_eq!(replay["request"]["run_id"], first["request"]["run_id"]);
    assert_eq!(
        client
            .delete(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("content-type", "application/json")
            .header("x-hyz-csrf", "qb-csrf")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        client
            .get(format!("{endpoint}/requests/{id}"))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    server.abort();
}

#[tokio::test]
async fn ai_request_insert_failure_rolls_back_review_and_user_message() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, pool) =
        bank_server_fixture_with_ai(true, Some(Arc::new(BlockingAi { started }))).await;
    bank.sync().await.unwrap();
    sqlx::raw_sql("CREATE TRIGGER reject_ai_request BEFORE INSERT ON question_ai_requests BEGIN SELECT RAISE(ABORT, 'injected'); END;")
        .execute(&pool).await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let response = reqwest::Client::new().post(format!("{base}/api/v1/question-bank/practice/questions/{question}/ai"))
        .header("cookie", &cookie).header("origin", &base).header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"request_id":"019a3d8e-1b32-7a60-9c83-f34217a6e211","instruction":"解释"}))
        .send().await.unwrap();
    assert_eq!(response.status(), 503);
    for table in [
        "question_ai_reviews",
        "question_ai_messages",
        "question_ai_requests",
    ] {
        let count: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE question_id=?"))
                .bind(question)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    assert!(turns.try_recv().is_err());
    server.abort();
}

type AiTestTurn = (
    Option<String>,
    String,
    tokio::sync::oneshot::Sender<Result<String, String>>,
);

async fn ai_test_recv<T>(
    receiver: &mut tokio::sync::mpsc::UnboundedReceiver<T>,
    context: &str,
) -> T {
    tokio::time::timeout(std::time::Duration::from_secs(5), receiver.recv())
        .await
        .unwrap_or_else(|_| panic!("AI test timed out waiting for {context}"))
        .expect("AI backend channel closed")
}

struct RetryAi {
    turns: tokio::sync::mpsc::UnboundedSender<AiTestTurn>,
}
struct RetryTurn {
    previous: Option<String>,
    turns: tokio::sync::mpsc::UnboundedSender<AiTestTurn>,
}
#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewBackend for RetryAi {
    async fn connect(
        &self,
        previous: Option<&str>,
    ) -> Result<Box<dyn hyz_things::application::question_bank::practice::AiReviewTurn>, String>
    {
        Ok(Box::new(RetryTurn {
            previous: previous.map(str::to_owned),
            turns: self.turns.clone(),
        }))
    }
}
#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewTurn for RetryTurn {
    fn thread_id(&self) -> &str {
        "retry-thread"
    }
    async fn turn(
        &mut self,
        prompt: &str,
        _: &[String],
        _: tokio::sync::watch::Sender<bool>,
    ) -> Result<String, String> {
        let (send, receive) = tokio::sync::oneshot::channel();
        self.turns
            .send((self.previous.clone(), prompt.into(), send))
            .map_err(|_| "test closed")?;
        receive.await.map_err(|_| "test closed")?
    }
}

#[tokio::test]
async fn ai_retry_requires_confirmation_and_reuses_input_and_user_message() {
    let (turns, mut started) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, pool) =
        bank_server_fixture_with_ai(true, Some(Arc::new(RetryAi { turns }))).await;
    bank.sync().await.unwrap();
    let client = reqwest::Client::new();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let first_id = "019a3d8e-1b32-7a60-9c83-f34217a6e211";
    let retry_id = "019a3d8e-1b32-7a60-9c83-f34217a6e212";
    let first: serde_json::Value = client
        .post(&endpoint)
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"request_id":first_id,"instruction":"请详细分析"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let (_, first_prompt, finish) = started.recv().await.unwrap();
    finish.send(Err("连接中断".into())).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let info: serde_json::Value = client
                .get(format!("{endpoint}/requests/{first_id}"))
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if info["status"] == "failed" {
                assert_eq!(info["remote_uncertain"], true);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        client
            .delete(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("content-type", "application/json")
            .header("x-hyz-csrf", "qb-csrf")
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({"request_id":retry_id}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    let retry_url = format!("{endpoint}/requests/{first_id}/retry");
    assert_eq!(
        client
            .post(&retry_url)
            .header("cookie", &cookie)
            .header("origin", &base)
            .json(&serde_json::json!({"request_id":retry_id}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let retry = |confirmed: bool| {
        client
            .post(&retry_url)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({"request_id":retry_id,"confirm_uncertain":confirmed}))
    };
    assert_eq!(retry(false).send().await.unwrap().status(), 409);
    let accepted: serde_json::Value = retry(true).send().await.unwrap().json().await.unwrap();
    let (previous, retry_prompt, finish) = started.recv().await.unwrap();
    assert_eq!(previous.as_deref(), Some("retry-thread"));
    assert_eq!(retry_prompt, first_prompt);
    assert_eq!(
        accepted["request"]["user_message_id"],
        first["request"]["user_message_id"]
    );
    let repeated: serde_json::Value = retry(true).send().await.unwrap().json().await.unwrap();
    assert_eq!(repeated["request"]["run_id"], accepted["request"]["run_id"]);
    assert!(started.try_recv().is_err());
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM question_ai_messages WHERE question_id=? AND role='user'",
    )
    .bind(question)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    finish.send(Ok("完成".into())).unwrap();
    server.abort();
}

struct FailingResumeAi {
    calls: tokio::sync::mpsc::UnboundedSender<Option<String>>,
    turns: tokio::sync::mpsc::UnboundedSender<AiTestTurn>,
}
#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewBackend for FailingResumeAi {
    async fn connect(
        &self,
        previous: Option<&str>,
    ) -> Result<Box<dyn hyz_things::application::question_bank::practice::AiReviewTurn>, String>
    {
        self.calls
            .send(previous.map(str::to_owned))
            .map_err(|_| "closed")?;
        if previous.is_some() {
            return Err("resume failed".into());
        }
        Ok(Box::new(RetryTurn {
            previous: None,
            turns: self.turns.clone(),
        }))
    }
}

#[tokio::test]
async fn ai_failed_thread_resume_requires_explicit_new_thread_confirmation() {
    let (calls, mut connections) = tokio::sync::mpsc::unbounded_channel();
    let (turns, mut started) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, pool) =
        bank_server_fixture_with_ai(true, Some(Arc::new(FailingResumeAi { calls, turns }))).await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let fingerprint = bank
        .question_ai_locator(question)
        .await
        .unwrap()
        .stem_fingerprint;
    sqlx::query("INSERT INTO question_ai_reviews(question_id,stem_fingerprint,thread_id,status,updated_at) VALUES(?,?,'old-thread','complete',1)")
        .bind(question).bind(fingerprint).execute(&pool).await.unwrap();
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let client = reqwest::Client::new();
    let id = "019a3d8e-1b32-7a60-9c83-f34217a6e211";
    let retry_id = "019a3d8e-1b32-7a60-9c83-f34217a6e212";
    let first: serde_json::Value = client
        .post(format!("{endpoint}/messages"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"request_id":id,"message":"继续讲解"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ai_test_recv(&mut connections, "initial thread resume")
            .await
            .as_deref(),
        Some("old-thread")
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let info: serde_json::Value = client
                .get(format!("{endpoint}/requests/{id}"))
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if info["status"] == "failed" {
                assert!(info["error"].as_str().unwrap().contains("上下文不可用"));
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(connections.try_recv().is_err());
    let retry: serde_json::Value = client
        .post(format!("{endpoint}/requests/{id}/retry"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"request_id":retry_id,"confirm_new_thread":true}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        retry["request"]["new_thread_requested"], true,
        "retry response: {retry}"
    );
    assert_eq!(
        ai_test_recv(&mut connections, "retry thread resume")
            .await
            .as_deref(),
        Some("old-thread")
    );
    assert_eq!(
        ai_test_recv(&mut connections, "new thread connection").await,
        None
    );
    let (_, prompt, finish) = ai_test_recv(&mut started, "retry turn").await;
    assert_eq!(prompt, "继续讲解");
    assert_eq!(retry["request"]["new_thread_requested"], true);
    assert_eq!(
        retry["request"]["user_message_id"],
        first["request"]["user_message_id"]
    );
    finish.send(Ok("完成".into())).unwrap();
    server.abort();
}

struct BlockingAi {
    started: tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<String>>,
}

#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewBackend for BlockingAi {
    async fn connect(
        &self,
        _previous: Option<&str>,
    ) -> Result<Box<dyn hyz_things::application::question_bank::practice::AiReviewTurn>, String>
    {
        Ok(Box::new(BlockingTurn {
            started: self.started.clone(),
        }))
    }
}
struct BlockingTurn {
    started: tokio::sync::mpsc::UnboundedSender<tokio::sync::oneshot::Sender<String>>,
}
#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewTurn for BlockingTurn {
    fn thread_id(&self) -> &str {
        "test-thread"
    }
    async fn turn(
        &mut self,
        _prompt: &str,
        _images: &[String],
        _cancel: tokio::sync::watch::Sender<bool>,
    ) -> Result<String, String> {
        let (release, result) = tokio::sync::oneshot::channel();
        self.started
            .send(release)
            .map_err(|_| "test closed".to_owned())?;
        result.await.map_err(|_| "test closed".to_owned())
    }
}

#[tokio::test]
async fn deleting_running_ai_prevents_old_completion_from_overwriting_new_task() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let generator = Arc::new(BlockingAi { started });
    let (server, base, cookie, _, bank, _) =
        bank_server_fixture_with_ai(true, Some(generator)).await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let client = reqwest::Client::new();
    let post = |url: &str| {
        client
            .post(url)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({}))
    };
    assert_eq!(post(&endpoint).send().await.unwrap().status(), 202);
    let first = turns.recv().await.unwrap();
    let delete_client = client.clone();
    let delete_endpoint = endpoint.clone();
    let delete_cookie = cookie.clone();
    let delete_base = base.clone();
    let deleting = tokio::spawn(async move {
        delete_client
            .delete(delete_endpoint)
            .header("content-type", "application/json")
            .header("cookie", delete_cookie)
            .header("origin", delete_base)
            .header("x-hyz-csrf", "qb-csrf")
            .send()
            .await
            .unwrap()
            .status()
    });
    tokio::task::yield_now().await;
    first.send("旧回答".into()).unwrap();
    assert_eq!(deleting.await.unwrap(), 200);
    assert_eq!(post(&endpoint).send().await.unwrap().status(), 202);
    let second = turns.recv().await.unwrap();
    second.send("新回答".into()).unwrap();
    let value = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let value: serde_json::Value = client
                .get(&endpoint)
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if value["status"] == "complete" {
                break value;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(value["messages"].as_array().unwrap().len(), 1);
    assert_eq!(value["messages"][0]["content"], "新回答");
    server.abort();
}

struct CancellableAi {
    started: tokio::sync::mpsc::UnboundedSender<()>,
}
#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewBackend for CancellableAi {
    async fn connect(
        &self,
        _previous: Option<&str>,
    ) -> Result<Box<dyn hyz_things::application::question_bank::practice::AiReviewTurn>, String>
    {
        Ok(Box::new(CancellableTurn {
            started: self.started.clone(),
        }))
    }
}
struct CancellableTurn {
    started: tokio::sync::mpsc::UnboundedSender<()>,
}
#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewTurn for CancellableTurn {
    fn thread_id(&self) -> &str {
        "test-thread"
    }
    async fn turn(
        &mut self,
        _prompt: &str,
        _images: &[String],
        cancellation: tokio::sync::watch::Sender<bool>,
    ) -> Result<String, String> {
        self.started
            .send(())
            .map_err(|_| "test closed".to_owned())?;
        cancellation
            .subscribe()
            .wait_for(|cancelled| *cancelled)
            .await
            .map_err(|_| "test closed".to_owned())?;
        Err("stopped".into())
    }
}

#[tokio::test]
async fn stopping_question_ai_persists_stopped_state() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, _) =
        bank_server_fixture_with_ai(true, Some(Arc::new(CancellableAi { started }))).await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let client = reqwest::Client::new();
    let post = |url: &str| {
        client
            .post(url)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({}))
    };
    assert_eq!(post(&endpoint).send().await.unwrap().status(), 202);
    turns.recv().await.unwrap();
    let duplicate: serde_json::Value = post(&endpoint).send().await.unwrap().json().await.unwrap();
    assert_eq!(duplicate["status"], "running");
    assert!(turns.try_recv().is_err());
    let stopped: serde_json::Value = post(&format!("{endpoint}/stop"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stopped["status"], "stopped");
    assert!(stopped["messages"].as_array().unwrap().is_empty());
    server.abort();
}

#[tokio::test]
async fn question_ai_followup_reuses_history_without_a_practice_session() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, _) =
        bank_server_fixture_with_ai(true, Some(Arc::new(BlockingAi { started }))).await;
    bank.sync().await.unwrap();
    let endpoint = format!(
        "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210/ai"
    );
    let client = reqwest::Client::new();
    let post = |url: &str, body: serde_json::Value| {
        client
            .post(url)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&body)
    };
    assert_eq!(
        post(&endpoint, serde_json::json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    turns.recv().await.unwrap().send("首次解析".into()).unwrap();
    async fn wait_complete(
        client: &reqwest::Client,
        endpoint: &str,
        cookie: &str,
    ) -> serde_json::Value {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let value: serde_json::Value = client
                    .get(endpoint)
                    .header("cookie", cookie)
                    .send()
                    .await
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if value["status"] == "complete" {
                    break value;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }
    let first = wait_complete(&client, &endpoint, &cookie).await;
    assert_eq!(first["messages"][0]["content"], "首次解析");
    assert_eq!(
        post(
            &format!("{endpoint}/messages"),
            serde_json::json!({"message":"为什么？"})
        )
        .send()
        .await
        .unwrap()
        .status(),
        202
    );
    turns.recv().await.unwrap().send("追问回答".into()).unwrap();
    let followup = wait_complete(&client, &endpoint, &cookie).await;
    assert_eq!(followup["messages"].as_array().unwrap().len(), 3);
    assert_eq!(followup["messages"][1]["content"], "为什么？");
    assert_eq!(followup["messages"][2]["content"], "追问回答");
    server.abort();
}

#[tokio::test]
async fn stopping_a_queued_question_ai_does_not_wait_for_a_permit() {
    let (started, mut turns) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, pool) =
        bank_server_fixture_with_ai(true, Some(Arc::new(BlockingAi { started }))).await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let client = reqwest::Client::new();
    let post = |url: &str| {
        client
            .post(url)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({}))
    };
    assert_eq!(post(&endpoint).send().await.unwrap().status(), 202);
    let first = turns.recv().await.unwrap();
    sqlx::query("UPDATE questions SET stem='第二题干' WHERE id=?")
        .bind(question)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(post(&endpoint).send().await.unwrap().status(), 202);
    let second = turns.recv().await.unwrap();
    sqlx::query("UPDATE questions SET stem='第三题干' WHERE id=?")
        .bind(question)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(post(&endpoint).send().await.unwrap().status(), 202);
    let stopped = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        post(&format!("{endpoint}/stop")).send(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(stopped.status(), 200);
    let value: serde_json::Value = stopped.json().await.unwrap();
    assert_eq!(value["status"], "stopped");
    drop(first);
    drop(second);
    server.abort();
}

#[tokio::test]
async fn changed_question_stem_does_not_reuse_an_old_ai_conversation() {
    let (server, base, cookie, _, bank, pool) = bank_server_fixture(true).await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let original = bank
        .question_ai_locator(question)
        .await
        .unwrap()
        .stem_fingerprint;
    sqlx::query("INSERT INTO question_ai_reviews(question_id,stem_fingerprint,status,updated_at) VALUES(?,?,'complete',1)")
        .bind(question).bind(&original).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO question_ai_messages(question_id,stem_fingerprint,role,content,created_at) VALUES(?,?,'assistant','旧解析',1)")
        .bind(question).bind(&original).execute(&pool).await.unwrap();
    sqlx::query("UPDATE questions SET stem='修改后的题干' WHERE id=?")
        .bind(question)
        .execute(&pool)
        .await
        .unwrap();
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let response = reqwest::Client::new()
        .get(endpoint)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let state: serde_json::Value = response.json().await.unwrap();
    assert_eq!(state["status"], "idle");
    assert!(state["messages"].as_array().unwrap().is_empty());
    server.abort();
}

#[tokio::test]
async fn question_ai_delete_rejects_oversized_body() {
    let (server, base, cookie, _, bank, _) = bank_server_fixture(true).await;
    bank.sync().await.unwrap();
    let endpoint = format!(
        "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210/ai"
    );
    let response = reqwest::Client::new()
        .delete(endpoint)
        .header("cookie", cookie)
        .header("origin", base)
        .header("x-hyz-csrf", "qb-csrf")
        .header("content-type", "application/json")
        .body(" ".repeat(9000))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 413);
    server.abort();
}

struct CaptureSvgPrompt {
    prompts: tokio::sync::mpsc::UnboundedSender<(Option<String>, String)>,
}

struct CaptureSvgTurn {
    prompts: tokio::sync::mpsc::UnboundedSender<(Option<String>, String)>,
    previous: Option<String>,
}

#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewBackend for CaptureSvgPrompt {
    async fn connect(
        &self,
        previous: Option<&str>,
    ) -> Result<Box<dyn hyz_things::application::question_bank::practice::AiReviewTurn>, String>
    {
        Ok(Box::new(CaptureSvgTurn {
            prompts: self.prompts.clone(),
            previous: previous.map(str::to_owned),
        }))
    }
}

#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewTurn for CaptureSvgTurn {
    fn thread_id(&self) -> &str {
        "test-existing-thread"
    }

    async fn turn(
        &mut self,
        prompt: &str,
        _images: &[String],
        _cancel: tokio::sync::watch::Sender<bool>,
    ) -> Result<String, String> {
        self.prompts
            .send((self.previous.clone(), prompt.to_owned()))
            .map_err(|_| "test closed".to_owned())?;
        Ok("解析完成".into())
    }
}

#[tokio::test]
async fn ai_start_sends_the_user_requirements_in_the_first_prompt() {
    let (prompts, mut received) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, _) =
        bank_server_fixture_with_ai(true, Some(Arc::new(CaptureSvgPrompt { prompts }))).await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let response = reqwest::Client::new()
        .post(&endpoint)
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"instruction": "用线段图讲解，只讲速算"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 202);
    let (previous, prompt) =
        tokio::time::timeout(std::time::Duration::from_secs(5), received.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(previous, None);
    assert!(prompt.contains("【用户要求】"), "{prompt}");
    assert!(prompt.contains("用线段图讲解，只讲速算"), "{prompt}");
    server.abort();
}

#[tokio::test]
async fn ai_follow_up_resumes_the_thread_with_only_the_user_message() {
    let (prompts, mut received) = tokio::sync::mpsc::unbounded_channel();
    let (server, base, cookie, _, bank, pool) =
        bank_server_fixture_with_ai(true, Some(Arc::new(CaptureSvgPrompt { prompts }))).await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let locator = bank.question_ai_locator(question).await.unwrap();
    sqlx::query("INSERT INTO question_ai_reviews(question_id,stem_fingerprint,thread_id,status,updated_at) VALUES(?,?,?,'complete',1)")
        .bind(question)
        .bind(&locator.stem_fingerprint)
        .bind("test-existing-thread")
        .execute(&pool)
        .await
        .unwrap();
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let client = reqwest::Client::new();
    let response = client
        .post(format!("{endpoint}/messages"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"message":"请画一张线段图"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 202);
    let (previous, prompt) =
        tokio::time::timeout(std::time::Duration::from_secs(5), received.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(previous.as_deref(), Some("test-existing-thread"));
    assert_eq!(prompt, "请画一张线段图");
    let messages: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM question_ai_messages WHERE question_id=? AND role='user'",
    )
    .bind(question)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(messages, ["请画一张线段图"]);
    server.abort();
}

struct ImageCaptureAi {
    turns: tokio::sync::mpsc::UnboundedSender<(Option<String>, String, Vec<String>)>,
}

#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewBackend for ImageCaptureAi {
    async fn connect(
        &self,
        previous: Option<&str>,
    ) -> Result<Box<dyn hyz_things::application::question_bank::practice::AiReviewTurn>, String>
    {
        Ok(Box::new(ImageCaptureTurn {
            turns: self.turns.clone(),
            previous: previous.map(str::to_owned),
        }))
    }
}

struct ImageCaptureTurn {
    turns: tokio::sync::mpsc::UnboundedSender<(Option<String>, String, Vec<String>)>,
    previous: Option<String>,
}

#[async_trait]
impl hyz_things::application::question_bank::practice::AiReviewTurn for ImageCaptureTurn {
    fn thread_id(&self) -> &str {
        "test-image-thread"
    }

    async fn turn(
        &mut self,
        prompt: &str,
        images: &[String],
        _cancel: tokio::sync::watch::Sender<bool>,
    ) -> Result<String, String> {
        self.turns
            .send((self.previous.clone(), prompt.to_owned(), images.to_vec()))
            .map_err(|_| "test closed".to_owned())?;
        Ok("解析完成".into())
    }
}

struct CaptureRelay {
    path: String,
    uploads: Arc<std::sync::Mutex<Vec<(String, usize)>>>,
}

#[async_trait]
impl hyz_things::application::question_bank::practice::AiAttachmentRelay for CaptureRelay {
    async fn upload(&self, media_type: &str, bytes: &[u8]) -> Result<String, String> {
        self.uploads
            .lock()
            .unwrap()
            .push((media_type.to_owned(), bytes.len()));
        Ok(self.path.clone())
    }
}

fn test_png() -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&1u32.to_be_bytes());
    bytes.extend_from_slice(&1u32.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
    bytes.extend_from_slice(&[0; 4]);
    bytes
}

#[tokio::test]
async fn ai_attachment_upload_requires_admin_origin_csrf_and_strict_typed_body() {
    let (server, base, cookie, _, bank, _) = bank_server_fixture(true).await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let endpoint =
        format!("{base}/api/v1/question-bank/practice/questions/{question}/ai/attachments");
    let client = reqwest::Client::new();
    let png = test_png();

    for (cookie, origin, csrf, expected) in [
        (None, Some(base.as_str()), Some("qb-csrf"), 401),
        (
            Some(cookie.as_str()),
            Some("https://other.example"),
            Some("qb-csrf"),
            403,
        ),
        (Some(cookie.as_str()), Some(base.as_str()), None, 403),
    ] {
        let mut request = client
            .post(&endpoint)
            .header("content-type", "image/png")
            .body(png.clone());
        if let Some(cookie) = cookie {
            request = request.header("cookie", cookie);
        }
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        if let Some(csrf) = csrf {
            request = request.header("x-hyz-csrf", csrf);
        }
        assert_eq!(request.send().await.unwrap().status(), expected);
    }

    let send = |content_type: &str, body: Vec<u8>| {
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .header("content-type", content_type)
            .body(body)
            .send()
    };
    assert_eq!(send("image/gif", png.clone()).await.unwrap().status(), 400);
    assert_eq!(
        send("image/png", b"not png".to_vec())
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        send("image/png", vec![0u8; 8 * 1024 * 1024 + 1])
            .await
            .unwrap()
            .status(),
        413
    );
    // Without a configured PC receiver, a valid image is unavailable rather than stored on-device.
    assert_eq!(send("image/png", png).await.unwrap().status(), 503);
    server.abort();
}

#[tokio::test]
async fn ai_start_and_follow_up_forward_uploaded_images_as_local_paths() {
    let (turns, mut received) = tokio::sync::mpsc::unbounded_channel();
    let uploads = Arc::new(std::sync::Mutex::new(Vec::new()));
    let upload_path =
        "/home/hyz/hyz_things/tmp/hyz-ai-uploads/019a3d8e-1b32-7a60-9c83-f34217a6e210.png";
    let relay = Arc::new(CaptureRelay {
        path: upload_path.into(),
        uploads: uploads.clone(),
    });
    let (server, base, cookie, _, bank, pool) = bank_server_fixture_with_ai_and_relay(
        true,
        Some(Arc::new(ImageCaptureAi { turns })),
        Some(relay),
    )
    .await;
    bank.sync().await.unwrap();
    let question = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let endpoint = format!("{base}/api/v1/question-bank/practice/questions/{question}/ai");
    let client = reqwest::Client::new();
    let upload = |body: Vec<u8>| {
        client
            .post(format!("{endpoint}/attachments"))
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .header("content-type", "image/png")
            .body(body)
            .send()
    };
    let first: serde_json::Value = upload(test_png()).await.unwrap().json().await.unwrap();
    let second: serde_json::Value = upload(test_png()).await.unwrap().json().await.unwrap();
    assert!(first["id"].as_str().is_some());
    assert_ne!(first["id"], second["id"]);
    let uploads = uploads.lock().unwrap().clone();
    assert_eq!(uploads.len(), 2);
    assert_eq!(uploads[0].0, "image/png");
    assert_eq!(uploads[0].1, test_png().len());

    // More than three images, unknown IDs and expired IDs are rejected.
    let too_many = serde_json::json!({"attachments": ["a", "b", "c", "d"]});
    assert_eq!(
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&too_many)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        client
            .post(&endpoint)
            .header("cookie", &cookie)
            .header("origin", &base)
            .header("x-hyz-csrf", "qb-csrf")
            .json(&serde_json::json!({"attachments": ["unknown"]}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );

    let id = first["id"].as_str().unwrap();
    let response = client
        .post(&endpoint)
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"instruction": "看图讲题", "attachments": [id]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 202);
    let (previous, prompt, images) =
        tokio::time::timeout(std::time::Duration::from_secs(5), received.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(previous, None);
    assert!(prompt.contains("看图讲题"), "{prompt}");
    assert_eq!(images, [upload_path.to_owned()]);
    let messages: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM question_ai_messages WHERE question_id=? AND role='user'",
    )
    .bind(question)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(messages[0].contains("临时图片"), "{messages:?}");
    assert!(!messages[0].contains(upload_path));

    // A follow-up resumes the same thread with its own image.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let state: serde_json::Value = client
                .get(&endpoint)
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            if state["status"] == "complete" {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let id = second["id"].as_str().unwrap();
    let response = client
        .post(format!("{endpoint}/messages"))
        .header("cookie", &cookie)
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"message": "", "attachments": [id]}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 202);
    let (previous, prompt, images) =
        tokio::time::timeout(std::time::Duration::from_secs(5), received.recv())
            .await
            .unwrap()
            .unwrap();
    assert_eq!(previous.as_deref(), Some("test-image-thread"));
    assert!(prompt.contains("请结合本次图片继续分析"));
    assert_eq!(images, [upload_path.to_owned()]);
    server.abort();
}

#[tokio::test]
async fn codex_rate_limits_require_admin_and_same_origin() {
    use hyz_things::application::question_bank::practice::{AiReviewBackend, AiReviewTurn};
    use hyz_things::domain::question_bank::{CodexLimitWindow, CodexLimits};
    struct LimitsBackend;
    #[async_trait::async_trait]
    impl AiReviewBackend for LimitsBackend {
        async fn connect(&self, _: Option<&str>) -> Result<Box<dyn AiReviewTurn>, String> {
            Err("unexpected thread creation".into())
        }
        async fn rate_limits(&self) -> Result<CodexLimits, String> {
            Ok(CodexLimits {
                five_hour: Some(CodexLimitWindow {
                    remaining_percent: 72,
                    resets_at: Some(1234),
                }),
                week: None,
            })
        }
    }
    let (server, base, cookie, _, _, _) =
        bank_server_fixture_with_ai(false, Some(Arc::new(LimitsBackend))).await;
    let client = reqwest::Client::new();
    let url = format!("{base}/api/v1/question-bank/ai/rate-limits");
    assert_eq!(client.get(&url).send().await.unwrap().status(), 401);
    assert_eq!(
        client
            .get(&url)
            .header("cookie", &cookie)
            .header("sec-fetch-site", "cross-site")
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let response = client
        .get(&url)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["five_hour"]["remaining_percent"], 72);
    assert!(body["week"].is_null());
    assert_eq!(
        client
            .post(&url)
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    server.abort();
}

#[tokio::test]
async fn watch_login_form_accepts_same_origin_and_establishes_admin_session() {
    let (server, base, _cookie, _ports) = bank_server().await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let login_page = client.get(format!("{base}/watch")).send().await.unwrap();
    let page = login_page.text().await.unwrap();
    assert!(page.contains("id=\"watch-react-root\""));
    assert!(page.contains("data-csrf=\"qb-csrf\""));
    let response = client
        .post(format!("{base}/api/v1/auth/login"))
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"password": "Question-bank-test-password-2026"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert!(response
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("hyz_admin_session="));
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["authenticated"], true);
    server.abort();
}

#[tokio::test]
async fn watch_authenticated_entry_lists_training_modules() {
    let (server, base, cookie, _ports) = bank_server().await;
    let page = reqwest::Client::new()
        .get(format!("{base}/watch"))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains("id=\"watch-react-root\""));
    assert!(page.contains("/watch-dist/watch-app.js"));
    server.abort();
}

#[tokio::test]
async fn watch_login_rejects_foreign_origin_and_bad_csrf() {
    let (server, base, _cookie, _ports) = bank_server().await;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    for (origin, csrf) in [
        ("https://evil.example", "qb-csrf"),
        (base.as_str(), "wrong"),
    ] {
        let response = client
            .post(format!("{base}/api/v1/auth/login"))
            .header("origin", origin)
            .header("x-hyz-csrf", csrf)
            .json(&serde_json::json!({"password": "Question-bank-test-password-2026"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FORBIDDEN);
        assert!(response.headers().get("set-cookie").is_none());
    }
    server.abort();
}

#[tokio::test]
async fn watch_direct_navigation_accepts_existing_session() {
    let (server, base, cookie, _ports) = bank_server().await;
    let page = reqwest::Client::new()
        .get(format!("{base}/watch"))
        .header("cookie", cookie)
        .header("sec-fetch-site", "none")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains("id=\"watch-react-root\""));
    server.abort();
}

#[tokio::test]
async fn watch_question_bank_menu_requires_session_and_exposes_read_views() {
    let (server, base, cookie, _ports) = bank_server().await;
    let client = reqwest::Client::new();
    let denied = client
        .get(format!("{base}/watch/module"))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), reqwest::StatusCode::UNAUTHORIZED);
    for module in ["module", "drill"] {
        let response = client
            .get(format!("{base}/watch/{module}"))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let text = response.text().await.unwrap();
        assert!(text.contains("id=\"watch-react-root\""));
        assert!(text.contains("/watch-dist/watch-app.js"));
    }
    server.abort();
}

#[tokio::test]
async fn watch_favorites_list_reads_saved_question_bank_items() {
    let (server, base, cookie, _ports, bank, _) = bank_server_fixture_with_ai(true, None).await;
    bank.sync().await.unwrap();
    bank.set_favorite("019a3d8e-1b32-7a60-9c83-f34217a6e210", true)
        .await
        .unwrap();
    let response = reqwest::Client::new()
        .get(format!("{base}/watch/module/favorites"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let page = response.text().await.unwrap();
    assert!(page.contains("id=\"watch-react-root\""));
    let data = reqwest::Client::new()
        .get(format!(
            "{base}/api/v1/question-bank/practice/questions?mode=favorite"
        ))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(data.contains("示例卷"));
    assert!(data.contains("019a3d8e-1b32-7a60-9c83-f34217a6e210"));
    server.abort();
}

#[tokio::test]
async fn watch_question_detail_shows_real_question_answer_and_explanation() {
    let (server, base, cookie, _ports, bank, _) = bank_server_fixture_with_ai(true, None).await;
    bank.sync().await.unwrap();
    let response = reqwest::Client::new()
        .get(format!(
            "{base}/watch/module/question/019a3d8e-1b32-7a60-9c83-f34217a6e210"
        ))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let page = response.text().await.unwrap();
    assert!(page.contains("id=\"watch-react-root\""));
    let data = reqwest::Client::new()
        .get(format!(
            "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210"
        ))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    for text in ["题干。", "甲", "B", "秘密解析。", "共享材料。"] {
        assert!(data.contains(text), "missing {text}");
    }
    server.abort();
}

#[tokio::test]
async fn watch_question_options_are_rendered_as_markdown() {
    let (server, base, cookie, _ports, bank, _) = bank_server_fixture_with_ai(true, None).await;
    bank.sync().await.unwrap();
    let page = reqwest::Client::new()
        .get(format!(
            "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210"
        ))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains("options_markdown"));
    assert!(page.contains("甲"));
    server.abort();
}

#[tokio::test]
async fn watch_history_navigates_to_its_questions() {
    use hyz_things::domain::question_bank::{CreatePracticeRequest, PracticeMode};
    let (server, base, cookie, _ports, bank, _) = bank_server_fixture_with_ai(true, None).await;
    bank.sync().await.unwrap();
    let session = bank
        .create_practice(CreatePracticeRequest {
            mode: PracticeMode::Module,
            paper_id: None,
            module: Some("资料分析".into()),
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await
        .unwrap();
    let client = reqwest::Client::new();
    let list = client
        .get(format!("{base}/api/v1/question-bank/practice/history"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(list.contains(&session.id));
    assert!(list.contains("active"));
    let detail = client
        .get(format!("{base}/watch/module/record/{}", session.id))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(detail.contains("id=\"watch-react-root\""));
    let data = client
        .get(format!(
            "{base}/api/v1/question-bank/practice/sessions/{}",
            session.id
        ))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(data.contains("019a3d8e-1b32-7a60-9c83-f34217a6e210"));
    server.abort();
}

#[tokio::test]
async fn watch_question_shows_saved_ai_review_and_follow_up() {
    let (server, base, cookie, _ports, bank, pool) = bank_server_fixture_with_ai(true, None).await;
    bank.sync().await.unwrap();
    let id = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    let fingerprint = bank.question_ai_locator(id).await.unwrap().stem_fingerprint;
    sqlx::query("INSERT INTO question_ai_reviews(question_id,stem_fingerprint,thread_id,status,error,updated_at) VALUES(?,?,?, 'complete',NULL,1)")
        .bind(id).bind(&fingerprint).bind("thread").execute(&pool).await.unwrap();
    for (role, content) in [
        ("assistant", "**AI 解题说明**"),
        ("user", "为什么？"),
        ("assistant", "因为选项 B"),
    ] {
        sqlx::query("INSERT INTO question_ai_messages(question_id,stem_fingerprint,role,content,created_at) VALUES(?,?,?,?,2)")
            .bind(id).bind(&fingerprint).bind(role).bind(content).execute(&pool).await.unwrap();
    }
    let page = reqwest::Client::new()
        .get(format!(
            "{base}/api/v1/question-bank/practice/questions/{id}/ai"
        ))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    for text in ["**AI 解题说明**", "为什么？", "因为选项 B"] {
        assert!(page.contains(text), "missing {text}");
    }
    server.abort();
}

#[tokio::test]
async fn watch_module_history_includes_favorite_practice_sessions() {
    use hyz_things::domain::question_bank::{CreatePracticeRequest, PracticeMode};
    let (server, base, cookie, _ports, bank, _) = bank_server_fixture_with_ai(true, None).await;
    bank.sync().await.unwrap();
    bank.set_favorite("019a3d8e-1b32-7a60-9c83-f34217a6e210", true)
        .await
        .unwrap();
    let session = bank
        .create_practice(CreatePracticeRequest {
            mode: PracticeMode::Favorite,
            paper_id: None,
            module: None,
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await
        .unwrap();
    let client = reqwest::Client::new();
    let list = client
        .get(format!("{base}/api/v1/question-bank/practice/history"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(list.contains(&session.id));
    let record = client
        .get(format!("{base}/watch/module/record/{}", session.id))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(record.status(), reqwest::StatusCode::OK);
    server.abort();
}

#[tokio::test]
async fn watch_bad_password_returns_readable_error_without_cookie() {
    let (server, base, _cookie, _ports) = bank_server().await;
    let response = reqwest::Client::new()
        .post(format!("{base}/api/v1/auth/login"))
        .header("origin", &base)
        .header("x-hyz-csrf", "qb-csrf")
        .json(&serde_json::json!({"password": "incorrect"}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
    assert!(response.headers().get("set-cookie").is_none());
    assert!(response.text().await.unwrap().contains("error"));
    server.abort();
}

struct WatchImageBank;
#[async_trait]
impl QuestionBankSourcePort for WatchImageBank {
    async fn scan(&self, _: Vec<IndexedPaper>) -> Result<BankSnapshot, BankError> {
        let name = format!("{}.png", "a".repeat(64));
        let source = PAPER.replace(
            "题干。",
            &format!("题干。\n\n![示意图](hyz-bank-asset:{name})"),
        );
        Ok(BankSnapshot {
            papers: vec![IndexedPaper::new(
                "papers/a.md".into(),
                "image-hash".into(),
                parse(&source).unwrap(),
            )],
            generated_ids: 0,
        })
    }
    async fn load(&self, _: IndexedPaper) -> Result<Document, BankError> {
        let name = format!("{}.png", "a".repeat(64));
        Ok(parse(&PAPER.replace(
            "题干。",
            &format!("题干。\n\n![示意图](hyz-bank-asset:{name})"),
        ))
        .unwrap())
    }
    async fn asset(&self, name: String) -> Result<BankAsset, BankError> {
        if name == format!("{}.png", "a".repeat(64)) {
            Ok(BankAsset {
                content_type: "image/png",
                contents: vec![
                    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0,
                    0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156,
                    99, 0, 1, 0, 0, 5, 0, 1, 13, 10, 45, 180, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
                    96, 130,
                ],
            })
        } else {
            Err(BankError::NotFound)
        }
    }
}

#[derive(Default)]
struct WatchImageRepository(Mutex<Vec<IndexedPaper>>);
#[async_trait]
impl QuestionBankRepositoryPort for WatchImageRepository {
    async fn list(&self) -> Result<Vec<IndexedPaper>, BankError> {
        Ok(self.0.lock().unwrap().clone())
    }
    async fn apply(&self, papers: Vec<IndexedPaper>) -> Result<(), BankError> {
        *self.0.lock().unwrap() = papers;
        Ok(())
    }
    async fn indexed_paper(&self, id: &str) -> Result<IndexedPaper, BankError> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find(|paper| paper.summary.id == id)
            .cloned()
            .ok_or(BankError::NotFound)
    }
    async fn question_contents(
        &self,
        ids: &[String],
    ) -> Result<Vec<hyz_things::application::question_bank::PracticeContent>, BankError> {
        let papers = self.0.lock().unwrap();
        Ok(papers
            .iter()
            .flat_map(|paper| {
                paper
                    .content
                    .questions
                    .iter()
                    .filter(|question| ids.contains(&question.id))
                    .map(
                        |question| hyz_things::application::question_bank::PracticeContent {
                            paper_id: paper.summary.id.clone(),
                            paper_title: paper.summary.title.clone(),
                            source_hash: paper.hash.clone(),
                            active: true,
                            question: question.clone(),
                            materials: paper.content.materials.clone(),
                        },
                    )
            })
            .collect())
    }
}

#[tokio::test]
async fn watch_question_images_load_through_authenticated_asset_route() {
    use hyz_things::{
        adapters::inbound::http::{app_with_admin_control_at_address, with_question_bank},
        application::{admin::AdminApplication, status::PortalStatus},
        domain::admin::{AdminLoginRequest, AdminPasswordChangeRequest, SecretString},
    };
    let auth = Arc::new(AuthPorts::default());
    let admin =
        Arc::new(AdminApplication::initialize(auth.clone(), auth.clone(), auth.clone()).unwrap());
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
                new_password: SecretString::new("Question-bank-test-password-2026"),
            },
        )
        .unwrap();
    let repo = Arc::new(WatchImageRepository::default());
    let bank = Arc::new(QuestionBankApplication::new(Arc::new(WatchImageBank), repo));
    bank.sync().await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = with_question_bank(
        app_with_admin_control_at_address(
            PortalStatus::new(auth.clone()),
            auth,
            admin,
            "csrf".into(),
            address.ip().to_string().parse().unwrap(),
            address.port(),
        ),
        Some(bank),
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let base = format!("http://{address}");
    let cookie = format!("hyz_admin_session={}", session.expose());
    let client = reqwest::Client::new();
    let page = client
        .get(format!(
            "{base}/api/v1/question-bank/practice/questions/019a3d8e-1b32-7a60-9c83-f34217a6e210"
        ))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let asset = format!("/api/v1/question-bank/assets/{}.png", "a".repeat(64));
    assert!(page.contains(&format!("hyz-bank-asset:{}.png", "a".repeat(64))));
    assert_eq!(
        client
            .get(format!("{base}{asset}"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::UNAUTHORIZED
    );
    let image = client
        .get(format!("{base}{asset}"))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(image.status(), reqwest::StatusCode::OK);
    assert_eq!(image.headers()["content-type"], "image/png");
    assert_eq!(&image.bytes().await.unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    server.abort();
}

#[tokio::test]
async fn watch_reads_do_not_modify_study_data_and_reject_cross_site_requests() {
    let (server, base, cookie, _ports, bank, _) = bank_server_fixture_with_ai(true, None).await;
    bank.sync().await.unwrap();
    let id = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    bank.set_favorite(id, true).await.unwrap();
    let before = bank.data_version().await.unwrap();
    let client = reqwest::Client::new();
    for path in [
        "/watch/module/favorites".to_owned(),
        format!("/watch/module/question/{id}"),
    ] {
        assert_eq!(
            client
                .get(format!("{base}{path}"))
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .status(),
            reqwest::StatusCode::OK
        );
        assert_eq!(
            client
                .get(format!("{base}{path}"))
                .header("cookie", &cookie)
                .header("sec-fetch-site", "cross-site")
                .send()
                .await
                .unwrap()
                .status(),
            reqwest::StatusCode::FORBIDDEN
        );
    }
    assert_eq!(before, bank.data_version().await.unwrap());
    assert!(bank.favorite(id).await.unwrap().favorite);
    server.abort();
}

#[tokio::test]
async fn watch_reports_unavailable_ai_service_instead_of_an_empty_list() {
    let (server, base, cookie, _ports) = bank_server().await;
    let response = reqwest::Client::new()
        .get(format!("{base}/api/v1/study/data-analysis/history"))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    assert!(!response.text().await.unwrap().is_empty());
    server.abort();
}

#[tokio::test]
async fn watch_wrong_list_reads_actual_incorrect_attempts() {
    use hyz_things::domain::question_bank::{CreatePracticeRequest, PracticeMode};
    let (server, base, cookie, _ports, bank, _) = bank_server_fixture_with_ai(true, None).await;
    bank.sync().await.unwrap();
    let session = bank
        .create_practice(CreatePracticeRequest {
            mode: PracticeMode::Module,
            paper_id: None,
            module: Some("资料分析".into()),
            category: None,
            collection_id: None,
            filters: Default::default(),
        })
        .await
        .unwrap();
    let id = "019a3d8e-1b32-7a60-9c83-f34217a6e210";
    bank.save_practice_answer(&session.id, id, vec!["A".into()])
        .await
        .unwrap();
    bank.submit_practice(&session.id).await.unwrap();
    let page = reqwest::Client::new()
        .get(format!(
            "{base}/api/v1/question-bank/practice/questions?mode=wrong"
        ))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains(id));
    assert!(page.contains("示例卷"));
    server.abort();
}

#[tokio::test]
async fn legacy_watch_script_and_login_endpoints_are_not_exposed() {
    let (server, base, cookie, _ports) = bank_server().await;
    let client = reqwest::Client::new();
    for path in [
        "/watch/ai.js",
        "/watch/math.js",
        "/watch/question-ai.js",
        "/watch/swipe.js",
    ] {
        let response = client
            .get(format!("{base}{path}"))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND, "{path}");
    }
    let response = client
        .post(format!("{base}/watch/login"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::METHOD_NOT_ALLOWED);
    server.abort();
}
