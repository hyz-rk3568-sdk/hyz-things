use super::*;
use crate::domain::ai_practice::AiPracticeQuestionId;
use axum::response::Html;

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

async fn authorize_watch_read(state: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let fetch_site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    if fetch_site.is_some_and(|value| value != "same-origin" && value != "none") {
        return Err(forbidden_json());
    }
    require_admin(state, headers, AdminRequirement::Normal)
        .await
        .map(|_| ())
}

pub(super) async fn entry(State(state): State<AppState>) -> Html<String> {
    Html(format!(
        r#"<!doctype html><html lang="zh-CN" data-theme="dracula"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>手表登录</title><link rel="stylesheet" href="/watch-theme.css"><link rel="stylesheet" href="/watch/style.css"><link rel="stylesheet" href="/watch/katex.css"><script defer src="/watch-dist/watch-app.js"></script></head><body><main id="watch-react-root" data-csrf="{}"></main></body></html>"#,
        escape(&state.csrf_token)
    ))
}

pub(super) async fn style() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/frontend/watch/watch.css"
        )),
    )
}

pub(super) async fn katex_style() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, DEFAULT_ASSET_CACHE_CONTROL),
        ],
        include_bytes!("../../../../frontend/katex/katex.min.css").as_slice(),
    )
}

pub(super) async fn font(
    State(state): State<AppState>,
    Path(font): Path<String>,
    headers: HeaderMap,
) -> Response {
    if font.is_empty()
        || font.contains("..")
        || !font
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_-.".contains(character))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    asset_response(
        &state.assets,
        &format!("fonts/{font}"),
        &headers,
        IMMUTABLE_ASSET_CACHE_CONTROL,
    )
}

pub(super) async fn module(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(module): Path<String>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    if !matches!(
        module.as_str(),
        "module" | "drill" | "logic" | "quantitative" | "data-analysis"
    ) {
        return StatusCode::NOT_FOUND.into_response();
    }
    entry(State(state)).await.into_response()
}

pub(super) async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, view)): Path<(String, String)>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    let valid = match module.as_str() {
        "module" | "drill" => matches!(view.as_str(), "wrong" | "favorites" | "history"),
        "logic" | "quantitative" | "data-analysis" => {
            matches!(view.as_str(), "favorites" | "history")
        }
        _ => false,
    };
    if !valid {
        return StatusCode::NOT_FOUND.into_response();
    }
    entry(State(state)).await.into_response()
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct QuestionNavigation {
    record: Option<String>,
    source: Option<String>,
}

pub(super) async fn question(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, id)): Path<(String, String)>,
    axum::extract::Query(navigation): axum::extract::Query<QuestionNavigation>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    if !matches!(module.as_str(), "module" | "drill") || uuid::Uuid::parse_str(&id).is_err() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Some(record) = navigation.record.as_deref() {
        if uuid::Uuid::parse_str(record).is_err() {
            return StatusCode::BAD_REQUEST.into_response();
        }
    } else if navigation
        .source
        .as_deref()
        .is_some_and(|source| !matches!(source, "wrong" | "favorites"))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    entry(State(state)).await.into_response()
}

pub(super) async fn record(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, id)): Path<(String, String)>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    if !matches!(
        module.as_str(),
        "module" | "drill" | "logic" | "quantitative" | "data-analysis"
    ) || uuid::Uuid::parse_str(&id).is_err()
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    entry(State(state)).await.into_response()
}

fn ai_module(module: &str) -> Option<crate::domain::ai_practice::AiPracticeModule> {
    use crate::domain::ai_practice::AiPracticeModule;
    match module {
        "logic" => Some(AiPracticeModule::LogicJudgment),
        "quantitative" => Some(AiPracticeModule::QuantitativeRelations),
        "data-analysis" => Some(AiPracticeModule::DataAnalysis),
        _ => None,
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AiItemNavigation {
    source: Option<String>,
}

pub(super) async fn ai_item(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((module, id, index)): Path<(String, String, usize)>,
    axum::extract::Query(navigation): axum::extract::Query<AiItemNavigation>,
) -> Response {
    if let Err(response) = authorize_watch_read(&state, &headers).await {
        return response;
    }
    let Some(module_kind) = ai_module(&module) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let question = AiPracticeQuestionId {
        module: module_kind,
        session_id: id,
        question: index,
    };
    if !question.is_valid() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if navigation
        .source
        .as_deref()
        .is_some_and(|source| source != "favorites")
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    entry(State(state)).await.into_response()
}
