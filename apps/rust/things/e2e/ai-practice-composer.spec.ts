import { expect, test, type Page } from '@playwright/test';
import { resetHarness } from './fixtures';

const session = '019a31b7-8c42-7c16-a6d1-0c1f0f34c821';
const card = '019a31b7-8c42-7c16-a6d1-0c1f0f34c822';
const otherCard = '019a31b7-8c42-7c16-a6d1-0c1f0f34c823';
const modules = { analysis: 'data_analysis', logic: 'logic_judgment', quant: 'quantitative_relations' } as const;
test.beforeEach(async ({ request }) => { await resetHarness(request); });

async function openReview(page: Page, prefix: string, mode: string, endpoint: string, cardState: "available" | "missing" | "unavailable" = "available", extraSession?: string) {
    let favorites: any[] = [];
    let restoreFailed = false;
    const conversations = new Map<string, any[]>();
    const sentMessages: any[] = [];
    let failNext = false;
    let loseNext = false;
    let expireNext = false;
    const extra = extraSession ?? '019a31b7-8c42-7c16-a6d1-0c1f0f34c899';
    const uploads: string[] = [];
    const key = (id: any) => `${id.module}:${id.session_id}:${id.question}`;
    await page.route('**/api/v1/study/ai-practice/favorites', async route => {
      if (route.request().method() === 'POST') {
        const { id, favorite } = route.request().postDataJSON();
        favorites = favorites.filter(item => key(item) !== key(id));
        if (favorite) favorites.push(id);
        return route.fulfill({json:{favorite}});
      }
      return route.fulfill({json:favorites});
    });
    await page.route('**/api/v1/study/ai-practice/agent**', async route => {
      const url = new URL(route.request().url());
      const id = { module:url.searchParams.get('module'), session_id:url.searchParams.get('session_id'), question:Number(url.searchParams.get('question')) };
      if (url.pathname.endsWith('/events')) {
        // Exercise the polling fallback; the dedicated storage spec covers SSE.
        return route.fulfill({status:204});
      }
      if (route.request().method() === 'DELETE') {
        conversations.delete(key(id));
        return route.fulfill({json:{deleted:true}});
      }
      if (url.pathname.endsWith('/attachments')) {
        uploads.push(route.request().headers()['content-type']);
        return route.fulfill({json:{id:'attachment-1'}});
      }
      if (route.request().method() === 'GET') {
        if (restoreFailed) {
          return route.fulfill({json:{status:'failed',messages:[{role:'user',content:'原来的问题',tool:null}],partial:'',error:'原解析会话无法恢复，需要确认后新建会话'}});
        }
        const messages = conversations.get(key(id));
        return route.fulfill({json:{status:messages?'complete':'idle',messages:messages ?? [],partial:'',error:null}});
      }
      const body = route.request().postDataJSON();
      if (url.pathname.endsWith('/messages')) {
        sentMessages.push(body);
        if (failNext) { failNext = false; return route.fulfill({status:503, json:{error:'暂不可用'}}); }
        if (expireNext && body.attachments?.length) { expireNext = false; return route.fulfill({status:400, json:{error:{code:'ai_practice_attachment_expired',message:'图片已过期或无效，请重新上传后再发送'}}}); }
        if (loseNext) { loseNext = false; conversations.set(key(body.id), [{role:'user',content:body.message}]); return route.fulfill({status:503, json:{error:'response lost'}}); }
        conversations.set(key(body.id), [...(conversations.get(key(body.id)) ?? []), {role:'user',content:body.message}, {role:'assistant',content:'',tool:{name:'command',status:'completed',detail:'rg 卡片'}}, {role:'assistant',content:'按关联方法卡解题。\n\n**关键条件： **三种方式走的是同一段路程。\n\n$$\n\\binom{9}{2}=36\n$$\n\n```svg\n<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><rect x="10" y="10" width="80" height="80" fill="none" stroke="#333"/></svg>\n```'}]);
      }
      return route.fulfill({json:{accepted:true}});
    });
    await page.route('**/api/v1/study/cards/*/current', route => route.fulfill({json:{source_file:'卡片/cards.md',front_markdown:'方法卡',back_markdown:'方法'}}));
    await page.route(`**/api/v1/study/${endpoint}/**`, async route => {
      const path = new URL(route.request().url()).pathname;
      let data: unknown = [];
      if (path.endsWith('/status')) data = prefix === 'analysis' ? {configured:true, model:'fixture',preparing_job_id:null,answer_summary:{answered_count:5,correct_count:3},card_stats:[{card_id:card,category:'方法',source_file:'卡片/cards.md',front_markdown:'方法卡',back_markdown:'方法',answered_count:5,correct_count:3}]} : {configured:true,eligible_cards:20,preparing_job_id:null};
      else if (path.endsWith('/card-performance')) data=[{card_id:card,category:'方法',card_path:'卡片/cards.md',front:'方法卡',back:'方法',answered_count:5,correct_count:3}];
      else if (path.endsWith('/user-prompt')) data={user_prompt:'',customized:false};
      else if (path.endsWith('/history')) data=[{id:session,correct:10,total:10,answered:10,ended_at_ms:Date.now(),started_at_ms:Date.now(),elapsed_ms:1000,topics:['材料']},{id:extra,correct:10,total:10,answered:10,ended_at_ms:Date.now(),started_at_ms:Date.now(),elapsed_ms:1000,topics:['材料']}];
      else if (path.endsWith('/result')) {
        const runSession = path.split('/runs/')[1]?.split('/')[0];
        if (runSession === extra) { data={id:extra,correct:10,total:10,answered:10,questions:Array.from({length:prefix==='analysis'?20:10},(_,i)=>({number:i+1,question:`跨练习收藏 B 第 ${i+1} 题`,options:['甲','乙','丙','丁'],chosen:0,correct_index:0,explanation:'B 解析',skill:'方法',evidence:'材料',card_id:card,card_path:'用户整理/资料分析/方法A/cards.md',front:'旧卡',back:'旧卡'})),materials:Array.from({length:4},()=>({topic:'材料',text:'B 材料'}))}; return route.fulfill({json:data}); }
        const questions=Array.from({length:prefix==='analysis'?20:10},(_,i)=>({number:i+1,question:`题目 ${i+1}`,options:['甲','乙','丙','丁'],chosen:0,correct_index:0,explanation:'**关键条件： **\\(x=1\\)，因此 $\\binom{9}{2}=36$。',skill:'方法',evidence:'材料',card_id:i===1?otherCard:cardState==='missing'&&prefix==='analysis'?null:cardState==='unavailable'?otherCard:card,card_path:`用户整理/资料分析/方法${i===1?'B':'A'}/cards.md`,front:'旧卡',back:'旧卡'}));
        data={id:session,correct:10,total:questions.length,answered:10,questions,materials:Array.from({length:4},()=>({topic:'材料',text:'统计材料'}))};
      }
      await route.fulfill({json:data});
    });
    await page.goto('/#/study/training');
    await page.getByTestId(`training-mode-${mode}`).click();
    await page.getByTestId(`${prefix}-history-open`).click();
    await page.getByRole('button',{name:'查看原题与解析',exact:true}).first().click();
    return {
      failNext: () => { failNext = true; },
      loseNext: () => { loseNext = true; },
      expireNext: () => { expireNext = true; },
      setRestoreFailed: () => { restoreFailed = true; },
      sent: () => sentMessages,
      setFavorites: (items: any[]) => { favorites = items; },
      favorites: () => favorites,
    };
}

for (const [prefix, mode, endpoint] of [
  ['analysis', 'comprehensive', 'data-analysis'],
  ['logic', 'logic-judgment', 'logic-judgment'],
  ['quant', 'quantitative', 'quantitative-relations'],
] as const) {
  test(`${prefix} resets the multiline composer after successful sends`, async ({ page }) => {
    await openReview(page, prefix, mode, endpoint);
    await page.getByTestId('ai-practice-agent-tab').click();
    const input = page.getByTestId('ai-practice-agent-input-field');
    const singleHeight = await input.evaluate(el => el.getBoundingClientRect().height);
    await input.fill('第一行\n第二行\n第三行');
    await expect.poll(() => input.evaluate(el => el.getBoundingClientRect().height)).toBeGreaterThan(singleHeight);
    await page.getByTestId('ai-practice-agent-send').click();
    await expect(input).toHaveValue('');
    await expect.poll(() => input.evaluate(el => el.getBoundingClientRect().height)).toBeLessThanOrEqual(singleHeight + 1);
    await expect(page.getByTestId('ai-practice-agent-page')).toContainText('第一行');
    await input.fill('追问一\n追问二\n追问三');
    await expect.poll(() => input.evaluate(el => el.getBoundingClientRect().height)).toBeGreaterThan(singleHeight);
    await page.getByTestId('ai-practice-agent-send').click();
    await expect(input).toHaveValue('');
    await expect.poll(() => input.evaluate(el => el.getBoundingClientRect().height)).toBeLessThanOrEqual(singleHeight + 1);
  });

  test(`${prefix} keeps unsent drafts per question after failure and navigation`, async ({ page }) => {
    const control = await openReview(page, prefix, mode, endpoint);
    await page.getByTestId('ai-practice-agent-tab').click();
    const input = page.getByTestId('ai-practice-agent-input-field');
    await input.fill('第一题未发送\n需要保留');
    control.failNext();
    await page.getByTestId('ai-practice-agent-send').click();
    await expect(page.getByTestId('ai-practice-agent-page')).toContainText('AI 解析');
    await expect(input).toHaveValue('第一题未发送\n需要保留');
    await page.getByRole('button', {name:'下一题', exact:true}).click();
    await page.getByTestId('ai-practice-agent-tab').click();
    await expect(input).toHaveValue('');
    await input.fill('第二题草稿');
    await page.getByRole('button', {name:'上一题', exact:true}).click();
    await page.getByTestId('ai-practice-agent-tab').click();
    await expect(input).toHaveValue('第一题未发送\n需要保留');
    await page.reload();
    await page.getByTestId(`training-mode-${mode}`).click();
    await page.getByTestId(`${prefix}-history-open`).click();
    await page.getByRole('button',{name:'查看原题与解析',exact:true}).first().click();
    await page.getByTestId('ai-practice-agent-tab').click();
    await expect(input).toHaveValue('第一题未发送\n需要保留');
    await page.getByRole('button', {name:'下一题', exact:true}).click();
    await page.getByTestId('ai-practice-agent-tab').click();
    await expect(input).toHaveValue('第二题草稿');
  });
  test(`${prefix} reports unavailable method-card statistics`, async ({ page }) => {
    await openReview(page, prefix, mode, endpoint, 'unavailable');
    await page.getByTestId('ai-practice-agent-tab').click();
    const counts = page.getByTestId('ai-practice-agent-counts');
    await expect(counts).toContainText('方法卡累计：统计暂不可用');
    await expect(counts).not.toHaveAttribute('data-correct', '0');
    await expect(counts).not.toHaveAttribute('data-wrong', '0');
  });
  if (prefix === 'analysis') {
    test('analysis identifies a question without an associated method card', async ({ page }) => {
      await openReview(page, prefix, mode, endpoint, 'missing');
      await page.getByTestId('ai-practice-agent-tab').click();
      const counts = page.getByTestId('ai-practice-agent-counts');
      await expect(counts).toContainText('方法卡累计：未关联方法卡');
      await expect(counts).not.toHaveAttribute('data-correct', '0');
    });
  }

  test(`${prefix} walks only saved questions across exercise sessions`, async ({ page }) => {
    const control = await openReview(page, prefix, mode, endpoint, 'available', `${session}-b`);
    const extra = `${session}-b`;
    control.setFavorites([
      {module:modules[prefix], session_id:session, question:0},
      {module:modules[prefix], session_id:extra, question:2},
    ]);
    await page.getByRole('button',{name:'查看练习记录',exact:true}).click();
    await page.getByTestId('ai-practice-favorites').click();
    const collection = page.getByTestId('ai-practice-favorites-page');
    await expect(collection.getByTestId('ai-practice-favorite-item')).toHaveCount(2);
    await collection.getByRole('button',{name:/题目 1/}).click();
    const navigation = page.getByTestId(prefix === 'analysis' ? 'analysis-navigation' : `${prefix}-navigation`);
    const questionPane = page.getByTestId(prefix === 'analysis' ? 'analysis-review-content' : `${prefix}-question`);
    await expect(navigation).toHaveAttribute('data-scope','favorites');
    await expect(page.getByTestId('training-answer-sheet-toggle')).toContainText('1/2');
    await navigation.getByRole('button',{name:'下一题'}).click();
    await expect(questionPane).toContainText('跨练习收藏 B 第 3 题');
    await expect(page.getByTestId('training-answer-sheet-toggle')).toContainText('2/2');
    await page.getByTestId('ai-practice-agent-tab').click();
    await expect(page.getByTestId('ai-practice-agent-input-field')).toBeVisible();
    // Removing the open saved question shrinks the saved scope immediately.
    await expect(page.getByTestId('ai-practice-favorite')).toHaveAttribute('aria-label','取消收藏');
    await page.getByTestId('ai-practice-favorite').click();
    await expect(page.getByTestId('training-answer-sheet-toggle')).toContainText('1/1');
    await expect(questionPane).toContainText('题目 1');
    await expect(page.getByTestId('ai-practice-favorite')).toHaveAttribute('aria-label','取消收藏');
    await page.getByTestId('ai-practice-favorite').click();
    await expect(page.getByTestId('ai-practice-favorites-page')).toBeVisible();
    await expect(page.getByTestId('ai-practice-favorites-page-content')).toContainText('暂无收藏');
  });

  test(`${prefix} confirms a new thread when the saved one cannot resume`, async ({ page }) => {
    const control = await openReview(page, prefix, mode, endpoint);
    control.setRestoreFailed();
    await page.getByTestId('ai-practice-agent-tab').click();
    await expect(page.getByTestId('ai-practice-agent-restore')).toBeVisible();
    await expect(page.getByTestId('ai-practice-agent-restart')).toBeVisible();
    await page.getByTestId('ai-practice-agent-restart').click();
    await expect(page.getByTestId('ai-practice-agent-restart-confirm')).toBeVisible();
    await page.getByTestId('ai-practice-agent-restart-confirm').click();
    await expect.poll(() => control.sent().length).toBe(1);
    expect(control.sent()[0]).toMatchObject({fresh:true, message:'原来的问题'});
  });

  test(`${prefix} reuses the request id when the outcome is unknown`, async ({ page }) => {
    const control = await openReview(page, prefix, mode, endpoint);
    await page.getByTestId('ai-practice-agent-tab').click();
    const input = page.getByTestId('ai-practice-agent-input-field');
    await input.fill('不确定是否已提交');
    control.failNext();
    await page.getByTestId('ai-practice-agent-send').click();
    await expect(input).toHaveValue('不确定是否已提交');
    await expect.poll(() => control.sent().length).toBe(1);
    const first = control.sent()[0].request_id;
    expect(first).toBeTruthy();
    await page.getByTestId('ai-practice-agent-send').click();
    await expect.poll(() => control.sent().length).toBe(2);
    expect(control.sent()[1].request_id).toBe(first);
  });

  test(`${prefix} asks the reader to re-upload an expired image`, async ({ page }) => {
    const control = await openReview(page, prefix, mode, endpoint);
    await page.getByTestId('ai-practice-agent-tab').click();
    const picker = page.getByTestId('ai-practice-agent-images');
    await picker.locator('input[type=file]').setInputFiles({
      name: 'note.png',
      mimeType: 'image/png',
      buffer: Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==','base64'),
    });
    await expect(picker.getByRole('img')).toBeVisible();
    const input = page.getByTestId('ai-practice-agent-input-field');
    await input.fill('看图讲解');
    control.expireNext();
    await page.getByTestId('ai-practice-agent-send').click();
    await expect(page.getByTestId('ai-practice-agent-page')).toContainText('图片已过期');
    await expect(picker.getByRole('img')).toHaveCount(0);
    await expect(input).toHaveValue('看图讲解');
    expect(control.sent().length).toBe(1);
  });

  test(`${prefix} treats an accepted turn as sent when the response is lost`, async ({ page }) => {
    const control = await openReview(page, prefix, mode, endpoint);
    await page.getByTestId('ai-practice-agent-tab').click();
    const input = page.getByTestId('ai-practice-agent-input-field');
    await input.fill('响应丢失后不要重复提交');
    control.loseNext();
    await page.getByTestId('ai-practice-agent-send').click();
    await expect(input).toHaveValue('');
    await expect(page.getByTestId('ai-practice-agent-page')).toContainText('响应丢失后不要重复提交');
    expect(control.sent().length).toBe(1);
  });

}
