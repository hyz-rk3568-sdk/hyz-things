import React, { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { Marked } from 'marked';
import markedKatex from 'marked-katex-extension';
import DOMPurify from 'dompurify';

DOMPurify.addHook('uponSanitizeAttribute', (node, data) => {
  const localSvg = node.namespaceURI === 'http://www.w3.org/2000/svg' && /^#[a-zA-Z_][a-zA-Z0-9_.:-]*$/.test(data.attrValue);
  if ((data.attrName === 'href' || data.attrName === 'src' || data.attrName === 'xlink:href') && !localSvg &&
      (!data.attrValue.startsWith('/') || data.attrValue.startsWith('//') || data.attrValue.includes('\\'))) data.keepAttr = false;
});
function imagePath(href: string, cardSource?: string): string | null {
  let name: string | undefined;
  if (href.startsWith('hyz-bank-asset:')) name = href.slice('hyz-bank-asset:'.length);
  else if (!/[:\\\0?#]/.test(href) && href.split('/').includes('assets')) name = href.split('/').pop();
  if (name && /^[0-9a-f]{64}\.(png|jpg|jpeg|webp|gif|bmp)$/.test(name)) return `/api/v1/question-bank/assets/${name}`;
  if (!cardSource || !href || href.startsWith('/') || /[:\\\0?#]/.test(href) || /[\\\0]/.test(cardSource)) return null;
  const parts = cardSource.replace(/^flashcards\//, '').split('/').slice(0, -1).filter(Boolean);
  if (parts.some(part => part === '.' || part === '..')) return null;
  for (const part of href.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') { if (!parts.length) return null; parts.pop(); }
    else parts.push(part);
  }
  return parts.length ? `/api/v1/study/assets/${parts.map(encodeURIComponent).join('/')}` : null;
}

function escapeAttribute(value: string): string {
  return value.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

function safeSvg(source: string): boolean {
  if (!source || new TextEncoder().encode(source).length > 32768 || source.includes('<!') || source.includes('<?')) return false;
  const doc = new DOMParser().parseFromString(source, 'image/svg+xml');
  const root = doc.documentElement;
  if (root.localName !== 'svg' || root.namespaceURI !== 'http://www.w3.org/2000/svg' || doc.querySelector('parsererror')) return false;
  const nodes = [root, ...Array.from(root.querySelectorAll('*'))];
  if (nodes.length > 256) return false;
  const localRef = /^#[a-zA-Z_][a-zA-Z0-9_.:-]*$/;
  function safeCss(value: string): boolean {
    const lower = value.toLowerCase(), compact = lower.replace(/\s/g, '');
    if (compact.includes('image(') || compact.includes('src(') || /\\|@|\/\*|\*\/|image-set|https?:|data:|file:|\/\//.test(lower)) return false;
    for (const match of lower.matchAll(/url\s*\(([^)]*)\)/g)) if (!localRef.test(match[1].trim().replace(/^['"]|['"]$/g, ''))) return false;
    return !/url\s*\([^)]*$/.test(lower);
  }
  return nodes.every(node => {
    let depth = 0; for (let parent: Element | null = node; parent; parent = parent.parentElement) depth++;
    if (depth > 16 || node.namespaceURI !== 'http://www.w3.org/2000/svg' || ['script', 'foreignObject', 'animate', 'animateMotion', 'animateTransform', 'set', 'discard'].includes(node.localName)) return false;
    if (node.localName === 'style' && !safeCss(node.textContent || '')) return false;
    return Array.from(node.attributes).every(attr => {
      const name = attr.localName;
      if (attr.namespaceURI === 'http://www.w3.org/2000/xmlns/') return attr.value === 'http://www.w3.org/2000/svg' || attr.value === 'http://www.w3.org/1999/xlink';
      if (name.toLowerCase().startsWith('on') || name === 'constructor' || name === 'base') return false;
      if (name === 'href') return (attr.namespaceURI === null || attr.namespaceURI === 'http://www.w3.org/1999/xlink') && localRef.test(attr.value);
      return safeCss(attr.value);
    });
  });
}

function normalizeLatex(source: string): string {
  let fence: { marker: string; length: number } | null = null;
  return (source.match(/[^\n]*\n|[^\n]+$/g) || []).map(line => {
    const trimmed = line.replace(/^ */, '');
    if (fence) {
      const closing = trimmed.match(/^(`+|~+)\s*$/);
      if (closing && closing[1][0] === fence.marker && closing[1].length >= fence.length) fence = null;
      return line;
    }
    const opening = line.match(/^ {0,3}(`{3,}|~{3,})/);
    if (opening) { fence = { marker: opening[1][0], length: opening[1].length }; return line; }
    if (line.startsWith('    ') || line.startsWith('\t')) return line;
    let output = '', ticks = 0;
    for (let index = 0; index < line.length;) {
      if (line[index] === '`') {
        let end = index; while (line[end] === '`') end++;
        const length = end - index;
        if (!ticks) ticks = length; else if (ticks === length) ticks = 0;
        output += line.slice(index, end); index = end; continue;
      }
      if (line[index] === '\\' && !ticks) {
        let end = index; while (line[end] === '\\') end++;
        const count = end - index;
        if (count % 2 && '()[]'.includes(line[end] || '\0')) {
          output += '\\'.repeat(count - 1) + ('()'.includes(line[end]) ? '$' : '$$');
          index = end + 1; continue;
        }
        output += '\\'.repeat(count); index = end; continue;
      }
      output += line[index++];
    }
    return output;
  }).join('');
}

const mathStyleProperties = new Set(['height', 'width', 'min-width', 'max-width', 'min-height', 'max-height', 'vertical-align', 'margin-left', 'margin-right', 'margin-top', 'margin-bottom', 'padding-left', 'padding-right', 'padding-top', 'padding-bottom', 'border-bottom-width', 'border-top-width', 'border-left-width', 'border-right-width', 'color', 'top', 'left', 'right', 'bottom', 'position', 'transform']);
const svgStyleProperties = new Set(['fill', 'stroke', 'stroke-width', 'stroke-linecap', 'stroke-linejoin', 'stroke-dasharray', 'stroke-dashoffset', 'opacity', 'fill-opacity', 'stroke-opacity', 'color', 'font-size', 'font-weight', 'font-style', 'text-anchor']);
type SafeStyle = { id: string; values: [string, string][] };
function prepareMarkup(html: string): { html: string; styles: SafeStyle[] } {
  const template = document.createElement('template');
  template.innerHTML = html;
  template.content.querySelectorAll('[data-watch-style]').forEach(element => element.removeAttribute('data-watch-style'));
  const styles: SafeStyle[] = [];
  template.content.querySelectorAll('[style]').forEach(element => {
    const math = !!element.closest('.katex-html');
    const svg = !!element.closest('.watch-diagram svg');
    const allowed = math ? mathStyleProperties : svg ? svgStyleProperties : null;
    const values: [string, string][] = [];
    for (const declaration of (element.getAttribute('style') || '').split(';')) {
      const colon = declaration.indexOf(':');
      if (colon < 0 || !allowed) continue;
      const name = declaration.slice(0, colon).trim().toLowerCase();
      const value = declaration.slice(colon + 1).trim();
      const localPaint = svg && (name === 'fill' || name === 'stroke') && /^url\(#[a-zA-Z_][a-zA-Z0-9_.:-]*\)$/.test(value);
      if (!allowed.has(name) || !value || (!localPaint && (!/^[a-zA-Z0-9#(),.%+\-\s]+$/.test(value) || /(?:url|expression|javascript|https?|data|file)\s*[:(]/i.test(value)))) continue;
      if (name === 'position' && value !== 'relative' && value !== 'absolute') continue;
      values.push([name, value]);
    }
    element.removeAttribute('style');
    if (values.length) { const id = String(styles.length); element.setAttribute('data-watch-style', id); styles.push({ id, values }); }
  });
  return { html: template.innerHTML, styles };
}

function Markdown({ source, cardSource, inline = false }: { source: string; cardSource?: string; inline?: boolean }) {
  const normalized = normalizeLatex(source);
  const parser = new Marked(markedKatex({ throwOnError: false, trust: false, nonStandard: true }), {
    renderer: {
      image({ href, text }) { const path = imagePath(href, cardSource); return `<img${path ? ` src="${escapeAttribute(path)}"` : ''} alt="${escapeAttribute(text)}">`; },
      html({ text }) { return escapeAttribute(text); },
      code({ text, lang }) {
        if (lang?.trim().split(/\s+/)[0].toLowerCase() !== 'svg') return false;
        return safeSvg(text) ? `<div class="watch-diagram">${text}</div>` : `<p class="watch-note">此 SVG 不符合安全绘图格式，已保留源码。</p><pre><code>${escapeAttribute(text)}</code></pre>`;
      },
    },
  });
  const rendered = (inline ? parser.parseInline(normalized, { async: false }) : parser.parse(normalized, { async: false })).replace(/<table>/g, '<div class="watch-table"><table>').replace(/<\/table>/g, '</table></div>');
  const prepared = prepareMarkup(DOMPurify.sanitize(rendered));
  const root = useRef<HTMLElement | null>(null);
  const signature = JSON.stringify(prepared.styles);
  useLayoutEffect(() => {
    for (const style of prepared.styles) {
      const element = root.current?.querySelector<HTMLElement>(`[data-watch-style="${style.id}"]`);
      if (element) for (const [name, value] of style.values) element.style.setProperty(name, value);
    }
  }, [prepared.html, signature]);
  const ref = (element: HTMLElement | null) => { root.current = element; };
  return inline ? <span ref={ref} className="watch-markdown" dangerouslySetInnerHTML={{ __html: prepared.html }} /> : <div ref={ref} className="watch-markdown" dangerouslySetInnerHTML={{ __html: prepared.html }} />;
}

type Session = { authenticated: boolean; must_change: boolean };

type State = { status: 'loading' } | { status: 'ready'; csrf: string; session: Session } | { status: 'error'; message: string };

function useJson<T>(url: string | null, unavailable: string): { value: T | null; error: string } {
  const [value, setValue] = useState<T | null>(null);
  const [error, setError] = useState('');
  useEffect(() => {
    const controller = new AbortController();
    if (!url) return () => controller.abort();
    fetch(url, { signal: controller.signal })
      .then(response => { if (!response.ok) throw new Error(unavailable); return response.json() as Promise<T>; })
      .then(setValue)
      .catch(reason => { if (!controller.signal.aborted) setError(reason instanceof Error ? reason.message : unavailable); });
    return () => controller.abort();
  }, [url, unavailable]);
  return { value, error };
}

type BrowseItem = { question_id: string; paper_title: string; number: number };

function Browse({ module, view, navigate }: { module: string; view: 'favorites' | 'wrong'; navigate: (event: React.MouseEvent<HTMLAnchorElement>) => void }) {
  const title = view === 'wrong' ? '我的错题' : '我的收藏';
  const { value: items, error } = useJson<BrowseItem[]>(`/api/v1/question-bank/practice/questions?mode=${view === 'wrong' ? 'wrong' : 'favorite'}`, `${title}暂不可用`);
  return <><a href={`/watch/${module}`} onClick={navigate}>‹ 返回</a><h1>{title}</h1>{error ? <p role="alert">{error}</p> : items === null ? <p role="status">加载中…</p> : items.length === 0 ? <p>暂无内容</p> : <nav>{items.map(item => <a key={item.question_id} href={`/watch/${module}/question/${encodeURIComponent(item.question_id)}?source=${view}`} onClick={navigate}>{item.paper_title} · 第 {item.number} 题</a>)}</nav>}</>;
}

type PracticeSession = { id: string; mode: string; collection_title: string | null; module: string | null; status: string; created_at: number; items: unknown[] };

function History({ module, navigate }: { module: string; navigate: (event: React.MouseEvent<HTMLAnchorElement>) => void }) {
  const { value: items, error } = useJson<PracticeSession[]>('/api/v1/question-bank/practice/history', '练习记录暂不可用');
  const filtered = items?.filter(item => module === 'drill' ? item.mode === 'drill' : item.mode !== 'drill');
  return <><a href={`/watch/${module}`} onClick={navigate}>‹ 返回</a><h1>练习记录</h1>{error ? <p role="alert">{error}</p> : !filtered ? <p role="status">加载中…</p> : filtered.length === 0 ? <p>暂无记录</p> : <nav>{filtered.map(item => <a key={item.id} href={`/watch/${module}/record/${encodeURIComponent(item.id)}`} onClick={navigate}>{item.collection_title || item.module || '练习记录'} · {item.items.length} 题<br/><small>{item.status === 'active' ? '进行中' : item.status === 'completed' ? '已完成' : '状态未知'}</small></a>)}</nav>}</>;
}

const aiModules: Record<string, { path: string; key: string }> = {
  logic: { path: 'logic-judgment', key: 'logic_judgment' },
  quantitative: { path: 'quantitative-relations', key: 'quantitative_relations' },
  'data-analysis': { path: 'data-analysis', key: 'data_analysis' },
};
const validUuid = (value: string) => /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value);
type AiHistoryEntry = { id: string; total: number; ended_at_ms: number | null };

function AiHistory({ module, navigate }: { module: string; navigate: (event: React.MouseEvent<HTMLAnchorElement>) => void }) {
  const { value, error } = useJson<AiHistoryEntry[]>(`/api/v1/study/${aiModules[module].path}/history`, '练习记录暂不可用');
  const entries = value?.filter(item => validUuid(item.id));
  return <><a href={`/watch/${module}`} onClick={navigate}>‹ 返回</a><h1>练习记录</h1>{error ? <p role="alert">{error}</p> : !entries ? <p role="status">加载中…</p> : entries.length === 0 ? <p>暂无记录</p> : <nav>{entries.map(item => <a key={item.id} href={`/watch/${module}/record/${encodeURIComponent(item.id)}`} onClick={navigate}>练习记录 · {item.total} 题</a>)}</nav>}</>;
}

type AiFavorite = { module: string; session_id: string; question: number };

function AiFavoriteItem({ module, favorite, navigate }: { module: string; favorite: AiFavorite; navigate: (event: React.MouseEvent<HTMLAnchorElement>) => void }) {
  const { value, error } = useJson<AiResult>(`/api/v1/study/${aiModules[module].path}/runs/${encodeURIComponent(favorite.session_id)}/result`, '收藏题目暂不可用');
  if (error) return <p>{error}</p>;
  if (!value) return <p role="status">加载中…</p>;
  const question = value.questions[favorite.question];
  if (!question) return <p>收藏题目不存在</p>;
  return <a href={`/watch/${module}/item/${encodeURIComponent(favorite.session_id)}/${favorite.question}?source=favorites`} onClick={navigate}>{question.question || '题目'}</a>;
}

function AiFavorites({ module, navigate }: { module: string; navigate: (event: React.MouseEvent<HTMLAnchorElement>) => void }) {
  const { value, error } = useJson<AiFavorite[]>('/api/v1/study/ai-practice/favorites', '收藏暂不可用');
  const filtered = value?.filter(item => item.module === aiModules[module].key && validUuid(item.session_id) && Number.isInteger(item.question) && item.question >= 0 && item.question < (module === 'data-analysis' ? 20 : 10));
  return <><a href={`/watch/${module}`} onClick={navigate}>‹ 返回</a><h1>我的收藏</h1>{error ? <p role="alert">{error}</p> : !filtered ? <p role="status">加载中…</p> : filtered.length === 0 ? <p>暂无收藏</p> : <nav>{filtered.map(item => <AiFavoriteItem key={`${item.session_id}:${item.question}`} module={module} favorite={item} navigate={navigate} />)}</nav>}</>;
}

type AiQuestion = { question: string; options: string[]; correct_index: number | null; explanation: string; front?: string; back?: string; card_path?: string; related_card?: { front?: string; back?: string } };
type AiResult = { questions: AiQuestion[]; materials?: { text: string }[] };

function AiRecord({ module, id, navigate }: { module: string; id: string; navigate: (event: React.MouseEvent<HTMLAnchorElement>) => void }) {
  const { value, error } = useJson<AiResult>(`/api/v1/study/${aiModules[module].path}/runs/${encodeURIComponent(id)}/result`, '练习记录暂不可用');
  return <><a href={`/watch/${module}/history`} onClick={navigate}>‹ 返回</a><h1>练习记录</h1>{error ? <p role="alert">{error}</p> : !value ? <p role="status">加载中…</p> : value.questions.length === 0 ? <p>暂无题目</p> : <nav>{value.questions.map((question, index) => <a key={index} href={`/watch/${module}/item/${encodeURIComponent(id)}/${index}`} onClick={navigate}>{index + 1} · {question.question || '题目'}</a>)}</nav>}</>;
}

type AgentMessage = { role: string; content: string; tool?: { name: string; status: string; detail: string } | null };
function ToolActivity({ messages }: { messages: AgentMessage[] }) {
  const tools = messages.flatMap(message => message.tool ? [message.tool] : []);
  if (!tools.length) return null;
  const status = tools.some(tool => tool.status === 'running') ? 'running' : tools.some(tool => tool.status === 'failed') ? 'failed' : tools.every(tool => tool.status === 'stopped') ? 'stopped' : 'completed';
  const last = tools[tools.length - 1];
  const summary = (last.detail.trim() || last.name).split(/\s+/).join(' ');
  return <details className={`watch-tool-history watch-tool-${status}`}><summary><span className="watch-tool-command">{summary}</span></summary><div className="watch-tool-list">{tools.map((tool, index) => <div className="watch-tool-item" key={index}><div className="watch-tool-name">{tool.name} · {tool.status}</div>{tool.detail.trim() && <pre className="watch-tool-detail">{tool.detail}</pre>}</div>)}</div></details>;
}

function AgentTranscript({ state }: { state: AgentState }) {
  const result: React.ReactNode[] = [];
  let previous = '', index = 0;
  function message(role: string, content: string, key: string) {
    if (!content.trim()) return;
    const label = role === 'user' ? '提问' : 'AI';
    if (label !== previous) { result.push(<div className="watch-ai-role" key={`${key}-role`}>{label}</div>); previous = label; }
    result.push(<Markdown key={key} source={content} />);
  }
  while (index < state.messages.length) {
    const start = index;
    if (state.messages[index].tool) {
      while (index < state.messages.length && state.messages[index].tool) index++;
      const group = state.messages.slice(start, index);
      result.push(<ToolActivity key={`tools-${start}`} messages={group} />);
      group.forEach((item, offset) => message(item.role, item.content, `message-${start + offset}`));
    } else {
      const item = state.messages[index++];
      message(item.role, item.content, `message-${start}`);
    }
  }
  if (state.partial.trim()) message('assistant', state.partial, 'partial');
  else if (state.status === 'running') result.push(<p className="watch-ai-thinking" key="thinking">正在思考…</p>);
  return <>{result}</>;
}

type AgentState = { status: string; messages: AgentMessage[]; partial: string; error: string | null };

function AiConversation({ module, id, index, csrf }: { module: string; id: string; index: number; csrf: string }) {
  const [open, setOpen] = useState(false);
  const [state, setState] = useState<AgentState | null>(null);
  const [message, setMessage] = useState('');
  const [status, setStatus] = useState('');
  const [pending, setPending] = useState(false);
  const request = useRef('');
  const key = aiModules[module].key;
  const query = `module=${encodeURIComponent(key)}&session_id=${encodeURIComponent(id)}&question=${index}`;
  useEffect(() => {
    if (!open) return;
    if (typeof EventSource !== 'function') { setStatus('当前浏览器不支持实时更新'); return; }
    const source = new EventSource(`/api/v1/study/ai-practice/agent/events?${query}`);
    source.onmessage = event => { try { const value = JSON.parse(event.data) as AgentState; setState(value); setPending(false); setStatus(value.error ? `出错：${value.error}` : ''); } catch { setStatus('读取 AI 状态失败'); } };
    source.onerror = () => setStatus('连接中断，正在重连…');
    return () => source.close();
  }, [open, query]);
  const busy = pending || state?.status === 'running';
  async function action(event: React.FormEvent) {
    event.preventDefault();
    if (busy) return;
    setPending(true); setStatus('');
    if (!request.current) {
      request.current = requestId();
    }
    try {
      const response = await fetch('/api/v1/study/ai-practice/agent/messages', { method: 'POST', credentials: 'same-origin', headers: { 'Content-Type': 'application/json', 'X-HYZ-CSRF': csrf }, body: JSON.stringify({ id: { module: key, session_id: id, question: index }, message: message.trim() || '请解答本题', attachments: [], request_id: request.current, fresh: false }) });
      if (!response.ok) throw new Error('发送失败，请稍后重试');
      request.current = ''; setMessage(''); setStatus('正在生成…');
    } catch (reason) { setPending(false); setStatus(reason instanceof Error ? reason.message : '发送失败'); }
  }
  async function stop() {
    try {
      const response = await fetch('/api/v1/study/ai-practice/agent/stop', { method: 'POST', credentials: 'same-origin', headers: { 'Content-Type': 'application/json', 'X-HYZ-CSRF': csrf }, body: JSON.stringify({ id: { module: key, session_id: id, question: index } }) });
      if (!response.ok) throw new Error('停止失败');
      setStatus('正在停止…');
    } catch { setStatus('停止失败，请稍后重试'); }
  }
  return <details className="watch-fold watch-ai" onToggle={event => setOpen(event.currentTarget.open)}><summary>AI 解析与追问</summary><div className="watch-ai-transcript">{state && state.messages.length === 0 && !state.partial && !busy && <p className="watch-ai-empty">还没有 AI 解析。输入问题后点击发送，AI 会开始解题。</p>}{state && <AgentTranscript state={state} />}</div><form className="watch-ai-composer" onSubmit={action}><label>{state?.messages.length ? '继续追问' : '向 AI 提问'}<textarea id="watch-ai-message" name="message" rows={2} value={message} onChange={event => setMessage(event.target.value)} /></label><div className="watch-ai-actions">{busy ? <button id="watch-ai-stop" type="button" onClick={() => void stop()}>停止</button> : <button type="submit">发送</button>}</div><p role="status">{status || (busy ? '正在生成…' : '')}</p></form></details>;
}

function AiQuestionView({ module, id, index, navigate, go, csrf }: { module: string; id: string; index: number; navigate: (event: React.MouseEvent<HTMLAnchorElement>) => void; go: (href: string) => void; csrf: string }) {
  const { value, error } = useJson<AiResult>(`/api/v1/study/${aiModules[module].path}/runs/${encodeURIComponent(id)}/result`, '题目暂不可用');
  const question = value?.questions[index];
  const source = new URLSearchParams(window.location.search).get('source');
  const { value: favorites } = useJson<AiFavorite[]>(source === 'favorites' ? '/api/v1/study/ai-practice/favorites' : null, '收藏暂不可用');
  const entries = favorites?.filter(item => item.module === aiModules[module].key && validUuid(item.session_id) && Number.isInteger(item.question) && item.question >= 0 && item.question < (module === 'data-analysis' ? 20 : 10)) || [];
  const position = entries.findIndex(item => item.session_id === id && item.question === index);
  const favoriteHref = (entry: AiFavorite | undefined) => entry ? `/watch/${module}/item/${encodeURIComponent(entry.session_id)}/${entry.question}?source=favorites` : null;
  const previous = source === 'favorites' ? favoriteHref(position > 0 ? entries[position - 1] : undefined) : value && index > 0 ? `/watch/${module}/item/${encodeURIComponent(id)}/${index - 1}` : null;
  const next = source === 'favorites' ? favoriteHref(position >= 0 ? entries[position + 1] : undefined) : value && index + 1 < value.questions.length ? `/watch/${module}/item/${encodeURIComponent(id)}/${index + 1}` : null;
  useQuestionSwipe(previous, next, go);
  const back = source === 'favorites' ? `/watch/${module}/favorites` : `/watch/${module}/record/${encodeURIComponent(id)}`;
  const material = value?.materials?.[module === 'data-analysis' ? Math.floor(index / 5) : 0]?.text;
  return <><a href={back} onClick={navigate}>‹ 返回</a>{error || (value && !question) ? <p role="alert">{error || '题目不存在'}</p> : !question ? <p role="status">加载中…</p> : <><h1>第 {index + 1} 题</h1>{material && <section><h2>材料</h2><Markdown source={material} /></section>}<Markdown source={question.question} /><ul className="watch-options">{question.options.map((option, optionIndex) => <li className={`watch-option${question.correct_index === optionIndex ? ' watch-option-correct' : ''}`} key={optionIndex}><span className="watch-option-label">{String.fromCharCode(65 + optionIndex)}</span><Markdown source={option} inline /></li>)}</ul>{question.correct_index != null && <><h2>答案</h2><p className="watch-answer">{String.fromCharCode(65 + question.correct_index)}</p></>}<details className="watch-fold" open><summary>原始解析</summary><Markdown source={question.explanation || '暂无解析'} /></details><AiConversation module={module} id={id} index={index} csrf={csrf} />{[question, question.related_card].flatMap((card, cardIndex) => (['front', 'back'] as const).map((key, side) => { const text = card?.[key]; return text ? <details className="watch-fold" key={`${cardIndex}-${key}`}><summary>{side === 0 ? '卡片正面' : '卡片背面'}</summary><Markdown source={text} cardSource={question.card_path} /></details> : null; }))}<nav>{previous && <a href={previous} onClick={navigate}>‹ 上一题</a>}{next && <a href={next} onClick={navigate}>下一题 ›</a>}</nav></>}</>;
}

type Workspace = { session: { mode: string }; questions: { item: { question_id: string; number: number; answer?: string[] }; paper_title: string }[] };

function RecordView({ module, id, navigate }: { module: string; id: string; navigate: (event: React.MouseEvent<HTMLAnchorElement>) => void }) {
  const { value, error } = useJson<Workspace>(`/api/v1/question-bank/practice/sessions/${encodeURIComponent(id)}`, '练习记录暂不可用');
  const valid = value && (module === 'drill') === (value.session.mode === 'drill');
  return <><a href={`/watch/${module}/history`} onClick={navigate}>‹ 返回</a><h1>练习记录</h1>{error || (value && !valid) ? <p role="alert">{error || '练习记录不存在'}</p> : !value ? <p role="status">加载中…</p> : value.questions.length === 0 ? <p>暂无题目</p> : <nav>{value.questions.map(question => <a key={question.item.question_id} href={`/watch/${module}/question/${encodeURIComponent(question.item.question_id)}?record=${encodeURIComponent(id)}`} onClick={navigate}>{question.paper_title} · 第 {question.item.number} 题</a>)}</nav>}</>;
}

function QuestionOptions({ source, correct, chosen }: { source: string; correct: string[]; chosen: string[] }) {
  const options: { label: string; text: string }[] = [];
  const preamble: string[] = [];
  for (const line of source.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const candidate = trimmed.replace(/^(?:- |\* )/, '');
    const match = candidate.match(/^([A-Z])[.．、 ]\s*(.+)$/);
    if (match) options.push({ label: match[1], text: match[2] });
    else if (options.length) options[options.length - 1].text += `\n${trimmed}`;
    else preamble.push(trimmed);
  }
  if (options.length < 2) return <Markdown source={source} />;
  return <>{preamble.length > 0 && <Markdown source={preamble.join('\n')} />}<ul className="watch-options">{options.map(option => <li key={option.label} className={`watch-option${correct.includes(option.label) ? ' watch-option-correct' : chosen.includes(option.label) ? ' watch-option-wrong' : ''}`}><span className="watch-option-label">{option.label}</span><Markdown source={option.text} inline /></li>)}</ul></>;
}

type QuestionDetail = { item: { number: number }; question: { stem: string; options_markdown: string }; materials: { markdown: string }[]; correct_answer: string[]; explanation: string };

type Review = { status: string; error: string | null; messages: AgentMessage[] };
type ReviewSnapshot = { version: number; run_id: string | null; seq: number; status: string; text: string; progress: ReviewEvent[] };
type ReviewEvent = { version: number; run_id: string; seq: number; kind: string; payload: Record<string, unknown> };

function ReviewTools({ progress }: { progress: ReviewEvent[] }) {
  const tools: { id: string; name: string; status: string; detail: string }[] = [];
  for (const event of progress) {
    const itemId = typeof event.payload.item_id === 'string' ? event.payload.item_id : '';
    const tool = [...tools].reverse().find(item => item.id === itemId);
    if (event.kind === 'tool_started') {
      const details = event.payload.details;
      const command = details && typeof details === 'object' && 'command' in details && typeof details.command === 'string' ? details.command.split(/\s+/).join(' ') : '';
      const next = { id: itemId, name: typeof event.payload.tool === 'string' ? event.payload.tool : '工具', status: 'running', detail: command };
      if (tool) Object.assign(tool, next); else tools.push(next);
    } else if (event.kind === 'tool_finished' && tool) {
      tool.status = typeof event.payload.status === 'string' ? event.payload.status : 'completed';
    }
  }
  return <ToolActivity messages={tools.map(tool => ({ role: 'tool', content: '', tool }))} />;
}

function requestId(): string {
  const bytes = new Uint8Array(16); crypto.getRandomValues(bytes);
  bytes[6] = (bytes[6] & 15) | 64; bytes[8] = (bytes[8] & 63) | 128;
  const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

function QuestionReview({ id, csrf }: { id: string; csrf: string }) {
  const [open, setOpen] = useState(false);
  const [review, setReview] = useState<Review | null>(null);
  const [stream, setStream] = useState<ReviewSnapshot | null>(null);
  const [message, setMessage] = useState('');
  const [status, setStatus] = useState('');
  const [pending, setPending] = useState(false);
  const [started, setStarted] = useState(false);
  const [reconnect, setReconnect] = useState(0);
  const [deleteArmed, setDeleteArmed] = useState(false);
  const [confirmUncertain, setConfirmUncertain] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const request = useRef('');
  useEffect(() => {
    if (!deleteArmed) return;
    const timer = window.setTimeout(() => setDeleteArmed(false), confirmUncertain ? 8000 : 5000);
    return () => window.clearTimeout(timer);
  }, [deleteArmed, confirmUncertain]);
  const cursor = useRef<ReviewSnapshot | null>(null);
  const endpoint = `/api/v1/question-bank/practice/questions/${encodeURIComponent(id)}/ai`;
  useEffect(() => {
    if (!open) return;
    let active = true;
    async function load() {
      try {
        const response = await fetch(endpoint);
        if (!response.ok) throw new Error('AI 解析暂不可用');
        const value = await response.json() as Review;
        if (active) { setReview(value); setStarted(value.messages.length > 0 || value.status === 'running'); }
      } catch { if (active) setStatus('AI 解析暂不可用'); }
    }
    void load();
    if (typeof EventSource !== 'function') { setStatus('当前浏览器不支持实时更新'); return () => { active = false; }; }
    const source = new EventSource(`${endpoint}/events`);
    source.addEventListener('snapshot', event => {
      try { const value = JSON.parse((event as MessageEvent).data) as ReviewSnapshot; if (value.version === 1) { cursor.current = value; setStream(value); } } catch { setStatus('读取 AI 状态失败'); }
    });
    source.onmessage = event => {
      try {
        const update = JSON.parse(event.data) as ReviewEvent, current = cursor.current;
        if (update.version !== 1) return;
        if (!current || current.run_id !== update.run_id || update.seq > current.seq + 1) { source.close(); setReconnect(value => value + 1); return; }
        if (update.seq <= current.seq) return;
        const next = { ...current, seq: update.seq, progress: [...current.progress] };
        if (update.kind === 'text_delta' && typeof update.payload.text === 'string') next.text += update.payload.text;
        else if (update.kind === 'answer_final' && typeof update.payload.text === 'string') next.text = update.payload.text;
        else if (update.kind === 'run_finished') next.status = 'complete';
        else if (update.kind === 'run_failed') next.status = 'failed';
        else if (update.kind === 'run_stopped') next.status = 'stopped';
        else next.progress.push(update);
        cursor.current = next; setStream(next);
        if (['run_finished', 'run_failed', 'run_stopped'].includes(update.kind)) { setPending(false); void load(); }
      } catch { setStatus('读取 AI 状态失败'); }
    };
    source.onerror = () => setStatus('连接中断，正在重连…');
    return () => { active = false; source.close(); };
  }, [open, endpoint, reconnect]);
  const busy = pending || stream?.status === 'running' || review?.status === 'running';
  async function send(event: React.FormEvent) {
    event.preventDefault(); if (busy) return;
    if (!request.current) request.current = requestId();
    setPending(true); setStatus('正在生成…');
    try {
      const body = started ? { message: message.trim() || '请继续解释', attachments: [], request_id: request.current } : { instruction: message.trim() || '请解答本题', attachments: [], request_id: request.current };
      const response = await fetch(started ? `${endpoint}/messages` : endpoint, { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-HYZ-CSRF': csrf }, body: JSON.stringify(body) });
      if (!response.ok) throw new Error('发送失败，请稍后重试');
      request.current = ''; setMessage(''); setStarted(true);
    } catch (reason) { setPending(false); setStatus(reason instanceof Error ? reason.message : '发送失败'); }
  }
  async function stop() {
    try { const response = await fetch(`${endpoint}/stop`, { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-HYZ-CSRF': csrf }, body: '{}' }); if (!response.ok) throw new Error(); setStatus('正在停止…'); } catch { setStatus('停止失败，请稍后重试'); }
  }
  async function remove() {
    if (busy || deleting) return;
    if (!deleteArmed) { setDeleteArmed(true); setStatus('再次点击删除以确认'); return; }
    setDeleting(true);
    try {
      const response = await fetch(endpoint, { method: 'DELETE', headers: { 'Content-Type': 'application/json', 'X-HYZ-CSRF': csrf }, body: JSON.stringify({ confirm_uncertain: confirmUncertain }) });
      if (!response.ok) {
        const body = await response.json().catch(() => null) as { error?: { code?: string } } | null;
        if (body?.error?.code === 'question_bank_ai_confirmation_required') { setConfirmUncertain(true); setDeleteArmed(true); setStatus('远端状态不确定，再次点击确认删除'); return; }
        throw new Error('删除失败，请稍后重试');
      }
      setDeleteArmed(false); setConfirmUncertain(false); setStarted(false); setReview(null); setStream(null); cursor.current = null; setStatus('已删除');
    } catch (reason) { setDeleteArmed(false); setStatus(reason instanceof Error ? reason.message : '删除失败'); }
    finally { setDeleting(false); }
  }
  const label = started ? '继续追问' : '生成 AI 解析';
  return <details className="watch-fold watch-ai" onToggle={event => setOpen(event.currentTarget.open)}><summary>AI 解析与追问</summary><div className="watch-ai-transcript">{review && review.messages.length === 0 && !busy && <p className="watch-ai-empty">还没有 AI 解析。输入问题后点击发送，AI 会开始解题。</p>}{review?.messages.map((item, itemIndex) => <React.Fragment key={itemIndex}>{stream && stream.status !== 'running' && itemIndex === review.messages.map(message => message.role).lastIndexOf('assistant') && <ReviewTools progress={stream.progress} />}<div><div className="watch-ai-role">{item.role === 'user' ? '提问' : 'AI'}</div><Markdown source={item.content} /></div></React.Fragment>)}{stream && (stream.status === 'running' || !review?.messages.some(message => message.role === 'assistant')) && <ReviewTools progress={stream.progress} />}{stream?.text && stream.status === 'running' && <Markdown source={stream.text} />}</div><form className="watch-ai-composer" onSubmit={send}><label>{label}<textarea id="watch-ai-message" name="message" rows={2} value={message} onChange={event => setMessage(event.target.value)} /></label><div className="watch-ai-actions">{busy ? <button id="watch-ai-stop" type="button" onClick={() => void stop()}>停止</button> : <><button type="submit">{started ? '发送追问' : '生成 AI 解析'}</button>{started && <button type="button" disabled={deleting} onClick={() => void remove()}>{deleteArmed ? '确认删除' : '删除'}</button>}</>}</div><p role="status">{status || (busy ? '正在生成…' : '')}</p></form></details>;
}

type CardPreview = { existing: { front: string; back: string; source_file: string }[] };
function RelatedCard({ id }: { id: string }) {
  const { value } = useJson<CardPreview>(`/api/v1/question-bank/practice/questions/${encodeURIComponent(id)}/flashcard-preview`, '卡片暂不可用');
  const card = value?.existing[0];
  if (!card) return null;
  return <>{(['front', 'back'] as const).map((key, index) => card[key].trim() && <details className="watch-fold" key={key}><summary>{index === 0 ? '卡片正面' : '卡片背面'}</summary><Markdown source={card[key]} cardSource={card.source_file} /></details>)}</>;
}

function Question({ module, id, navigate, go, csrf }: { module: string; id: string; navigate: (event: React.MouseEvent<HTMLAnchorElement>) => void; go: (href: string) => void; csrf: string }) {
  const { value, error } = useJson<QuestionDetail>(`/api/v1/question-bank/practice/questions/${encodeURIComponent(id)}`, '题目暂不可用');
  const params = new URLSearchParams(window.location.search);
  const source = params.get('source');
  const record = params.get('record');
  const contextUrl = record ? `/api/v1/question-bank/practice/sessions/${encodeURIComponent(record)}` : source === 'favorites' || source === 'wrong' ? `/api/v1/question-bank/practice/questions?mode=${source === 'wrong' ? 'wrong' : 'favorite'}` : null;
  const { value: context, error: contextError } = useJson<Workspace | BrowseItem[]>(contextUrl, '题目顺序暂不可用');
  const ids = context ? Array.isArray(context) ? context.map(item => item.question_id) : context.questions.map(item => item.item.question_id) : [];
  const index = ids.indexOf(id);
  const chosen = context && !Array.isArray(context) ? context.questions.find(item => item.item.question_id === id)?.item.answer || [] : [];
  const invalidSource = !record && !!source && source !== 'wrong' && source !== 'favorites';
  const invalidContext = !!context && (index < 0 || (!Array.isArray(context) && (module === 'drill') !== (context.session.mode === 'drill')));
  const problem = error || contextError || (invalidSource || invalidContext ? '题目不属于当前练习记录' : '');
  const query = record ? `record=${encodeURIComponent(record)}` : `source=${encodeURIComponent(source || '')}`;
  const previous = index > 0 ? `/watch/${module}/question/${encodeURIComponent(ids[index - 1])}?${query}` : null;
  const next = index >= 0 && index + 1 < ids.length ? `/watch/${module}/question/${encodeURIComponent(ids[index + 1])}?${query}` : null;
  useQuestionSwipe(previous, next, go);
  const back = record ? `/watch/${module}/record/${encodeURIComponent(record)}` : source === 'wrong' || source === 'favorites' ? `/watch/${module}/${source}` : `/watch/${module}`;
  return <><a href={back} onClick={navigate}>‹ 返回</a>{problem ? <p role="alert">{problem}</p> : !value || (contextUrl && !context) ? <p role="status">加载中…</p> : <><h1>第 {value.item.number} 题</h1>{value.materials.map((item, index) => <section key={index}><h2>材料</h2><Markdown source={item.markdown} /></section>)}<Markdown source={value.question.stem} /><QuestionOptions source={value.question.options_markdown} correct={value.correct_answer} chosen={chosen} /><h2>答案</h2><p>{value.correct_answer.join('、') || '暂无答案'}</p><details className="watch-fold" open><summary>原始解析</summary><Markdown source={value.explanation || '暂无解析'} /></details><QuestionReview id={id} csrf={csrf} /><RelatedCard id={id} /><nav>{previous && <a href={previous} onClick={navigate}>‹ 上一题</a>}{next && <a href={next} onClick={navigate}>下一题 ›</a>}</nav></>}</>;
}

function useQuestionSwipe(previous: string | null, next: string | null, go: (href: string) => void) {
  const start = useRef<{ x: number; y: number } | null>(null);
  useEffect(() => {
    let navigating = false;
    const begin = (target: EventTarget | null, x: number, y: number) => {
      start.current = target instanceof Element && !target.closest('a,button,input,textarea,select,summary,[contenteditable],table,pre,svg,img,.katex-display') ? { x, y } : null;
    };
    const end = (x: number, y: number) => {
      const point = start.current; start.current = null;
      if (!point || navigating) return;
      const dx = x - point.x, dy = y - point.y;
      if (Math.abs(dx) < 48 || Math.abs(dx) <= Math.abs(dy) * 1.5) return;
      const target = dx < 0 ? next : previous;
      if (target) { navigating = true; go(target); }
    };
    const pointerDown = (event: PointerEvent) => { if (event.pointerType === 'touch') begin(event.target, event.clientX, event.clientY); };
    const pointerUp = (event: PointerEvent) => { if (event.pointerType === 'touch') end(event.clientX, event.clientY); };
    const touchStart = (event: TouchEvent) => { if (event.touches.length === 1) begin(event.target, event.touches[0].clientX, event.touches[0].clientY); else start.current = null; };
    const touchEnd = (event: TouchEvent) => { if (event.changedTouches.length === 1) end(event.changedTouches[0].clientX, event.changedTouches[0].clientY); };
    const touchCancel = () => { start.current = null; };
    document.addEventListener('pointerdown', pointerDown); document.addEventListener('pointerup', pointerUp);
    document.addEventListener('touchstart', touchStart, { passive: true }); document.addEventListener('touchend', touchEnd, { passive: true }); document.addEventListener('touchcancel', touchCancel, { passive: true });
    return () => { document.removeEventListener('pointerdown', pointerDown); document.removeEventListener('pointerup', pointerUp); document.removeEventListener('touchstart', touchStart); document.removeEventListener('touchend', touchEnd); document.removeEventListener('touchcancel', touchCancel); };
  }, [previous, next, go]);
}

function App({ csrf }: { csrf: string }) {
  const [state, setState] = useState<State>({ status: 'loading' });
  const [password, setPassword] = useState('');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [location, setLocation] = useState(window.location.pathname + window.location.search);
  const path = location.split('?')[0];
  useEffect(() => {
    const onPopState = () => setLocation(window.location.pathname + window.location.search);
    window.addEventListener('popstate', onPopState);
    return () => window.removeEventListener('popstate', onPopState);
  }, []);
  function go(href: string) {
    window.history.pushState(null, '', href);
    setLocation(window.location.pathname + window.location.search);
    window.scrollTo(0, 0);
  }
  function navigate(event: React.MouseEvent<HTMLAnchorElement>) {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    go(event.currentTarget.href);
  }
  useEffect(() => {
    const controller = new AbortController();
    async function load() {
      try {
        if (!csrf) throw new Error('认证配置暂不可用');
        const session = await fetch('/api/v1/auth/session', { signal: controller.signal });
        if (!session.ok) throw new Error('认证服务暂不可用');
        const auth = await session.json() as Session;
        if (!controller.signal.aborted) setState({ status: 'ready', csrf, session: auth });
      } catch (reason) {
        if (!controller.signal.aborted) setState({ status: 'error', message: reason instanceof Error ? reason.message : '服务暂不可用' });
      }
    }
    void load();
    return () => controller.abort();
  }, [csrf]);
  async function login(event: React.FormEvent) {
    event.preventDefault();
    if (state.status !== 'ready' || busy) return;
    setBusy(true); setError('');
    try {
      const response = await fetch('/api/v1/auth/login', {
        method: 'POST', credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'X-HYZ-CSRF': state.csrf },
        body: JSON.stringify({ password }),
      });
      if (!response.ok) throw new Error(response.status === 429 ? '尝试次数过多，请稍后重试' : '登录失败，请检查密码');
      const session = await response.json() as Session;
      setPassword(''); setState({ ...state, session });
    } catch (reason) { setError(reason instanceof Error ? reason.message : '登录失败'); }
    finally { setBusy(false); }
  }
  if (state.status === 'loading') return <p role="status">加载中…</p>;
  if (state.status === 'error') return <><h1>读取失败</h1><p role="alert">{state.message}</p></>;
  if (!state.session.authenticated) return <><h1>手表登录</h1><form onSubmit={login}><label>管理员密码 <input className="input input-bordered" type="password" autoComplete="current-password" required value={password} onChange={event => setPassword(event.target.value)} /></label><button className="btn btn-primary" disabled={busy}>{busy ? '登录中…' : '登录'}</button>{error && <p role="alert">{error}</p>}</form></>;
  if (state.session.must_change) return <><h1>需要修改密码</h1><p>请先在主站修改管理员密码。</p></>;
  const modules: Record<string, string> = { module: '模块训练', drill: '专项练习', 'data-analysis': '资料分析', logic: '判断推理', quantitative: '数量关系' };
  const aiQuestion = path.match(/^\/watch\/(logic|quantitative|data-analysis)\/item\/([^/]+)\/(\d+)$/);
  if (aiQuestion) return <AiQuestionView key={location} module={aiQuestion[1]} id={decodeURIComponent(aiQuestion[2])} index={Number(aiQuestion[3])} navigate={navigate} go={go} csrf={state.csrf} />;
  const aiRecord = path.match(/^\/watch\/(logic|quantitative|data-analysis)\/record\/([^/]+)$/);
  if (aiRecord) return <AiRecord key={path} module={aiRecord[1]} id={decodeURIComponent(aiRecord[2])} navigate={navigate} />;
  const record = path.match(/^\/watch\/(module|drill)\/record\/([^/]+)$/);
  if (record) return <RecordView key={path} module={record[1]} id={decodeURIComponent(record[2])} navigate={navigate} />;
  const question = path.match(/^\/watch\/(module|drill)\/question\/([^/]+)$/);
  if (question) return <Question key={location} module={question[1]} id={decodeURIComponent(question[2])} navigate={navigate} go={go} csrf={state.csrf} />;
  const aiFavorites = path.match(/^\/watch\/(logic|quantitative|data-analysis)\/favorites$/);
  if (aiFavorites) return <AiFavorites key={path} module={aiFavorites[1]} navigate={navigate} />;
  const aiHistory = path.match(/^\/watch\/(logic|quantitative|data-analysis)\/history$/);
  if (aiHistory) return <AiHistory key={path} module={aiHistory[1]} navigate={navigate} />;
  const history = path.match(/^\/watch\/(module|drill)\/history$/);
  if (history) return <History key={history[1]} module={history[1]} navigate={navigate} />;
  const browse = path.match(/^\/watch\/(module|drill)\/(favorites|wrong)$/);
  if (browse) return <Browse key={path} module={browse[1]} view={browse[2] as 'favorites' | 'wrong'} navigate={navigate} />;
  const module = path.match(/^\/watch\/([^/]+)$/)?.[1];
  if (module && modules[module]) return <><a href="/watch" onClick={navigate}>‹ 返回</a><h1>{modules[module]}</h1><nav>{[['wrong', '我的错题'], ['favorites', '我的收藏'], ['history', '练习记录']].filter(([view]) => view !== 'wrong' || module === 'module' || module === 'drill').map(([view, title]) => <a key={view} href={`/watch/${module}/${view}`} onClick={navigate}>{title}</a>)}</nav></>;
  return <><h1>专项训练</h1><nav>{Object.entries(modules).map(([key, title]) => <a key={key} href={`/watch/${key}`} onClick={navigate}>{title}</a>)}</nav></>;
}

const root = document.getElementById('watch-react-root');
if (root) createRoot(root).render(<App csrf={root.dataset.csrf || ''} />);
