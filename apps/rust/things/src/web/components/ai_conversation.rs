//! Shared AI conversation surface. One transport drives the simple
//! full-state agent protocol used by AI practice, while the status labels,
//! message rows and delete dialog are shared with the question-bank review.
//! The question-bank transport keeps its idempotent request/receipt recovery
//! on top of the same presentation pieces.
use super::*;
use gloo_timers::callback::Interval;
use hyz_things::domain::ai_practice::{
    AiPracticeAgentState, AiPracticeMessage, AiPracticeModule, AiPracticeQuestionId, AiPracticeTool,
};
use std::{cell::Cell, rc::Rc};

const AGENT: &str = "/api/v1/study/ai-practice/agent";

fn module_key(module: AiPracticeModule) -> &'static str {
    match module {
        AiPracticeModule::DataAnalysis => "data_analysis",
        AiPracticeModule::LogicJudgment => "logic_judgment",
        AiPracticeModule::QuantitativeRelations => "quantitative_relations",
    }
}

fn practice_request_key(id: &AiPracticeQuestionId) -> String {
    format!(
        "hyz.ai-practice.request.{}.{}.{}",
        module_key(id.module),
        id.session_id,
        id.question
    )
}

fn practice_request_read(id: &AiPracticeQuestionId) -> String {
    web_sys::window()
        .and_then(|window| window.session_storage().ok().flatten())
        .and_then(|storage| storage.get_item(&practice_request_key(id)).ok().flatten())
        .unwrap_or_default()
}

fn practice_request_write(id: &AiPracticeQuestionId, value: &str) {
    if let Some(storage) =
        web_sys::window().and_then(|window| window.session_storage().ok().flatten())
    {
        let key = practice_request_key(id);
        if value.is_empty() {
            let _ = storage.remove_item(&key);
        } else {
            let _ = storage.set_item(&key, value);
        }
    }
}

/// One id per unanswered turn; a resend after a lost response reuses it so the
/// server can recognise the turn it already accepted.
fn practice_request_id(id: &AiPracticeQuestionId) -> String {
    let existing = practice_request_read(id);
    if !existing.is_empty() {
        return existing;
    }
    let generated = format!(
        "{}-{}",
        js_sys::Date::now() as i64,
        (js_sys::Math::random() * 1_000_000_000.0) as u64
    );
    practice_request_write(id, &generated);
    generated
}

fn practice_draft_key(id: &AiPracticeQuestionId) -> String {
    format!(
        "hyz.ai-practice.draft.{}.{}.{}",
        module_key(id.module),
        id.session_id,
        id.question
    )
}

fn practice_draft_read(id: &AiPracticeQuestionId) -> String {
    web_sys::window()
        .and_then(|window| window.session_storage().ok().flatten())
        .and_then(|storage| storage.get_item(&practice_draft_key(id)).ok().flatten())
        .unwrap_or_default()
}

fn practice_draft_write(id: &AiPracticeQuestionId, value: &str) {
    if let Some(storage) =
        web_sys::window().and_then(|window| window.session_storage().ok().flatten())
    {
        let key = practice_draft_key(id);
        if value.is_empty() {
            let _ = storage.remove_item(&key);
        } else {
            let _ = storage.set_item(&key, value);
        }
    }
}

fn has_existing_ai_analysis(state: &AiPracticeAgentState) -> bool {
    state.status == "running"
        || state
            .messages
            .iter()
            .any(|message| message.role == "assistant" && !message.content.trim().is_empty())
}

/// Header/status copy shared by every AI 解析与追问 surface.
pub(crate) fn ai_conversation_status_label(status: Option<&str>, running: bool) -> &'static str {
    if running {
        return "正在生成";
    }
    match status {
        Some("complete") => "已完成",
        Some("stopped") => "已停止",
        Some("failed") => "生成失败",
        Some("running") => "正在生成",
        Some("loading") => "正在加载",
        Some(_) => "未生成",
        None => "正在加载",
    }
}

#[derive(Properties, PartialEq)]
pub(crate) struct AiMessageRowProps {
    pub assistant: bool,
    #[prop_or("AI 解析")]
    pub assistant_label: &'static str,
    #[prop_or("你的追问")]
    pub user_label: &'static str,
    #[prop_or_default]
    pub test_id: Option<AttrValue>,
    pub content: Html,
}

#[function_component(AiMessageRow)]
pub(crate) fn ai_message_row(props: &AiMessageRowProps) -> Html {
    html! {
        <div class={if props.assistant {"py-2"} else {"rounded-xl bg-primary/10 p-3"}}
            data-testid={props.test_id.clone()}>
            <div class="mb-2 text-xs font-semibold text-base-content/60">
                {if props.assistant { props.assistant_label } else { props.user_label }}
            </div>
            {props.content.clone()}
        </div>
    }
}

/// Sticky-bottom behavior shared by every AI transcript: keep following new
/// output while the reader is at the bottom, otherwise surface a jump-to-bottom
/// button. Returning to a restored review question keeps its saved position.
#[hook]
pub(crate) fn use_follow_bottom<K>(
    scroller: NodeRef,
    key: K,
    reset: bool,
    forward_scroll: Callback<Event>,
) -> (
    UseStateHandle<bool>,
    Callback<Event>,
    Callback<MouseEvent>,
    Callback<()>,
)
where
    K: PartialEq + 'static,
{
    let follow_bottom = use_mut_ref(|| true);
    let new_content = use_state(|| false);
    {
        let scroller = scroller.clone();
        let follow_bottom = follow_bottom.clone();
        let new_content = new_content.clone();
        use_effect_with(key, move |_| {
            if let Some(element) = scroller.cast::<web_sys::HtmlElement>() {
                if reset {
                    // A new question starts a fresh transcript; resume following it.
                    *follow_bottom.borrow_mut() = true;
                    new_content.set(false);
                    element.set_scroll_top(0);
                } else if element.has_attribute("data-review-scroll-restoring") {
                    // Returning to a review question restores its saved position
                    // after AI history arrives; never override it with chat autoscroll.
                    *follow_bottom.borrow_mut() = false;
                    new_content.set(false);
                } else if *follow_bottom.borrow() {
                    element.set_scroll_top(element.scroll_height());
                    new_content.set(false);
                } else {
                    new_content.set(true);
                }
            }
            || ()
        });
    }
    let on_scroll = {
        let scroller = scroller.clone();
        let follow_bottom = follow_bottom.clone();
        let new_content = new_content.clone();
        Callback::from(move |event: Event| {
            forward_scroll.emit(event);
            if let Some(element) = scroller.cast::<web_sys::HtmlElement>() {
                let near_bottom =
                    element.scroll_height() - element.client_height() - element.scroll_top() <= 48;
                *follow_bottom.borrow_mut() = near_bottom;
                if near_bottom {
                    new_content.set(false);
                }
            }
        })
    };
    let scroll_to_bottom = {
        let scroller = scroller.clone();
        let follow_bottom = follow_bottom.clone();
        let new_content = new_content.clone();
        Callback::from(move |_: MouseEvent| {
            *follow_bottom.borrow_mut() = true;
            if let Some(element) = scroller.cast::<web_sys::HtmlElement>() {
                element.set_scroll_top(element.scroll_height());
            }
            new_content.set(false);
        })
    };
    let follow_now = {
        let follow_bottom = follow_bottom.clone();
        Callback::from(move |_| *follow_bottom.borrow_mut() = true)
    };
    (new_content, on_scroll, scroll_to_bottom, follow_now)
}

#[derive(Properties, PartialEq)]
pub(crate) struct AiDeleteDialogProps {
    pub visible: bool,
    /// Test-id prefix; the dialog appends `-dialog`, `-error`, `-cancel`,
    /// `-confirm` and `-confirm-uncertain`.
    #[prop_or("question-bank-ai-delete")]
    pub test_prefix: &'static str,
    #[prop_or("确认删除 AI 解析")]
    pub aria_label: &'static str,
    #[prop_or("确定删除这道题的 AI 解析和全部追问吗？")]
    pub prompt: &'static str,
    #[prop_or(false)]
    pub confirmation_required: bool,
    #[prop_or(false)]
    pub confirm_uncertain: bool,
    #[prop_or_default]
    pub error: Option<String>,
    pub submitting: bool,
    pub on_cancel: Callback<MouseEvent>,
    pub on_confirm: Callback<MouseEvent>,
    #[prop_or_default]
    pub on_confirm_uncertain: Callback<bool>,
}

#[function_component(AiDeleteDialog)]
pub(crate) fn ai_delete_dialog(props: &AiDeleteDialogProps) -> Html {
    if !props.visible {
        return Html::default();
    }
    let test_id = |suffix: &str| format!("{}{suffix}", props.test_prefix);
    html! {
        <div class="absolute inset-0 z-20 flex items-center justify-center bg-black/40 p-4" role="dialog" aria-modal="true"
            aria-label={props.aria_label} data-testid={test_id("-dialog")}>
            <div class="w-full max-w-sm space-y-4 rounded-box bg-base-100 p-5 shadow-xl">
                <p>{props.prompt}</p>
                if props.confirmation_required {
                    <p class="text-sm text-warning" role="alert">{"远端执行结果不确定，可能仍在运行；删除将清空本地 AI 解析和追问记录，请确认后继续。"}</p>
                    <label class="flex items-start gap-2 text-sm">
                        <input type="checkbox" class="checkbox checkbox-sm"
                            checked={props.confirm_uncertain}
                            data-testid={test_id("-confirm-uncertain")}
                            onchange={Callback::from({let callback=props.on_confirm_uncertain.clone(); move |event: Event| {
                                let input: HtmlInputElement=event.target_unchecked_into();
                                callback.emit(input.checked());
                            }})}/>
                        <span>{"我确认清除可能仍在远端执行的 AI 请求记录。"}</span>
                    </label>
                }
                if let Some(error) = props.error.as_ref() {
                    <p class="text-sm text-error" role="alert" data-testid={test_id("-error")}>{error.clone()}</p>
                }
                <div class="flex justify-end gap-2">
                    <button type="button" class="btn btn-ghost btn-sm" data-testid={test_id("-cancel")} disabled={props.submitting}
                        onclick={props.on_cancel.clone()}>{"取消"}</button>
                    <button type="button" class="btn btn-error btn-sm" data-testid={test_id("-confirm")}
                        disabled={props.submitting || (props.confirmation_required && !props.confirm_uncertain)}
                        onclick={props.on_confirm.clone()}>{"确认删除"}</button>
                </div>
            </div>
        </div>
    }
}

/// One state instance drives the AI tab, composer, delete confirmation and
/// message timeline for a single generated question.
#[derive(Clone, PartialEq)]
pub(crate) struct AiConversation {
    pub active: bool,
    pub status: String,
    pub messages: Vec<AiPracticeMessage>,
    pub partial: String,
    pub error: Option<String>,
    pub busy: bool,
    pub draft: String,
    pub attachments_endpoint: String,
    pub can_delete: bool,
    pub csrf: String,
    pub delete_open: bool,
    pub deleting: bool,
    pub delete_error: Option<String>,
    pub attachments: UseStateHandle<Vec<PendingImage>>,
    pub uploading: UseStateHandle<bool>,
    pub on_input: Callback<InputEvent>,
    pub on_send: Callback<MouseEvent>,
    pub on_stop: Callback<MouseEvent>,
    pub on_keydown: Callback<KeyboardEvent>,
    pub restore_failed: bool,
    pub on_restart: Callback<MouseEvent>,
    pub on_ai: Callback<MouseEvent>,
    pub on_original: Callback<MouseEvent>,
    pub on_request_delete: Callback<MouseEvent>,
    pub on_cancel_delete: Callback<MouseEvent>,
    pub on_confirm_delete: Callback<MouseEvent>,
}

/// Full-state conversation transport: snapshot fetch, SSE stream and the
/// one-second poll fallback while a run is active. Mutations stay here because
/// the endpoint and payload shape are fixed by the AI practice contract.
#[hook]
pub(crate) fn use_ai_conversation(
    id: Option<AiPracticeQuestionId>,
    csrf: String,
) -> AiConversation {
    let active = use_state(|| false);
    let agent = use_state(|| None::<AiPracticeAgentState>);
    let agent_error = use_state(|| None::<String>);
    let agent_busy = use_state(|| false);
    let draft = use_state(String::new);
    let attachments = use_state(Vec::<PendingImage>::new);
    let uploading = use_state(|| false);
    let revision = use_state(|| 0_u64);
    let stream_connected = use_state(|| false);
    let chosen = use_mut_ref(|| false);
    let current_id = use_mut_ref(|| id.clone());
    let draft_revision = use_mut_ref(|| 0_u64);
    *current_id.borrow_mut() = id.clone();
    let agent_endpoint = id.as_ref().map(|id| {
        format!(
            "{AGENT}?module={}&session_id={}&question={}",
            module_key(id.module),
            id.session_id,
            id.question
        )
    });
    let attachments_endpoint = id.as_ref().map(|id| {
        format!(
            "{AGENT}/attachments?module={}&session_id={}&question={}",
            module_key(id.module),
            id.session_id,
            id.question
        )
    });
    let events_endpoint = id.as_ref().map(|id| {
        format!(
            "{AGENT}/events?module={}&session_id={}&question={}",
            module_key(id.module),
            id.session_id,
            id.question
        )
    });
    {
        let agent = agent.clone();
        let agent_error = agent_error.clone();
        let draft = draft.clone();
        let attachments = attachments.clone();
        let uploading = uploading.clone();
        let active = active.clone();
        let chosen = chosen.clone();
        let endpoint = agent_endpoint.clone();
        use_effect_with(id.clone(), move |id| {
            agent.set(None);
            agent_error.set(None);
            draft.set(id.as_ref().map(practice_draft_read).unwrap_or_default());
            attachments.set(Vec::new());
            uploading.set(false);
            active.set(false);
            *chosen.borrow_mut() = false;
            // Match question-bank review: default to the original explanation
            // and only open AI when this question already has a transcript.
            let alive = Rc::new(Cell::new(true));
            if let Some(endpoint) = endpoint.clone() {
                let pending = alive.clone();
                spawn_local(async move {
                    if let Ok(state) =
                        fetch_json::<AiPracticeAgentState>(&endpoint, "AI 解析").await
                    {
                        if pending.get() && !*chosen.borrow() && has_existing_ai_analysis(&state) {
                            agent.set(Some(state));
                            active.set(true);
                            *chosen.borrow_mut() = true;
                        }
                    }
                });
            }
            move || alive.set(false)
        });
    }
    {
        let agent = agent.clone();
        let agent_error = agent_error.clone();
        let connected = stream_connected.clone();
        use_effect_with(
            (id.clone(), events_endpoint.clone(), *active),
            move |(_, endpoint, active)| {
                let alive = Rc::new(Cell::new(true));
                connected.set(false);
                let source = if *active {
                    endpoint.as_ref().and_then(|endpoint| {
                        web_sys::EventSource::new(endpoint).ok().map(|stream| {
                            let onmessage = {
                                let agent = agent.clone();
                                let agent_error = agent_error.clone();
                                let connected = connected.clone();
                                let alive = alive.clone();
                                Closure::wrap(Box::new(move |event: web_sys::MessageEvent| {
                                    let Some(data) = event.data().as_string() else {
                                        return;
                                    };
                                    let Ok(value) =
                                        serde_json::from_str::<AiPracticeAgentState>(&data)
                                    else {
                                        return;
                                    };
                                    if !alive.get() {
                                        return;
                                    }
                                    connected.set(true);
                                    agent_error.set(None);
                                    agent.set(Some(value));
                                })
                                    as Box<dyn FnMut(_)>)
                            };
                            stream.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
                            let onerror = {
                                let connected = connected.clone();
                                Closure::wrap(Box::new(move |_: Event| connected.set(false))
                                    as Box<dyn FnMut(_)>)
                            };
                            stream.set_onerror(Some(onerror.as_ref().unchecked_ref()));
                            (stream, onmessage, onerror)
                        })
                    })
                } else {
                    None
                };
                move || {
                    alive.set(false);
                    if let Some((stream, _, _)) = source {
                        stream.close();
                    }
                }
            },
        );
    }
    let polling = !*stream_connected
        && agent
            .as_ref()
            .as_ref()
            .is_none_or(|state| state.status == "running");
    {
        let agent = agent.clone();
        let agent_error = agent_error.clone();
        let revision = revision.clone();
        use_effect_with(
            (
                id.clone(),
                *revision,
                agent_endpoint.clone(),
                *active,
                polling,
            ),
            move |(_, _, endpoint, active, polling)| {
                let alive = Rc::new(Cell::new(true));
                let timer = if *active && endpoint.is_some() {
                    if let Some(endpoint) = endpoint.clone() {
                        let alive_request = alive.clone();
                        let agent = agent.clone();
                        let agent_error = agent_error.clone();
                        spawn_local(async move {
                            match fetch_json::<AiPracticeAgentState>(&endpoint, "AI 解析").await {
                                Ok(value) if alive_request.get() => agent.set(Some(value)),
                                Err(message) if alive_request.get() => {
                                    agent_error.set(Some(message))
                                }
                                _ => {}
                            }
                        });
                    }
                    (*polling).then(|| {
                        Interval::new(1000, move || revision.set(revision.wrapping_add(1)))
                    })
                } else {
                    None
                };
                move || {
                    alive.set(false);
                    drop(timer);
                }
            },
        );
    }
    let show_ai = {
        let active = active.clone();
        let revision = revision.clone();
        let available = id.is_some();
        let chosen = chosen.clone();
        Callback::from(move |_| {
            *chosen.borrow_mut() = true;
            if !available || *active {
                return;
            }
            active.set(true);
            revision.set(revision.wrapping_add(1));
        })
    };
    let show_original = {
        let active = active.clone();
        let chosen = chosen.clone();
        Callback::from(move |_| {
            *chosen.borrow_mut() = true;
            active.set(false);
        })
    };
    let send = {
        let agent = agent.clone();
        let id = id.clone();
        let csrf = csrf.clone();
        let busy = agent_busy.clone();
        let agent_error = agent_error.clone();
        let revision = revision.clone();
        let draft = draft.clone();
        let attachments = attachments.clone();
        let current_id = current_id.clone();
        let draft_revision = draft_revision.clone();
        Callback::from(move |_: ()| {
            let Some(id) = id.clone() else {
                return;
            };
            if *busy {
                return;
            }
            let images = attachments
                .iter()
                .map(|image| image.id.clone())
                .collect::<Vec<_>>();
            let sent_draft = (*draft).clone();
            let sent_revision = *draft_revision.borrow();
            let request_id = practice_request_id(&id);
            let message = {
                let text = sent_draft.trim().to_owned();
                if text.is_empty() {
                    if images.is_empty() {
                        "请解答本题".to_owned()
                    } else {
                        "请解析图片并说明思路".to_owned()
                    }
                } else {
                    text
                }
            };
            busy.set(true);
            agent_error.set(None);
            let busy = busy.clone();
            let agent_error = agent_error.clone();
            let revision = revision.clone();
            let draft = draft.clone();
            let attachments = attachments.clone();
            let csrf = csrf.clone();
            let current_id = current_id.clone();
            let draft_revision = draft_revision.clone();
            let agent = agent.clone();
            spawn_local(async move {
                match post_json_typed(
                    &format!("{AGENT}/messages"),
                    &csrf,
                    &serde_json::json!({"id":id,"message":message,"attachments":images,"request_id":request_id,"fresh":false}),
                    "AI 解析",
                )
                .await
                {
                    Ok(_) => {
                        practice_request_write(&id, "");
                        if practice_draft_read(&id) == sent_draft {
                            practice_draft_write(&id, "");
                        }
                        if current_id.borrow().as_ref() == Some(&id) {
                            if *draft_revision.borrow() == sent_revision {
                                draft.set(String::new());
                            }
                            attachments.set(Vec::new());
                            revision.set(revision.wrapping_add(1));
                        }
                    }
                    Err(error) => {
                        let message_text = error.to_string();
                        // The server may have accepted the turn before the
                        // response was lost. Confirm against stored state
                        // before offering a resend that would duplicate it.
                        let endpoint = format!(
                            "{AGENT}?module={}&session_id={}&question={}",
                            module_key(id.module),
                            id.session_id,
                            id.question
                        );
                        match fetch_json::<AiPracticeAgentState>(&endpoint, "AI 解析").await {
                            Ok(state)
                                if state.messages.iter().any(|row| {
                                    row.role == "user" && row.content == message
                                }) =>
                            {
                                // The turn is stored; treat it as sent and clear
                                // the pending prompt so it is not sent twice.
                                practice_request_write(&id, "");
                                if current_id.borrow().as_ref() == Some(&id) {
                                    if *draft_revision.borrow() == sent_revision {
                                        draft.set(String::new());
                                        practice_draft_write(&id, "");
                                    }
                                    attachments.set(Vec::new());
                                    revision.set(revision.wrapping_add(1));
                                }
                                agent.set(Some(state));
                            }
                            _ => {
                                // A definite 4xx rejection was not stored, so a
                                // later retry starts a new turn. For 5xx or a
                                // network failure the outcome is unknown; keep
                                // the request id so a resend stays idempotent.
                                if error.status().is_some_and(|status| status < 500) {
                                    practice_request_write(&id, "");
                                    if error.is_code("ai_practice_attachment_expired") {
                                        // Old upload ids cannot be reused; let
                                        // the reader pick the images again.
                                        attachments.set(Vec::new());
                                    }
                                }
                                agent_error.set(Some(message_text));
                            }
                        }
                    }
                }
                busy.set(false);
            });
        })
    };
    let on_send = {
        let send = send.clone();
        Callback::from(move |_: MouseEvent| send.emit(()))
    };
    let on_stop = {
        let id = id.clone();
        let csrf = csrf.clone();
        let busy = agent_busy.clone();
        let agent_error = agent_error.clone();
        let revision = revision.clone();
        Callback::from(move |_: MouseEvent| {
            let Some(id) = id.clone() else {
                return;
            };
            if *busy {
                return;
            }
            busy.set(true);
            let busy = busy.clone();
            let agent_error = agent_error.clone();
            let revision = revision.clone();
            let csrf = csrf.clone();
            spawn_local(async move {
                if let Err(message) = post_json(
                    &format!("{AGENT}/stop"),
                    &csrf,
                    &serde_json::json!({"id":id}),
                    "停止生成",
                )
                .await
                {
                    agent_error.set(Some(message));
                }
                revision.set(revision.wrapping_add(1));
                busy.set(false);
            });
        })
    };
    let on_input = {
        let draft = draft.clone();
        let id = id.clone();
        let draft_revision = draft_revision.clone();
        Callback::from(move |event: InputEvent| {
            let input: web_sys::HtmlTextAreaElement = event.target_unchecked_into();
            let value = input.value();
            let next_revision = draft_revision.borrow().wrapping_add(1);
            *draft_revision.borrow_mut() = next_revision;
            if let Some(id) = id.as_ref() {
                practice_draft_write(id, &value);
            }
            draft.set(value);
        })
    };
    let on_keydown = {
        let send = send.clone();
        let busy = agent_busy.clone();
        let draft = draft.clone();
        let running = agent
            .as_ref()
            .as_ref()
            .is_some_and(|state| state.status == "running");
        Callback::from(move |event: KeyboardEvent| {
            if event.key() != "Enter" || event.shift_key() {
                return;
            }
            event.prevent_default();
            if *busy || running || draft.trim().is_empty() {
                return;
            }
            send.emit(());
        })
    };
    let on_deleted = {
        let agent = agent.clone();
        let agent_error = agent_error.clone();
        let draft = draft.clone();
        let attachments = attachments.clone();
        let revision = revision.clone();
        Callback::from(move |_| {
            agent.set(None);
            agent_error.set(None);
            draft.set(String::new());
            attachments.set(Vec::new());
            revision.set(revision.wrapping_add(1));
        })
    };
    let on_restart = {
        let id = id.clone();
        let csrf = csrf.clone();
        let agent = agent.clone();
        let busy = agent_busy.clone();
        let agent_error = agent_error.clone();
        let revision = revision.clone();
        Callback::from(move |_: MouseEvent| {
            let Some(id) = id.clone() else {
                return;
            };
            if *busy {
                return;
            }
            let message = agent
                .as_ref()
                .as_ref()
                .and_then(|state| {
                    state
                        .messages
                        .iter()
                        .rev()
                        .find(|row| row.role == "user")
                        .map(|row| row.content.clone())
                })
                .filter(|text| !text.trim().is_empty())
                .unwrap_or_else(|| "请重新解答本题".to_owned());
            practice_request_write(&id, "");
            let request_id = practice_request_id(&id);
            busy.set(true);
            agent_error.set(None);
            let busy = busy.clone();
            let agent_error = agent_error.clone();
            let revision = revision.clone();
            let agent = agent.clone();
            let csrf = csrf.clone();
            spawn_local(async move {
                match post_json(
                    &format!("{AGENT}/messages"),
                    &csrf,
                    &serde_json::json!({"id":id,"message":message,"attachments":[],"request_id":request_id,"fresh":true}),
                    "新建 AI 解析会话",
                )
                .await
                {
                    Ok(_) => {
                        practice_request_write(&id, "");
                        agent.set(None);
                        revision.set(revision.wrapping_add(1));
                    }
                    Err(message) => agent_error.set(Some(message)),
                }
                busy.set(false);
            });
        })
    };
    let delete_open = use_state(|| false);
    let deleting = use_state(|| false);
    let delete_error = use_state(|| None::<String>);
    let on_request_delete = {
        let delete_open = delete_open.clone();
        let delete_error = delete_error.clone();
        Callback::from(move |_: MouseEvent| {
            delete_error.set(None);
            delete_open.set(true);
        })
    };
    let on_cancel_delete = {
        let delete_open = delete_open.clone();
        let delete_error = delete_error.clone();
        Callback::from(move |_: MouseEvent| {
            delete_open.set(false);
            delete_error.set(None);
        })
    };
    let on_confirm_delete = {
        let endpoint = agent_endpoint.clone().unwrap_or_default();
        let csrf = csrf.clone();
        let on_deleted = on_deleted.clone();
        let delete_open = delete_open.clone();
        let deleting = deleting.clone();
        let delete_error = delete_error.clone();
        Callback::from(move |_: MouseEvent| {
            if *deleting || endpoint.is_empty() {
                return;
            }
            deleting.set(true);
            delete_error.set(None);
            let endpoint = endpoint.clone();
            let csrf = csrf.clone();
            let on_deleted = on_deleted.clone();
            let delete_open = delete_open.clone();
            let deleting = deleting.clone();
            let delete_error = delete_error.clone();
            spawn_local(async move {
                match delete_json_response::<serde_json::Value>(&endpoint, &csrf, "AI 会话").await
                {
                    Ok(_) => {
                        delete_open.set(false);
                        on_deleted.emit(());
                    }
                    Err(message) => delete_error.set(Some(message)),
                }
                deleting.set(false);
            });
        })
    };
    let state = (*agent).as_ref();
    let restore_failed = state
        .and_then(|state| state.error.as_deref())
        .is_some_and(|error| error.contains("原解析会话无法恢复"));
    let status = state.map(|state| state.status.clone()).unwrap_or_else(|| {
        if *active {
            "loading".to_owned()
        } else {
            "idle".to_owned()
        }
    });
    let messages = state
        .map(|state| state.messages.clone())
        .unwrap_or_default();
    let can_delete = !messages.is_empty() && status != "running";
    AiConversation {
        active: *active,
        status,
        messages,
        partial: state.map(|state| state.partial.clone()).unwrap_or_default(),
        error: (*agent_error)
            .clone()
            .or_else(|| state.and_then(|state| state.error.clone())),
        busy: *agent_busy,
        draft: (*draft).clone(),
        attachments_endpoint: attachments_endpoint.unwrap_or_default(),
        can_delete,
        csrf,
        delete_open: *delete_open,
        deleting: *deleting,
        delete_error: (*delete_error).clone(),
        attachments,
        uploading,
        on_input,
        on_send,
        on_stop,
        on_keydown,
        restore_failed,
        on_restart,
        on_ai: show_ai,
        on_original: show_original,
        on_request_delete,
        on_cancel_delete,
        on_confirm_delete,
    }
}

#[derive(Properties, PartialEq)]
pub(crate) struct AiToolActivityProps {
    pub tools: Vec<AiPracticeTool>,
}

#[function_component(AiToolActivity)]
pub(crate) fn ai_tool_activity(props: &AiToolActivityProps) -> Html {
    let opened = use_state(|| false);
    let toggle = {
        let opened = opened.clone();
        Callback::from(move |_: MouseEvent| opened.set(!*opened))
    };
    let status = if props.tools.iter().any(|tool| tool.status == "running") {
        "running"
    } else if props.tools.iter().any(|tool| tool.status == "failed") {
        "failed"
    } else if props.tools.iter().all(|tool| tool.status == "stopped") {
        "stopped"
    } else {
        "completed"
    };
    let summary = props
        .tools
        .last()
        .map(|tool| {
            if tool.detail.is_empty() {
                tool.name.clone()
            } else {
                tool.detail.clone()
            }
        })
        .unwrap_or_default();
    html! {
        <ToolActivity test_id="ai-practice-agent-tools" summary_test_id="ai-practice-agent-tools-summary"
            label={format!("工具调用 · {status}")} summary={summary}
            opened={*opened} on_toggle={toggle}>
            {for props.tools.iter().map(|tool| tool_execution_item(
                &format!("{} · {}", tool.name, tool.status),
                &tool.detail, "", "ai-practice-agent"))}
        </ToolActivity>
    }
}
