#![cfg(feature = "e2e")]

use async_trait::async_trait;
use axum::{
    extract::{DefaultBodyLimit, State},
    routing::{get, put},
    Json, Router,
};
use hyz_contract::router::{ControlOperation, ControlProxyMode, ControlResult};
use hyz_things::{
    adapters::inbound::http::{
        app_with_loopback_runtime_frontend_and_flashcards, with_ai_practice,
        with_ai_practice_agent, with_favorite_flashcards, with_question_bank,
        with_question_bank_ai, with_training_time,
    },
    adapters::outbound::{
        data_analysis::DataAnalysisService,
        favorite_flashcard_source::FilesystemFavoriteFlashcardWriter,
        flashcard_source::FilesystemFlashcardSource, flashcard_sqlite::SqliteFlashcardRepository,
        logic_judgment::LogicJudgmentService, quantitative_relations::QuantitativeRelationsService,
        question_bank_ai::QuestionBankAiService,
        question_bank_sqlite::SqliteQuestionBankRepository, training_time::TrainingTimeService,
    },
    application::{
        admin::AdminApplication,
        camera::{CameraApplication, CameraControlPort, CameraError, CameraSession},
        favorite_flashcard_ports::{FavoriteMountIdentity, FavoriteMountObservationPort},
        favorite_flashcards::FavoriteFlashcardApplication,
        flashcards::{FlashcardApplication, FlashcardError},
        logic_judgment::LogicJudgmentPort,
        ports::{
            AdminCredentialStorePort, AdminRandomPort, ClockPort, InstalledAppsPort, PlatformError,
            PortalControlError, PortalControlHandler,
        },
        quantitative_relations::QuantitativeRelationsPort,
        question_bank::{
            document::{self, Document},
            practice::{
                AiAttachmentRelay, AiReviewBackend, AiReviewEventSink, AiReviewProgress,
                AiReviewTurn,
            },
            BankAsset, BankError, BankSnapshot, IndexedPaper, QuestionBankApplication,
            QuestionBankSourcePort,
        },
        status::PortalStatus,
    },
    domain::{
        admin::AdminCredential,
        apps::InstalledApp,
        camera::{
            CameraAccessScope, CameraPipelineState, CameraRotation, CameraStatus,
            CameraStreamPreset, CameraStreamProfile,
        },
        device_policy::{
            DevicePolicyConfigV1, DevicePolicySnapshot, DeviceRoutePolicy, LanClientObservation,
        },
        network_config::{
            NetworkConfigSummary, PendingNetworkConfigSummary, WifiCountry, WifiSsid,
        },
        panel::{
            DisplayStatus, PanelSnapshot, ProxyDelayResult, ProxyGroup, ProxyGroupKind, ProxyOption,
        },
        status::{
            Component, ComponentState, InterfaceStats, LanTunEffective, LanTunStatus, LinkState,
            LocalSystemProxyEffective, LocalSystemProxyStatus, MihomoCoreStatus,
            ProxyResourceState, ProxyStatus, RouterStatus, SnapshotState, StatusSnapshot,
            SystemStats, TailscaleConnectionStatus, TailscaleConnectionType,
            TailscaleRouteApproval, TailscaleStatus, UplinkId, UplinkStatus,
        },
        subscription::{SubscriptionSummary, SubscriptionSummaryState},
        tailscale::{
            TailscaleBackendState, TailscaleLoginUrl, TailscaleMode, TailscalePeer,
            TailscalePeerConnection, TailscalePeerSnapshot,
        },
        wifi::WifiScanEntry,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    env,
    error::Error,
    fs,
    io::Write,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
};

const QUESTION_BANK_FIXTURE: &str = r#"---
schema: hyz-paper/v1
title: 行测真题训练端到端样卷
year: 2008
region: 国考
variant: 统考
---
<!-- hyz-paper-id: 019a3d8c-7f23-7b6e-927d-3c951851d3a2 -->
# 样卷
## Material M1
<!-- hyz-material-id: 019a3d8d-4a21-739a-8b15-7c54e259b610 -->
两道题共用材料。
## Question 26
<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e210 -->
```yaml
module: 资料分析
category: 比重
topics: [现期比重, 原卷模块]
materials: [M1]
```
### Stem
材料中的正确选项是什么？
### Options
- A. 错误项
- B. 正确项
- C. 干扰项
- D. 其他项
### Answer
B
### Explanation
原始解析：B 是正确项。
## Question 27
<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e211 -->
```yaml
module: 资料分析
category: 增长
topics: [共用材料]
materials: [M1]
```
### Stem
第二道题答案？
### Options
- A. 甲
- B. 乙
- C. 丙
- D. 丁
### Answer
C
### Explanation
第二题解析。
## Question 28
<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e212 -->
```yaml
module: 图形推理
category: 图形推理
topics: [模块别名兼容]
materials: []
```
### Stem
这是一道判断推理题。
### Options
- A. 对
- B. 错
### Answer
A
### Explanation
判断推理解析。
"#;

const QUESTION_BANK_SECOND_FIXTURE: &str = r#"---
schema: hyz-paper/v1
title: 第二份跨卷模块练习卷
year: 2018
region: 广东
variant: 省考
---
<!-- hyz-paper-id: 019a3d8c-7f23-7b6e-927d-3c951851d3a3 -->
# 第二份试卷
## Question 12
<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e213 -->
```yaml
module: 资料分析
category: 比重
topics: [跨卷来源]
materials: []
```
### Stem
第二份试卷的比重题。
### Options
- A. 甲
- B. 乙
- C. 丙
- D. 丁
### Answer
D
### Explanation
跨卷第二题解析。
"#;

fn duplicate_fixture() -> String {
    QUESTION_BANK_FIXTURE
        .replace("year: 2008", "year: 2019")
        .replace("region: 国考", "region: 湖南")
        .replace("行测真题训练端到端样卷", "湖南跨省同题卷")
        .replace(
            "019a3d8c-7f23-7b6e-927d-3c951851d3a2",
            "019a3d8c-7f23-7b6e-927d-3c951851d3a4",
        )
        .replace(
            "019a3d8d-4a21-739a-8b15-7c54e259b610",
            "019a3d8d-4a21-739a-8b15-7c54e259b611",
        )
        .replace(
            "019a3d8e-1b32-7a60-9c83-f34217a6e210",
            "019a3d8e-1b32-7a60-9c83-f34217a6e220",
        )
        .replace(
            "019a3d8e-1b32-7a60-9c83-f34217a6e211",
            "019a3d8e-1b32-7a60-9c83-f34217a6e221",
        )
        .replace(
            "019a3d8e-1b32-7a60-9c83-f34217a6e212",
            "019a3d8e-1b32-7a60-9c83-f34217a6e222",
        )
}

const QUESTION_BANK_DRILL_FIXTURE: &str = r#"---
schema: hyz-paper/v1
title: 方程关系
year: 2026
region: 专项
variant: 数量关系
role: primary
kind: drill
collection_id: xiaop-2026-shuliang
collection_title: 小P 2026 数量关系讲义
---
<!-- hyz-paper-id: 019a3d8c-7f23-7b6e-927d-3c951851d3a5 -->
# 方程关系
## Question 1
<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e230 -->
```yaml
module: 数量关系
category: 方程关系
```
### Stem
专项样卷第一题。
### Options
- A. 甲
- B. 乙
- C. 丙
- D. 丁
### Answer
B
### Explanation
专项解析。
## Question 2
<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e231 -->
```yaml
module: 数量关系
category: 方程关系
```
### Stem
专项样卷第二题，暂无答案。

![配图](../../assets/431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460.png)

### Options
- A. 甲
- B. 乙
- C. 丙
- D. 丁
### Answer

"#;

const QUESTION_BANK_SHENLUN_FIXTURE: &str = r#"---
schema: hyz-paper/v2
kind: exam
subject: shenlun
title: 申论 OCR 端到端样卷
year: 2025
region: 国考
variant: 地市级
role: primary
---

<!-- hyz-paper-id: 019a3d8c-7f23-7b6e-927d-3c951851d3a6 -->

# 申论 OCR 端到端样卷

## Material M1

<!-- hyz-material-id: 019a3d8d-4a21-739a-8b15-7c54e259b612 -->
基层治理需要明确责任，完善公共服务。

## Question 1

<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e250 -->
```yaml
answer_type: subjective
grading_mode: ai
question_type: summary
max_score: 20
materials: [M1]
```
### Stem
请概括基层治理的要求。
### Options
### Answer
### Reference Answer
压实基层责任，完善公共服务。
### Explanation
本题依据给定材料概括基层治理要求。

## Question 2

<!-- hyz-question-id: 019a3d8e-1b32-7a60-9c83-f34217a6e251 -->
```yaml
answer_type: subjective
grading_mode: ai
question_type: measures
max_score: 20
materials: [M1]
```
### Stem
请提出优化基层服务的对策。
### Options
### Answer
### Reference Answer
健全服务机制，提升基层治理效能。
### Explanation
本题依据给定材料提出可行对策。
"#;

const E2E_IMAGE_NAME: &str = "431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460.png";
const E2E_IMAGE: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4, 0,
    0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 100, 248, 15, 0, 1, 5, 1, 1,
    39, 24, 227, 102, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];
const E2E_WATCH_IMAGE_NAME: &str =
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.png";
const E2E_WATCH_IMAGE: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 1, 64, 0, 0, 0, 180, 8, 2,
    0, 0, 0, 106, 134, 98, 70, 0, 0, 2, 25, 73, 68, 65, 84, 120, 218, 237, 211, 65, 13, 0, 32, 12,
    4, 65, 172, 33, 3, 137, 24, 227, 137, 5, 176, 208, 15, 36, 133, 185, 140, 130, 54, 91, 150,
    153, 165, 93, 113, 2, 51, 1, 155, 153, 128, 205, 76, 192, 102, 2, 54, 51, 1, 155, 153, 128,
    205, 76, 192, 102, 2, 54, 51, 1, 155, 153, 128, 205, 4, 108, 102, 2, 54, 51, 1, 155, 153, 128,
    205, 4, 108, 102, 2, 54, 51, 1, 155, 153, 128, 205, 4, 108, 102, 2, 54, 51, 1, 155, 9, 216,
    204, 190, 12, 184, 213, 14, 4, 9, 24, 4, 44, 96, 16, 176, 128, 65, 192, 32, 96, 1, 131, 128, 5,
    12, 2, 6, 4, 12, 2, 22, 48, 8, 88, 192, 32, 96, 16, 176, 128, 65, 192, 2, 6, 1, 3, 2, 6, 1, 11,
    24, 4, 44, 96, 16, 48, 32, 96, 16, 176, 128, 65, 192, 2, 6, 1, 131, 128, 5, 12, 2, 22, 48, 8,
    24, 16, 48, 8, 88, 192, 32, 96, 1, 131, 128, 1, 1, 131, 128, 5, 12, 2, 22, 48, 8, 24, 4, 44,
    96, 16, 176, 128, 65, 192, 128, 128, 65, 192, 2, 6, 1, 11, 24, 222, 12, 216, 204, 238, 79, 192,
    102, 2, 54, 51, 1, 155, 153, 128, 205, 4, 108, 102, 2, 54, 51, 1, 155, 217, 201, 128, 199, 4,
    162, 4, 12, 2, 22, 48, 8, 88, 192, 32, 96, 16, 176, 128, 65, 192, 2, 6, 1, 3, 2, 6, 1, 11, 24,
    4, 44, 96, 16, 48, 8, 88, 192, 32, 96, 1, 131, 128, 1, 1, 131, 128, 5, 12, 2, 22, 48, 8, 24,
    16, 48, 8, 88, 192, 32, 96, 1, 131, 128, 65, 192, 2, 6, 1, 11, 24, 4, 12, 8, 24, 4, 44, 96, 16,
    176, 128, 65, 192, 128, 128, 65, 192, 2, 6, 1, 11, 24, 4, 12, 2, 22, 48, 8, 88, 192, 32, 96,
    64, 192, 32, 96, 1, 131, 128, 5, 12, 2, 6, 1, 11, 24, 4, 44, 96, 16, 176, 151, 128, 128, 65,
    192, 2, 6, 1, 11, 24, 4, 12, 8, 24, 4, 44, 96, 16, 176, 128, 65, 192, 32, 96, 1, 131, 128, 5,
    12, 2, 6, 4, 12, 2, 22, 48, 8, 88, 192, 32, 96, 64, 192, 32, 96, 1, 131, 128, 5, 12, 2, 6, 1,
    11, 24, 4, 44, 96, 16, 48, 32, 96, 16, 176, 128, 65, 192, 2, 6, 1, 3, 2, 6, 1, 11, 24, 4, 44,
    96, 16, 48, 8, 88, 192, 32, 96, 1, 131, 128, 1, 1, 131, 128, 5, 12, 2, 22, 48, 8, 24, 4, 44,
    96, 16, 176, 128, 65, 192, 190, 2, 121, 3, 54, 179, 251, 19, 176, 153, 128, 205, 76, 192, 102,
    38, 96, 51, 1, 155, 153, 128, 205, 76, 192, 102, 38, 96, 51, 1, 155, 153, 128, 205, 76, 192,
    102, 2, 54, 51, 1, 155, 153, 128, 205, 76, 192, 102, 2, 54, 51, 1, 155, 153, 128, 205, 76, 192,
    102, 2, 54, 51, 1, 155, 153, 128, 205, 4, 108, 102, 169, 182, 1, 29, 124, 121, 185, 207, 63,
    76, 175, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

#[derive(Clone, Debug, Serialize)]
struct FixtureAiUploadObservation {
    media_type: String,
    bytes: Vec<u8>,
}

#[derive(Clone)]
struct FixturePracticeBackend {
    prompts: Arc<Mutex<Vec<String>>>,
}
struct FixturePracticeTurn {
    prompts: Arc<Mutex<Vec<String>>>,
}
#[async_trait]
impl AiReviewBackend for FixturePracticeBackend {
    async fn connect(
        &self,
        _previous_thread: Option<&str>,
    ) -> Result<Box<dyn AiReviewTurn>, String> {
        Ok(Box::new(FixturePracticeTurn {
            prompts: self.prompts.clone(),
        }))
    }
}
#[async_trait]
impl AiReviewTurn for FixturePracticeTurn {
    fn thread_id(&self) -> &str {
        "fixture-practice-thread"
    }
    async fn turn(
        &mut self,
        prompt: &str,
        _images: &[String],
        _cancel: tokio::sync::watch::Sender<bool>,
    ) -> Result<String, String> {
        self.prompts
            .lock()
            .map_err(|_| "fixture prompt lock failed")?
            .push(prompt.to_owned());
        Ok(PRACTICE_FIXTURE_AI_REPLY.into())
    }
    async fn turn_stream(
        &mut self,
        prompt: &str,
        images: &[String],
        cancel: tokio::sync::watch::Sender<bool>,
        sink: AiReviewEventSink,
    ) -> Result<String, String> {
        if prompt.contains("阻塞模式") {
            self.prompts
                .lock()
                .map_err(|_| "fixture prompt lock failed")?
                .push(prompt.to_owned());
            sink(AiReviewProgress::TextDelta {
                item_id: "fixture-message".into(),
                text: "已开始解题。".into(),
            })
            .await?;
            let mut receiver = cancel.subscribe();
            receiver
                .wait_for(|value| *value)
                .await
                .map_err(|_| "fixture cancellation channel closed")?;
            return Err("fixture stopped".into());
        }
        sink(AiReviewProgress::ToolStarted {
            item_id: "fixture-tool".into(),
            tool: "command".into(),
            details: serde_json::json!({"command":"rg 卡片 --files"}),
        })
        .await?;
        sink(AiReviewProgress::ToolFinished {
            item_id: "fixture-tool".into(),
            tool: "command".into(),
            status: "completed".into(),
            details: serde_json::json!({}),
        })
        .await?;
        sink(AiReviewProgress::TextDelta {
            item_id: "fixture-message".into(),
            text: "按当前方法卡求解。".into(),
        })
        .await?;
        self.turn(prompt, images, cancel).await
    }
}

struct FixtureAiAttachmentRelay {
    observation: Arc<Mutex<Option<FixtureAiUploadObservation>>>,
}

#[async_trait]
impl AiAttachmentRelay for FixtureAiAttachmentRelay {
    async fn upload(&self, media_type: &str, bytes: &[u8]) -> Result<String, String> {
        let extension = match media_type {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            _ => return Err("unsupported fixture image type".to_owned()),
        };
        *self
            .observation
            .lock()
            .map_err(|_| "fixture image observation lock is poisoned".to_owned())? =
            Some(FixtureAiUploadObservation {
                media_type: media_type.to_owned(),
                bytes: bytes.to_vec(),
            });
        Ok(format!("/fixture/ai-uploads/e2e-upload.{extension}"))
    }
}

struct QuestionBankFixture;

#[async_trait]
impl QuestionBankSourcePort for QuestionBankFixture {
    async fn scan(&self, _known: Vec<IndexedPaper>) -> Result<BankSnapshot, BankError> {
        let mut papers = vec![
            IndexedPaper::new(
                "papers/e2e.md".into(),
                "e2e-test-hash".into(),
                document::parse(QUESTION_BANK_FIXTURE).map_err(|_| BankError::Invalid)?,
            ),
            IndexedPaper::new(
                "papers/second.md".into(),
                "e2e-second-hash".into(),
                document::parse(QUESTION_BANK_SECOND_FIXTURE).map_err(|_| BankError::Invalid)?,
            ),
            IndexedPaper::new(
                "papers/duplicate.md".into(),
                "e2e-duplicate-hash".into(),
                document::parse(&duplicate_fixture()).map_err(|_| BankError::Invalid)?,
            ),
            IndexedPaper::new(
                "collections/xiaop-2026-shuliang/01.md".into(),
                "e2e-drill-hash".into(),
                document::parse(QUESTION_BANK_DRILL_FIXTURE).map_err(|_| BankError::Invalid)?,
            ),
        ];
        if env::var_os("HYZ_THINGS_E2E_SHENLUN_UPLOAD_FIXTURE").is_some() {
            papers.push(IndexedPaper::new(
                "papers/shenlun-e2e.md".into(),
                "e2e-shenlun-hash".into(),
                document::parse(QUESTION_BANK_SHENLUN_FIXTURE).map_err(|_| BankError::Invalid)?,
            ));
        }
        Ok(BankSnapshot {
            papers,
            generated_ids: 0,
        })
    }
    async fn load(&self, paper: IndexedPaper) -> Result<Document, BankError> {
        if paper.summary.id == "019a3d8c-7f23-7b6e-927d-3c951851d3a6" {
            return document::parse(QUESTION_BANK_SHENLUN_FIXTURE).map_err(|_| BankError::Invalid);
        }
        if paper.summary.id == "019a3d8c-7f23-7b6e-927d-3c951851d3a4" {
            return document::parse(&duplicate_fixture()).map_err(|_| BankError::Invalid);
        }
        if paper.summary.id == "019a3d8c-7f23-7b6e-927d-3c951851d3a5" {
            return document::parse(QUESTION_BANK_DRILL_FIXTURE).map_err(|_| BankError::Invalid);
        }
        let markdown = if paper.summary.id == "019a3d8c-7f23-7b6e-927d-3c951851d3a3" {
            QUESTION_BANK_SECOND_FIXTURE
        } else {
            QUESTION_BANK_FIXTURE
        };
        document::parse(markdown).map_err(|_| BankError::Invalid)
    }
    async fn asset(&self, name: String) -> Result<BankAsset, BankError> {
        if name == E2E_IMAGE_NAME {
            return Ok(BankAsset {
                contents: E2E_IMAGE.to_vec(),
                content_type: "image/png",
            });
        }
        if name == E2E_WATCH_IMAGE_NAME {
            return Ok(BankAsset {
                contents: E2E_WATCH_IMAGE.to_vec(),
                content_type: "image/png",
            });
        }
        Err(BankError::NotFound)
    }
}

const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
const CSRF_TOKEN: &str = "hyz-things-e2e-csrf";
const AP_CONFIRM_TIMEOUT_SECS: u64 = 120;
const NETWORK_CONFIG_VERSION: u8 = 1;
const MAX_FRONTEND_TAR_BYTES: u64 = 64 * 1024 * 1024;
const MAX_HARNESS_JSON_BYTES: usize = 256 * 1024;
const USAGE: &str =
    "Usage: router-web-e2e <frontend.tar> [web-port] [harness-control-port]\nPorts default to 0 (ephemeral) and always bind 127.0.0.1.";

type HarnessResult<T> = Result<T, String>;

struct HarnessControlError {
    code: &'static str,
    message: String,
}

impl HarnessControlError {
    fn generic(message: impl Into<String>) -> Self {
        Self {
            code: "harness_operation_failed",
            message: message.into(),
        }
    }

    fn device_policy_generation_conflict() -> Self {
        Self {
            code: "device_policy_generation_conflict",
            message: "device policy generation conflict".to_owned(),
        }
    }
}

impl From<String> for HarnessControlError {
    fn from(message: String) -> Self {
        Self::generic(message)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HarnessProxyFailures {
    lan_tun: bool,
    local_system_proxy: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HarnessCameraState {
    status: CameraStatus,
    create_count: u64,
    close_count: u64,
    last_offer_sdp: Option<String>,
    sessions: Vec<String>,
}

impl Default for HarnessCameraState {
    fn default() -> Self {
        Self {
            status: CameraStatus {
                available: true,
                pipeline: CameraPipelineState::Stopped,
                active_sessions: 0,
                profile: CameraStreamProfile {
                    codec: "h264".to_owned(),
                    width: 3840,
                    height: 2160,
                    fps: 30,
                    bitrate_bps: 20_000_000,
                    rotation: CameraRotation::Deg0,
                },
                access: hyz_things::domain::camera::CameraAccessKind::Lan,
                error_category: None,
                audio: Some(hyz_things::domain::camera::CameraAudioStatus {
                    supported: true,
                    volume_percent: hyz_things::domain::camera::DEFAULT_SPEAKER_VOLUME_PERCENT,
                }),
            },
            create_count: 0,
            close_count: 0,
            last_offer_sdp: None,
            sessions: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HarnessState {
    observed_at_unix_ms: u64,
    router: Component<RouterStatus>,
    proxy: Component<ProxyStatus>,
    tailscale: Component<TailscaleStatus>,
    tailscale_peers: TailscalePeerSnapshot,
    tailscale_peers_failure: bool,
    system: Component<SystemStats>,
    camera: HarnessCameraState,
    panel: PanelSnapshot,
    network: NetworkConfigSummary,
    pending_network: Option<PendingNetworkConfigSummary>,
    pending_network_applied: bool,
    scan_entries: Vec<WifiScanEntry>,
    subscription: SubscriptionSummary,
    device_policies: DevicePolicySnapshot,
    proxy_failures: HarnessProxyFailures,
    installed_apps: Vec<InstalledApp>,
}

impl Default for HarnessState {
    fn default() -> Self {
        let proxy_groups = vec![ProxyGroup {
            name: "自动选择".to_owned(),
            kind: ProxyGroupKind::Selector,
            selectable: true,
            selected: Some("东京".to_owned()),
            options: vec![
                ProxyOption {
                    name: "东京".to_owned(),
                    region: Some("日本".to_owned()),
                    delay_ms: Some(42),
                    alive: Some(true),
                },
                ProxyOption {
                    name: "新加坡".to_owned(),
                    region: Some("新加坡".to_owned()),
                    delay_ms: Some(68),
                    alive: Some(true),
                },
            ],
        }];
        Self {
            observed_at_unix_ms: 1_786_406_400_000,
            router: Component::available(RouterStatus {
                sta_state: Some(LinkState::Up),
                sta_ssid: Some("E2E-Upstream".to_owned()),
                sta_address: Some("192.0.2.10/24".to_owned()),
                sta_signal_dbm: Some(-48),
                default_route_present: Some(true),
                default_route_metric: Some(600),
                ap_state: Some(LinkState::Up),
                ap_client_count: Some(1),
                lan_present: Some(true),
                lan_address: Some("192.168.8.1/24".to_owned()),
                ap_attached_to_lan: Some(true),
                ipv4_forwarding: Some(true),
                masquerade_enabled: Some(true),
                ethernet: Some(UplinkStatus {
                    link_up: Some(true),
                    session_up: Some(true),
                    address_present: Some(true),
                    address: Some("192.0.2.20/24".to_owned()),
                    default_route_present: Some(true),
                    default_route_metric: Some(100),
                    gateway: Some(Ipv4Addr::new(192, 0, 2, 1)),
                    resolver_present: Some(true),
                }),
                wifi: Some(UplinkStatus {
                    link_up: Some(true),
                    session_up: Some(true),
                    address_present: Some(true),
                    address: Some("192.0.2.10/24".to_owned()),
                    default_route_present: Some(true),
                    default_route_metric: Some(600),
                    gateway: Some(Ipv4Addr::new(192, 0, 2, 1)),
                    resolver_present: Some(true),
                }),
                active_uplink: Some(UplinkId::Ethernet),
                ..RouterStatus::default()
            }),
            proxy: Component::available(ProxyStatus {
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
                    ordinary_nat_fallback: Some(true),
                },
                local_system_proxy: LocalSystemProxyStatus {
                    desired: Some(false),
                    effective: LocalSystemProxyEffective::Disabled,
                },
            }),
            tailscale: Component::available(TailscaleStatus {
                desired_mode: Some(TailscaleMode::Disabled),
                effective_mode: Some(TailscaleMode::Disabled),
                backend_state: TailscaleBackendState::Stopped,
                authenticated: Some(true),
                ipv4: None,
                route_advertised: Some(false),
                local_firewall_ready: Some(false),
                route_approval: TailscaleRouteApproval::UnknownExternalApprovalRequired,
                connection: TailscaleConnectionStatus {
                    kind: TailscaleConnectionType::Unknown,
                    derp_region: None,
                },
                error_category: None,
            }),
            tailscale_peers: TailscalePeerSnapshot::new_with_self(
                Some(
                    TailscalePeer::with_details(
                        "hyz-router",
                        Ipv4Addr::new(100, 64, 0, 7),
                        true,
                        Some("linux".to_owned()),
                        Some(true),
                        Some(TailscalePeerConnection::Direct {
                            address: "192.168.1.3:41641".parse().unwrap(),
                        }),
                        None,
                        Some(1_024),
                        Some(2_048),
                    )
                    .unwrap(),
                ),
                vec![
                    TailscalePeer::with_details(
                        "laptop",
                        Ipv4Addr::new(100, 64, 0, 8),
                        true,
                        Some("linux".to_owned()),
                        Some(true),
                        Some(TailscalePeerConnection::Direct {
                            address: "192.168.1.3:41641".parse().unwrap(),
                        }),
                        None,
                        Some(789),
                        Some(1_234),
                    )
                    .unwrap(),
                    TailscalePeer::with_details(
                        "hyz-iphone",
                        Ipv4Addr::new(100, 64, 0, 10),
                        true,
                        Some("iOS".to_owned()),
                        Some(true),
                        Some(TailscalePeerConnection::Relay {
                            region: "sfo".to_owned(),
                        }),
                        None,
                        Some(2_727_352),
                        Some(446_096),
                    )
                    .unwrap(),
                    TailscalePeer::with_details(
                        "tablet",
                        Ipv4Addr::new(100, 64, 0, 9),
                        false,
                        Some("android".to_owned()),
                        Some(false),
                        None,
                        Some(1_786_320_000_000),
                        Some(0),
                        Some(0),
                    )
                    .unwrap(),
                ],
            )
            .unwrap(),
            tailscale_peers_failure: false,
            system: Component::available(SystemStats {
                uptime_seconds: Some(3_600),
                cpu_temperature_millidegrees: Some(46_000),
                cpu_usage_percent: Some(18),
                memory_total_bytes: Some(4 * 1024 * 1024 * 1024),
                memory_available_bytes: Some(2 * 1024 * 1024 * 1024),
                interfaces: vec![
                    InterfaceStats {
                        name: "eth0".to_owned(),
                        rx_bytes: 23_456_789,
                        tx_bytes: 4_567_890,
                    },
                    InterfaceStats {
                        name: "wlan0".to_owned(),
                        rx_bytes: 12_345_678,
                        tx_bytes: 2_345_678,
                    },
                ],
            }),
            camera: HarnessCameraState::default(),
            panel: PanelSnapshot {
                display: Component::available(DisplayStatus {
                    enabled: true,
                    brightness: 128,
                    actual_brightness: 128,
                    max_brightness: 255,
                }),
                proxy_groups: Component::available(proxy_groups),
            },
            network: NetworkConfigSummary {
                version: NETWORK_CONFIG_VERSION,
                ap_ssid: ssid("HYZ Router E2E"),
                sta_ssid: ssid("E2E-Upstream"),
                country: WifiCountry::Cn,
            },
            pending_network: None,
            pending_network_applied: false,
            scan_entries: vec![
                WifiScanEntry {
                    ssid: ssid("E2E-Upstream"),
                    bssid: "02:00:00:00:00:01".to_owned(),
                    frequency_mhz: 2_437,
                    signal_dbm: -48,
                    secured: true,
                },
                WifiScanEntry {
                    ssid: ssid("Guest-Network"),
                    bssid: "02:00:00:00:00:02".to_owned(),
                    frequency_mhz: 2_412,
                    signal_dbm: -67,
                    secured: true,
                },
            ],
            subscription: SubscriptionSummary {
                configured: true,
                state: SubscriptionSummaryState::Active,
            },
            device_policies: DevicePolicySnapshot {
                config: DevicePolicyConfigV1::empty(),
                clients: vec![LanClientObservation {
                    mac: "02:00:00:00:00:10".parse().unwrap(),
                    lease_address: Some("192.168.8.10".parse().unwrap()),
                    hostname: Some("e2e-phone".to_owned()),
                    associated: true,
                    policy: DeviceRoutePolicy::Proxy,
                }],
                effective: true,
                activity: None,
            },
            proxy_failures: HarnessProxyFailures::default(),
            installed_apps: e2e_installed_apps(),
        }
    }
}

fn e2e_installed_apps() -> Vec<InstalledApp> {
    fn versions(pairs: &[(&str, u32)]) -> std::collections::BTreeMap<String, u32> {
        pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }
    // 与生产适配器一致，按名字排序输出。
    let mut apps = vec![
        InstalledApp {
            name: "router".to_owned(),
            binary: "/usr/bin/hyz-router".to_owned(),
            init_script: "/etc/init.d/S81hyz-router".to_owned(),
            sha256: Some("e2e-router-sha-0001".to_owned()),
            deployed_at_unix_ms: Some(1_700_000_000_000),
            protocol_versions: versions(&[("router", 2)]),
        },
        InstalledApp {
            name: "things".to_owned(),
            binary: "/usr/bin/hyz-things".to_owned(),
            init_script: "/etc/init.d/S83hyz-things".to_owned(),
            sha256: Some("e2e-things-sha-0001".to_owned()),
            deployed_at_unix_ms: Some(1_700_000_100_000),
            protocol_versions: versions(&[("router", 2), ("camera", 1)]),
        },
        InstalledApp {
            name: "camera".to_owned(),
            binary: "/usr/bin/hyz-camera".to_owned(),
            init_script: "/etc/init.d/S82hyz-camera".to_owned(),
            sha256: Some("e2e-camera-sha-0001".to_owned()),
            deployed_at_unix_ms: Some(1_700_000_200_000),
            protocol_versions: versions(&[("camera", 1)]),
        },
    ];
    apps.sort_by(|left, right| left.name.cmp(&right.name));
    apps
}

struct HarnessBackend {
    state: Mutex<HarnessState>,
    credential: Mutex<Option<AdminCredential>>,
    random_sequence: AtomicU64,
}

#[derive(Clone)]
struct HarnessControlState {
    backend: Arc<HarnessBackend>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    question_bank: sqlx::SqlitePool,
    practice_db: sqlx::SqlitePool,
    practice_prompts: Arc<Mutex<Vec<String>>>,
    ai_upload_observation: Arc<Mutex<Option<FixtureAiUploadObservation>>>,
}

impl Default for HarnessBackend {
    fn default() -> Self {
        Self {
            state: Mutex::new(HarnessState::default()),
            credential: Mutex::new(None),
            random_sequence: AtomicU64::new(1),
        }
    }
}

impl HarnessBackend {
    fn state(&self) -> HarnessResult<MutexGuard<'_, HarnessState>> {
        self.state
            .lock()
            .map_err(|_| "harness state lock is poisoned".to_owned())
    }

    fn snapshot(&self) -> HarnessResult<HarnessState> {
        Ok(self.state()?.clone())
    }

    fn replace(&self, state: HarnessState) -> HarnessResult<HarnessState> {
        validate_harness_state(&state)?;
        *self.state()? = state;
        self.snapshot()
    }
}

struct HarnessCamera {
    backend: Arc<HarnessBackend>,
}

#[async_trait]
impl CameraControlPort for HarnessCamera {
    async fn status(&self, scope: CameraAccessScope) -> Result<CameraStatus, CameraError> {
        let mut status = self
            .backend
            .state()
            .map_err(|_| CameraError::Unavailable)?
            .camera
            .status
            .clone();
        status.access = scope.kind();
        Ok(status)
    }

    async fn create_session(
        &self,
        _scope: CameraAccessScope,
        _ipv6_candidate: Option<std::net::Ipv6Addr>,
        offer_sdp: String,
    ) -> Result<CameraSession, CameraError> {
        let mut state = self.backend.state().map_err(|_| CameraError::Unavailable)?;
        if !state.camera.status.available {
            return Err(CameraError::NotReady);
        }
        state.camera.create_count += 1;
        let session_id = format!(
            "e2e-camera.{}{:02x}",
            "a".repeat(46),
            state.camera.create_count
        );
        state.camera.last_offer_sdp = Some(offer_sdp);
        state.camera.sessions.push(session_id.clone());
        state.camera.status.pipeline = CameraPipelineState::Streaming;
        state.camera.status.active_sessions =
            u8::try_from(state.camera.sessions.len()).unwrap_or(u8::MAX);
        Ok(CameraSession {
            session_id,
            answer_sdp: "v=0\r\n".to_owned(),
            negotiation_timeout_seconds: 5,
        })
    }

    async fn close_session(&self, session_id: &str) -> Result<(), CameraError> {
        let mut state = self.backend.state().map_err(|_| CameraError::Unavailable)?;
        let Some(index) = state.camera.sessions.iter().position(|id| id == session_id) else {
            return Err(CameraError::UnknownSession);
        };
        state.camera.sessions.remove(index);
        state.camera.close_count += 1;
        state.camera.status.pipeline = if state.camera.sessions.is_empty() {
            CameraPipelineState::Stopped
        } else {
            CameraPipelineState::Streaming
        };
        state.camera.status.active_sessions =
            u8::try_from(state.camera.sessions.len()).unwrap_or(u8::MAX);
        Ok(())
    }

    async fn set_profile(&self, preset: CameraStreamPreset) -> Result<(), CameraError> {
        let mut state = self.backend.state().map_err(|_| CameraError::Unavailable)?;
        if !state.camera.sessions.is_empty() {
            return Err(CameraError::Busy);
        }
        state.camera.status.profile = CameraStreamProfile {
            codec: "h264".to_owned(),
            width: preset.width(),
            height: preset.height(),
            fps: preset.fps(),
            bitrate_bps: preset.bitrate_bps(),
            rotation: state.camera.status.profile.rotation,
        };
        Ok(())
    }

    async fn set_rotation(&self, rotation: CameraRotation) -> Result<(), CameraError> {
        let mut state = self.backend.state().map_err(|_| CameraError::Unavailable)?;
        if !state.camera.sessions.is_empty() {
            return Err(CameraError::Busy);
        }
        state.camera.status.profile.rotation = rotation;
        Ok(())
    }

    async fn set_volume(&self, volume_percent: u8) -> Result<(), CameraError> {
        let mut state = self.backend.state().map_err(|_| CameraError::Unavailable)?;
        let Some(audio) = state.camera.status.audio.as_mut() else {
            return Err(CameraError::Unavailable);
        };
        if !audio.supported || volume_percent > 100 {
            return Err(CameraError::InvalidRequest);
        }
        audio.volume_percent = volume_percent;
        Ok(())
    }
}

impl HarnessBackend {
    async fn handle_control(
        &self,
        operation: ControlOperation,
    ) -> Result<ControlResult, HarnessControlError> {
        let mut state = self.state()?;
        match operation {
            ControlOperation::Status {} => Ok(ControlResult::Status {
                snapshot: Box::new(harness_snapshot(&state)),
            }),
            ControlOperation::PanelStatus {} => Ok(ControlResult::PanelStatus {
                snapshot: Box::new(state.panel.clone()),
            }),
            ControlOperation::Display { request } => {
                let display = state
                    .panel
                    .display
                    .data
                    .as_mut()
                    .ok_or_else(|| "display is unavailable".to_owned())?;
                display.enabled = request.enabled;
                display.brightness = if request.enabled {
                    let brightness = request.brightness.unwrap_or(display.brightness.max(1));
                    if brightness > display.max_brightness {
                        return Err(HarnessControlError::generic(
                            "display brightness exceeds the fake panel maximum",
                        ));
                    }
                    brightness
                } else {
                    0
                };
                display.actual_brightness = display.brightness;
                Ok(completed("display applied"))
            }
            ControlOperation::Proxy { mode } => {
                let (mut lan_tun_enabled, mut local_system_proxy_enabled) = {
                    let proxy = state
                        .proxy
                        .data
                        .as_ref()
                        .ok_or_else(|| "proxy status is unavailable".to_owned())?;
                    (
                        proxy.lan_tun.desired.unwrap_or(false),
                        proxy.local_system_proxy.desired.unwrap_or(false),
                    )
                };
                match mode {
                    ControlProxyMode::Tun => lan_tun_enabled = true,
                    ControlProxyMode::Explicit => local_system_proxy_enabled = true,
                    ControlProxyMode::Disabled => {
                        lan_tun_enabled = false;
                        local_system_proxy_enabled = false;
                    }
                }
                set_proxy_features(&mut state, lan_tun_enabled, local_system_proxy_enabled)?;
                Ok(completed("legacy proxy mode applied"))
            }
            ControlOperation::ProxyLanTun { enabled } => {
                if state.proxy_failures.lan_tun {
                    return Err(HarnessControlError::generic("injected LAN TUN failure"));
                }
                let local_system_proxy_enabled = state
                    .proxy
                    .data
                    .as_ref()
                    .and_then(|status| status.local_system_proxy.desired)
                    .unwrap_or(false);
                set_proxy_features(&mut state, enabled, local_system_proxy_enabled)?;
                Ok(completed("LAN TUN applied"))
            }
            ControlOperation::ProxyLocalSystem { enabled } => {
                if state.proxy_failures.local_system_proxy {
                    return Err(HarnessControlError::generic(
                        "injected local system proxy failure",
                    ));
                }
                let lan_tun_enabled = state
                    .proxy
                    .data
                    .as_ref()
                    .and_then(|status| status.lan_tun.desired)
                    .unwrap_or(false);
                set_proxy_features(&mut state, lan_tun_enabled, enabled)?;
                Ok(completed("local system proxy applied"))
            }
            ControlOperation::ProxySelection { request } => {
                let groups = proxy_groups_mut(&mut state)?;
                let group = groups
                    .iter_mut()
                    .find(|group| group.name == request.group && group.selectable)
                    .ok_or_else(|| "selectable proxy group was not found".to_owned())?;
                if !group
                    .options
                    .iter()
                    .any(|option| option.name == request.proxy)
                {
                    return Err(HarnessControlError::generic(
                        "proxy is not a member of the selected group",
                    ));
                }
                group.selected = Some(request.proxy);
                Ok(completed("proxy selection applied"))
            }
            ControlOperation::ProxyDelay { request } => {
                let groups = proxy_groups_mut(&mut state)?;
                let option = groups
                    .iter_mut()
                    .flat_map(|group| group.options.iter_mut())
                    .find(|option| option.name == request.proxy)
                    .ok_or_else(|| "proxy was not found".to_owned())?;
                let delay_ms = option.delay_ms.unwrap_or(50);
                option.delay_ms = Some(delay_ms);
                option.alive = Some(true);
                Ok(ControlResult::ProxyDelay {
                    result: ProxyDelayResult {
                        proxy: request.proxy,
                        delay_ms,
                    },
                })
            }
            ControlOperation::ProxyDelayRefresh { .. } => {
                let groups = proxy_groups_mut(&mut state)?;
                for (index, option) in groups
                    .iter_mut()
                    .flat_map(|group| group.options.iter_mut())
                    .enumerate()
                {
                    option.delay_ms = Some(40 + index as u32 * 17);
                    option.alive = Some(true);
                }
                Ok(ControlResult::ProxyDelays {
                    groups: groups.clone(),
                })
            }
            ControlOperation::WifiStatus {} => Ok(ControlResult::WifiConfig {
                config: state.network.clone(),
            }),
            ControlOperation::WifiPending {} => {
                let remaining_seconds = if state.pending_network_applied {
                    state.pending_network.as_ref().map(|pending| {
                        let elapsed = state
                            .observed_at_unix_ms
                            .saturating_sub(pending.staged_at_unix_ms)
                            / 1_000;
                        AP_CONFIRM_TIMEOUT_SECS.saturating_sub(elapsed)
                    })
                } else {
                    None
                };
                Ok(ControlResult::WifiPendingStatus {
                    pending: state.pending_network.clone(),
                    applied: state.pending_network_applied,
                    remaining_seconds,
                })
            }
            ControlOperation::WifiScan {} => Ok(ControlResult::WifiScan {
                entries: state.scan_entries.clone(),
            }),
            ControlOperation::WifiStaApply { request } => {
                if let Some(router) = state.router.data.as_mut() {
                    router.sta_ssid = Some(request.ssid.as_str().to_owned());
                    router.sta_state = Some(LinkState::Up);
                }
                state.network.sta_ssid = request.ssid;
                state.pending_network = None;
                state.pending_network_applied = false;
                Ok(ControlResult::WifiConfig {
                    config: state.network.clone(),
                })
            }
            ControlOperation::WifiApPrepare { request } => {
                let mut config = state.network.clone();
                config.ap_ssid = request.ssid;
                config.country = request.country;
                let pending = PendingNetworkConfigSummary {
                    version: NETWORK_CONFIG_VERSION,
                    staged_at_unix_ms: state.observed_at_unix_ms,
                    config,
                };
                state.pending_network = Some(pending.clone());
                state.pending_network_applied = false;
                Ok(ControlResult::WifiPending { pending })
            }
            ControlOperation::WifiApApply {} => {
                let pending = state
                    .pending_network
                    .clone()
                    .ok_or_else(|| "no AP candidate is pending".to_owned())?;
                state.pending_network_applied = true;
                Ok(ControlResult::WifiPending { pending })
            }
            ControlOperation::WifiApConfirm {} => {
                let pending = state
                    .pending_network
                    .take()
                    .ok_or_else(|| "no AP candidate is pending".to_owned())?;
                state.network = pending.config;
                state.pending_network_applied = false;
                Ok(ControlResult::WifiConfig {
                    config: state.network.clone(),
                })
            }
            ControlOperation::WifiApCancel {} => {
                state.pending_network = None;
                state.pending_network_applied = false;
                Ok(ControlResult::WifiConfig {
                    config: state.network.clone(),
                })
            }
            ControlOperation::DevicePoliciesGet {} => Ok(ControlResult::DevicePolicies {
                snapshot: state.device_policies.clone(),
            }),
            ControlOperation::DevicePoliciesSet { request } => {
                if request.expected_generation != state.device_policies.config.generation {
                    return Err(HarnessControlError::device_policy_generation_conflict());
                }
                let candidate = request.candidate().map_err(str::to_owned)?;
                for client in &mut state.device_policies.clients {
                    client.policy = candidate.policy_for(client.mac);
                }
                for entry in &candidate.entries {
                    if !state
                        .device_policies
                        .clients
                        .iter()
                        .any(|client| client.mac == entry.mac)
                    {
                        state.device_policies.clients.push(LanClientObservation {
                            mac: entry.mac,
                            lease_address: None,
                            hostname: None,
                            associated: false,
                            policy: entry.policy,
                        });
                    }
                }
                state.device_policies.config = candidate;
                Ok(ControlResult::DevicePolicies {
                    snapshot: state.device_policies.clone(),
                })
            }
            ControlOperation::SubscriptionGet {} => Ok(ControlResult::Subscription {
                summary: state.subscription.clone(),
            }),
            ControlOperation::SubscriptionSet { .. } => {
                state.subscription = SubscriptionSummary {
                    configured: true,
                    state: SubscriptionSummaryState::Active,
                };
                Ok(ControlResult::Subscription {
                    summary: state.subscription.clone(),
                })
            }
            ControlOperation::SubscriptionRefresh {} => {
                if !state.subscription.configured {
                    return Err(HarnessControlError::generic(
                        "subscription source is not configured",
                    ));
                }
                state.subscription.state = SubscriptionSummaryState::Active;
                Ok(ControlResult::Subscription {
                    summary: state.subscription.clone(),
                })
            }
            ControlOperation::TailscaleGet {} => Ok(ControlResult::Tailscale {
                status: tailscale_status(&state)?.clone(),
            }),
            ControlOperation::TailscalePeersGet {} => {
                let tailscale = tailscale_status(&state)?;
                if state.tailscale_peers_failure
                    || tailscale.backend_state != TailscaleBackendState::Running
                    || tailscale.authenticated != Some(true)
                {
                    Err(HarnessControlError::generic(
                        "injected or unavailable Tailscale peers read",
                    ))
                } else {
                    Ok(ControlResult::TailscalePeers {
                        snapshot: state.tailscale_peers.clone(),
                    })
                }
            }
            ControlOperation::TailscaleMode { mode } => {
                let status = tailscale_status_mut(&mut state)?;
                status.desired_mode = Some(mode);
                let login_url = if mode == TailscaleMode::Disabled {
                    status.effective_mode = Some(TailscaleMode::Disabled);
                    status.backend_state = TailscaleBackendState::Stopped;
                    status.ipv4 = None;
                    status.route_advertised = Some(false);
                    status.local_firewall_ready = Some(false);
                    status.connection = TailscaleConnectionStatus {
                        kind: TailscaleConnectionType::Unknown,
                        derp_region: None,
                    };
                    None
                } else if status.authenticated == Some(false) {
                    status.effective_mode = None;
                    status.backend_state = TailscaleBackendState::NeedsLogin;
                    status.ipv4 = None;
                    status.route_advertised = Some(false);
                    status.local_firewall_ready = Some(false);
                    Some(
                        TailscaleLoginUrl::new("https://login.tailscale.com/a/router-e2e").unwrap(),
                    )
                } else {
                    status.backend_state = TailscaleBackendState::Running;
                    status.ipv4 = Some("100.64.0.10".parse().unwrap());
                    status.local_firewall_ready = Some(true);
                    status.effective_mode = Some(mode);
                    status.route_advertised = Some(mode == TailscaleMode::LanSubnetAccess);
                    status.connection = TailscaleConnectionStatus {
                        kind: TailscaleConnectionType::Direct,
                        derp_region: None,
                    };
                    None
                };
                Ok(ControlResult::TailscaleMutation {
                    status: status.clone(),
                    login_url,
                })
            }
            ControlOperation::TailscaleLogin {} => {
                let status = tailscale_status_mut(&mut state)?;
                let login_url = (status.authenticated == Some(false)).then(|| {
                    TailscaleLoginUrl::new("https://login.tailscale.com/a/router-e2e").unwrap()
                });
                Ok(ControlResult::TailscaleMutation {
                    status: status.clone(),
                    login_url,
                })
            }
            ControlOperation::TailscaleLogout {} => {
                let status = tailscale_status_mut(&mut state)?;
                status.desired_mode = Some(TailscaleMode::Disabled);
                status.effective_mode = Some(TailscaleMode::Disabled);
                status.backend_state = TailscaleBackendState::Stopped;
                status.authenticated = Some(false);
                status.ipv4 = None;
                status.route_advertised = Some(false);
                status.local_firewall_ready = Some(false);
                status.connection = TailscaleConnectionStatus {
                    kind: TailscaleConnectionType::Unknown,
                    derp_region: None,
                };
                Ok(ControlResult::TailscaleMutation {
                    status: status.clone(),
                    login_url: None,
                })
            }
            ControlOperation::Router { .. }
            | ControlOperation::Ota { .. }
            | ControlOperation::Dhcp { .. } => Err(HarnessControlError::generic(
                "operation is outside the router web harness boundary",
            )),
        }
    }
}

#[async_trait]
impl PortalControlHandler for HarnessBackend {
    async fn handle(
        &self,
        operation: ControlOperation,
    ) -> Result<ControlResult, PortalControlError> {
        self.handle_control(operation)
            .await
            .map_err(|error| PortalControlError::remote(error.code, error.message))
    }
}

fn harness_snapshot(state: &HarnessState) -> StatusSnapshot {
    let snapshot_state = if state.router.state == ComponentState::Available
        && state.proxy.state == ComponentState::Available
        && state.tailscale.state == ComponentState::Available
        && state.system.state == ComponentState::Available
    {
        SnapshotState::Ok
    } else {
        SnapshotState::Degraded
    };
    StatusSnapshot {
        state: snapshot_state,
        observed_at_unix_ms: state.observed_at_unix_ms,
        router: state.router.clone(),
        proxy: state.proxy.clone(),
        tailscale: state.tailscale.clone(),
        system: state.system.clone(),
    }
}

impl ClockPort for HarnessBackend {
    fn unix_time_millis(&self) -> u64 {
        self.state()
            .map(|state| state.observed_at_unix_ms)
            .unwrap_or_default()
    }
}

impl AdminCredentialStorePort for HarnessBackend {
    fn load_admin_credential(&self) -> Result<Option<AdminCredential>, PlatformError> {
        self.credential
            .lock()
            .map(|credential| credential.clone())
            .map_err(|_| PlatformError::InvalidState("e2e credential lock is poisoned".to_owned()))
    }

    fn save_admin_credential(&self, credential: &AdminCredential) -> Result<(), PlatformError> {
        *self.credential.lock().map_err(|_| {
            PlatformError::InvalidState("e2e credential lock is poisoned".to_owned())
        })? = Some(credential.clone());
        Ok(())
    }
}

impl AdminRandomPort for HarnessBackend {
    fn fill_random(&self, destination: &mut [u8]) -> Result<(), PlatformError> {
        let sequence = self.random_sequence.fetch_add(1, Ordering::Relaxed);
        for (index, byte) in destination.iter_mut().enumerate() {
            *byte = sequence.wrapping_add(index as u64) as u8;
        }
        Ok(())
    }
}

impl InstalledAppsPort for HarnessBackend {
    fn installed_apps(&self) -> Result<Vec<InstalledApp>, PlatformError> {
        self.state()
            .map(|state| state.installed_apps.clone())
            .map_err(PlatformError::InvalidState)
    }
}

#[derive(Debug)]
struct Config {
    frontend_tar: PathBuf,
    web_port: u16,
    control_port: u16,
}

impl Config {
    fn parse() -> Result<Self, String> {
        let mut arguments = env::args_os().skip(1);
        let frontend_tar = arguments
            .next()
            .map(PathBuf::from)
            .ok_or_else(|| USAGE.to_owned())?;
        let web_port = parse_port(arguments.next(), "web port")?;
        let control_port = parse_port(arguments.next(), "harness control port")?;
        if arguments.next().is_some() {
            return Err(USAGE.to_owned());
        }
        Ok(Self {
            frontend_tar,
            web_port,
            control_port,
        })
    }
}

async fn seed_training_statistics(pool: &sqlx::SqlitePool) -> Result<(), Box<dyn Error>> {
    let midnight = chrono::DateTime::parse_from_rfc3339("2026-01-01T16:00:00Z")?.timestamp_millis();
    let answers = |answered: usize, total: usize| {
        serde_json::to_string(
            &(0..total)
                .map(|index| (index < answered).then_some(index % 4))
                .collect::<Vec<_>>(),
        )
    };
    let question = serde_json::json!({
        "question": "历史统计样题", "options": ["甲", "乙", "丙", "丁"],
        "correct_index": 0, "answer": "甲", "explanation": "历史统计解析",
        "skill": "统计", "evidence": "历史统计材料"
    });
    let groups = serde_json::to_string(&vec![
        serde_json::json!({
            "version": 1,
            "material": {"topic": "历史统计", "text": "历史统计材料"},
            "questions": vec![question; 5]
        });
        4
    ])?;
    let mut tx = pool.begin().await?;
    // Only immutable run answers are seeded; legacy result rows/flags are deliberately absent.
    for (id, status, answered, ended, origin, attempt) in [
        (
            "e2e-stats-comprehensive-original",
            "submitted",
            2,
            midnight - 1,
            None,
            1,
        ),
        (
            "e2e-stats-comprehensive-retry",
            "submitted",
            1,
            midnight,
            Some("e2e-stats-comprehensive-original"),
            2,
        ),
        (
            "e2e-stats-comprehensive-blank",
            "submitted",
            0,
            midnight,
            None,
            1,
        ),
        (
            "e2e-stats-comprehensive-ready",
            "ready",
            4,
            midnight,
            None,
            1,
        ),
        (
            "e2e-stats-comprehensive-active",
            "active",
            4,
            midnight,
            None,
            1,
        ),
    ] {
        sqlx::query(
            "INSERT INTO data_analysis_runs
             (id,groups_json,answers_json,status,created_at_ms,started_at_ms,ended_at_ms,origin_run_id,attempt_no)
             VALUES(?,?,?,?,?,?,?,?,?)",
        )
        .bind(id)
        .bind(&groups)
        .bind(answers(answered, 20)?)
        .bind(status)
        .bind(midnight - 600_000)
        .bind((status != "ready").then_some(midnight - 600_000))
        .bind(ended)
        .bind(origin)
        .bind(attempt)
        .execute(&mut *tx)
        .await?;
    }
    for (table, before, after) in [
        ("logic_judgment_runs", 1, 2),
        ("quantitative_relations_runs", 3, 1),
    ] {
        let questions = serde_json::to_string(
            &(0..10).map(|index| {
                let card_id = format!("e2e-stats-{table}-card-{index}");
                serde_json::json!({
                    "generated": {
                        "target_id": card_id, "kind": "formal", "question": "历史统计样题",
                        "options": ["甲", "乙", "丙", "丁"], "correct_index": 0,
                        "explanation": "历史统计解析"
                    },
                    "card": {
                        "id": card_id, "card_path": "统计样题/cards.md", "front": "历史统计方法",
                        "back": "历史统计解析", "source_hash": "e2e-stats", "kind": "formal"
                    }
                })
            }).collect::<Vec<_>>()
        )?;
        for (suffix, answered, ended, status) in [
            ("before", before, midnight - 1, "submitted"),
            ("after", after, midnight, "submitted"),
            ("blank", 0, midnight, "submitted"),
        ]
        .into_iter()
        .chain(
            (table == "quantitative_relations_runs")
                .then_some([
                    ("prepared", 4, midnight, "prepared"),
                    ("active", 4, midnight, "active"),
                ])
                .into_iter()
                .flatten(),
        ) {
            let query = format!(
                "INSERT INTO {table}
                 (id,questions_json,answers_json,status,created_at_ms,started_at_ms,ended_at_ms,paused_at_ms)
                 VALUES(?,?,?,?,?,?,?,?)"
            );
            sqlx::query(&query)
                .bind(format!("e2e-stats-{table}-{suffix}"))
                .bind(&questions)
                .bind(answers(answered, 10)?)
                .bind(status)
                .bind(midnight - 600_000)
                .bind((status != "prepared").then_some(midnight - 600_000))
                .bind(ended)
                .bind((status == "active").then_some(midnight))
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

struct FixtureMount;

impl FavoriteMountObservationPort for FixtureMount {
    fn observe(&self, _root: &Path) -> Result<FavoriteMountIdentity, FlashcardError> {
        Ok(FavoriteMountIdentity {
            mount_id: "e2e-fixture".into(),
            source: "fixture/hyz-cards".into(),
        })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let config = Config::parse().map_err(std::io::Error::other)?;
    let metadata = fs::metadata(&config.frontend_tar)?;
    if !metadata.is_file() || metadata.len() > MAX_FRONTEND_TAR_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "frontend tar must be a regular file no larger than 64 MiB",
        )
        .into());
    }
    let frontend_tar = fs::read(&config.frontend_tar)?;

    let web_listener =
        tokio::net::TcpListener::bind(SocketAddr::from((LOOPBACK, config.web_port))).await?;
    let web_address = web_listener.local_addr()?;
    let control_listener =
        tokio::net::TcpListener::bind(SocketAddr::from((LOOPBACK, config.control_port))).await?;
    let control_address = control_listener.local_addr()?;
    let web_origin = format!("http://{web_address}");
    let control_origin = format!("http://{control_address}");

    let backend = Arc::new(HarnessBackend::default());
    let admin = Arc::new(AdminApplication::initialize(
        backend.clone(),
        backend.clone(),
        backend.clone(),
    )?);
    let web_control: Arc<dyn PortalControlHandler> = backend.clone();
    let read_status = PortalStatus::new(web_control.clone());
    let camera = Arc::new(CameraApplication::new(Arc::new(HarnessCamera {
        backend: backend.clone(),
    })));
    let fixture_root =
        env::temp_dir().join(format!("hyz-things-e2e-flashcards-{}", std::process::id()));
    let _ = fs::remove_dir_all(&fixture_root);
    let cards_root = fixture_root.join("cards");
    fs::create_dir_all(cards_root.join("判断推理/逻辑判断"))?;
    fs::create_dir_all(cards_root.join("资料分析"))?;
    fs::create_dir_all(cards_root.join("images"))?;
    fs::write(cards_root.join("images/watch-rich.png"), E2E_WATCH_IMAGE)?;
    fs::create_dir_all(cards_root.join("用户整理/资料分析/增长率"))?;
    fs::create_dir_all(cards_root.join("用户整理/资料分析/分数比较大小"))?;
    fs::create_dir_all(cards_root.join("用户整理/数量关系/方程比例与应用"))?;
    fs::write(
        cards_root.join("判断推理/逻辑判断/cards.md"),
        "---\ntags:\n  - 基础\n---\n\n## Card\n<!-- hyz-card-id: 019a31b7-8c42-7c16-a6d1-0c1f0f34c821 -->\n<!-- tags: 错题, 高频 -->\n\n### Front\n\n因果倒置是什么？\n\n### Back\n\n把原因和结果的方向混淆。\n\n---\n\n## Card\n<!-- hyz-card-id: 019a31b7-8c42-7c16-a6d1-0c1f0f34c822 -->\n<!-- tags: 错题 -->\n\n### Front\n\n另有他因如何削弱？\n\n### Back\n\n结果可能由第三因素产生。\n",
    )?;
    fs::write(
        cards_root.join("资料分析/cards.md"),
        r##"## Card
<!-- hyz-card-id: 019a31b7-8c42-7c16-a6d1-0c1f0f34c823 -->
<!-- tags: 高频 -->

### Front

基期量公式？

**公式**：$B=\frac{A}{1+r}$

![配图](../images/watch-rich.png)

| 指标名称 | 2018 年数值 | 2019 年数值 | 同比增长率 | 基期值 $A$ | 计算式 $B=A/(1+r)$ |
| --- | ---: | ---: | ---: | ---: | --- |
| 累计产量（万吨） | 3.25 | 7.50 | 130.77% | 3.25 | $B=A/(1+r)$ |
| 累计销量（万吨） | 11.75 | 13.20 | 12.34% | 11.75 | $B=A/(1+r)$ |

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 40"><rect width="120" height="40" fill="#eef"/><text x="8" y="24">卡片图表</text></svg>
```

### Back

现期量除以一加增长率。
"##,
    )?;
    let flashcard_source = Arc::new(FilesystemFlashcardSource::new(&cards_root));
    let flashcard_repository =
        SqliteFlashcardRepository::connect(fixture_root.join("flashcards.db"))
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))?;
    let practice_db = flashcard_repository.pool().clone();
    let practice_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let ai_practice = Arc::new(
        hyz_things::application::ai_practice::AiPracticeFavorites::new(Arc::new(
            hyz_things::adapters::outbound::ai_practice::SqliteAiPracticeFavorites::new(
                flashcard_repository.pool().clone(),
            ),
        )),
    );
    let ai_upload_observation = Arc::new(Mutex::new(None));
    let ai_practice_agent = Arc::new(hyz_things::application::ai_practice::AiPracticeAgent::new(
        Arc::new(
            hyz_things::adapters::outbound::ai_practice_agent::SqliteAiPracticeAgent::new(
                flashcard_repository.pool().clone(),
                Some(Arc::new(FixturePracticeBackend {
                    prompts: practice_prompts.clone(),
                })),
            )
            .with_attachment_relay(
                Some(Arc::new(FixtureAiAttachmentRelay {
                    observation: Arc::clone(&ai_upload_observation),
                })),
                Some("/fixture/ai-uploads".to_owned()),
            ),
        ),
    ));
    let training_time = Arc::new(TrainingTimeService::new(
        flashcard_repository.pool().clone(),
    ));
    seed_training_statistics(flashcard_repository.pool()).await?;
    let logic_service = LogicJudgmentService::new(flashcard_repository.pool().clone(), None)
        .map_err(std::io::Error::other)?;
    logic_service
        .recover_interrupted()
        .await
        .map_err(std::io::Error::other)?;
    let logic_judgment = Some(Arc::new(logic_service) as Arc<dyn LogicJudgmentPort>);
    let data_analysis = Some(Arc::new(
        DataAnalysisService::new(practice_db.clone(), None).map_err(std::io::Error::other)?,
    ));
    let quantitative = QuantitativeRelationsService::new(practice_db.clone(), None)
        .map_err(std::io::Error::other)?;
    quantitative
        .recover_interrupted()
        .await
        .map_err(std::io::Error::other)?;
    let quantitative = Some(Arc::new(quantitative) as Arc<dyn QuantitativeRelationsPort>);
    let flashcards = Arc::new(FlashcardApplication::new(
        flashcard_source.clone(),
        Arc::new(flashcard_repository),
        backend.clone(),
    ));
    flashcards
        .sync()
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let web_app = app_with_loopback_runtime_frontend_and_flashcards(
        read_status,
        web_control,
        admin.clone(),
        camera.clone(),
        CSRF_TOKEN.to_owned(),
        web_origin.clone(),
        &frontend_tar,
        Some(backend.clone()),
        Some(flashcards.clone()),
        Some(flashcard_source),
        logic_judgment,
        data_analysis,
        quantitative,
    )?;
    let bank_repository = Arc::new(
        SqliteQuestionBankRepository::connect(&format!(
            "sqlite://{}",
            fixture_root.join("question-bank.db").display()
        ))
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?,
    );
    let source = Arc::new(QuestionBankFixture);
    let bank = Arc::new(QuestionBankApplication::new(
        source.clone(),
        bank_repository.clone(),
    ));
    bank.sync()
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let ai = Arc::new(
        QuestionBankAiService::new(bank.clone(), bank_repository.pool().clone(), None)
            .with_attachment_relay(
                Some(Arc::new(FixtureAiAttachmentRelay {
                    observation: Arc::clone(&ai_upload_observation),
                })),
                Some("/fixture/ai-uploads".to_owned()),
            ),
    );
    let favorite_flashcards = Arc::new(FavoriteFlashcardApplication::new(
        bank.clone(),
        flashcards,
        Arc::new(FilesystemFavoriteFlashcardWriter::with_observer(
            cards_root,
            Arc::new(FixtureMount),
        )),
    ));
    let web_app = with_ai_practice_agent(web_app, Some(ai_practice_agent));
    let web_app = with_ai_practice(web_app, Some(ai_practice));
    let web_app = with_question_bank(web_app, Some(bank));
    let web_app = with_favorite_flashcards(web_app, Some(favorite_flashcards));
    let web_app = with_question_bank_ai(web_app, Some(ai));
    let web_app = with_training_time(web_app, Some(training_time));
    let harness_app = harness_control_app(
        backend,
        admin,
        camera,
        bank_repository.pool().clone(),
        practice_db,
        practice_prompts,
        ai_upload_observation,
    );

    println!(
        "{}",
        serde_json::json!({
            "web_origin": web_origin,
            "harness_control_origin": control_origin,
            "frontend_tar": config.frontend_tar,
        })
    );
    std::io::stdout().flush()?;

    tokio::select! {
        result = axum::serve(web_listener, web_app) => result?,
        result = axum::serve(control_listener, harness_app) => result?,
        result = tokio::signal::ctrl_c() => result?,
    }
    let _ = fs::remove_dir_all(&fixture_root);
    Ok(())
}

fn harness_control_app(
    backend: Arc<HarnessBackend>,
    admin: Arc<AdminApplication>,
    camera: Arc<CameraApplication>,
    question_bank: sqlx::SqlitePool,
    practice_db: sqlx::SqlitePool,
    practice_prompts: Arc<Mutex<Vec<String>>>,
    ai_upload_observation: Arc<Mutex<Option<FixtureAiUploadObservation>>>,
) -> Router {
    Router::new()
        .route("/health", get(harness_health))
        .route("/state", get(harness_state).put(replace_harness_state))
        .route("/reset", put(reset_harness_state))
        .route("/reset-question-bank", put(reset_question_bank))
        .route(
            "/ai-practice-fixtures",
            put(seed_ai_practice_fixtures).delete(clear_ai_practice_fixtures),
        )
        .route("/ai-practice-prompts", get(ai_practice_prompts))
        .route("/ai-uploads", get(harness_ai_upload))
        .layer(DefaultBodyLimit::max(MAX_HARNESS_JSON_BYTES))
        .with_state(HarnessControlState {
            backend,
            admin,
            camera,
            question_bank,
            practice_db,
            practice_prompts,
            ai_upload_observation,
        })
}

const PRACTICE_FIXTURE_IDS: [&str; 3] = [
    "019a31b7-8c42-7c16-a6d1-000000000101",
    "019a31b7-8c42-7c16-a6d1-000000000102",
    "019a31b7-8c42-7c16-a6d1-000000000103",
];
const PRACTICE_FIXTURE_CARD: &str = "019a31b7-8c42-7c16-a6d1-0c1f0f34c823";
const PRACTICE_FIXTURE_AI_REPLY: &str = r##"按当前方法卡求解。

## 解析

**思路**：先确定首尾周期，再计算标记点。

- 蓝色标记间隔 5
- 红色标记间隔 7

![配图](hyz-bank-asset:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.png)

| 标记类型 | 起始位置 | 标记间隔 | 单轮数量 | 累计数量 | 基期值 $A$ | 计算式 $B=A/(1+r)$ | 备注说明文字 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 蓝色标记 | 第 3 个点 | 5 | 29 | 12345678901234567890 | 3.25 | $B=A/(1+r)$ | 首尾周期内按固定间隔递增 |
| 红色标记 | 第 3 个点 | 7 | 21 | 98765432109876543210 | 7.50 | $B=A/(1+r)$ | 两种标记重合后继续向下计数 |

$$n=5\times7\times k+3$$

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 40"><rect width="120" height="40" fill="#eef"/><text x="8" y="24">解析图表</text></svg>
```"##;
const PRACTICE_FIXTURE_RICH_EXPLANATION: &str = r##"练习解析

$m=\frac{3n}{7}$

$$\sqrt{3}$$

$$x_1+x_2+x_3+x_4+x_5+x_6+x_7+x_8+x_9+x_{10}+x_{11}+x_{12}+x_{13}+x_{14}+x_{15}+x_{16}=123456789$$

| 年份 | 产量（万吨） | 销量（万吨） | 库存（万吨） | 平均单价（元） | 销售金额（亿元） |
| --- | ---: | ---: | ---: | ---: | ---: |
| 2019年度累计 | 3.25 | 7.50 | 11.75 | 13.20 | 17.90 |

```svg
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 40"><rect width="120" height="40" fill="#eef"/><text x="8" y="24">chart</text></svg>
```"##;

async fn clear_practice_rows(pool: &sqlx::SqlitePool) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    for id in PRACTICE_FIXTURE_IDS {
        for table in [
            "ai_practice_agent_messages",
            "ai_practice_agent_threads",
            "ai_practice_favorites",
        ] {
            sqlx::query(&format!("DELETE FROM {table} WHERE session_id=?"))
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        for table in ["logic_judgment_results", "quantitative_relations_results"] {
            sqlx::query(&format!("DELETE FROM {table} WHERE run_id=?"))
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        for table in [
            "data_analysis_runs",
            "logic_judgment_runs",
            "quantitative_relations_runs",
        ] {
            sqlx::query(&format!("DELETE FROM {table} WHERE id=?"))
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await
}
async fn clear_ai_practice_fixtures(
    State(control): State<HarnessControlState>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    clear_practice_rows(&control.practice_db)
        .await
        .map_err(|error| harness_internal_error(error.to_string()))?;
    control
        .practice_prompts
        .lock()
        .map_err(|_| harness_internal_error("prompt lock".into()))?
        .clear();
    Ok(Json(serde_json::json!({"ok":true})))
}
async fn seed_ai_practice_fixtures(
    State(control): State<HarnessControlState>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    clear_practice_rows(&control.practice_db)
        .await
        .map_err(|error| harness_internal_error(error.to_string()))?;
    control
        .practice_prompts
        .lock()
        .map_err(|_| harness_internal_error("prompt lock".into()))?
        .clear();
    let q = serde_json::json!({"question":"资料模拟题", "options":["甲","乙","丙","丁"], "correct_index":0, "answer":"甲", "explanation":"资料解析", "skill":"增长率", "evidence":"资料事实", "card_id":PRACTICE_FIXTURE_CARD});
    let groups = (0..4).map(|_| serde_json::json!({"version":5,"material":{"topic":"人口","text":"共享统计材料"},"questions":vec![q.clone();5]})).collect::<Vec<_>>();
    sqlx::query("INSERT INTO data_analysis_runs(id,groups_json,answers_json,status,created_at_ms,started_at_ms,ended_at_ms) VALUES(?,?,?,'submitted',1,1,2)")
        .bind(PRACTICE_FIXTURE_IDS[0]).bind(serde_json::to_string(&groups).unwrap()).bind(serde_json::to_string(&vec![Some(0);20]).unwrap()).execute(&control.practice_db).await.map_err(|error| harness_internal_error(error.to_string()))?;
    for (index, table, kind) in [
        (1, "logic_judgment_runs", "formal"),
        (2, "quantitative_relations_runs", "quantitative"),
    ] {
        let explanation = if kind == "quantitative" {
            PRACTICE_FIXTURE_RICH_EXPLANATION
        } else {
            "练习解析"
        };
        let mut generated = serde_json::json!({"target_id":PRACTICE_FIXTURE_CARD,"kind":kind,"question":format!("{kind}模拟题"),"options":["甲","乙","丙","丁"],"correct_index":0,"explanation":explanation});
        if kind == "quantitative" {
            generated["diagram_required"] = false.into();
        }
        let stored = serde_json::json!({"generated":generated,"card":{"id":PRACTICE_FIXTURE_CARD,"card_path":"资料分析/cards.md","front":"旧卡片正文","back":"旧卡片背面","source_hash":"old","kind":kind}});
        let sql = format!("INSERT INTO {table}(id,questions_json,answers_json,status,created_at_ms,started_at_ms,ended_at_ms) VALUES(?,?,?,'submitted',1,1,2)");
        sqlx::query(&sql)
            .bind(PRACTICE_FIXTURE_IDS[index])
            .bind(serde_json::to_string(&vec![stored; 10]).unwrap())
            .bind(serde_json::to_string(&vec![Some(0); 10]).unwrap())
            .execute(&control.practice_db)
            .await
            .map_err(|error| harness_internal_error(error.to_string()))?;
        let results_table = if index == 1 {
            "logic_judgment_results"
        } else {
            "quantitative_relations_results"
        };
        for question_no in 0..10 {
            let sql = format!("INSERT INTO {results_table}(run_id,question_no,card_id,was_answered,is_correct) VALUES(?,?,?,1,1)");
            sqlx::query(&sql)
                .bind(PRACTICE_FIXTURE_IDS[index])
                .bind(question_no)
                .bind(PRACTICE_FIXTURE_CARD)
                .execute(&control.practice_db)
                .await
                .map_err(|error| harness_internal_error(error.to_string()))?;
        }
    }
    Ok(Json(
        serde_json::json!({"sessions":PRACTICE_FIXTURE_IDS,"card":PRACTICE_FIXTURE_CARD}),
    ))
}
async fn ai_practice_prompts(
    State(control): State<HarnessControlState>,
) -> Result<Json<Vec<String>>, (axum::http::StatusCode, String)> {
    Ok(Json(
        control
            .practice_prompts
            .lock()
            .map_err(|_| harness_internal_error("prompt lock".into()))?
            .clone(),
    ))
}

async fn reset_question_bank(
    State(control): State<HarnessControlState>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let mut transaction = control
        .question_bank
        .begin()
        .await
        .map_err(|e| harness_internal_error(e.to_string()))?;
    for statement in [
        "DELETE FROM question_ai_messages",
        "DELETE FROM question_ai_reviews",
        "DELETE FROM practice_attempts",
        "DELETE FROM question_progress",
        "DELETE FROM favorites",
        "DELETE FROM practice_items",
        "DELETE FROM practice_sessions",
        "DELETE FROM module_practice_settings",
    ] {
        sqlx::query(statement)
            .execute(&mut *transaction)
            .await
            .map_err(|e| harness_internal_error(e.to_string()))?;
    }
    transaction
        .commit()
        .await
        .map_err(|e| harness_internal_error(e.to_string()))?;
    Ok(Json(serde_json::json!({"status": "ok"})))
}

async fn harness_health() -> Json<serde_json::Value> {
    Json(serde_json::json!({"status": "ok"}))
}

async fn harness_ai_upload(
    State(control): State<HarnessControlState>,
) -> Result<Json<Option<FixtureAiUploadObservation>>, (axum::http::StatusCode, String)> {
    let observation = control
        .ai_upload_observation
        .lock()
        .map_err(|_| harness_internal_error("fixture image observation lock is poisoned".into()))?
        .clone();
    Ok(Json(observation))
}

async fn harness_state(
    State(control): State<HarnessControlState>,
) -> Result<Json<HarnessState>, (axum::http::StatusCode, String)> {
    control
        .backend
        .snapshot()
        .map(Json)
        .map_err(harness_control_error)
}

async fn replace_harness_state(
    State(control): State<HarnessControlState>,
    Json(state): Json<HarnessState>,
) -> Result<Json<HarnessState>, (axum::http::StatusCode, String)> {
    control
        .backend
        .replace(state)
        .map(Json)
        .map_err(harness_control_error)
}

async fn reset_harness_state(
    State(control): State<HarnessControlState>,
) -> Result<Json<HarnessState>, (axum::http::StatusCode, String)> {
    control.camera.close_all().await;
    control
        .admin
        .reset_e2e_bootstrap()
        .map_err(|error| harness_internal_error(error.to_string()))?;
    *control.ai_upload_observation.lock().map_err(|_| {
        harness_internal_error("fixture image observation lock is poisoned".into())
    })? = None;
    control
        .backend
        .replace(HarnessState::default())
        .map(Json)
        .map_err(harness_control_error)
}

fn validate_harness_state(state: &HarnessState) -> HarnessResult<()> {
    validate_component("router", &state.router)?;
    validate_component("proxy", &state.proxy)?;
    validate_component("tailscale", &state.tailscale)?;
    validate_component("system", &state.system)?;
    validate_component("display", &state.panel.display)?;
    validate_component("proxy groups", &state.panel.proxy_groups)?;
    if state.network.version != NETWORK_CONFIG_VERSION {
        return Err("network summary version is unsupported".to_owned());
    }
    if state.device_policies.config.version
        != hyz_things::domain::device_policy::DEVICE_POLICY_VERSION
    {
        return Err("device policy version is unsupported".to_owned());
    }
    if state.pending_network_applied && state.pending_network.is_none() {
        return Err("an applied network candidate must be present".to_owned());
    }
    if state.pending_network.as_ref().is_some_and(|pending| {
        pending.version != NETWORK_CONFIG_VERSION
            || pending.config.version != NETWORK_CONFIG_VERSION
    }) {
        return Err("pending network summary version is unsupported".to_owned());
    }
    let validated_self = state
        .tailscale_peers
        .self_node
        .as_ref()
        .map(validate_tailscale_peer)
        .transpose()?;
    let validated_peers = state
        .tailscale_peers
        .peers
        .iter()
        .map(validate_tailscale_peer)
        .collect::<HarnessResult<Vec<_>>>()?;
    let validated_snapshot = TailscalePeerSnapshot::new_with_self(validated_self, validated_peers)
        .ok_or_else(|| "Tailscale peer snapshot violates count or uniqueness bounds".to_owned())?;
    if validated_snapshot != state.tailscale_peers {
        return Err("Tailscale peer snapshot counts or ordering are inconsistent".to_owned());
    }
    if let Some(display) = &state.panel.display.data {
        if display.brightness > display.max_brightness
            || display.actual_brightness > display.max_brightness
            || (!display.enabled && (display.brightness != 0 || display.actual_brightness != 0))
        {
            return Err("display state violates brightness invariants".to_owned());
        }
    }
    if let Some(groups) = &state.panel.proxy_groups.data {
        for group in groups {
            if group.selectable
                && group.selected.as_ref().is_some_and(|selected| {
                    !group.options.iter().any(|option| &option.name == selected)
                })
            {
                return Err("selected proxy must belong to its group".to_owned());
            }
        }
    }
    Ok(())
}

fn validate_tailscale_peer(peer: &TailscalePeer) -> HarnessResult<TailscalePeer> {
    TailscalePeer::with_details(
        peer.name.clone(),
        peer.ipv4,
        peer.online,
        peer.os.clone(),
        peer.active,
        peer.connection.clone(),
        peer.last_seen_unix_ms,
        peer.rx_bytes,
        peer.tx_bytes,
    )
    .ok_or_else(|| "Tailscale peer state violates field bounds".to_owned())
}

fn validate_component<T>(label: &str, component: &Component<T>) -> HarnessResult<()> {
    let valid = match component.state {
        hyz_things::domain::status::ComponentState::Available => {
            component.data.is_some() && component.issue.is_none()
        }
        hyz_things::domain::status::ComponentState::Degraded => {
            component.data.is_some() && component.issue.is_some()
        }
        hyz_things::domain::status::ComponentState::Unavailable => {
            component.data.is_none() && component.issue.is_some()
        }
    };
    if valid {
        Ok(())
    } else {
        Err(format!("{label} component state is inconsistent"))
    }
}

fn set_proxy_features(
    state: &mut HarnessState,
    lan_tun_enabled: bool,
    local_system_proxy_enabled: bool,
) -> HarnessResult<()> {
    let core_required = lan_tun_enabled || local_system_proxy_enabled;
    let core_state = if core_required {
        ProxyResourceState::Ready
    } else {
        ProxyResourceState::Absent
    };
    let proxy = state
        .proxy
        .data
        .as_mut()
        .ok_or_else(|| "proxy status is unavailable".to_owned())?;
    proxy.mihomo.configured_required = Some(core_required);
    proxy.mihomo.process = core_state;
    proxy.mihomo.runtime_config = core_state;
    proxy.mihomo.mixed_port = core_state;
    proxy.lan_tun.desired = Some(lan_tun_enabled);
    proxy.lan_tun.effective = if lan_tun_enabled {
        LanTunEffective::Ready
    } else {
        LanTunEffective::OrdinaryNat
    };
    proxy.lan_tun.ordinary_nat_fallback = Some(true);
    proxy.local_system_proxy.desired = Some(local_system_proxy_enabled);
    proxy.local_system_proxy.effective = if local_system_proxy_enabled {
        LocalSystemProxyEffective::Ready
    } else {
        LocalSystemProxyEffective::Disabled
    };
    state.proxy.state = hyz_things::domain::status::ComponentState::Available;
    state.proxy.issue = None;
    state.device_policies.effective = lan_tun_enabled;
    Ok(())
}

fn tailscale_status(state: &HarnessState) -> HarnessResult<&TailscaleStatus> {
    state
        .tailscale
        .data
        .as_ref()
        .ok_or_else(|| "Tailscale status is unavailable".to_owned())
}

fn tailscale_status_mut(state: &mut HarnessState) -> HarnessResult<&mut TailscaleStatus> {
    state
        .tailscale
        .data
        .as_mut()
        .ok_or_else(|| "Tailscale status is unavailable".to_owned())
}

fn proxy_groups_mut(state: &mut HarnessState) -> HarnessResult<&mut Vec<ProxyGroup>> {
    state
        .panel
        .proxy_groups
        .data
        .as_mut()
        .ok_or_else(|| "proxy groups are unavailable".to_owned())
}

fn completed(message: impl Into<String>) -> ControlResult {
    ControlResult::Completed {
        message: message.into(),
    }
}

fn harness_control_error(error: String) -> (axum::http::StatusCode, String) {
    (axum::http::StatusCode::BAD_REQUEST, error)
}

fn harness_internal_error(error: String) -> (axum::http::StatusCode, String) {
    (axum::http::StatusCode::INTERNAL_SERVER_ERROR, error)
}

fn ssid(value: &str) -> WifiSsid {
    WifiSsid::new(value).expect("fixed e2e SSID must be valid")
}

fn parse_port(value: Option<std::ffi::OsString>, label: &str) -> Result<u16, String> {
    let Some(value) = value else {
        return Ok(0);
    };
    value
        .into_string()
        .map_err(|_| format!("{label} must be UTF-8"))?
        .parse::<u16>()
        .map_err(|_| format!("{label} must be an integer from 0 through 65535"))
}
