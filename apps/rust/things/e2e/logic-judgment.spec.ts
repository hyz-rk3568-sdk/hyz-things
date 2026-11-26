import { expect, test } from '@playwright/test';
import { expectDisabledScrollShield, resetHarness, expectNoHorizontalOverflow } from './fixtures';

import { expectInlineInkControls, inkSnapshot } from './ink-fixtures';

const DEFAULT_LOGIC_PROMPT='默认出题要求';

test.beforeEach(async ({ request }) => { await resetHarness(request); });

test("logic judgment persists answers, recovers deadline and reviews exact-paper retry", async ({ page }) => {
  const now = Date.now();
  let run = {id:'logic-paper',status:'prepared',started_at_ms:null as number|null,deadline_at_ms:null as number|null,server_now_ms:now,duration_seconds:600,questions:Array.from({length:10},(_,i)=>({question:`独立逻辑题 ${i+1}`,options:['甲','乙','丙','丁']})),answers:Array(10).fill(null)};
  let submitted = false;
  let prepared = 0;
  await page.route('**/api/v1/study/logic-judgment/**', async route => {
    const path = new URL(route.request().url()).pathname;
    const body = route.request().postDataJSON();
    let data: unknown = {};
    const result = {id:run.id,correct:1,total:10,answered:1,questions:run.questions.map((q,i)=>({...q,chosen:run.answers[i],correct_index:0,explanation:'仅交卷后可见的解析',card_id:`card-${i}`,card_path:'判断/形式推理/S1-直言命题/cards.md',front:'关联方法',back:'方法详解'}))};
    if(path.endsWith('/status')) data={configured:true,eligible_cards:24,preparing_job_id:null};
    else if(path.endsWith('/user-prompt')) data={user_prompt:'',customized:false};
    else if(path.endsWith('/card-performance')) data=[];
    else if(path.endsWith('/unfinished')) data=submitted?[]:[run];
    else if(path.endsWith('/history')) data=submitted?[{id:run.id,correct:1,total:10,answered:1,ended_at_ms:now}]:[];
    else if(path.endsWith('/prepare')) { prepared++; data={job_id:'job'}; }
    else if(path.endsWith('/prepare/job')) data={state:'ready',verified:10,message:'完成',run_id:run.id};
    else if(path.endsWith('/start')) {run={...run,status:'active',started_at_ms:now,deadline_at_ms:now+600000}; data=run;}
    else if(path.endsWith('/answers')) {run.answers[body.question]=body.choice; data={saved:true};}
    else if(path.endsWith('/submit')) {submitted=true; run.status='submitted'; data=result;}
    else if(path.endsWith('/result')) data=result;
    else if(path.endsWith('/retry')) {submitted=false; run={...run,id:'logic-retry',status:'prepared',answers:Array(10).fill(null),deadline_at_ms:null}; data={run_id:run.id};}
    else if(path.includes('/runs/')) data=run;
    await route.fulfill({json:data});
  });
  await page.setViewportSize({width:834,height:1112});
  await page.goto('/#/study/training');
  await page.getByTestId('training-mode-logic-judgment').click();
  await expect(page.getByTestId('training-mode-logic-judgment')).toHaveAttribute('aria-pressed','true');
  await expect(page.getByTestId('logic-setup')).toContainText('24');
  await page.getByTestId('logic-resume').click();
  await expect(page.getByTestId('logic-run').getByTestId('question-detail-layout')).toBeVisible();
  await expect(page.getByTestId('training-workspace-header')).toBeVisible();
  await expect(page.getByTestId('logic-clock')).toHaveText(/^00:0[0-9]$/);
  await expect(page.getByText('仅交卷后可见的解析')).toHaveCount(0);
  await page.getByTestId('logic-choice').first().click();
  await expect(page.getByTestId('logic-choice').first()).toHaveClass(/btn-primary/);
  await expect(page.getByTestId('logic-status-bar')).toBeVisible();
  await expect(page.getByTestId('logic-answered')).toHaveAttribute('aria-label', '已答 1');
  await expect(page.getByTestId('logic-unanswered')).toHaveAttribute('aria-label', '未答 9');
  await page.getByRole('button',{name:'下一题',exact:true}).click();
  await expect(page.getByTestId('logic-question')).toHaveText('独立逻辑题 2');
  await expectNoHorizontalOverflow(page);
  await page.reload();
  await page.getByTestId('training-mode-logic-judgment').click();
  await page.getByTestId('logic-resume').click();
  await expect(page.getByTestId('logic-choice').first()).toHaveAttribute('aria-pressed','true');
  await page.getByTestId('calculation-scratchpad-toggle').click();
  await expect(page.getByTestId('calculation-scratchpad-canvas')).toBeVisible();
  await page.getByTestId('logic-submit').click();
  await expect(page.getByTestId('logic-result').getByTestId('question-detail-layout')).toBeVisible();
  await expect(page.getByTestId('logic-result').getByTestId('training-workspace-header')).toBeVisible();
  const reviewTimer=page.getByTestId('logic-result').getByTestId('training-workspace-header').getByTestId('logic-review-timer');
  await expect(reviewTimer).toBeVisible();
  await expect(reviewTimer).toHaveText(/^\d{2}:\d{2}:\d{2}$/);
  await expect(page.getByTestId('logic-result')).toContainText('1/10');
  await expect(page.getByTestId('logic-result-correct')).toHaveAttribute('aria-label', '正确 1');
  await expect(page.getByTestId('logic-result-wrong')).toHaveAttribute('aria-label', '错误 0');
  await expect(page.getByTestId('logic-result-unanswered')).toHaveAttribute('aria-label', '未答 9');
  await expect(page.getByTestId('logic-review-choice').first()).toHaveAttribute('data-state','correct');
  await expect(page.getByTestId('logic-result')).toContainText('仅交卷后可见的解析');
  await expect(page.getByTestId('logic-review-content').locator('.study-markdown').filter({hasText:'仅交卷后可见的解析'})).toHaveCSS('font-size','16px');
  await expect(page.getByTestId('logic-records')).toBeVisible();
  await page.getByTestId('logic-records').click();
  await expect(page.getByTestId('logic-history')).toBeVisible();
  await expect(page.getByTestId('logic-history')).toContainText('1/10 正确');
  await page.getByRole('button',{name:'返回训练',exact:true}).click();
  await expect(page.getByTestId('logic-result')).toBeVisible();
  await expect(page.getByTestId('logic-question-pane')).toBeVisible();
  await expect(page.getByTestId('logic-answer-pane')).toBeVisible();
  const reviewQuestion=await page.getByTestId('logic-question-pane').boundingBox();
  const reviewAnswer=await page.getByTestId('logic-answer-pane').boundingBox();
  expect(reviewQuestion!.x+reviewQuestion!.width).toBeLessThanOrEqual(reviewAnswer!.x+2);
  await page.getByRole('button',{name:'← 返回训练',exact:true}).click();
  await page.getByTestId('logic-history-open').click();
  await expect(page.getByTestId('logic-history')).toContainText('1/10 正确');
  await page.getByRole('button',{name:'查看原题与解析',exact:true}).click();
  await expect(page.getByTestId('logic-result')).toContainText('1/10');
  await page.getByTestId('logic-retry').click();
  await expect(page.getByTestId('logic-run')).toBeVisible();
  expect(prepared).toBe(0);
});

async function logicFixture(page: import('@playwright/test').Page, subject: 'logic' | 'quant' = 'logic') {
  const now = Date.now();
  const prefix = subject;
  const endpoint = subject === 'quant' ? 'quantitative-relations' : 'logic-judgment';
  const trainingMode = subject === 'quant' ? 'quantitative' : 'logic-judgment';
  const durationSeconds = subject === 'quant' ? 900 : 600;
  const state = {
    run: {id:'logic-boundary',status:'active',deadline_at_ms:now+durationSeconds*1000 as number|null,paused_remaining_ms:null as number|null,server_now_ms:now,elapsed_ms:0,duration_seconds:durationSeconds,
      questions:Array.from({length:10},(_,i)=>({question:`单题 ${i+1}`,options:['甲','乙','丙','丁']})),answers:Array<number|null>(10).fill(null)},
    job: null as string|null, ready:false, polls:0, prepared:0, submitted:0,
    available:true, started:0, eligible:24, configured:true,
    failAnswer:false, saveGate:null as Promise<void>|null,
    prompt:'原提示', promptWrites:[] as unknown[],
    explanation:'交卷解析：$A \\rightarrow B$',
  };
  await page.route(`**/api/v1/study/${endpoint}/**`,async route=>{
    const path=new URL(route.request().url()).pathname;
    const body=route.request().postDataJSON();
    let data:unknown={};
    if(path.endsWith('/status')) data={configured:state.configured,eligible_cards:state.eligible,preparing_job_id:state.job};
    else if(path.endsWith('/user-prompt')) {
      if(route.request().method()==='POST') {
        state.promptWrites.push(body.user_prompt);
        if(body.user_prompt==='') { await route.fulfill({status:400,json:{error:{code:'invalid_prompt',message:'空白提示必须传 null'}}}); return; }
        state.prompt=body.user_prompt??DEFAULT_LOGIC_PROMPT;
      }
      data={user_prompt:state.prompt,customized:!!state.prompt};
    }
    else if(path.endsWith('/card-performance')) data=[{card_id:'method-card',category:'形式推理',card_path:'判断/形式推理/S1-直言命题/cards.md',front:'方法卡\n\n$$\nA\\rightarrow B\n$$',back:'方法解析',answered_count:3,correct_count:2}];
    else if(path.endsWith('/unfinished')) data=state.submitted || !state.available || (state.job && !state.ready)?[]:[state.run];
    else if(path.endsWith('/history')) data=[];
    else if(path.endsWith('/prepare')) { state.prepared++; state.job='recover-job'; data={job_id:state.job}; }
    else if(path.includes('/prepare/')) {
      state.polls++;
      data={state:state.ready?'ready':'running',verified:state.ready?10:3,message:state.ready?'完成':'正在验证',run_id:state.ready?state.run.id:null};
      if(state.ready) {state.job=null; state.available=true;}
    }
    else if(path.endsWith('/start')) {state.started++; state.run.status='active'; data=state.run;}
    else if(path.endsWith('/pause')) {
      if(state.run.paused_remaining_ms===null) {
        state.run.paused_remaining_ms=Math.max(0,(state.run.deadline_at_ms??state.run.server_now_ms)-state.run.server_now_ms);
        state.run.deadline_at_ms=null;
      } else {
        state.run.deadline_at_ms=state.run.server_now_ms+state.run.paused_remaining_ms;
        state.run.paused_remaining_ms=null;
      }
      data=state.run;
    }
    else if(path.endsWith('/answers')) {
      if(state.saveGate) await state.saveGate;
      if(state.failAnswer) { await route.fulfill({status:503,json:{error:{code:'save_failed',message:'保存失败，请重试'}}}); return; }
      state.run.answers[body.question]=body.choice; data={saved:true};
    }
    else if(path.endsWith('/submit') || path.endsWith('/result')) {
      if(path.endsWith('/submit')) state.submitted++;
      data={id:state.run.id,correct:0,total:10,answered:state.run.answers.filter(a=>a!==null).length,
        questions:state.run.questions.map((q,i)=>({...q,chosen:state.run.answers[i],correct_index:1,explanation:state.explanation,card_id:`card-${i}`,card_path:'判断/形式推理/S1-直言命题/cards.md',front:'方法 $A \\rightarrow B$',back:'说明'}))};
    }
    else if(path.includes('/runs/')) data=state.run;
    await route.fulfill({json:data});
  });
  const open=async()=>{
    await page.goto('/#/study/training');
    await page.getByTestId(`training-mode-${trainingMode}`).click();
    await expect(page.getByTestId(`${prefix}-setup`)).toContainText('当前有效卡片');
  };
  return {state,open};
}

test("logic judgment typesets KaTeX in stems, choices, review and source cards", async ({ page }) => {
  const {state,open}=await logicFixture(page);
  state.run.questions[0].question='已知 $A \\rightarrow B$，推断哪项成立？';
  state.run.questions[0].options[0]='选项 $\\neg B$';
  await page.route('**/api/v1/study/cards/*/current', route => route.fulfill({json:{
    source_file:'判断/形式推理/S1-直言命题/cards.md',
    front_markdown:'关联方法 $A \\rightarrow B$',
    back_markdown:'方法详解 $\\neg B$',
  }}));
  await open();
  await page.getByTestId('logic-statistics').locator('summary').click();
  await page.getByTestId('logic-card-item').first().click();
  await expect(page.getByTestId('logic-card-detail').locator('.katex')).toBeVisible();
  await page.getByTestId('logic-card-detail').getByRole('button',{name:'← 返回'}).click();
  await page.getByTestId('logic-resume').click();
  await expect(page.getByTestId('logic-question').locator('.katex')).toBeVisible();
  await expect(page.getByTestId('logic-choice').first().locator('.katex')).toBeVisible();
  await page.getByTestId('logic-submit').click();
  const review=page.getByTestId('logic-review-content');
  await expect(review.locator('.katex').first()).toBeVisible();
  await expect(review.getByTestId('logic-explanation')).toContainText('交卷解析');
  await expect(review.getByTestId('logic-explanation').locator('.katex').first()).toBeVisible();
});

test("passing the former deadline keeps the answer and waits for manual submission", async ({ page }) => {
  await page.clock.install();
  const {state,open}=await logicFixture(page);
  state.run.deadline_at_ms=state.run.server_now_ms+3000;
  let release!:()=>void;
  state.saveGate=new Promise<void>(resolve=>{release=resolve;});
  await open();
  await page.getByTestId('logic-resume').click();
  const saving=page.waitForRequest('**/answers');
  await page.getByTestId('logic-choice').first().click();
  await saving;
  await page.clock.fastForward(4000);
  await expect(page.getByTestId('logic-clock')).toHaveText('00:04');
  await expect(page.getByTestId('logic-choice').first()).toBeDisabled();
  expect(state.submitted).toBe(0);
  release();
  await expect(page.getByTestId('logic-choice').first()).toBeEnabled();
  await page.getByTestId('logic-submit').click();
  await expect(page.getByTestId('logic-result')).toBeVisible();
  expect(state.submitted).toBe(1);
  expect(state.run.answers[0]).toBe(0);
});

test("user prompt clears through null instead of sending invalid blank text", async ({ page }) => {
  const {state,open}=await logicFixture(page);
  await open();
  await page.getByTestId('logic-user-prompt').locator('summary').click();
  const prompt=page.getByLabel('补充偏好（保留题型范围与 Codex 自检要求）');
  await expect(prompt).toHaveValue('原提示');
  await prompt.fill('');
  await page.getByRole('button',{name:'保存用户提示',exact:true}).click();
  await expect.poll(()=>state.promptWrites).toEqual([null]);
  await expect(prompt).toHaveValue(DEFAULT_LOGIC_PROMPT);
  await expect(page.getByRole('alert')).toHaveCount(0);
  await page.reload();
  await page.getByTestId('training-mode-logic-judgment').click();
  await page.getByTestId('logic-user-prompt').locator('summary').click();
  await expect(prompt).toHaveValue(DEFAULT_LOGIC_PROMPT);
});

test("preparing task resumes polling after reload without creating another paper", async ({ page }) => {
  const {state,open}=await logicFixture(page);
  state.job='recover-job';
  await open();
  await expect(page.getByTestId('logic-progress')).toContainText('3/10');
  await page.reload();
  await page.getByTestId('training-mode-logic-judgment').click();
  await expect(page.getByTestId('logic-progress')).toContainText('3/10');
  state.ready=true;
  await expect(page.getByTestId('logic-resume')).toBeVisible();
  expect(state.prepared).toBe(0);
  expect(state.polls).toBeGreaterThanOrEqual(3);
});

test("failed answer stays unselected and can be retried without losing the paper", async ({ page }) => {
  const {state,open}=await logicFixture(page);
  state.failAnswer=true;
  await open();
  await page.getByTestId('logic-resume').click();
  const choice=page.getByTestId('logic-choice').first();
  await choice.click();
  await expect(page.getByRole('alert')).toContainText('保存失败');
  await expect(choice).toHaveAttribute('aria-pressed','false');
  expect(state.run.answers[0]).toBeNull();
  state.failAnswer=false;
  await choice.click();
  await expect(choice).toHaveAttribute('aria-pressed','true');
  await expect(page.getByRole('alert')).toHaveCount(0);
});

test("server clock compensates a slow device and pause survives exit and resume", async ({ page }) => {
  const {state,open}=await logicFixture(page);
  state.run.deadline_at_ms=state.run.server_now_ms+127000;
  state.run.elapsed_ms=127000;
  await page.clock.setFixedTime(new Date(state.run.server_now_ms-240000));
  await open();
  await page.getByTestId('logic-resume').click();
  await expect(page.getByTestId('logic-clock')).toHaveText('02:07');
  await page.getByRole('button',{name:'← 暂停并退出',exact:true}).click();
  expect(state.run.paused_remaining_ms).toBe(127000);
  state.run.server_now_ms+=60000;
  await page.reload();
  await page.getByTestId('training-mode-logic-judgment').click();
  await page.getByTestId('logic-resume').click();
  await expect(page.getByTestId('logic-paused')).toBeVisible();
  await expect(page.getByTestId('logic-run')).toBeVisible();
  const pausedHeader=await page.getByTestId('logic-run').locator('header').boundingBox();
  const pausedNav=await page.getByTestId('logic-navigation').boundingBox();
  const pausedCard=await page.getByTestId('logic-paused').locator('.rounded-box').first().boundingBox();
  expect(pausedCard!.y).toBeGreaterThanOrEqual(pausedHeader!.y+pausedHeader!.height);
  expect(pausedCard!.y+pausedCard!.height).toBeLessThanOrEqual(pausedNav!.y);
  await expect(page.getByTestId('logic-clock')).toHaveText('02:07');
  await expect(page.getByTestId('logic-choice')).toHaveCount(0);
  await page.getByTestId('logic-continue').click();
  await expect(page.getByTestId('logic-run')).toBeVisible();
  await expect(page.getByTestId('logic-clock')).toHaveText('02:07');
  expect(state.run.deadline_at_ms).toBe(state.run.server_now_ms+127000);
});

test("review question tabs retain correct and wrong colours even on the selected question", async ({ page }) => {
  const {open}=await logicFixture(page);
  await open();
  await page.getByTestId('logic-resume').click();
  await page.getByTestId('logic-choice').nth(1).click(); // Correct.
  await page.getByRole('button',{name:'下一题',exact:true}).click();
  await page.getByTestId('logic-choice').first().click(); // Wrong.
  await page.getByTestId('logic-submit').click();
  const tabs=page.getByTestId('logic-question-tab');
  await expect(tabs).toHaveCount(10);
  await expect(tabs.nth(0)).toHaveClass(/btn-success/);
  await expect(tabs.nth(1)).toHaveClass(/btn-error/);
  await tabs.nth(0).click();
  await expect(tabs.nth(0)).toHaveClass(/btn-success/);
  await expect(tabs.nth(0)).toHaveAttribute('aria-current','true');
  await tabs.nth(1).click();
  await expect(tabs.nth(1)).toHaveClass(/btn-error/);
  await tabs.nth(2).click();
  await expect(tabs.nth(2)).toHaveClass(/btn-primary/);
  await expect(tabs.nth(2)).toHaveAttribute('aria-label','第3题 未答');
});

test("mobile single-question ink is transparent and survives question navigation and reload", async ({ page }) => {
  await page.setViewportSize({width:390,height:844});
  const {open}=await logicFixture(page);
  await open();
  await page.getByTestId('logic-resume').click();
  await expect(page.getByRole('group',{name:'训练模式'})).toHaveCount(0);
  await expect(page.getByTestId('analysis-material')).toHaveCount(0);
  await expectNoHorizontalOverflow(page);
  const toggle=page.getByTestId('calculation-scratchpad-toggle');
  const canvas=page.getByTestId('calculation-scratchpad-canvas');
  const save=page.getByTestId('calculation-scratchpad-save-status');
  // Compare actual occupied pixels, not WebKit's variable edge-alpha encoding.
  const snapshot=()=>inkSnapshot(canvas);
  const hasInk=()=>canvas.evaluate(element=>{
    const bitmap=element as HTMLCanvasElement;
    const data=bitmap.getContext('2d')!.getImageData(0,0,bitmap.width,bitmap.height).data;
    for(let i=3;i<data.length;i+=4) if(data[i]!==0) return true;
    return false;
  });
  await toggle.click();
  await expect(save).toHaveCount(0);
  const blank=await snapshot();
  const box=await canvas.boundingBox();
  expect(box).not.toBeNull();
  for(const [type,x,y] of [['pointerdown',50,120],['pointermove',110,150],['pointerup',110,150]] as const) {
    await canvas.dispatchEvent(type,{pointerId:7,pointerType:'pen',isPrimary:true,button:0,buttons:type==='pointerup'?0:1,clientX:box!.x+x,clientY:box!.y+y});
  }
  await expect.poll(snapshot).not.toEqual(blank);
  const marked=await snapshot();
  await expect(save).toHaveCount(0);
  await expect(page.getByTestId('logic-question')).toBeVisible();
  await page.getByRole('button',{name:'下一题',exact:true}).click();
  await toggle.click();
  await expect(save).toHaveCount(0);
  expect(await snapshot()).toEqual(blank);
  await page.getByRole('button',{name:'上一题',exact:true}).click();
  await toggle.click();
  await expect.poll(snapshot).toEqual(marked);
  await page.reload();
  await page.getByTestId('training-mode-logic-judgment').click();
  await page.getByTestId('logic-resume').click();
  await toggle.click();
  await expect.poll(snapshot).toEqual(marked);
  await page.getByTestId('logic-submit').click();
  await expect(page.getByTestId('logic-result')).toBeVisible();
  await expect(save).toHaveCount(0);
  await toggle.click();
  await expect.poll(hasInk).toBe(true);
  // The review and live-paper canvas can have different pixel heights.
  // Verify actual drawn alpha instead of comparing size-dependent PNG data.
  await page.getByRole('button',{name:'下一题',exact:true}).click();
  await toggle.click();
  await expect(save).toHaveCount(0);
  await expect.poll(hasInk).toBe(false);
  await page.getByRole('button',{name:'上一题',exact:true}).click();
  await toggle.click();
  await expect.poll(hasInk).toBe(true);
});


test("opening an already expired server-submitted paper goes directly to its result", async ({ page }) => {
  const {state,open}=await logicFixture(page);
  await open();
  state.run.status='submitted';
  state.run.deadline_at_ms=state.run.server_now_ms-1000;
  await page.getByTestId('logic-resume').click();
  await expect(page.getByTestId('logic-result')).toContainText('交卷解析');
  await expect(page.getByTestId('logic-run')).toHaveCount(0);
  expect(state.submitted).toBe(0);
});


test("newly generated paper stays untimed until explicit entry and statistics remain separate", async ({ page }) => {
  const {state,open}=await logicFixture(page);
  state.available=false;
  state.run.status='prepared';
  await open();
  await page.getByTestId('logic-statistics').locator('summary').click();
  await expect(page.getByTestId('logic-statistics')).toContainText('方法卡');
  await page.getByTestId('logic-card-item').click();
  await expect(page.getByTestId('logic-card-detail')).toContainText('方法解析');
  await page.getByRole('button',{name:'← 返回',exact:true}).click();
  await page.getByTestId('logic-prepare').click();
  await expect(page.getByTestId('logic-progress')).toContainText('3/10');
  expect(state.prepared).toBe(1);
  state.ready=true;
  await expect(page.getByTestId('logic-resume')).toBeVisible();
  await expect(page.getByTestId('logic-clock')).toHaveCount(0);
  expect(state.started).toBe(0);
  await page.getByTestId('logic-resume').click();
  await expect(page.getByTestId('logic-run')).toBeVisible();
  expect(state.started).toBe(1);
});

test("insufficient card pool and unconfigured generation cannot create fake papers", async ({ page }) => {
  const {state,open}=await logicFixture(page);
  state.eligible=9;
  state.configured=false;
  await open();
  await expect(page.getByTestId('logic-setup')).toContainText('至少需要10张');
  await expect(page.getByTestId('logic-setup')).toContainText('请先配置');
  await expect(page.getByTestId('logic-prepare')).toBeDisabled();
  expect(state.prepared).toBe(0);
});

test("disabled logic scroll buttons shield text in practice and review", async ({page})=>{
  await page.clock.install();
  const {open}=await logicFixture(page);
  await open();
  await page.getByTestId('logic-resume').click();
  await page.getByTestId('calculation-scratchpad-toggle').click();
  await page.clock.pauseAt((await page.evaluate(()=>Date.now()))+1000);
  for (const mode of ['practice','review']) {
    if (mode==='review') {
      await page.getByTestId('logic-submit').click();
      await expect(page.getByTestId('logic-result')).toBeVisible();
    }
    const first=page.getByRole('button',{name:'题目向上滚动',exact:true});
    if (!(await first.isVisible())) await page.getByTestId('calculation-scratchpad-toggle').click();
    for (const viewport of [{width:1180,height:820},{width:834,height:1112},{width:390,height:844}]) {
      await page.setViewportSize(viewport);
      await page.clock.runFor(100);
      for (const [paneId,target] of [['logic-question-scroll','题目'],['logic-answer-scroll','选项']]) {
        const pane=page.getByTestId(paneId);
        for (const direction of ['上','下']) {
          await pane.evaluate((el,direction)=>{el.scrollTop=direction==='上'?0:el.scrollHeight;},direction);
          await page.clock.runFor(20);
          const before=await pane.evaluate(el=>el.scrollTop);
          await expectDisabledScrollShield(page,page.getByRole('button',{name:`${target}向${direction}滚动`,exact:true}));
          expect(await pane.evaluate(el=>el.scrollTop)).toBe(before);
        }
      }
      await expectNoHorizontalOverflow(page);
    }
  }
});

test("logic review remembers both pane scroll positions per question", async ({page})=>{
  await page.setViewportSize({width:834,height:1112});
  const {state,open}=await logicFixture(page);
  state.run.questions[0].question='长题干与演算条件。\n\n'.repeat(80);
  state.run.questions[0].options=['甲'.repeat(400),'乙'.repeat(400),'丙'.repeat(400),'丁'.repeat(400)];
  state.explanation='解析步骤与验算过程。\n\n'.repeat(120);
  await open();
  await page.getByTestId('logic-resume').click();
  await page.getByTestId('logic-submit').click();
  await expect(page.getByTestId('logic-result')).toBeVisible();
  const question=page.getByTestId('logic-question-scroll');
  const answer=page.getByTestId('logic-answer-scroll');
  await expect.poll(()=>question.evaluate(el=>el.scrollHeight-el.clientHeight)).toBeGreaterThan(240);
  await expect.poll(()=>answer.evaluate(el=>el.scrollHeight-el.clientHeight)).toBeGreaterThan(240);
  await question.evaluate(el=>{el.scrollTop=160;});
  await answer.evaluate(el=>{el.scrollTop=220;});
  await expect.poll(()=>question.evaluate(el=>el.scrollTop)).toBe(160);
  await expect.poll(()=>answer.evaluate(el=>el.scrollTop)).toBe(220);
  await page.getByRole('button',{name:'下一题',exact:true}).click();
  await expect(page.getByTestId('logic-question')).toContainText('单题 2');
  await expect.poll(()=>question.evaluate(el=>el.scrollTop)).toBe(0);
  await expect.poll(()=>answer.evaluate(el=>el.scrollTop)).toBe(0);
  await page.getByRole('button',{name:'上一题',exact:true}).click();
  await expect(page.getByTestId('logic-question')).toContainText('长题干与演算条件');
  await expect.poll(()=>question.evaluate(el=>el.scrollTop)).toBe(160);
  await expect.poll(()=>answer.evaluate(el=>el.scrollTop)).toBe(220);
});

test("quantitative scratch ink follows the quantitative question and answer panes", async ({ page }) => {
  await page.setViewportSize({width:834,height:1112});
  const {open}=await logicFixture(page,'quant');
  await open();
  await page.getByTestId('quant-resume').click();
  const toggle=page.getByTestId('calculation-scratchpad-toggle');
  const canvas=page.getByTestId('calculation-scratchpad-canvas');
  await expectInlineInkControls(page.getByTestId('quant-answer-pane').locator(':scope > div').first());
  await toggle.click();
  await expect(page.getByTestId('calculation-scratchpad-save-status')).toHaveCount(0);
  const hasInk=()=>canvas.evaluate(element=>{
    const bitmap=element as HTMLCanvasElement;
    const data=bitmap.getContext('2d')!.getImageData(0,0,bitmap.width,bitmap.height).data;
    for(let i=3;i<data.length;i+=4) if(data[i]!==0) return true;
    return false;
  });
  const drawInPane=async(testId:string,pointerId:number)=>{
    const paneBox=await page.getByTestId(testId).boundingBox();
    expect(paneBox).not.toBeNull();
    const pointer={pointerId,pointerType:'pen',isPrimary:true,button:0,buttons:1,
      clientX:paneBox!.x+paneBox!.width/2,clientY:paneBox!.y+paneBox!.height/2};
    await canvas.dispatchEvent('pointerdown',pointer);
    await canvas.dispatchEvent('pointermove',{...pointer,clientX:pointer.clientX+40,clientY:pointer.clientY+35});
    await canvas.dispatchEvent('pointerup',{...pointer,buttons:0});
    await expect.poll(hasInk).toBe(true);
  };
  await drawInPane('quant-question-scroll',17);
  await expect(page.getByTestId('calculation-scratchpad-save-status')).toHaveCount(0);
  const clear=page.getByTestId('calculation-scratchpad-clear');
  await expect(clear).toBeEnabled();
  await clear.click();
  await expect.poll(hasInk).toBe(false);
  await drawInPane('quant-answer-scroll',18);
  await expect(page.getByTestId('calculation-scratchpad-save-status')).toHaveCount(0);
  await page.getByTestId('quant-submit').click();
  await expect(page.getByTestId('quant-result')).toBeVisible();
  await expect(page.getByTestId('quant-result').getByTestId('question-detail-layout')).toBeVisible();
  await expect(page.getByTestId('quant-result').getByTestId('training-workspace-header')).toBeVisible();
  await expectInlineInkControls(page.getByTestId('quant-answer-pane').locator(':scope > div').first());
  await expect(page.getByTestId('calculation-scratchpad-save-status')).toHaveCount(0);
  await toggle.click();
  await expect.poll(hasInk).toBe(true);
});

test("transparent ink controls do not cover the single question stem on mobile", async ({ page }) => {
  await page.setViewportSize({width:390,height:844});
  const {state,open}=await logicFixture(page);
  state.run.questions[0].question='如果甲参加，则乙不参加。已知乙参加，以下哪项必然成立？'.repeat(20);
  state.run.questions[0].options=['甲'.repeat(80),'乙'.repeat(80),'丙'.repeat(80),'丁'.repeat(80)];
  await open();
  await page.getByTestId('logic-resume').click();
  const left=page.getByTestId('logic-question-pane');
  const right=page.getByTestId('logic-answer-pane');
  const leftBox=await left.boundingBox();
  const rightBox=await right.boundingBox();
  expect(leftBox!.y+leftBox!.height).toBeLessThanOrEqual(rightBox!.y+2);
  await page.getByTestId('calculation-scratchpad-toggle').click();
  const question=await page.getByTestId('logic-answer-scroll').boundingBox();
  await expectInlineInkControls(right.locator(':scope > div').first());
  const controls=await page.getByTestId('calculation-scratchpad-controls').boundingBox();
  expect(question).not.toBeNull();
  expect(controls).not.toBeNull();
  expect(question!.y).toBeGreaterThanOrEqual(controls!.y+controls!.height);
  const questionScroll=page.getByTestId('logic-question-scroll');
  const answerScroll=page.getByTestId('logic-answer-scroll');
  const questionDown=page.getByRole('button',{name:'题目向下滚动',exact:true});
  const answerDown=page.getByRole('button',{name:'选项向下滚动',exact:true});
  await expect(questionDown).toBeEnabled();
  await expect(answerDown).toBeEnabled();
  await questionDown.click();
  expect(await questionScroll.evaluate(el=>el.scrollTop)).toBe(32);
  expect(await answerScroll.evaluate(el=>el.scrollTop)).toBe(0);
  await answerDown.click();
  expect(await answerScroll.evaluate(el=>el.scrollTop)).toBe(32);
  await page.getByTestId('calculation-scratchpad-toggle').click();
  await expect(questionDown).toHaveCount(0);
  await expect(answerDown).toHaveCount(0);
});

test("logic judgment keeps controls inside PWA safe areas across viewports", async ({ page }) => {
  const {open}=await logicFixture(page);
  await open();
  await page.getByTestId('logic-resume').click();
  await page.evaluate(()=>{
    const style=document.documentElement.style;
    style.setProperty('--app-safe-top','32px');
    style.setProperty('--app-safe-bottom','24px');
    style.setProperty('--app-safe-left','12px');
    style.setProperty('--app-safe-right','12px');
  });
  const screen=page.getByTestId('logic-run');
  const next=page.getByRole('button',{name:'下一题',exact:true});
  for(const viewport of [{width:1180,height:820},{width:820,height:1180},{width:360,height:800}]) {
    await page.setViewportSize(viewport);
    expect((await screen.locator('header').boundingBox())!.y).toBeGreaterThanOrEqual(40);
    const box=(await next.boundingBox())!;
    expect(box.y+box.height).toBeLessThanOrEqual(viewport.height-24);
    expect(viewport.height-24-box.y-box.height).toBeLessThanOrEqual(9);
    await expectNoHorizontalOverflow(page);
    const headerBox=(await screen.locator('header').boundingBox())!;
    const submitBox=(await page.getByTestId('logic-submit').boundingBox())!;
    const barsBox=(await page.getByTestId('study-goal-bars').boundingBox())!;
    // Everything except the title stays right-aligned, even after wrapping.
    expect(headerBox.x+headerBox.width-submitBox.x-submitBox.width).toBeLessThanOrEqual(20);
    expect(barsBox.x).toBeLessThan(submitBox.x);
    const leftPane=await page.getByTestId('logic-question-pane').boundingBox();
    const rightPane=await page.getByTestId('logic-answer-pane').boundingBox();
    if(viewport.width>=768) expect(leftPane!.x+leftPane!.width).toBeLessThanOrEqual(rightPane!.x+2);
    else expect(leftPane!.y+leftPane!.height).toBeLessThanOrEqual(rightPane!.y+2);
    await next.click();
    await expect(page.getByTestId('logic-question')).toHaveText('单题 2');
    await page.getByRole('button',{name:'上一题',exact:true}).click();
  }
});


async function expectGeneratedDrillWorkspace(page: import("@playwright/test").Page,subject:"logic"|"quant") {
  await page.setViewportSize({width:1180,height:820});
  const {open}=await logicFixture(page,subject);
  await open();
  await page.getByTestId(subject+"-resume").click();
  const screen=page.getByTestId(subject+"-run");
  await expect(screen.getByTestId("question-detail-layout")).toBeVisible();
  const split=screen.getByTestId(subject+"-scroll-workspace");
  await expect(split).toHaveAttribute("data-split-resizable","true");
  const handle=split.getByTestId("training-split-handle");
  await expect(handle).toHaveAttribute("aria-label","调整题目与选项比例");
  await handle.focus();
  const initial=await handle.getAttribute("aria-valuenow");
  await handle.press("ArrowRight");
  await expect.poll(async()=>handle.getAttribute("aria-valuenow")).not.toBe(initial);
  await handle.press("Home");
  await screen.getByTestId("training-answer-sheet-toggle").click();
  const sheet=screen.getByTestId("training-answer-sheet");
  await expect(sheet).toBeVisible();
  await expect(sheet.getByTestId("question-bank-practice-group")).toHaveCount(1);
  await expect(sheet.getByTestId("training-answer-sheet-number")).toHaveCount(10);
  await sheet.getByTestId("training-answer-sheet-number").nth(2).click();
  await expect(screen.getByTestId(subject+"-question")).toContainText("单题 3");
  await expect(screen.getByRole("button",{name:/收藏|创建 Flashcard/})).toHaveCount(0);
  await expect(screen.getByText("Codex 限额")).toHaveCount(0);
}

test("generated logic questions share the draggable workspace and answer sheet",async({page})=>{
  await expectGeneratedDrillWorkspace(page,"logic");
});

test("generated quantitative questions share the draggable workspace and answer sheet",async({page})=>{
  await expectGeneratedDrillWorkspace(page,"quant");
});

test('quantitative geometry diagrams appear in practice and review', async ({page}) => {
  const {open, state} = await logicFixture(page, 'quant');
  state.run.questions[0].question = '三角形 ABC\n\n```svg\n<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><polygon points="10,90 50,10 90,90" fill="none" stroke="black"/><text x="50" y="10">A</text></svg>\n```';
  await open();
  await page.getByTestId('quant-resume').click();
  await expect(page.getByTestId('quant-question').locator('img')).toBeVisible();
  await page.getByTestId('quant-submit').click();
  await expect(page.getByTestId('quant-result').getByTestId('quant-question').locator('img')).toBeVisible();
});


const activity = (jobId: string) => ({
  job_id: jobId,
  seq: 3,
  status: 'ready',
  events: [
    {seq:1,kind:'tool_started',payload:{item_id:'out:cmd',tool:'commandExecution',details:{command:'cat flashcards/cards.md',source:'出题'}}},
    {seq:2,kind:'command_output_delta',payload:{item_id:'out:cmd',text:'卡片已读取'}},
    {seq:3,kind:'tool_finished',payload:{item_id:'out:cmd',status:'completed',details:{source:'出题'}}},
  ],
});

test('logic and quantitative preparation display transient Codex activity', async ({page}) => {
for (const [module, prefix, mode] of [
  ['logic-judgment','logic','training-mode-logic-judgment'],
  ['quantitative-relations','quant','training-mode-quantitative'],
] as const) {
    const paper = {
      id:'prepared-paper', status:'prepared', server_now_ms:Date.now(),
      started_at_ms:null, deadline_at_ms:null, duration_seconds:module==='quantitative-relations'?900:600,
      paused_remaining_ms:null,
      questions:Array.from({length:10},(_,n)=>({question:'题 '+(n+1),options:['甲','乙','丙','丁']})),
      answers:Array(10).fill(null),
    };
    await page.route('**/api/v1/study/'+module+'/**', async route => {
      const path = new URL(route.request().url()).pathname;
      if(path.endsWith('/prepare/my-job/events')) {
        await route.fulfill({
          status:200,
          contentType:'text/event-stream',
          headers:{'cache-control':'no-store'},
          body:'event: snapshot\ndata: '+JSON.stringify(activity('my-job'))+'\n\n',
        });
        return;
      }
      let value: unknown = {};
      if (path.endsWith('/status')) value={configured:true,eligible_cards:24,preparing_job_id:null};
      else if (path.endsWith('/user-prompt')) value={user_prompt:'默认',customized:false};
      else if (path.endsWith('/card-performance') || path.endsWith('/history')) value=[];
      else if (path.endsWith('/unfinished')) value=[paper];
      else if (path.endsWith('/prepare')) value={job_id:'my-job'};
      else if (path.endsWith('/prepare/my-job')) value={state:'ready',verified:10,message:'完成',run_id:paper.id};
      else if (path.endsWith('/start')) value={...paper,status:'active',started_at_ms:Date.now(),deadline_at_ms:Date.now()+600000};
      else if (path.endsWith('/runs/'+paper.id)) value=paper;
      await route.fulfill({json:value});
    });
    await page.goto('/#/study/training');
    await page.getByTestId(mode).click();
    await page.getByTestId(prefix+'-prepare').click();
    const panel=page.getByTestId(prefix+'-activity');
    await expect(panel).toContainText('cat flashcards/cards.md');
    await expect(panel).not.toContainText('AI 执行过程');
    await expect(panel).not.toContainText('Codex 正在执行');
    const toggle=panel.getByRole('button');
    await expect(toggle).toHaveAttribute('aria-expanded','false');
    await expect(panel.getByTestId(prefix+'-activity-output')).toHaveCount(0);
    const dock=page.getByTestId('training-setup-activity');
    const footer=page.getByTestId('training-setup-action');
    await expect(dock).toBeVisible();
    const dockBox=await dock.boundingBox();
    const footerBox=await footer.boundingBox();
    expect(dockBox).not.toBeNull();
    expect(footerBox).not.toBeNull();
    expect(Math.abs(dockBox!.y+dockBox!.height-footerBox!.y)).toBeLessThan(2);
    const before=await panel.boundingBox();
    await page.evaluate(() => {
      const sheet=new CSSStyleSheet();
      sheet.replaceSync('.training-setup-content { padding-bottom: 1200px !important; }');
      document.adoptedStyleSheets=[...document.adoptedStyleSheets,sheet];
    });
    const scroll=page.getByTestId('training-setup-scroll');
    await scroll.evaluate(node => { node.scrollTop=node.scrollHeight; });
    await expect.poll(() => scroll.evaluate(node => node.scrollTop)).toBeGreaterThan(100);
    await expect(panel).toBeVisible();
    const after=await panel.boundingBox();
    expect(before).not.toBeNull();
    expect(after).not.toBeNull();
    expect(Math.abs(before!.y-after!.y)).toBeLessThan(2);
    await toggle.click();
    await expect(toggle).toHaveAttribute('aria-expanded','true');
    await expect(panel.getByTestId(prefix+'-activity-command')).toContainText('cat flashcards/cards.md');
    await expect(panel.getByTestId(prefix+'-activity-output')).toContainText('卡片已读取');
    await expect(page.getByTestId(prefix+'-resume')).toBeVisible();
    await page.getByTestId(prefix+'-resume').click();
    await expect(panel).toHaveCount(0);
}
});
