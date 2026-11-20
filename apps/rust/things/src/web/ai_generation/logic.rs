//! Independent logic drills use server-owned answers and deadlines.
use super::*;
use gloo_timers::callback::Interval;
use hyz_things::domain::ai_practice::{AiPracticeModule, AiPracticeQuestionId};

#[derive(Properties, PartialEq)]
pub(crate) struct LogicJudgmentProps {
    pub csrf: String,
    pub on_immersive_change: Callback<bool>,
    pub on_paper_pause_change: Callback<bool>,
    #[prop_or_default]
    pub quantitative: bool,
    #[prop_or_default]
    pub show_history: bool,
}

#[derive(Clone)]
enum LogicAction {
    Prepare,
    Open(String),
    Answer(usize, usize),
    Submit,
    Pause,
    PauseAndExit,
    Result(String, usize),
    Retry(String),
    Prompt,
    ResetPrompt,
    Back,
}

// Practice and review share one two-pane workspace: left is the question,
// right is the options (plus explanations in review). Each pane scrolls
// independently while Apple Pencil ink follows its underlying content.
#[derive(Properties, PartialEq)]
struct LogicScrollPaneProps {
    question_index: usize,
    prefix: &'static str,
    status: &'static str,
    right_title: AttrValue,
    question: Html,
    answers: Html,
    #[prop_or_default]
    header_actions: Html,
    #[prop_or_default]
    ai_page: Option<Html>,
    #[prop_or_default]
    flashcard_page: Option<Html>,
}

#[function_component(LogicScrollPane)]
fn logic_scroll_pane(props: &LogicScrollPaneProps) -> Html {
    let prefix = props.prefix;
    let scroll = use_training_scroll_pair();
    let question_scroll = scroll.first;
    let answer_scroll = scroll.second;
    let question_edges = scroll.first_edges;
    let answer_edges = scroll.second_edges;
    let refresh_edges = scroll.refresh;
    let on_scroll = scroll.on_scroll;
    let scratchpad_open = use_context::<bool>().unwrap_or(false);
    let page = props
        .flashcard_page
        .clone()
        .or_else(|| props.ai_page.clone());
    {
        let question_scroll = question_scroll.clone();
        let answer_scroll = answer_scroll.clone();
        let refresh_edges = refresh_edges.clone();
        use_effect_with((props.question_index, props.status), move |_| {
            if let Some(element) = question_scroll.cast::<web_sys::HtmlElement>() {
                element.set_scroll_top(0);
            }
            if let Some(element) = answer_scroll.cast::<web_sys::HtmlElement>() {
                element.set_scroll_top(0);
            }
            refresh_edges.emit(());
            || ()
        });
    }
    {
        let refresh_edges = refresh_edges.clone();
        use_effect_with(scratchpad_open, move |_| {
            refresh_edges.emit(());
            || ()
        });
    }
    html! {
        <TrainingSplitWorkspace test_id={if props.prefix == "logic" {"logic-scroll-workspace"} else {"quant-scroll-workspace"}} split_at_md={true} resizable={true}
            separator_label="调整题目与选项比例"
            left={html! {
                <section class="flex min-h-0 min-w-0 flex-col overflow-hidden rounded-box bg-base-100"
                    data-testid={format!("{prefix}-question-pane")}>
                <TrainingPaneHeader wrap={true} test_id={format!("{prefix}-question-header")}
                    title={html!{<div class="min-w-0 truncate text-sm font-semibold">{"题干"}</div>}}
                    scroll={if scratchpad_open {html!{
                        <div class="flex shrink-0 gap-1" role="group" aria-label="题目滚动" data-testid={format!("{prefix}-scroll-buttons")}>
                            <MaterialScrollButton passage={question_scroll.clone()} up={true}
                                disabled={!question_edges.can_scroll_up} question_index={props.question_index} target="题目" />
                            <MaterialScrollButton passage={question_scroll.clone()} up={false}
                                disabled={!question_edges.can_scroll_down} question_index={props.question_index} target="题目" />
                        </div>
                    }} else {Html::default()}}/>
                <article ref={question_scroll} onscroll={on_scroll.clone()}
                    class="min-h-0 flex-1 overflow-y-auto overscroll-contain touch-pan-y px-4 pb-8 sm:px-6"
                    data-testid={format!("{prefix}-question-scroll")} data-ink-pane="material">
                    {props.question.clone()}
                </article>
                </section>
            }}
            right={html! {
                <section class="flex min-h-0 min-w-0 flex-col overflow-hidden rounded-box bg-base-100"
                    data-testid={format!("{prefix}-answer-pane")}>
                <TrainingPaneHeader wrap={true} ink={true} test_id={format!("{prefix}-answer-header")}
                    title={html!{<span class="block min-w-0 truncate text-sm font-semibold">{props.right_title.clone()}</span>}}
                    actions={html!{<div class="flex shrink-0 items-center gap-1">
                        if !scratchpad_open {
                            {props.header_actions.clone()}
                        }
                        if scratchpad_open && page.is_none() {
                            <div class="flex shrink-0 gap-1" role="group" aria-label="选项滚动" data-testid={format!("{prefix}-answer-scroll-buttons")}>
                                <MaterialScrollButton passage={answer_scroll.clone()} up={true}
                                    disabled={!answer_edges.can_scroll_up} question_index={props.question_index} target="选项" />
                                <MaterialScrollButton passage={answer_scroll.clone()} up={false}
                                    disabled={!answer_edges.can_scroll_down} question_index={props.question_index} target="选项" />
                            </div>
                        }
                    </div>}}/>
                <article ref={answer_scroll} onscroll={on_scroll}
                    class={classes!("min-h-0", "flex-1", "touch-pan-y", if page.is_some() {"flex flex-col overflow-hidden"} else {"overflow-y-auto overscroll-contain px-4 pb-8 sm:px-6"})}
                    data-testid={format!("{prefix}-answer-scroll")} data-ink-pane="answer">
                    {page.unwrap_or_else(|| props.answers.clone())}
                </article>
                </section>
            }}
        />
    }
}

#[function_component(LogicJudgmentTraining)]
pub(crate) fn logic_judgment_training(props: &LogicJudgmentProps) -> Html {
    let study_clock = use_context::<StudyClockContext>();
    // The same independent-question UI serves formal reasoning and quantitative relations.
    // Data analysis separately uses the same split workspace, navigation, ink and metrics.
    let root: &'static str = if props.quantitative {
        QUANT_ROOT
    } else {
        LOGIC_ROOT
    };
    let prefix: &'static str = if props.quantitative { "quant" } else { "logic" };
    let subject: &'static str = if props.quantitative {
        "数量关系"
    } else {
        "逻辑判断"
    };
    let title: &'static str = if props.quantitative {
        "数量关系训练"
    } else {
        "逻辑判断综合训练"
    };
    let seconds: u64 = if props.quantitative { 900 } else { 600 };
    let subtitle: &'static str = if props.quantitative {
        "经济利润、工程、行程、溶液、最值、排列组合、概率与周期 · 10题/15分钟 · 支持暂停"
    } else {
        "形式推理 · 10题/10分钟 · 支持暂停"
    };
    let pool_description: &'static str = if props.quantitative {
        "按已同步的数量关系方法卡自动选择10张不同有效卡，覆盖经济利润至周期；不出共享材料题组。"
    } else {
        "从直言命题、联言选言假言命题、组合排列、特殊题型的方法卡和错题卡中智能选取10张，不出一拖多题组。"
    };

    let status = use_state(|| None::<LogicStatus>);
    let unfinished = use_state(Vec::<LogicRun>::new);
    let history = use_state(Vec::<LogicHistory>::new);
    let statistics = use_state(Vec::<LogicPerformance>::new);
    let history_open = use_state(|| props.show_history);
    let history_forced = use_state(|| false);
    let favorites_open = use_state(|| false);
    let opened_card = use_state(|| None::<String>);
    let prompt = use_state(String::new);
    let run = use_state(|| None::<LogicRun>);
    let result = use_state(|| None::<LogicResult>);
    let job = use_state(|| None::<String>);
    let activity_job = use_state(|| None::<String>);
    let progress = use_state(String::new);
    let error = use_state(|| None::<String>);
    let busy = use_state(|| false);
    let lock = use_mut_ref(|| false);
    let current = use_state(|| 0usize);
    // Opening a saved question from 我的收藏 walks that saved list only; the
    // original exercise keeps its own navigation when opened from history.
    let favorite_scope = use_state(|| None::<Vec<AiPracticeQuestionId>>);
    let favorite_index = use_state(|| 0usize);
    let favorite_runs = use_mut_ref(std::collections::BTreeMap::<String, LogicResult>::new);
    let practice_id = result.as_ref().as_ref().map(|score| AiPracticeQuestionId {
        module: if props.quantitative {
            AiPracticeModule::QuantitativeRelations
        } else {
            AiPracticeModule::LogicJudgment
        },
        session_id: score.id.clone(),
        question: (*current).min(score.questions.len().saturating_sub(1)),
    });
    let practice_card_id = result.as_ref().as_ref().and_then(|score| {
        score
            .questions
            .get((*current).min(score.questions.len().saturating_sub(1)))
            .map(|question| question.card_id.clone())
    });
    let practice =
        use_ai_practice_review(practice_id.clone(), practice_card_id, props.csrf.clone());
    {
        // Resolve the saved question's run lazily and keep it cached so page
        // turns stay instant even when the favorites span several runs.
        let current = current.clone();
        let result = result.clone();
        let favorite_index = favorite_index.clone();
        let favorite_scope = favorite_scope.clone();
        let favorite_runs = favorite_runs.clone();
        let root = if props.quantitative {
            "/api/v1/study/quantitative-relations"
        } else {
            "/api/v1/study/logic-judgment"
        };
        use_effect_with(
            (*favorite_index, (*favorite_scope).clone()),
            move |(position, scope)| {
                if let Some(id) = scope.as_ref().and_then(|ids| ids.get(*position)).cloned() {
                    current.set(id.question);
                    if let Some(score) = favorite_runs.borrow().get(&id.session_id).cloned() {
                        result.set(Some(score));
                    } else {
                        let cache = favorite_runs.clone();
                        let result = result.clone();
                        spawn_local(async move {
                            if let Ok(score) = read_drill_result(root, &id.session_id).await {
                                cache
                                    .borrow_mut()
                                    .insert(id.session_id.clone(), score.clone());
                                result.set(Some(score));
                            }
                        });
                    }
                }
                || ()
            },
        );
    }
    {
        // Un-favoriting the open question removes it from the saved scope at
        // once; removing the last one returns to the now-empty favorites list.
        let scope = favorite_scope.clone();
        let index = favorite_index.clone();
        let result = result.clone();
        let favorites_open = favorites_open.clone();
        let history_forced = history_forced.clone();
        let practice_id = practice_id.clone();
        let favorite = practice.favorite;
        use_effect_with((favorite, practice_id.clone()), move |(favorite, id)| {
            if *favorite == Some(false) {
                if let (Some(ids), Some(id)) = (scope.as_ref().cloned(), id.clone()) {
                    if let Some(position) = ids.iter().position(|item| *item == id) {
                        let mut next = ids;
                        next.remove(position);
                        if next.is_empty() {
                            scope.set(None);
                            result.set(None);
                            favorites_open.set(true);
                            // The review surface is gone; mount the saved list
                            // so the empty state keeps its return path.
                            history_forced.set(true);
                        } else {
                            index.set(position.min(next.len() - 1));
                            scope.set(Some(next));
                        }
                    }
                }
            }
            || ()
        });
    }
    let reload = use_state(|| 0u32);
    let clock = use_state(Date::now);
    let offset = use_state(|| 0f64);
    let expiry_attempted_run = use_mut_ref(|| None::<String>);
    // Match data-analysis: hydrate Markdown math when the visible question,
    // submitted review, or Flashcard detail is mounted/changed.
    {
        let math_view = (
            run.as_ref().map(|r| {
                (
                    r.id.clone(),
                    r.answers.clone(),
                    r.paused_remaining_ms.is_some(),
                )
            }),
            result.as_ref().map(|r| r.id.clone()),
            *current,
            (*opened_card).clone(),
            *practice.flashcard_open,
            practice
                .flashcard
                .as_ref()
                .map(|preview| preview.existing.first().map(|card| card.back.clone())),
            practice.flashcard_error.clone(),
        );
        use_effect_with(math_view, move |_| {
            hydrate_math();
            || ()
        });
    }
    {
        let clock = clock.clone();
        use_effect_with((), move |_| {
            let timer = Interval::new(250, move || clock.set(Date::now()));
            move || drop(timer)
        });
    }
    {
        let immersive = props.on_immersive_change.clone();
        use_effect_with(
            (run.is_some(), result.is_some()),
            move |(active, reviewing)| {
                immersive.emit(*active || *reviewing);
                move || immersive.emit(false)
            },
        );
    }
    // A paused paper hides the questions; effective study time stops with it.
    {
        let notify = props.on_paper_pause_change.clone();
        let paused = (*run)
            .as_ref()
            .is_some_and(|active| active.paused_remaining_ms.is_some());
        use_effect_with(paused, move |paused| {
            notify.emit(*paused);
            let notify = notify.clone();
            move || notify.emit(false)
        });
    }
    {
        let activity_job = activity_job.clone();
        let (status, unfinished, history, statistics, prompt, job, error) = (
            status.clone(),
            unfinished.clone(),
            history.clone(),
            statistics.clone(),
            prompt.clone(),
            job.clone(),
            error.clone(),
        );
        use_effect_with(*reload, move |_| {
            let alive = Rc::new(Cell::new(true));
            let check = alive.clone();
            spawn_local(async move {
                let loaded = async {
                    let state: LogicStatus =
                        fetch_json(&format!("{root}/status"), "逻辑判断状态").await?;
                    let pending: Vec<LogicRun> =
                        fetch_json(&format!("{root}/unfinished"), "未完成试卷").await?;
                    let records: Vec<LogicHistory> =
                        fetch_json(&format!("{root}/history"), "历史记录").await?;
                    let settings: UserPromptSettings =
                        fetch_json(&format!("{root}/user-prompt"), "用户提示").await?;
                    Ok::<_, String>((state, pending, records, settings))
                }
                .await;
                if !check.get() {
                    return;
                }
                match loaded {
                    Ok((state, pending, records, settings)) => {
                        if let Some(id) = &state.preparing_job_id {
                            activity_job.set(Some(id.clone()));
                        }
                        job.set(state.preparing_job_id.clone());
                        status.set(Some(state));
                        unfinished.set(pending);
                        history.set(records);
                        prompt.set(settings.user_prompt);
                    }
                    Err(message) => error.set(Some(message)),
                }
                match fetch_json::<Vec<LogicPerformance>>(
                    &format!("{root}/card-performance"),
                    "卡片统计",
                )
                .await
                {
                    Ok(items) if check.get() => statistics.set(items),
                    Err(message) if check.get() => error.set(Some(message)),
                    _ => {}
                }
            });
            move || alive.set(false)
        });
    }
    {
        let (job, progress, error, reload) =
            (job.clone(), progress.clone(), error.clone(), reload.clone());
        use_effect_with((*job).clone(), move |id| {
            let alive = Rc::new(Cell::new(true));
            if let Some(id) = id.clone() {
                let check = alive.clone();
                spawn_local(async move {
                    while check.get() {
                        match fetch_json::<PrepareProgress>(
                            &format!("{root}/prepare/{id}"),
                            "出题进度",
                        )
                        .await
                        {
                            Ok(state) if check.get() => {
                                progress.set(format!(
                                    "{} · 已接收 {}/10",
                                    state.message, state.verified
                                ));
                                if state.state == "ready" {
                                    if state.run_id.is_none() {
                                        error.set(Some("出题完成但缺少试卷标识".into()));
                                    }
                                    job.set(None);
                                    reload.set(*reload + 1);
                                    break;
                                }
                                if matches!(state.state.as_str(), "failed" | "cancelled") {
                                    error.set(Some(state.message));
                                    job.set(None);
                                    break;
                                }
                            }
                            Err(message) if check.get() => {
                                error.set(Some(message));
                            }
                            _ => break,
                        }
                        TimeoutFuture::new(1500).await;
                    }
                });
            }
            move || alive.set(false)
        });
    }
    let action = {
        let activity_job = activity_job.clone();
        let (
            run,
            result,
            job,
            error,
            busy,
            lock,
            current,
            reload,
            offset,
            prompt,
            history_forced,
            favorite_scope,
            favorite_index,
        ) = (
            run.clone(),
            result.clone(),
            job.clone(),
            error.clone(),
            busy.clone(),
            lock.clone(),
            current.clone(),
            reload.clone(),
            offset.clone(),
            prompt.clone(),
            history_forced.clone(),
            favorite_scope.clone(),
            favorite_index.clone(),
        );
        let csrf = props.csrf.clone();
        let study_clock = study_clock.clone();
        Callback::from(move |command: LogicAction| {
            if *lock.borrow() {
                return;
            }
            *lock.borrow_mut() = true;
            busy.set(true);
            error.set(None);
            let (
                run,
                result,
                job,
                error,
                busy,
                lock,
                current,
                reload,
                offset,
                prompt,
                csrf,
                history_forced,
                favorite_scope,
                favorite_index,
            ) = (
                run.clone(),
                result.clone(),
                job.clone(),
                error.clone(),
                busy.clone(),
                lock.clone(),
                current.clone(),
                reload.clone(),
                offset.clone(),
                prompt.clone(),
                csrf.clone(),
                history_forced.clone(),
                favorite_scope.clone(),
                favorite_index.clone(),
            );
            let study_clock = study_clock.clone();
            let activity_job = activity_job.clone();
            spawn_local(async move {
                let outcome = async {
                    match command {
                        LogicAction::Prepare => {
                            favorite_scope.set(None);
                            favorite_index.set(0);
                            let task: PrepareTask = post_json_response(
                                &format!("{root}/prepare"),
                                &csrf,
                                &EmptyRequest {},
                                "出题",
                            )
                            .await?;
                            activity_job.set(Some(task.job_id.clone()));
                            job.set(Some(task.job_id));
                        }
                        LogicAction::Open(id) => {
                            history_forced.set(false);
                            favorite_scope.set(None);
                            favorite_index.set(0);
                            let active = enter_drill_run(root, seconds, &id, &csrf).await?;
                            activity_job.set(None);
                            if active.status == "submitted" {
                                let score = read_drill_result(root, &id).await?;
                                result.set(Some(score));
                                run.set(None);
                                reload.set(*reload + 1);
                            } else {
                                offset.set(active.server_now_ms as f64 - Date::now());
                                current.set(0);
                                result.set(None);
                                run.set(Some(active));
                            }
                        }
                        LogicAction::Answer(question, choice) => {
                            if let Some(mut active) = (*run).clone() {
                                post_json(
                                    &format!("{root}/runs/{}/answers", active.id),
                                    &csrf,
                                    &LogicAnswer { question, choice },
                                    "保存答案",
                                )
                                .await?;
                                active.answers[question] = Some(choice);
                                run.set(Some(active));
                            }
                        }
                        LogicAction::Pause | LogicAction::PauseAndExit => {
                            if let Some(active) = run.as_ref() {
                                let exiting = matches!(command, LogicAction::PauseAndExit);
                                if active.paused_remaining_ms.is_none() || !exiting {
                                    let updated: LogicRun = post_json_response(
                                        &format!("{root}/runs/{}/pause", active.id),
                                        &csrf,
                                        &EmptyRequest {},
                                        "暂停或继续训练",
                                    )
                                    .await?;
                                    offset.set(updated.server_now_ms as f64 - Date::now());
                                    run.set(Some(updated));
                                }
                                if exiting {
                                    run.set(None);
                                    reload.set(*reload + 1);
                                }
                            }
                        }
                        LogicAction::Submit => {
                            if let Some(active) = run.as_ref() {
                                let score: LogicResult = post_json_response(
                                    &format!("{root}/runs/{}/submit", active.id),
                                    &csrf,
                                    &EmptyRequest {},
                                    "交卷",
                                )
                                .await?;
                                result.set(Some(score));
                                run.set(None);
                                reload.set(*reload + 1);
                                if let Some(context) = study_clock.clone() {
                                    context.refresh_goals.emit(());
                                }
                            }
                        }
                        LogicAction::Result(id, index) => {
                            history_forced.set(false);
                            favorite_scope.set(None);
                            favorite_index.set(0);
                            let score = read_drill_result(root, &id).await?;
                            current.set(index.min(score.questions.len().saturating_sub(1)));
                            result.set(Some(score));
                            run.set(None);
                        }
                        LogicAction::Retry(id) => {
                            history_forced.set(false);
                            favorite_scope.set(None);
                            favorite_index.set(0);
                            let retry: LogicRetry = post_json_response(
                                &format!("{root}/runs/{id}/retry"),
                                &csrf,
                                &EmptyRequest {},
                                "重做原卷",
                            )
                            .await?;
                            let active =
                                enter_drill_run(root, seconds, &retry.run_id, &csrf).await?;
                            offset.set(active.server_now_ms as f64 - Date::now());
                            current.set(0);
                            result.set(None);
                            run.set(Some(active));
                        }
                        LogicAction::ResetPrompt => {
                            let settings: UserPromptSettings = post_json_response(
                                &format!("{root}/user-prompt"),
                                &csrf,
                                &UserPromptUpdate { user_prompt: None },
                                "恢复默认出题要求",
                            )
                            .await?;
                            prompt.set(settings.user_prompt);
                        }
                        LogicAction::Prompt => {
                            let settings: UserPromptSettings = post_json_response(
                                &format!("{root}/user-prompt"),
                                &csrf,
                                &UserPromptUpdate {
                                    user_prompt: Some((*prompt).clone())
                                        .filter(|text| !text.trim().is_empty()),
                                },
                                "保存用户提示",
                            )
                            .await?;
                            prompt.set(settings.user_prompt);
                        }
                        LogicAction::Back => {
                            favorite_scope.set(None);
                            favorite_index.set(0);
                            run.set(None);
                            result.set(None);
                            reload.set(*reload + 1);
                        }
                    }
                    Ok::<_, String>(())
                }
                .await;
                if let Err(message) = outcome {
                    error.set(Some(message));
                }
                *lock.borrow_mut() = false;
                busy.set(false);
            });
        })
    };
    let remaining = run
        .as_ref()
        .map(|active| {
            active
                .paused_remaining_ms
                .map(|ms| (ms.max(0) as u64).div_ceil(1000))
                .or_else(|| {
                    active.deadline_at_ms.map(|deadline| {
                        ((deadline as f64 - (*clock + *offset)).max(0.0) / 1000.0).ceil() as u64
                    })
                })
                .unwrap_or(0)
        })
        .unwrap_or(0);
    {
        let action = action.clone();
        let expiry_attempted_run = expiry_attempted_run.clone();
        use_effect_with(
            (
                run.as_ref().map(|r| r.id.clone()),
                remaining == 0
                    && run
                        .as_ref()
                        .is_some_and(|r| r.paused_remaining_ms.is_none()),
                *busy,
            ),
            move |(id, expired, busy)| {
                if let Some(id) = id {
                    if *expired && !*busy && expiry_attempted_run.borrow().as_ref() != Some(id) {
                        *expiry_attempted_run.borrow_mut() = Some(id.clone());
                        action.emit(LogicAction::Submit);
                    }
                }
                || ()
            },
        );
    }

    let invoke = |command: LogicAction| {
        let action = action.clone();
        Callback::from(move |_| action.emit(command.clone()))
    };
    let edit_prompt = {
        let prompt = prompt.clone();
        Callback::from(move |event: InputEvent| {
            let target: web_sys::HtmlTextAreaElement = event.target_unchecked_into();
            prompt.set(target.value());
        })
    };
    let alert = html! { if let Some(message) = error.as_ref() { <p class="text-error break-words" role="alert">{message}</p> } };
    if let Some(active) = run.as_ref() {
        let paused = active.paused_remaining_ms.is_some();
        let index = (*current).min(active.questions.len().saturating_sub(1));
        let question = &active.questions[index];
        let active_status = TrainingStatusCounts::active(
            active
                .answers
                .iter()
                .filter(|answer| answer.is_some())
                .count(),
            active.answers.len(),
        );
        return html! {
            <TrainingDetailLayout root_class={classes!(TRAINING_WORKSPACE_ROOT, "z-[70]")} test_id={format!("{prefix}-run")}
                leading={html! {
                    <div class="flex min-w-0 flex-1 items-center gap-2">
                        <button class="btn btn-ghost btn-sm" disabled={*busy} onclick={invoke(LogicAction::PauseAndExit)}>{"← 暂停并退出"}</button>
                        <strong class="truncate text-sm">{title}</strong>
                        <span class="hidden text-xs text-base-content/60 sm:inline">{format!("第 {}/10 题",index+1)}</span>
                    </div>
                }}
                actions={html! {
                    <div class="ml-auto flex w-full shrink-0 flex-wrap items-center justify-end gap-2 sm:w-auto">
                        <TrainingStatusBar prefix={format!("{prefix}")} counts={active_status} mode={TrainingStatusMode::Active}/>
                        <button type="button" role="timer" class={if remaining<=60 {"btn btn-ghost font-mono text-xl text-error"} else {"btn btn-ghost font-mono text-xl"}} data-testid={format!("{prefix}-clock")} title={if paused {"点击继续计时"} else {"点击暂停计时"}} disabled={*busy || (remaining==0 && !paused)} onclick={invoke(LogicAction::Pause)}>{format!("{:02}:{:02}",remaining/60,remaining%60)}</button>
                        <button class="btn btn-sm btn-error btn-outline" data-testid={format!("{prefix}-submit")} disabled={*busy || paused} onclick={invoke(LogicAction::Submit)}>{"交卷"}</button>
                    </div>
                }}
                notices={alert}
                content={html! {
                    if paused {
                        <div class="flex h-full items-center justify-center overflow-y-auto p-4" data-testid={format!("{prefix}-paused")}>
                            <div class="w-full max-w-md rounded-box bg-base-100 p-6 text-center sm:p-8">
                                <h2 class="text-2xl font-bold">{"训练已暂停"}</h2>
                                <p class="mt-3 text-sm text-base-content/60">{"题目已隐藏，暂停期间不能答题。刷新或退出后剩余时间保持不变。"}</p>
                                <p class="my-6 font-mono text-3xl">{format!("{:02}:{:02}",remaining/60,remaining%60)}</p>
                                <div class="flex flex-wrap justify-center gap-3">
                                    <button class="btn btn-outline" disabled={*busy} onclick={invoke(LogicAction::PauseAndExit)}>{"← 退出训练"}</button>
                                    <button class="btn btn-primary" data-testid={format!("{prefix}-continue")} disabled={*busy} onclick={invoke(LogicAction::Pause)}>{"继续计时"}</button>
                                </div>
                            </div>
                        </div>
                    } else {
                        <TrainingSwipeSurface current={current.clone()} total={active.questions.len()}><InkOverlay question_index={index} responsive={true} scroll_linked={true} persist_key={format!("{prefix}-{}-{index}",active.id)}>
                            <LogicScrollPane prefix={prefix} question_index={index} status="作答中"
                                right_title={format!("第 {}/{} 题", index+1, active.questions.len())}
                                question={html! {
                                    <div class="study-markdown whitespace-pre-wrap break-words text-base font-normal leading-8" data-testid={format!("{prefix}-question")}>
                                        {render_markdown(&question.question, "")}
                                    </div>
                                }}
                                answers={html! {
                                    <div class="grid gap-3">{for question.options.iter().enumerate().map(|(choice, text)| {
                                        let selected = active.answers[index] == Some(choice);
                                        html! {
                                            <button class={classes!("btn", "h-auto", "min-h-14", "justify-start", "whitespace-normal", "py-3", "text-left", if selected { "btn-primary" } else { "btn-outline" })}
                                                data-testid={format!("{prefix}-choice")} aria-pressed={selected.to_string()} disabled={*busy || remaining == 0}
                                                onclick={invoke(LogicAction::Answer(index, choice))}>
                                                <span class="mr-2 shrink-0">{format!("{} ·", (b'A' + choice as u8) as char)}</span>
                                                <span class="study-markdown min-w-0">{render_markdown(text, "")}</span>
                                            </button>
                                        }
                                    })}</div>
                                }}
                            />
                        </InkOverlay></TrainingSwipeSurface>
                    }
                }}
                navigation={question_navigation(
                    current.clone(),
                    index,
                    &active.answers.iter().map(|answer| answer.is_some().then_some(true)).collect::<Vec<_>>(),
                    false,
                    None,
                    if prefix == "logic" { "logic-navigation" } else { "quant-navigation" },
                    if prefix == "logic" { "logic-question-tab" } else { "quant-question-tab" },
                )}
            />
        };
    }
    if let Some(score) = result.as_ref().filter(|_| !*history_forced) {
        let index = (*current).min(score.questions.len().saturating_sub(1));
        let favorite_ids = (*favorite_scope).clone();
        let saved_ids = favorite_ids.as_ref();
        let review_nav_index = saved_ids
            .map(|ids| (*favorite_index).min(ids.len().saturating_sub(1)))
            .unwrap_or(index);
        let review_nav_current = saved_ids
            .map(|_| favorite_index.clone())
            .unwrap_or_else(|| current.clone());
        let review_nav_markers = saved_ids
            .map(|ids| {
                ids.iter()
                    .map(|id| {
                        favorite_runs
                            .borrow()
                            .get(&id.session_id)
                            .and_then(|run| run.questions.get(id.question))
                            .and_then(|question| {
                                question
                                    .chosen
                                    .map(|chosen| chosen == question.correct_index)
                            })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| {
                score
                    .questions
                    .iter()
                    .map(|q| q.chosen.map(|chosen| chosen == q.correct_index))
                    .collect::<Vec<_>>()
            });
        let review_nav_total = saved_ids.map_or(score.questions.len(), |ids| ids.len());
        let review_scope_label =
            saved_ids.map(|ids| format!("收藏 {}/{} · ", review_nav_index + 1, ids.len()));
        let review_elapsed_seconds = history
            .iter()
            .find(|entry| entry.id == score.id)
            .map(|entry| entry.elapsed_ms.max(0) as u64 / 1000)
            .unwrap_or(0);
        let q = &score.questions[index];
        let grade = if q.chosen == Some(q.correct_index) {
            "正确"
        } else if q.chosen.is_some() {
            "错误"
        } else {
            "未答"
        };
        let answered = score
            .questions
            .iter()
            .filter(|question| question.chosen.is_some())
            .count();
        let wrong = score
            .questions
            .iter()
            .filter(|question| {
                question
                    .chosen
                    .is_some_and(|chosen| chosen != question.correct_index)
            })
            .count();
        let review_status = TrainingStatusCounts::review(
            score.correct,
            wrong,
            score.total.saturating_sub(answered),
            0,
        );
        let show_records = {
            let history_forced = history_forced.clone();
            Callback::from(move |_| history_forced.set(true))
        };
        let review_options = q
            .options
            .iter()
            .enumerate()
            .map(|(i, option)| {
                let state = ReviewChoiceState::for_single_choice(i, q.correct_index, q.chosen);
                let hint = match state {
                    ReviewChoiceState::Correct => "✓ 正确答案",
                    ReviewChoiceState::Wrong => "✕ 你的错选",
                    ReviewChoiceState::Neutral => "",
                };
                html! {<TrainingReviewChoice class="flex items-center justify-between rounded-box border p-3" state={state} test_id={format!("{prefix}-review-choice")}>
                    <span class="flex min-w-0 items-start gap-2"><span class="shrink-0">{format!("{}.",(b'A'+i as u8) as char)}</span><span class="study-markdown min-w-0">{render_markdown(option, "")}</span></span><span class="shrink-0 text-xs">{hint}</span>
                </TrainingReviewChoice>}
            })
            .collect::<Vec<_>>();
        let answer_stats = html! {
            <ReviewAnswerStats
                correct_answer={vec![((b'A' + q.correct_index as u8) as char).to_string()]}
                answer={q.chosen.map(|i| vec![((b'A' + i as u8) as char).to_string()])}
                correct_count={0} wrong_count={0}
                method_card_counts={Some(practice.method_card_counts.clone())}
                answer_test_id="ai-practice-agent-answer"
                counts_test_id="ai-practice-agent-counts"/>
        };
        let answer_actions = html! {
            <AiPracticeHeaderControls review={practice.clone()}/>
        };
        let agent_question = html! {
            <div class="space-y-4">
                <div class="grid gap-2">{for review_options.clone()}</div>
                {answer_stats.clone()}
            </div>
        };
        let ai_page = practice.conversation.active.then(|| {
            html! {
                <AiPracticeAgentPage review={practice.clone()} question={Some(agent_question.clone())}/>
            }
        });
        let flashcard_page = if *practice.flashcard_open {
            practice.flashcard.as_ref().map(|preview| {
                html! {
                    <div class="min-h-0 flex-1 overflow-y-auto p-3" data-testid={format!("{prefix}-flashcard-pane")}>
                        <FavoriteFlashcardWorkspace
                            target={FavoriteCardTarget::Card}
                            preview={preview.clone()} csrf={practice.conversation.csrf.clone()}
                            show_correct_answer={false}
                            on_changed={practice.on_flashcard_changed.clone()}
                            on_close={practice.on_flashcard_close.clone()}/>
                    </div>
                }
            })
        } else {
            None
        };
        return html! {
            <TrainingDetailLayout root_class={classes!(TRAINING_WORKSPACE_ROOT, "z-[70]")} test_id={format!("{prefix}-result")}
                leading={html! {
                    <button class="btn btn-ghost btn-sm" disabled={*busy} onclick={invoke(LogicAction::Back)}>{"← 返回训练"}</button>
                }}
                actions={html! {
                    <div class="ml-auto flex flex-wrap items-center justify-end gap-2">
                        <TrainingStatusBar prefix={format!("{prefix}-result")} counts={review_status} mode={TrainingStatusMode::Review}/>
                        <button type="button" class="btn btn-ghost px-2 font-mono text-xl font-semibold tabular-nums" role="timer"
                            data-testid={format!("{prefix}-review-timer")} title="训练已结束" disabled=true>
                            {format!("{:02}:{:02}:{:02}", review_elapsed_seconds / 3600, review_elapsed_seconds / 60 % 60, review_elapsed_seconds % 60)}
                        </button>
                        <button class="btn btn-outline btn-sm" data-testid={format!("{prefix}-records")} onclick={show_records}>{"查看练习记录"}</button>
                        <button class="btn btn-primary btn-sm" data-testid={format!("{prefix}-retry")} disabled={*busy} onclick={invoke(LogicAction::Retry(score.id.clone()))}>{"重做原题"}</button>
                    </div>
                }}
                notices={alert}
                content={html! {
                    <TrainingSwipeSurface current={review_nav_current.clone()} total={review_nav_total}><InkOverlay question_index={index} responsive={true} scroll_linked={true} persist_key={format!("{prefix}-{}-{index}",score.id)}>
                        <LogicScrollPane prefix={prefix} question_index={index} status={grade}
                            right_title={format!("{}第 {}/{} 题 · {}", review_scope_label.clone().unwrap_or_default(), index+1, score.questions.len(), grade)}
                            header_actions={answer_actions} ai_page={ai_page} flashcard_page={flashcard_page}
                            question={html! {
                                <div class="study-markdown whitespace-pre-wrap break-words text-base font-normal leading-8" data-testid={format!("{prefix}-question")}>
                                    {render_markdown(&q.question, "")}
                                </div>
                            }}
                            answers={html! {
                                <div data-testid={format!("{prefix}-review-content")}>
                                    <div class="grid gap-2">{for review_options.iter().cloned()}</div>
                                    <div class="mt-5 border-t border-base-content/10 pt-4">
                                        {answer_stats.clone()}
                                        <h3 class="mt-3 font-bold">{"原始解析"}</h3>
                                        <div class="study-markdown mt-2 whitespace-pre-wrap text-base leading-7 text-base-content/75" data-testid={format!("{prefix}-explanation")}>{render_markdown(&q.explanation, "")}</div>
                                    </div>
                                </div>
                            }}
                        />
                    </InkOverlay></TrainingSwipeSurface>
                }}
                navigation={if favorite_scope.as_ref().is_some() {
                    favorite_question_navigation(
                        review_nav_current.clone(),
                        review_nav_index,
                        &review_nav_markers,
                        if prefix == "logic" { "logic-navigation" } else { "quant-navigation" },
                        if prefix == "logic" { "logic-question-tab" } else { "quant-question-tab" },
                    )
                } else {
                    question_navigation(
                        current.clone(),
                        index,
                        &score.questions.iter().map(|q| q.chosen.map(|chosen| chosen == q.correct_index)).collect::<Vec<_>>(),
                        true,
                        None,
                        if prefix == "logic" { "logic-navigation" } else { "quant-navigation" },
                        if prefix == "logic" { "logic-question-tab" } else { "quant-question-tab" },
                    )
                }}
            />
        };
    }
    if *history_open || *history_forced {
        let favorites_module = if props.quantitative {
            hyz_things::domain::ai_practice::AiPracticeModule::QuantitativeRelations
        } else {
            hyz_things::domain::ai_practice::AiPracticeModule::LogicJudgment
        };
        if *favorites_open {
            return html! {
                <AiPracticeFavoritesPage module={favorites_module} subject={subject}
                    on_open={Callback::from({let favorites_open=favorites_open.clone();let favorite_scope=favorite_scope.clone();let favorite_index=favorite_index.clone();let current=current.clone();let history_forced=history_forced.clone();let history_open=history_open.clone(); move |(ids, position): (Vec<AiPracticeQuestionId>, usize)|{history_forced.set(false);history_open.set(false);favorites_open.set(false);if let Some(id)=ids.get(position){current.set(id.question);}favorite_index.set(position);favorite_scope.set(Some(ids));}})}
                    on_back={Callback::from({let favorites_open=favorites_open.clone(); move |_|favorites_open.set(false)})}/>
            };
        }
        return html! {
            <TrainingSetupLayout test_id={format!("{prefix}-history")} heading={Some(html!{
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <h2 class="text-xl font-bold">{format!("{subject}练习历史")}</h2>
                    <div class="flex items-center gap-2">
                        <AiPracticeFavoritesButton module={favorites_module} open={false}
                            onclick={Callback::from({let favorites_open=favorites_open.clone(); move |_|favorites_open.set(true)})}/>
                        <button class="btn btn-outline btn-sm" onclick={{let history_open=history_open.clone();let history_forced=history_forced.clone(); Callback::from(move |_|{history_open.set(false);history_forced.set(false);})}}>{"返回训练"}</button>
                    </div>
                </div>})}>
                <div class="space-y-4">
                if history.is_empty() { <p class="text-sm text-base-content/60">{format!("尚无已交卷的{subject}训练。")}</p> }
                {for history.iter().map(|h| {
                    let finished=Date::new(&JsValue::from_f64(h.ended_at_ms as f64)).to_locale_string("zh-CN",&JsValue::UNDEFINED);
                    html! {
                        <article class="rounded-box bg-base-100 p-4" key={h.id.clone()}>
                            <div class="flex flex-wrap items-center justify-between gap-3">
                                <div>
                                    <strong>{format!("{} · {}/{} 正确",finished,h.correct,h.total)}</strong>
                                    <p class="mt-1 text-xs text-base-content/60">{format!("作答 {} 题 · 可查看解析或重做",h.answered)}</p>
                                </div>
                                <div class="flex flex-wrap gap-2">
                                    <button class="btn btn-outline btn-sm" disabled={*busy} onclick={invoke(LogicAction::Result(h.id.clone(), 0))}>{"查看原题与解析"}</button>
                                    <button class="btn btn-primary btn-sm" disabled={*busy} onclick={invoke(LogicAction::Retry(h.id.clone()))}>{"重做原题"}</button>
                                </div>
                            </div>
                        </article>
                    }
                })}
                {alert}
                </div>
            </TrainingSetupLayout>
        };
    }
    let answered: i64 = statistics.iter().map(|s| s.answered_count as i64).sum();
    let correct: i64 = statistics.iter().map(|s| s.correct_count as i64).sum();
    html! {
        <TrainingSetupLayout test_id={format!("{prefix}-setup")} summary={format!("10题 · {}分钟",seconds/60)} detail="试卷准备完成后再进入答题"
            activity={(*activity_job).as_ref().map(|id| html! {
                <GenerationActivity module={if props.quantitative {"quantitative-relations"} else {"logic-judgment"}} job_id={id.clone()} test_prefix={prefix}/>
            })}
            action={Some(html!{<button type="button" class={TRAINING_PRIMARY_BUTTON} data-testid={format!("{prefix}-prepare")}
                disabled={*busy || job.is_some() || status.as_ref().is_none_or(|state|!state.configured || state.eligible_cards<10)} onclick={invoke(LogicAction::Prepare)}>
                {if job.is_some() {"正在出题中…"} else {"准备试卷 →"}}</button>})}>
            <div class="training-config">
                <div class="flex items-center justify-between gap-3">
                    <h2 class="font-bold">{title}</h2>
                    <button type="button" class="btn btn-outline btn-sm"
                        data-testid={format!("{prefix}-history-open")}
                        onclick={Callback::from({let history_open=history_open.clone(); move |_|history_open.set(true)})}>
                        {"练习记录"}
                    </button>
                </div>
                <p class="mt-1 text-sm text-base-content/60">{subtitle}</p>
                <div class="mt-5 grid gap-3">
                    if !unfinished.is_empty() {
                        <div class="space-y-3 rounded-box border border-primary/30 bg-primary/5 p-4" data-testid={format!("{prefix}-unfinished")}>
                            <h3 class="font-semibold">{format!("未完成的{subject}训练")}</h3>
                            <p class="text-xs text-base-content/60">{"答案和剩余时间保存在设备，暂停后可以随时回来继续。"}</p>
                            {for unfinished.iter().map(|r| {
                                let name=if r.status=="prepared" {"尚未开始"} else if r.paused_remaining_ms.is_some() {"已暂停"} else {"进行中"};
                                html! {
                                    <div class="flex flex-wrap items-center justify-between gap-3 rounded-box bg-base-100 p-3" key={r.id.clone()}>
                                        <div>
                                            <div class="font-semibold text-sm">{format!("{} · 已作答 {}/10 题",name,r.answers.iter().flatten().count())}</div>
                                            <p class="text-xs text-base-content/60">{if let Some(ms)=r.paused_remaining_ms {format!("剩余 {:02}:{:02}",ms.max(0)/60000,(ms.max(0)/1000)%60)} else {"服务器保存答题进度".into()}}</p>
                                        </div>
                                        <button class="btn btn-primary btn-sm" data-testid={format!("{prefix}-resume")} disabled={*busy} onclick={invoke(LogicAction::Open(r.id.clone()))}>{if r.status=="prepared" {"开始训练"} else {"继续训练"}}</button>
                                    </div>
                                }
                            })}
                        </div>
                    }

                    <div class="rounded-box border border-base-content/15 p-4 space-y-2">
                        <p class="font-semibold">{format!("智能选卡 · {subject}")}</p>
                        <p class="text-sm text-base-content/60">{pool_description}</p>
                        if let Some(state)=status.as_ref() {
                            <p class="text-xs text-base-content/60">{format!("当前有效卡片：{} 张",state.eligible_cards)}</p>
                        }
                    </div>
                    <GenerationPromptSettings prefix={prefix}
                        textarea_id={Some(AttrValue::from("logic-prompt"))}
                        text={(*prompt).clone()} status_label="点击编辑"
                        busy={*busy} editor_disabled={*busy}
                        save_disabled={*busy} reset_disabled={*busy}
                        save_label="保存用户提示" busy_label="保存用户提示" reset_label="恢复默认"
                        on_input={edit_prompt} on_save={invoke(LogicAction::Prompt)}
                        on_reset={invoke(LogicAction::ResetPrompt)}>
                        <p class="text-xs text-base-content/60">{"仅调整难度与命题偏好，系统仍固定题型范围及 Codex 自检约束。"}</p>
                        <label for="logic-prompt" class="text-sm">{"补充偏好（保留题型范围与 Codex 自检要求）"}</label>
                    </GenerationPromptSettings>
                    if job.is_some() {
                        <div class="rounded-box bg-base-200 p-3 text-sm" role="status" data-testid={format!("{prefix}-progress")}>{if progress.is_empty() {"正在恢复出题任务…".to_owned()} else {(*progress).clone()}}</div>
                    }
                    <TrainingMetrics answered={answered} correct={correct} prefix={prefix} />
                    <details class="min-w-0 max-w-full overflow-hidden rounded-box border border-base-content/15 p-3" data-testid={format!("{prefix}-statistics")}>
                        <summary class="cursor-pointer font-semibold">{format!("全部卡片（{}）",statistics.len())}</summary>
                        <div class="mt-3 max-h-72 w-full min-w-0 space-y-2 overflow-y-auto">
                            {for statistics.iter().enumerate().map(|(i,card)|{
                                let preview=card.front.lines().find(|line|!line.trim().is_empty())
                                    .unwrap_or("未命名卡片").trim_start_matches('#').trim().trim_matches('*').to_owned();
                                let accuracy=if card.answered_count==0 {"未作答".into()} else {format!("{:.1}%",100.0*card.correct_count as f64/card.answered_count as f64)};
                                let opened_card=opened_card.clone();
                                let id=card.card_id.clone();
                                html! {
                                    <button class="flex w-full min-w-0 items-center gap-2 overflow-hidden rounded-box bg-base-200 p-3 text-left hover:bg-base-300" key={card.card_id.clone()} data-testid={format!("{prefix}-card-item")}
                                        onclick={Callback::from(move |_|opened_card.set(Some(id.clone())))}>
                                        <span class="w-5 shrink-0 text-xs text-base-content/50">{i+1}</span>
                                        <span class="min-w-0 flex-1 overflow-hidden">
                                            <span class="block truncate text-sm font-semibold">{preview}</span>
                                            <span class="block truncate text-xs text-base-content/60">{format!("{} · 作答 {} 次",card.category,card.answered_count)}</span>
                                        </span>
                                        <span class="shrink-0 text-sm font-semibold">{accuracy}</span>
                                        <span aria-hidden="true">{"›"}</span>
                                    </button>
                                }
                            })}
                        </div>
                        <p class="mt-2 text-xs text-base-content/60">{"按虚拟调度次数排序，点开卡片可查看 Front/Back。"}</p>
                    </details>
                    if let Some(card)=opened_card.as_ref().as_ref().and_then(|id|statistics.iter().find(|c|c.card_id.as_str()==id.as_str())).cloned() {
                        <div class="fixed inset-0 z-[100] flex items-center justify-center bg-black/60 p-3 sm:p-6" data-testid={format!("{prefix}-card-detail")} role="dialog" aria-modal="true" aria-label="Flashcard 卡片详情">
                            <div class="flex max-h-[90dvh] w-full max-w-2xl flex-col overflow-hidden rounded-box bg-base-100 shadow-2xl">
                                <div class="flex shrink-0 items-center justify-between border-b border-base-content/10 p-3">
                                    <p class="font-semibold">{format!("卡片详情 · {}",card.category)}</p>
                                    <button class="btn btn-outline btn-sm" onclick={{let opened_card=opened_card.clone();Callback::from(move |_|opened_card.set(None))}}>{"← 返回"}</button>
                                </div>
                                <div class="min-h-0 space-y-4 overflow-y-auto p-4">
                                    <section class="rounded-box border border-base-content/15 p-3"><p class="mb-2 text-xs font-semibold text-base-content/60">{"Front"}</p><div class="study-markdown">{render_markdown(&card.front,&card.card_path)}</div></section>
                                    <section class="rounded-box border border-base-content/15 p-3"><p class="mb-2 text-xs font-semibold text-base-content/60">{"Back"}</p><div class="study-markdown">{render_markdown(&card.back,&card.card_path)}</div></section>
                                </div>
                            </div>
                        </div>
                    }
                    {alert}
                    if let Some(state)=status.as_ref() {
                        if !state.configured {<p class="text-error text-sm" role="status">{"请先配置 Codex 出题服务。"}</p>}
                        if state.eligible_cards<10 {<p class="text-error text-sm" role="status">{"至少需要10张不同的有效卡片。"}</p>}

                    }
                </div>
            </div>
        </TrainingSetupLayout>
    }
}
