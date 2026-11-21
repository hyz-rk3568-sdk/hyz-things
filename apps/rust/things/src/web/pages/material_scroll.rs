use gloo_timers::callback::{Interval, Timeout};
use std::collections::BTreeMap;
use wasm_bindgen::{closure::Closure, JsCast};
use web_sys::{Event, EventTarget, MouseEvent, PointerEvent};
use yew::prelude::*;

#[wasm_bindgen::prelude::wasm_bindgen(module = "/src/web/review_scroll.js")]
extern "C" {
    #[wasm_bindgen::prelude::wasm_bindgen(js_name = restoreReviewScroll)]
    pub(crate) fn restore_review_scroll(
        element: &web_sys::HtmlElement,
        offset: i32,
    ) -> js_sys::Function;
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct ScrollEdges {
    pub(crate) can_scroll_up: bool,
    pub(crate) can_scroll_down: bool,
}

pub(crate) fn scroll_edges(element: &web_sys::HtmlElement) -> ScrollEdges {
    let max_scroll = (element.scroll_height() - element.client_height()).max(0);
    let scroll_top = element.scroll_top().clamp(0, max_scroll);
    ScrollEdges {
        can_scroll_up: scroll_top > 0,
        can_scroll_down: scroll_top < max_scroll,
    }
}

pub(crate) struct TrainingScrollPair {
    pub(crate) first: NodeRef,
    pub(crate) second: NodeRef,
    pub(crate) first_edges: UseStateHandle<ScrollEdges>,
    pub(crate) second_edges: UseStateHandle<ScrollEdges>,
    pub(crate) refresh: Callback<()>,
    pub(crate) on_scroll: Callback<Event>,
}

#[hook]
pub(crate) fn use_training_scroll_pair() -> TrainingScrollPair {
    let first = use_node_ref();
    let second = use_node_ref();
    let first_edges = use_state_eq(ScrollEdges::default);
    let second_edges = use_state_eq(ScrollEdges::default);
    let refresh = {
        let first = first.clone();
        let second = second.clone();
        let first_edges = first_edges.clone();
        let second_edges = second_edges.clone();
        Callback::from(move |()| {
            if let Some(element) = first.cast::<web_sys::HtmlElement>() {
                first_edges.set(scroll_edges(&element));
            }
            if let Some(element) = second.cast::<web_sys::HtmlElement>() {
                second_edges.set(scroll_edges(&element));
            }
        })
    };
    let on_scroll = {
        let refresh = refresh.clone();
        Callback::from(move |_: Event| refresh.emit(()))
    };
    {
        let refresh = refresh.clone();
        use_effect_with((), move |_| {
            let window = web_sys::window();
            let handler = Closure::<dyn FnMut(Event)>::new(move |_| refresh.emit(()));
            let attached = window.as_ref().is_some_and(|window| {
                window
                    .add_event_listener_with_callback("resize", handler.as_ref().unchecked_ref())
                    .is_ok()
            });
            move || {
                if attached {
                    if let Some(window) = window {
                        let _ = window.remove_event_listener_with_callback(
                            "resize",
                            handler.as_ref().unchecked_ref(),
                        );
                    }
                }
            }
        });
    }
    TrainingScrollPair {
        first,
        second,
        first_edges,
        second_edges,
        refresh,
        on_scroll,
    }
}

/// Per-question scroll offsets for a split workspace. Mirrors the question
/// bank: offsets are saved only while the question is active and are restored
/// after programmatic content updates settle.
#[derive(Default)]
struct ReviewScrollMemory {
    scope: Option<String>,
    positions: BTreeMap<usize, (i32, i32)>,
}

/// A scroll pair that remembers where the reader was for each question.
///
/// `scope` identifies the practice run being reviewed; a change clears the
/// saved offsets. When `panel_open` is true the right pane hosts a nested AI or
/// flashcard surface, so offsets are neither saved nor restored.
#[hook]
pub(crate) fn use_review_scroll_pair(
    scope: Option<AttrValue>,
    question_index: usize,
    panel_open: bool,
) -> TrainingScrollPair {
    let mut pair = use_training_scroll_pair();
    let memory = use_mut_ref(ReviewScrollMemory::default);
    {
        let refresh = pair.refresh.clone();
        let memory = memory.clone();
        let scope = scope.clone();
        pair.on_scroll = Callback::from(move |event: Event| {
            if let Some(scope) = scope.as_ref() {
                let node = event.target_unchecked_into::<web_sys::HtmlElement>();
                if !node.has_attribute("data-review-scroll-restoring") {
                    let mut saved = memory.borrow_mut();
                    if saved.scope.as_deref() != Some(&**scope) {
                        saved.scope = Some(scope.to_string());
                        saved.positions.clear();
                    }
                    let position = saved.positions.entry(question_index).or_default();
                    if node.get_attribute("data-ink-pane").as_deref() == Some("material") {
                        position.0 = node.scroll_top();
                    } else {
                        position.1 = node.scroll_top();
                    }
                }
            }
            refresh.emit(());
        });
    }
    {
        let first = pair.first.clone();
        let second = pair.second.clone();
        let refresh = pair.refresh.clone();
        let memory = memory.clone();
        use_effect_with(
            (scope, question_index, panel_open),
            move |(scope, question_index, panel_open)| {
                let mut cleanup = Vec::new();
                if let Some(scope) = scope {
                    let saved = {
                        let mut saved = memory.borrow_mut();
                        if saved.scope.as_deref() != Some(&**scope) {
                            saved.scope = Some(scope.to_string());
                            saved.positions.clear();
                        }
                        saved.positions.get(question_index).copied()
                    };
                    if !*panel_open {
                        let (material, question) = saved.unwrap_or_default();
                        if let Some(node) = first.cast::<web_sys::HtmlElement>() {
                            cleanup.push(restore_review_scroll(&node, material));
                        }
                        if let Some(node) = second.cast::<web_sys::HtmlElement>() {
                            cleanup.push(restore_review_scroll(&node, question));
                        }
                    }
                } else {
                    if let Some(node) = first.cast::<web_sys::HtmlElement>() {
                        node.set_scroll_top(0);
                    }
                    if let Some(node) = second.cast::<web_sys::HtmlElement>() {
                        node.set_scroll_top(0);
                    }
                }
                refresh.emit(());
                move || {
                    for cancel in cleanup {
                        let _ = cancel.call0(&wasm_bindgen::JsValue::NULL);
                    }
                }
            },
        );
    }
    pair
}

const MATERIAL_HOLD_DELAY_MS: u32 = 300;
const MATERIAL_REPEAT_MS: u32 = 80;

#[derive(Default)]
struct MaterialScrollHold {
    pointer_id: Option<i32>,
    suppress_click: bool,
    delay: Option<Timeout>,
    repeat: Option<Interval>,
}

impl MaterialScrollHold {
    fn stop(&mut self) {
        self.pointer_id = None;
        self.delay = None;
        self.repeat = None;
    }

    fn finish_pointer(&mut self, pointer_id: i32, cancelled: bool) {
        if self.pointer_id == Some(pointer_id) {
            self.suppress_click |= cancelled;
            self.stop();
        }
    }
}

fn advance_material_line(passage: &NodeRef, up: bool) -> bool {
    let Some(element) = passage.cast::<web_sys::HtmlElement>() else {
        return false;
    };
    let max_scroll = (element.scroll_height() - element.client_height()).max(0);
    let top = element.scroll_top().clamp(0, max_scroll);
    element.set_scroll_top((top + if up { -32 } else { 32 }).clamp(0, max_scroll));
    if up {
        element.scroll_top() > 0
    } else {
        element.scroll_top() < max_scroll
    }
}

#[derive(Properties, PartialEq)]
pub(crate) struct MaterialScrollButtonProps {
    pub(crate) passage: NodeRef,
    pub(crate) up: bool,
    pub(crate) disabled: bool,
    pub(crate) question_index: usize,
    #[prop_or("材料")]
    pub(crate) target: &'static str,
}

#[function_component(MaterialScrollButton)]
pub(crate) fn material_scroll_button(props: &MaterialScrollButtonProps) -> Html {
    let hold = use_mut_ref(MaterialScrollHold::default);
    let button = use_node_ref();
    {
        let hold = hold.clone();
        use_effect_with((props.disabled, props.question_index), move |_| {
            hold.borrow_mut().stop();
            move || hold.borrow_mut().stop()
        });
    }
    {
        let hold = hold.clone();
        use_effect_with((), move |_| {
            let event_hold = hold.clone();
            let handler = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
                let mut state = event_hold.borrow_mut();
                if state.pointer_id.is_none() {
                    return;
                }
                if let Some(pointer) = event.dyn_ref::<PointerEvent>() {
                    state.finish_pointer(pointer.pointer_id(), event.type_() == "pointercancel");
                    return;
                } else {
                    if event.type_() == "visibilitychange"
                        && !web_sys::window()
                            .and_then(|w| w.document())
                            .is_some_and(|d| d.hidden())
                    {
                        return;
                    }
                    state.suppress_click = true;
                }
                state.stop();
            });
            let mut listeners: Vec<(EventTarget, &str)> = Vec::new();
            if let Some(window) = web_sys::window() {
                for name in ["pointerup", "pointercancel", "blur"] {
                    if window
                        .add_event_listener_with_callback(name, handler.as_ref().unchecked_ref())
                        .is_ok()
                    {
                        listeners.push((window.clone().into(), name));
                    }
                }
                if let Some(document) = window.document() {
                    if document
                        .add_event_listener_with_callback(
                            "visibilitychange",
                            handler.as_ref().unchecked_ref(),
                        )
                        .is_ok()
                    {
                        listeners.push((document.into(), "visibilitychange"));
                    }
                }
            }
            move || {
                hold.borrow_mut().stop();
                for (target, name) in listeners {
                    let _ = target.remove_event_listener_with_callback(
                        name,
                        handler.as_ref().unchecked_ref(),
                    );
                }
            }
        });
    }
    let on_down = {
        let button = button.clone();
        let hold = hold.clone();
        let passage = props.passage.clone();
        let up = props.up;
        let disabled = props.disabled;
        Callback::from(move |event: PointerEvent| {
            if disabled || event.button() != 0 || !event.is_primary() {
                return;
            }
            {
                let mut state = hold.borrow_mut();
                state.stop();
                state.suppress_click = false;
                state.pointer_id = Some(event.pointer_id());
            }
            if let Some(target) = button.cast::<web_sys::HtmlElement>() {
                let _ = target.set_pointer_capture(event.pointer_id());
            }
            let weak = std::rc::Rc::downgrade(&hold);
            let passage = passage.clone();
            hold.borrow_mut().delay = Some(Timeout::new(MATERIAL_HOLD_DELAY_MS, move || {
                let Some(hold) = weak.upgrade() else {
                    return;
                };
                hold.borrow_mut().suppress_click = true;
                if !advance_material_line(&passage, up) {
                    hold.borrow_mut().stop();
                    return;
                }
                let weak = std::rc::Rc::downgrade(&hold);
                hold.borrow_mut().repeat = Some(Interval::new(MATERIAL_REPEAT_MS, move || {
                    if let Some(hold) = weak.upgrade() {
                        if !advance_material_line(&passage, up) {
                            hold.borrow_mut().stop();
                        }
                    }
                }));
            }));
        })
    };
    let on_up = {
        let hold = hold.clone();
        Callback::from(move |event: PointerEvent| {
            hold.borrow_mut().finish_pointer(event.pointer_id(), false);
        })
    };
    let on_cancel = {
        let hold = hold.clone();
        Callback::from(move |event: PointerEvent| {
            hold.borrow_mut().finish_pointer(event.pointer_id(), true);
        })
    };
    let on_click = {
        let hold = hold.clone();
        let passage = props.passage.clone();
        let up = props.up;
        Callback::from(move |event: MouseEvent| {
            let suppress = std::mem::take(&mut hold.borrow_mut().suppress_click);
            // Keyboard activation has no pointer press and must remain usable after cancellation.
            if !suppress || event.detail() == 0 {
                advance_material_line(&passage, up);
            }
        })
    };
    let label = format!(
        "{}向{}滚动",
        props.target,
        if props.up { "上" } else { "下" }
    );
    html! {
        // Disabled buttons ignore hit testing; keep their gesture shield interactive.
        <span class="relative z-30 inline-flex touch-none select-none [-webkit-touch-callout:none]"
            onpointerdown={Callback::from(|event: PointerEvent| {
                event.prevent_default();
                event.stop_propagation();
            })}
            oncontextmenu={Callback::from(|event: MouseEvent| event.prevent_default())}>
            <button ref={button} type="button" class="btn btn-ghost btn-sm touch-none select-none px-2 [-webkit-touch-callout:none]"
                aria-label={label} title="单击滚动一行，长按连续滚动" disabled={props.disabled}
                onpointerdown={on_down} onpointerup={on_up} onpointercancel={on_cancel.clone()}
                onlostpointercapture={on_cancel} onclick={on_click}>
                {if props.up { "↑" } else { "↓" }}
            </button>
        </span>
    }
}
