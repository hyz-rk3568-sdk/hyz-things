use super::*;
use hyz_things::domain::ai_practice::{AiPracticeModule, AiPracticeQuestionId, AiPracticeTool};
use std::{cell::Cell, rc::Rc};

const FAVORITES: &str = "/api/v1/study/ai-practice/favorites";

/// One state instance drives the favorite marker and the AI 解析与追问 tab in
/// both pane headers, so the two copies can never disagree. The conversation
/// itself lives in the shared `use_ai_conversation` transport.
#[derive(Clone, PartialEq)]
pub(crate) struct AiPracticeReview {
    pub conversation: AiConversation,
    pub method_card_counts: String,
    pub favorite: Option<bool>,
    pub favorite_busy: bool,
    pub favorite_error: Option<String>,
    /// The source method card behind this generated question. Edit/delete only:
    /// AI practice has no question UUID to create a second card from.
    pub flashcard: Option<FavoritePreview>,
    pub flashcard_error: Option<String>,
    pub flashcard_open: UseStateHandle<bool>,
    pub on_favorite: Callback<MouseEvent>,
    pub on_flashcard: Callback<MouseEvent>,
    pub on_flashcard_close: Callback<()>,
    pub on_flashcard_changed: Callback<()>,
}

#[hook]
pub(crate) fn use_ai_practice_review(
    id: Option<AiPracticeQuestionId>,
    card_id: Option<String>,
    csrf: String,
) -> AiPracticeReview {
    let conversation = use_ai_conversation(id.clone(), csrf.clone());
    let counts = use_state(|| None::<(AiPracticeQuestionId, String)>);
    {
        let counts = counts.clone();
        let key = (id.clone(), card_id.clone());
        use_effect_with(key, move |(id, card_id)| {
            let alive = Rc::new(Cell::new(true));
            if let Some(id) = id.clone() {
                let pending = alive.clone();
                let counts = counts.clone();
                let card_id = card_id.clone();
                spawn_local(async move {
                    let text = if let Some(card_id) = card_id {
                        let (url, field) = match id.module {
                            AiPracticeModule::DataAnalysis => {
                                ("/api/v1/study/data-analysis/status", Some("card_stats"))
                            }
                            AiPracticeModule::LogicJudgment => {
                                ("/api/v1/study/logic-judgment/card-performance", None)
                            }
                            AiPracticeModule::QuantitativeRelations => (
                                "/api/v1/study/quantitative-relations/card-performance",
                                None,
                            ),
                        };
                        let response = fetch_json::<serde_json::Value>(url, "方法卡统计").await;
                        let values = response.ok().and_then(|value| {
                            let entries = match field {
                                Some(field) => value.get(field)?.as_array()?,
                                None => value.as_array()?,
                            };
                            let card = entries.iter().find(|entry| {
                                entry.get("card_id").and_then(|value| value.as_str())
                                    == Some(card_id.as_str())
                            })?;
                            let answered = card.get("answered_count")?.as_u64()?;
                            let correct = card.get("correct_count")?.as_u64()?;
                            Some((correct, answered.checked_sub(correct)?))
                        });
                        values
                            .map(|(correct, wrong)| {
                                format!("方法卡累计：做对 {correct} 次 · 做错 {wrong} 次")
                            })
                            .unwrap_or_else(|| "方法卡累计：统计暂不可用".to_owned())
                    } else {
                        "方法卡累计：未关联方法卡".to_owned()
                    };
                    if pending.get() {
                        counts.set(Some((id, text)));
                    }
                });
            }
            move || alive.set(false)
        });
    }
    let method_card_counts = counts
        .as_ref()
        .as_ref()
        .filter(|(source, _)| Some(source) == id.as_ref())
        .map(|(_, text)| text.clone())
        .unwrap_or_else(|| "方法卡累计：正在加载".to_owned());
    // Keep the question alongside the tag so a stale value from the previous
    // question can never prune the newly opened favorite.
    let favorite_state = use_state(|| None::<(AiPracticeQuestionId, bool)>);
    let favorite_busy = use_state(|| false);
    let favorite_error = use_state(|| None::<String>);
    let flashcard = use_state(|| None::<FavoritePreview>);
    let flashcard_error = use_state(|| None::<String>);
    let flashcard_open = use_state(|| false);
    let flashcard_revision = use_state(|| 0_u64);
    {
        let favorite_state = favorite_state.clone();
        let favorite_error = favorite_error.clone();
        use_effect_with(id.clone(), move |id| {
            favorite_state.set(None);
            favorite_error.set(None);
            let alive = Rc::new(Cell::new(true));
            if let Some(id) = id.clone() {
                let pending = alive.clone();
                spawn_local(async move {
                    match fetch_json::<Vec<AiPracticeQuestionId>>(FAVORITES, "练习收藏").await {
                        Ok(items) if pending.get() => {
                            favorite_state.set(Some((id.clone(), items.contains(&id))))
                        }
                        // A background read failure leaves the state unknown; headers stay compact.
                        _ => {}
                    }
                });
            }
            move || alive.set(false)
        });
    }
    {
        let flashcard = flashcard.clone();
        let flashcard_error = flashcard_error.clone();
        let flashcard_open = flashcard_open.clone();
        use_effect_with(
            (card_id.clone(), *flashcard_revision),
            move |(card_id, _)| {
                flashcard.set(None);
                flashcard_error.set(None);
                flashcard_open.set(false);
                let alive = Rc::new(Cell::new(true));
                if let Some(card_id) = card_id.clone() {
                    let pending = alive.clone();
                    let flashcard = flashcard.clone();
                    let flashcard_error = flashcard_error.clone();
                    spawn_local(async move {
                        match fetch_json::<FavoritePreview>(
                            &format!("/api/v1/study/cards/{card_id}/flashcard-preview"),
                            "闪卡",
                        )
                        .await
                        {
                            Ok(preview) if pending.get() => flashcard.set(Some(preview)),
                            Err(_) if pending.get() => {
                                flashcard_error.set(Some("来源方法卡已不可用".into()));
                            }
                            _ => {}
                        }
                    });
                }
                move || alive.set(false)
            },
        );
    }
    let toggle_favorite = {
        let id = id.clone();
        let csrf = csrf.clone();
        let favorite_state = favorite_state.clone();
        let busy = favorite_busy.clone();
        let favorite_error = favorite_error.clone();
        Callback::from(move |_| {
            let current = favorite_state
                .as_ref()
                .as_ref()
                .filter(|(source, _)| Some(source) == id.as_ref())
                .map(|(_, favorite)| *favorite);
            let (Some(id), Some(current)) = (id.clone(), current) else {
                return;
            };
            if *busy {
                return;
            }
            busy.set(true);
            favorite_error.set(None);
            let favorite_state = favorite_state.clone();
            let busy = busy.clone();
            let favorite_error = favorite_error.clone();
            let csrf = csrf.clone();
            spawn_local(async move {
                let body = serde_json::json!({"id":id,"favorite":!current});
                match post_json(FAVORITES, &csrf, &body, "练习收藏").await {
                    Ok(_) => favorite_state.set(Some((id.clone(), !current))),
                    Err(message) => favorite_error.set(Some(message)),
                }
                busy.set(false);
            });
        })
    };
    let on_flashcard = {
        let flashcard_open = flashcard_open.clone();
        Callback::from(move |_: MouseEvent| flashcard_open.set(true))
    };
    let on_flashcard_close = {
        let flashcard_open = flashcard_open.clone();
        Callback::from(move |_| flashcard_open.set(false))
    };
    let on_flashcard_changed = {
        let revision = flashcard_revision.clone();
        Callback::from(move |_| revision.set(*revision + 1))
    };
    AiPracticeReview {
        method_card_counts,
        conversation,
        favorite: favorite_state
            .as_ref()
            .as_ref()
            .filter(|(source, _)| Some(source) == id.as_ref())
            .map(|(_, favorite)| *favorite),
        favorite_busy: *favorite_busy,
        favorite_error: (*favorite_error).clone(),
        flashcard: (*flashcard).clone(),
        flashcard_error: (*flashcard_error).clone(),
        flashcard_open,
        on_favorite: toggle_favorite,
        on_flashcard,
        on_flashcard_close,
        on_flashcard_changed,
    }
}

#[derive(Properties, PartialEq)]
pub(crate) struct AiPracticeHeaderControlsProps {
    pub review: AiPracticeReview,
}

#[function_component(AiPracticeHeaderControls)]
pub(crate) fn ai_practice_header_controls(props: &AiPracticeHeaderControlsProps) -> Html {
    let review = &props.review;
    let conversation = &review.conversation;
    let favorite_label = if review.favorite == Some(true) {
        "取消收藏"
    } else {
        "收藏题目"
    };
    html! {
        <div class="flex shrink-0 items-center gap-0" role="group" aria-label="AI 解析与收藏">
                <QuestionHeaderActions favorite={review.favorite} favorite_busy={review.favorite_busy}
                    favorite_label={favorite_label} favorite_test_id="ai-practice-favorite"
                    on_favorite={review.on_favorite.clone()}
                    flashcard_count={review.flashcard.as_ref().map(|preview| preview.existing.len())}
                    flashcard_can_create={false}
                    flashcard_create_test_id="ai-practice-flashcard-create" flashcard_manage_test_id="ai-practice-flashcard-manage"
                    on_flashcard={review.on_flashcard.clone()}/>
                <QuestionAiModeTabs active={conversation.active}
                    original_test_id="ai-practice-answer-tab" ai_test_id="ai-practice-agent-tab"
                    original_label="答案与解析" ai_label="AI 解析与追问"
                    original={conversation.on_original.clone()} ai={conversation.on_ai.clone()}/>
                <QuestionAiMoreMenu can_delete={conversation.can_delete} delete={conversation.on_request_delete.clone()}
                    reset_key={conversation.status.clone()}
                    button_test_id="ai-practice-agent-more" delete_test_id="ai-practice-agent-delete"
                    button_label="更多 AI 操作" delete_label="删除 AI 会话"/>
                if let Some(message) = review.favorite_error.as_ref() {
                    <span class="text-error" role="alert" title={message.clone()} aria-label={message.clone()}>{"⚠"}</span>
                }
        </div>
    }
}

#[derive(Properties, PartialEq)]
pub(crate) struct AiPracticeAgentPageProps {
    pub review: AiPracticeReview,
    /// Answer options and attempt stats shown above the transcript, matching
    /// the question-bank review pane.
    #[prop_or_default]
    pub question: Option<Html>,
}

#[function_component(AiPracticeAgentPage)]
pub(crate) fn ai_practice_agent_page(props: &AiPracticeAgentPageProps) -> Html {
    let conversation = &props.review.conversation;
    let running = conversation.status == "running";
    let has_messages = !conversation.messages.is_empty();
    let status = ai_conversation_status_label(Some(conversation.status.as_str()), running);
    let scroller = use_node_ref();
    let input_ref = use_node_ref();
    {
        let input_ref = input_ref.clone();
        use_effect_with(conversation.draft.clone(), move |_| {
            if let Some(input) = input_ref.cast::<web_sys::HtmlTextAreaElement>() {
                let _ = input.style().set_property("height", "auto");
                let _ = input.style().set_property(
                    "height",
                    &format!("{}px", input.scroll_height().clamp(24, 160)),
                );
            }
            || ()
        });
    }
    let restart_confirm = use_state(|| false);
    let reset = conversation.messages.is_empty() && conversation.partial.is_empty();
    let (new_content, on_messages_scroll, scroll_to_bottom, _follow_now) = use_follow_bottom(
        scroller.clone(),
        (
            conversation.messages.len(),
            conversation.partial.len(),
            conversation.status.clone(),
        ),
        reset,
        Callback::from(|_| ()),
    );
    let can_send = !conversation.busy
        && (!has_messages
            || !conversation.draft.trim().is_empty()
            || !conversation.attachments.is_empty());
    let placeholder = if has_messages {
        "输入消息…"
    } else {
        "输入解析要求（可选）…"
    };
    let composer = html! {
        <AiComposerArea test_id="ai-practice-agent-composer-area">
            if *new_content {
                <button type="button" class="btn btn-circle btn-sm absolute bottom-full left-1/2 z-10 -translate-x-1/2 border border-base-content/15 bg-base-100 shadow-md"
                    aria-label="有新内容，回到底部" data-testid="ai-practice-agent-scroll-bottom"
                    onclick={scroll_to_bottom.clone()}>{"↓"}</button>
            }
            {ai_composer(AiComposer {
                id: "ai-practice-agent-input", input_ref: input_ref.clone(),
                compose_testid: "ai-practice-agent-compose",
                input_testid: "ai-practice-agent-input-field",
                button_testid: if running {"ai-practice-agent-stop"} else {"ai-practice-agent-send"},
                value: conversation.draft.as_str(), max_length: 8000, read_only: false,
                placeholder,
                button_label: if running {"停止生成"} else if has_messages {"发送追问"} else {"开始 AI 解析"},
                is_stop: running,
                disabled: !running && !can_send,
                endpoint: conversation.attachments_endpoint.clone(), csrf: conversation.csrf.clone(),
                attachments: conversation.attachments.clone(), uploading: conversation.uploading.clone(),
                picker_disabled: conversation.busy || running, picker_testid: "ai-practice-agent-images",
                oninput: conversation.on_input.clone(), onkeydown: conversation.on_keydown.clone(),
                onclick: if running {conversation.on_stop.clone()} else {conversation.on_send.clone()},
            })}
        </AiComposerArea>
    };
    let overlay = html! {
        <AiDeleteDialog visible={conversation.delete_open}
            test_prefix="ai-practice-agent-delete" aria_label="确认删除 AI 会话"
            prompt="确定删除这道题的 AI 会话和全部追问吗？"
            error={conversation.delete_error.clone()} submitting={conversation.deleting}
            on_cancel={conversation.on_cancel_delete.clone()}
            on_confirm={conversation.on_confirm_delete.clone()}/>
    };
    enum AgentRow {
        Message(usize),
        Tools(Vec<AiPracticeTool>),
    }
    let rows = {
        let mut rows = Vec::new();
        let mut tools = Vec::new();
        for (index, message) in conversation.messages.iter().enumerate() {
            if let Some(tool) = message.tool.as_ref() {
                tools.push(tool.clone());
            } else {
                if !tools.is_empty() {
                    rows.push(AgentRow::Tools(std::mem::take(&mut tools)));
                }
                rows.push(AgentRow::Message(index));
            }
        }
        if !tools.is_empty() {
            rows.push(AgentRow::Tools(tools));
        }
        rows
    };
    html! {
        <AiReviewPanel section_test_id="ai-practice-agent-page" messages_test_id="ai-practice-agent-messages"
            question_test_id={Some(AttrValue::from("ai-practice-agent-question-content"))}
            status_test_id="ai-practice-agent-status"
            messages_ref={scroller} on_messages_scroll={on_messages_scroll}
            question={props.question.clone()}
            title="AI 解析与追问" status={status} composer={composer} overlay={overlay}>
            if let Some(message) = conversation.error.as_ref() {
                <p class="text-sm text-error" role="alert">{message.clone()}</p>
            }
            if conversation.restore_failed {
                <section class="rounded-box border border-warning/40 bg-warning/10 p-3 text-sm"
                    data-testid="ai-practice-agent-restore">
                    <p>{"原解析会话已无法恢复。新建会话会重新发送完整题目，之前的对话不会保留。"}</p>
                    if *restart_confirm {
                        <p class="mt-2">{"确认用当前题目重新开始解析？"}</p>
                        <div class="mt-2 flex gap-2">
                            <button type="button" class="btn btn-warning btn-sm"
                                data-testid="ai-practice-agent-restart-confirm"
                                disabled={conversation.busy}
                                onclick={conversation.on_restart.clone()}>{"确认新建"}</button>
                            <button type="button" class="btn btn-ghost btn-sm"
                                data-testid="ai-practice-agent-restart-cancel"
                                onclick={Callback::from({let restart_confirm=restart_confirm.clone();move |_|restart_confirm.set(false)})}>{"取消"}</button>
                        </div>
                    } else {
                        <button type="button" class="btn btn-outline btn-sm mt-2"
                            data-testid="ai-practice-agent-restart"
                            onclick={Callback::from({let restart_confirm=restart_confirm.clone();move |_|restart_confirm.set(true)})}>{"重新开始解析"}</button>
                    }
                </section>
            }
            if !has_messages && !running && conversation.error.is_none() {
                <p class="text-sm text-base-content/60">{"AI 根据原题、相关给定材料和你的要求进行解析，来源参考答案仅作参考。"}</p>
            }
            {for rows.iter().map(|row| match row {
                AgentRow::Tools(tools) => html! { <AiToolActivity tools={tools.clone()}/> },
                AgentRow::Message(index) => {
                    let message = &conversation.messages[*index];
                    html! {
                        <AiMessageRow assistant={message.role != "user"}
                            content={if message.role == "assistant" {
                                html! { <AiReply content={message.content.clone()}/> }
                            } else {
                                html! { <div class="study-markdown">{render_question_bank_markdown(&message.content)}</div> }
                            }}/>
                    }
                }
            })}
            if !conversation.partial.is_empty() {
                <div class="py-2" data-testid="ai-practice-agent-stream">
                    <div class="mb-2 text-xs font-semibold text-base-content/60">{"AI 正在回复"}</div>
                    <StreamingMarkdown markdown={conversation.partial.clone()} complete={streaming_markdown_complete(&conversation.partial)}/>
                </div>
            }
        </AiReviewPanel>
    }
}

#[derive(Clone, PartialEq)]
struct AiFavoriteRow {
    id: AiPracticeQuestionId,
    title: String,
    group: String,
    category: String,
}

async fn load_favorite_ids(module: AiPracticeModule) -> Result<Vec<AiPracticeQuestionId>, String> {
    let items = fetch_json::<Vec<AiPracticeQuestionId>>(FAVORITES, "练习收藏").await?;
    Ok(items
        .into_iter()
        .filter(|item| item.module == module)
        .collect())
}

#[derive(Properties, PartialEq)]
pub(crate) struct AiPracticeFavoritesButtonProps {
    pub module: AiPracticeModule,
    pub open: bool,
    pub onclick: Callback<MouseEvent>,
}

#[function_component(AiPracticeFavoritesButton)]
pub(crate) fn ai_practice_favorites_button(props: &AiPracticeFavoritesButtonProps) -> Html {
    let count = use_state(|| None::<usize>);
    {
        let count = count.clone();
        let module = props.module;
        use_effect_with(module, move |_| {
            let alive = Rc::new(Cell::new(true));
            let pending = alive.clone();
            spawn_local(async move {
                if let Ok(items) = load_favorite_ids(module).await {
                    if pending.get() {
                        count.set(Some(items.len()));
                    }
                }
            });
            move || alive.set(false)
        });
    }
    html! {
        <button type="button"
            class={classes!("btn","btn-sm",if props.open {"btn-primary"} else {"btn-outline"})}
            data-testid="ai-practice-favorites" aria-pressed={props.open.to_string()}
            onclick={props.onclick.clone()}>
            {"我的收藏"}
            if let Some(count) = *count {
                <span class={classes!("question-bank-count","font-bold",
                    if props.open {"bg-white text-primary"} else {"bg-primary/10 text-primary"})}
                    data-testid="ai-practice-favorites-count">{count}</span>
            }
        </button>
    }
}

#[derive(Properties, PartialEq)]
pub(crate) struct AiPracticeFavoritesPageProps {
    pub module: AiPracticeModule,
    pub subject: AttrValue,
    /// Every question currently shown by the browser, in display order, plus
    /// the clicked position. The review page uses the whole list so its answer
    /// sheet and page turns cover only the saved questions.
    pub on_open: Callback<(Vec<AiPracticeQuestionId>, usize)>,
    pub on_back: Callback<MouseEvent>,
}

#[function_component(AiPracticeFavoritesPage)]
pub(crate) fn ai_practice_favorites_page(props: &AiPracticeFavoritesPageProps) -> Html {
    let entries = use_state(|| None::<Vec<AiFavoriteRow>>);
    let selected_group = use_state(String::new);
    let selected_category = use_state(String::new);
    let error = use_state(|| None::<String>);
    {
        let entries = entries.clone();
        let error = error.clone();
        let module = props.module;
        use_effect_with(module, move |_| {
            let alive = Rc::new(Cell::new(true));
            let pending = alive.clone();
            spawn_local(async move {
                let items = match load_favorite_ids(module).await {
                    Ok(items) => items,
                    Err(message) => {
                        if pending.get() {
                            error.set(Some(message));
                        }
                        return;
                    }
                };
                let root = match module {
                    AiPracticeModule::DataAnalysis => "/api/v1/study/data-analysis",
                    AiPracticeModule::LogicJudgment => "/api/v1/study/logic-judgment",
                    AiPracticeModule::QuantitativeRelations => {
                        "/api/v1/study/quantitative-relations"
                    }
                };
                let mut sessions =
                    std::collections::BTreeMap::<String, Option<serde_json::Value>>::new();
                for item in &items {
                    if !sessions.contains_key(&item.session_id) {
                        let result = fetch_json::<serde_json::Value>(
                            &format!("{root}/runs/{}/result", item.session_id),
                            "练习详情",
                        )
                        .await
                        .ok();
                        sessions.insert(item.session_id.clone(), result);
                    }
                }
                let items = items
                    .into_iter()
                    .map(|item| {
                        let title = sessions
                            .get(&item.session_id)
                            .and_then(Option::as_ref)
                            .and_then(|run| run.get("questions"))
                            .and_then(|questions| questions.get(item.question))
                            .and_then(|question| question.get("question"))
                            .and_then(|text| text.as_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                format!("第 {} 题（练习详情暂不可用）", item.question + 1)
                            });
                        let path = sessions
                            .get(&item.session_id)
                            .and_then(Option::as_ref)
                            .and_then(|run| run.get("questions"))
                            .and_then(|questions| questions.get(item.question))
                            .and_then(|question| question.get("card_path"))
                            .and_then(|path| path.as_str());
                        let (group, category) =
                            hyz_things::domain::ai_practice::favorite_card_category(path);
                        AiFavoriteRow {
                            id: item,
                            title,
                            group,
                            category,
                        }
                    })
                    .collect();
                if pending.get() {
                    entries.set(Some(items));
                }
            });
            move || alive.set(false)
        });
    }
    let mut groups =
        std::collections::BTreeMap::<String, std::collections::BTreeMap<String, usize>>::new();
    if let Some(items) = entries.as_ref() {
        for item in items {
            *groups
                .entry(item.group.clone())
                .or_default()
                .entry(item.category.clone())
                .or_default() += 1;
        }
    }
    let filtered = entries
        .as_ref()
        .map(|items| {
            items
                .iter()
                .filter(|item| {
                    (selected_group.is_empty() || *selected_group == item.group)
                        && (selected_category.is_empty() || *selected_category == item.category)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let browser_groups = groups
        .iter()
        .map(|(group, categories)| CollectionBrowserGroup {
            name: group.clone(),
            summary: format!("{} 题", categories.values().sum::<usize>()),
            value: categories.values().sum(),
            max: entries.as_ref().map_or(0, Vec::len),
            categories: categories
                .iter()
                .map(|(name, count)| (name.clone(), *count))
                .collect(),
        })
        .collect::<Vec<_>>();
    let rows = filtered
        .iter()
        .map(|item| CollectionBrowserRow {
            title: item.title.clone(),
            subtitle: format!(
                "{} / {} · 第 {} 题",
                item.group,
                item.category,
                item.id.question + 1
            ),
            badge: "AI".to_owned(),
            disabled: false,
        })
        .collect::<Vec<_>>();
    let result_count = format!("{} 题", rows.len());
    let on_open = {
        let ids = filtered
            .iter()
            .map(|item| item.id.clone())
            .collect::<Vec<_>>();
        let on_open = props.on_open.clone();
        Callback::from(move |index: usize| {
            if index < ids.len() {
                on_open.emit((ids.clone(), index));
            }
        })
    };
    let on_select_all = Callback::from({
        let selected_group = selected_group.clone();
        let selected_category = selected_category.clone();
        move |_| {
            selected_group.set(String::new());
            selected_category.set(String::new());
        }
    });
    let on_select_group = Callback::from({
        let selected_group = selected_group.clone();
        let selected_category = selected_category.clone();
        move |group: String| {
            selected_group.set(group);
            selected_category.set(String::new());
        }
    });
    let on_select_category = Callback::from({
        let selected_group = selected_group.clone();
        let selected_category = selected_category.clone();
        move |(group, category): (String, String)| {
            selected_group.set(group);
            selected_category.set(category);
        }
    });
    let body = if let Some(message) = error.as_ref() {
        html! { <p class="text-sm text-error" role="alert">{message.clone()}</p> }
    } else if let Some(items) = entries.as_ref() {
        if items.is_empty() {
            html! { <p class="text-sm text-base-content/60">{"暂无收藏题目"}</p> }
        } else {
            html! {
                <QuestionCollectionBrowser groups={browser_groups} rows={rows}
                    selected_group={(*selected_group).clone()} selected_category={(*selected_category).clone()}
                    groups_label="按卡组查看" all_label={format!("全部题目 {}", items.len())}
                    all_selected={selected_group.is_empty()}
                    result_label="筛选结果" result_count={result_count}
                    empty_label="这个分类还没有题目。"
                    group_test_id="ai-practice-favorite-group" category_test_id="ai-practice-favorite-category"
                    item_test_id="ai-practice-favorite-item"
                    on_select_all={on_select_all} on_select_group={on_select_group}
                    on_select_category={on_select_category} on_open={on_open}/>
            }
        }
    } else {
        html! { <p class="text-sm text-base-content/60">{"正在加载收藏…"}</p> }
    };
    let count_label = match (error.as_ref(), entries.as_ref()) {
        (Some(_), _) => "加载失败".to_owned(),
        (None, Some(items)) => format!("共 {} 题", items.len()),
        (None, None) => "正在加载…".to_owned(),
    };
    html! {
        <TrainingSetupLayout test_id="ai-practice-favorites-page" wide={true}
            heading={Some(html! {
                <div class="flex items-center justify-between gap-3">
                    <div class="min-w-0">
                        <h2 class="text-xl font-bold">{"我的收藏"}</h2>
                        <p class="text-xs text-base-content/60">{props.subject.clone()}{" · "}{count_label}</p>
                    </div>
                    <button type="button" class="btn btn-outline btn-sm" data-testid="ai-practice-favorites-back"
                        onclick={props.on_back.clone()}>{"← 返回练习历史"}</button>
                </div>
            })}>
            <div class="space-y-3" data-testid="ai-practice-favorites-page-content">{body}</div>
        </TrainingSetupLayout>
    }
}
