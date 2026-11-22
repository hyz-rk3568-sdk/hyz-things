import { expect, test } from '@playwright/test';
import { harnessOrigin, loginAsAdmin, resetHarness, webOrigin } from './fixtures';

test('watch login and read-only question navigation work without JavaScript', async ({ page, browser, request }, testInfo) => {
  await resetHarness(request);
  expect((await request.put(`${harnessOrigin}/reset-question-bank`)).ok()).toBeTruthy();
  await loginAsAdmin(page);
  const panel = await page.request.get('/api/v1/panel');
  const { csrf_token } = await panel.json() as { csrf_token: string };
  const headers = { Origin: webOrigin, 'X-HYZ-CSRF': csrf_token };
  const id = '019a3d8e-1b32-7a60-9c83-f34217a6e210';
  expect((await page.request.post(`/api/v1/question-bank/practice/favorites/${id}`, { headers, data: { favorite: true } })).ok()).toBeTruthy();
  const createdCards = new Set<string>();
  const createCard = async (questionId: string) => {
    if (createdCards.has(questionId)) return;
    const previewResponse = await page.request.get(`/api/v1/question-bank/practice/questions/${questionId}/flashcard-preview`);
    expect(previewResponse.ok()).toBeTruthy();
    const preview = await previewResponse.json() as { source_revision: string; eligible: boolean; recommended_target: string | null; allowed_targets: string[] };
    expect(preview.eligible).toBeTruthy();
    const targetDeck = preview.recommended_target ?? preview.allowed_targets[0];
    const cardResponse = await page.request.post(`/api/v1/question-bank/practice/questions/${questionId}/flashcard`, {
      headers,
      data: {
        target_deck: targetDeck,
        back: '关联卡片背面',
        source_revision: preview.source_revision,
        type_confirmed: true,
      },
    });
    expect(cardResponse.ok()).toBeTruthy();
    createdCards.add(questionId);
  };
  await createCard(id);
  const sessionResponse = await page.request.post('/api/v1/question-bank/practice/sessions', { headers, data: {
    mode: 'module', paper_id: null, module: '资料分析', category: null, collection_id: null, filters: {},
  } });
  expect(sessionResponse.ok()).toBeTruthy();
  const moduleSession = await sessionResponse.json() as { id: string; items: Array<{ question_id: string }> };
  const drillResponse = await page.request.post('/api/v1/question-bank/practice/sessions', { headers, data: {
    mode: 'drill', paper_id: null, module: null, category: null, collection_id: 'xiaop-2026-shuliang', filters: {},
  } });
  expect(drillResponse.ok()).toBeTruthy();
  const drill = await drillResponse.json() as { items: Array<{ question_id: string }> };
  const secondFavorite = drill.items[1]?.question_id;
  if (secondFavorite) {
    expect((await page.request.post(`/api/v1/question-bank/practice/favorites/${secondFavorite}`, { headers, data: { favorite: true } })).ok()).toBeTruthy();
  }

  const context = await browser.newContext({ baseURL: webOrigin, javaScriptEnabled: false, viewport: { width: 200, height: 250 } });
  const watch = await context.newPage();
  const errors: string[] = [];
  watch.on('pageerror', error => errors.push(error.message));
  await watch.goto('/watch');
  await watch.getByLabel('管理员密码').fill('router-e2e-password');
  await watch.getByRole('button', { name: '登录' }).click();
  await expect(watch.getByRole('heading', { name: '专项训练' })).toBeVisible();
  await watch.getByRole('link', { name: '模块训练' }).click();
  await watch.getByRole('link', { name: '我的收藏' }).click();
  await watch.getByRole('link', { name: /行测真题训练端到端样卷/ }).click();
  await expect(watch.getByText('材料中的正确选项是什么？').first()).toBeVisible();
  await expect(watch.getByText('原始解析：B 是正确项。').first()).toBeVisible();
  await expect(watch.locator('.watch-option-correct')).toContainText('正确项');
  const questionAi = watch.locator('summary').filter({ hasText: 'AI 解析与追问' });
  await expect(questionAi).toBeVisible();
  await questionAi.click();
  await expect(watch.getByText('还没有 AI 解析。')).toBeVisible();
  await expect(watch.getByRole('button', { name: '生成 AI 解析' })).toBeVisible();
  const favoriteNavigation = watch.locator('nav a').filter({ hasText: /上一题|下一题/ }).first();
  await expect(favoriteNavigation).toHaveAttribute('href', /\?source=favorites/);
  await favoriteNavigation.click();
  await expect(watch).toHaveURL(/\?source=favorites/);
  await watch.goBack();
  await expect(watch.getByText('材料中的正确选项是什么？').first()).toBeVisible();
  expect(await watch.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBeTruthy();
  await watch.screenshot({ path: testInfo.outputPath('watch-mobile.png'), fullPage: true });
  await watch.goto('/watch/module/history');
  await watch.getByRole('link', { name: /资料分析/ }).click();
  const recordLink = watch.getByRole('link', { name: /第 26 题/ });
  const recordHref = await recordLink.getAttribute('href');
  const recordQuestion = recordHref?.match(/\/watch\/module\/question\/([^?]+)/)?.[1];
  expect(recordQuestion).toBeTruthy();
  expect((await page.request.post(`/api/v1/question-bank/practice/sessions/${moduleSession.id}/answers/${recordQuestion}`, {
    headers,
    data: { answer: ['D'] },
  })).ok()).toBeTruthy();
  await createCard(recordQuestion!);
  await recordLink.click();
  await expect(watch.getByText('原始解析：B 是正确项。')).toBeVisible();
  await expect(watch.locator('.watch-option-correct')).toContainText('正确项');
  await expect(watch.locator('.watch-option-wrong')).toContainText('其他项');
  await expect(watch.locator('summary').filter({ hasText: '卡片正面' })).toBeVisible();
  await watch.locator('summary').filter({ hasText: '卡片背面' }).click();
  await expect(watch.getByText('关联卡片背面')).toBeVisible();
  await watch.getByRole('link', { name: '下一题 ›' }).click();
  await expect(watch.getByText('第二题解析。')).toBeVisible();
  await watch.getByRole('link', { name: '‹ 上一题' }).click();
  await expect(watch.getByText('原始解析：B 是正确项。')).toBeVisible();
  await watch.setViewportSize({ width: 1024, height: 768 });
  await watch.goto('/watch');
  await expect(watch.getByRole('link', { name: '专项练习' })).toBeVisible();
  await watch.getByRole('link', { name: '专项练习' }).click();
  await watch.getByRole('link', { name: '我的错题' }).click();
  await expect(watch.getByText('暂无内容')).toBeVisible();
  await watch.goto('/watch/drill/history');
  await watch.getByRole('link', { name: /小P 2026 数量关系讲义/ }).click();
  await watch.getByRole('link', { name: /第 1 题/ }).click();
  await expect(watch.getByText('专项解析。')).toBeVisible();
  await watch.getByRole('link', { name: '下一题 ›' }).click();
  await expect(watch.getByText('专项样卷第二题，暂无答案。')).toBeVisible();
  await expect(watch.getByText('暂无解析', { exact: true })).toBeVisible();
  await expect.poll(() => watch.locator('img').evaluate(image => (image as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
  await watch.screenshot({ path: testInfo.outputPath('watch-desktop.png'), fullPage: true });
  await watch.setViewportSize({ width: 200, height: 250 });
  await watch.emulateMedia({ colorScheme: 'dark' });
  await expect(watch.locator('html')).toHaveCSS('background-color', 'rgb(40, 42, 54)');
  await watch.screenshot({ path: testInfo.outputPath('watch-dark.png'), fullPage: true });
  expect(errors).toEqual([]);
  await context.close();
  expect((await request.put(`${harnessOrigin}/reset-question-bank`)).ok()).toBeTruthy();
});

test('watch shows saved AI practice favorites, history, cards, and AI review', async ({ page, browser, request }, testInfo) => {
  test.setTimeout(90_000);
  await resetHarness(request);
  const seed = await (await request.put(`${harnessOrigin}/ai-practice-fixtures`)).json() as { sessions: string[] };
  await loginAsAdmin(page);
  const { csrf_token } = await (await page.request.get('/api/v1/panel')).json() as { csrf_token: string };
  const headers = { Origin: webOrigin, 'X-HYZ-CSRF': csrf_token };
  const modules = [
    { path: 'data-analysis', id: 'data_analysis', title: '资料分析', question: '资料模拟题', explanation: '资料解析' },
    { path: 'logic', id: 'logic_judgment', title: '判断推理', question: 'formal模拟题', explanation: '练习解析' },
    { path: 'quantitative', id: 'quantitative_relations', title: '数量关系', question: 'quantitative模拟题', explanation: '练习解析' },
  ];
  for (let i = 0; i < modules.length; i++) {
    const id = { module: modules[i].id, session_id: seed.sessions[i], question: 0 };
    expect((await page.request.post('/api/v1/study/ai-practice/favorites', { headers, data: { id, favorite: true } })).ok()).toBeTruthy();
    expect((await page.request.post('/api/v1/study/ai-practice/agent/messages', { headers, data: { id, message: '请解释' } })).ok()).toBeTruthy();
    const query = new URLSearchParams({ module: id.module, session_id: id.session_id, question: '0' });
    await expect.poll(async () => (await (await page.request.get(`/api/v1/study/ai-practice/agent?${query}`)).json()).status).toBe('complete');
  }
  const context = await browser.newContext({ baseURL: webOrigin, javaScriptEnabled: false, viewport: { width: 200, height: 250 } });
  await context.addCookies(await page.context().cookies());
  const watch = await context.newPage();
  for (const item of modules) {
    await watch.goto('/watch');
    await watch.getByRole('link', { name: item.title }).click();
    await watch.getByRole('link', { name: '我的收藏' }).click();
    await watch.getByRole('link', { name: item.question }).click();
    await expect(watch.getByText(item.explanation)).toBeVisible();
    const openState = await watch.evaluate(() => Array.from(document.querySelectorAll('details')).map(detail => [detail.querySelector('summary')?.textContent ?? '', detail.open] as const));
    expect(openState).toContainEqual(['原始解析', true]);
    expect(openState).toContainEqual(['AI 解析与追问', false]);
    if (item.path === 'quantitative') {
      expect(openState).toContainEqual(['卡片正面', false]);
      expect(await watch.locator('main').innerText()).toMatch(/AI 解析与追问[\s\S]*卡片正面/);
    }
    await watch.locator('summary').filter({ hasText: 'AI 解析与追问' }).click();
    await expect(watch.getByText('按当前方法卡求解。')).toBeVisible();
    if (item.path === 'data-analysis') await expect(watch.getByText('共享统计材料')).toBeVisible();
    if (item.path === 'quantitative') {
      await expect(watch.locator('math').first()).toBeVisible();
      await expect(watch.locator('math[display="block"]').first()).toBeVisible();
      await expect(watch.locator('.watch-diagram svg').first()).toBeVisible();
      await expect(watch.locator('.watch-table table').first()).toBeVisible();
      expect(await watch.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBeTruthy();
      const tableLayout = await watch.locator('.watch-table').first().evaluate(element => {
        const table = element.querySelector('table')!;
        const firstCell = table.querySelector('th, td')!;
        table.scrollLeft = 60;
        return {
          wrapperWidth: element.clientWidth,
          tableWidth: table.getBoundingClientRect().width,
          tableClientWidth: table.clientWidth,
          tableScrollWidth: table.scrollWidth,
          tableScrollLeft: table.scrollLeft,
          firstCellWidth: firstCell.getBoundingClientRect().width,
        };
      });
      expect(tableLayout.tableWidth).toBeLessThanOrEqual(tableLayout.wrapperWidth + 1);
      expect(tableLayout.tableScrollWidth).toBeGreaterThan(tableLayout.tableClientWidth);
      expect(tableLayout.tableScrollLeft).toBeGreaterThan(0);
      expect(tableLayout.firstCellWidth).toBeGreaterThanOrEqual(50);
      const overflowingFolds = await watch.locator('.watch-fold[open]').evaluateAll(folds =>
        folds.filter(fold => fold.scrollWidth > fold.clientWidth + 1).length,
      );
      expect(overflowingFolds).toBe(0);
      const aiFold = watch.locator('.watch-fold').filter({ hasText: 'AI 解析与追问' });
      await expect(aiFold.getByRole('heading', { name: '解析' })).toBeVisible();
      await expect(aiFold.locator('li').filter({ hasText: '蓝色标记间隔 5' })).toBeVisible();
      await expect(watch.locator('.watch-option-correct')).toHaveCount(1);
      await expect(aiFold.locator('img')).toBeVisible();
      await expect.poll(() => aiFold.locator('img').evaluate(image => (image as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
      const aiImageBox = await aiFold.locator('img').boundingBox();
      expect(aiImageBox!.width).toBeGreaterThan(100);
      expect(aiImageBox!.height).toBeGreaterThan(40);
      expect(await aiFold.locator('table thead th').count()).toBe(8);
      await expect(aiFold.locator('table math').first()).toBeVisible();
      const cardFront = watch.locator('.watch-fold').filter({ hasText: '卡片正面' }).first();
      await cardFront.locator('summary').click();
      await expect(cardFront.getByText('基期量公式？')).toBeVisible();
      await expect(cardFront.locator('img')).toBeVisible();
      await expect(cardFront.locator('img')).toHaveAttribute('src', /\/api\/v1\/study\/assets\/images\/watch-rich\.png/);
      await expect.poll(() => cardFront.locator('img').evaluate(image => (image as HTMLImageElement).naturalWidth)).toBeGreaterThan(0);
      const cardImageBox = await cardFront.locator('img').boundingBox();
      expect(cardImageBox!.width).toBeGreaterThan(100);
      expect(cardImageBox!.height).toBeGreaterThan(40);
      await expect(cardFront.locator('.watch-diagram svg')).toBeVisible();
      await expect(cardFront.locator('table')).toBeVisible();
      await expect(cardFront.locator('table math').first()).toBeVisible();
      await expect(cardFront.locator('math').first()).toBeVisible();
      expect(await watch.evaluate(() => Array.from(document.querySelectorAll('img, svg, .watch-table, .katex-display')).filter(element => {
        const rect = element.getBoundingClientRect();
        return rect.left < -1 || rect.right > document.documentElement.clientWidth + 1;
      }).length)).toBe(0);
      await watch.screenshot({ path: testInfo.outputPath('watch-ai-review-rich.png'), fullPage: true });
    }
    await watch.goto(`/watch/${item.path}/history`);
    await watch.getByRole('link', { name: /练习记录 ·/ }).first().click();
    await expect(watch.getByRole('link', { name: `1 · ${item.question}`, exact: true })).toBeVisible();
  }
  await context.close();
  expect((await request.delete(`${harnessOrigin}/ai-practice-fixtures`)).ok()).toBeTruthy();
});

test('watch offers AI review generation for a favorite without one', async ({ page, browser, request }) => {
  await resetHarness(request);
  const seed = await (await request.put(`${harnessOrigin}/ai-practice-fixtures`)).json() as { sessions: string[] };
  await loginAsAdmin(page);
  const { csrf_token } = await (await page.request.get('/api/v1/panel')).json() as { csrf_token: string };
  const headers = { Origin: webOrigin, 'X-HYZ-CSRF': csrf_token };
  const id = { module: 'quantitative_relations', session_id: seed.sessions[2], question: 0 };
  expect((await page.request.post('/api/v1/study/ai-practice/favorites', { headers, data: { id, favorite: true } })).ok()).toBeTruthy();
  const secondId = { ...id, question: 1 };
  expect((await page.request.post('/api/v1/study/ai-practice/favorites', { headers, data: { id: secondId, favorite: true } })).ok()).toBeTruthy();
  const context = await browser.newContext({ baseURL: webOrigin, viewport: { width: 200, height: 250 } });
  await context.addCookies(await page.context().cookies());
  const watch = await context.newPage();
  await watch.goto('/watch/quantitative/favorites');
  await watch.getByRole('link', { name: 'quantitative模拟题', exact: true }).first().click();
  const aiFold = watch.locator('summary').filter({ hasText: 'AI 解析与追问' });
  await expect(aiFold).toBeVisible();
  await aiFold.click();
  await expect(watch.getByText('还没有 AI 解析。输入问题后点击发送，AI 会开始解题。')).toBeVisible();
  await expect(watch.getByLabel('向 AI 提问')).toBeVisible();
  await watch.getByLabel('向 AI 提问').fill('请解释');
  await watch.getByRole('button', { name: '发送' }).click();
  await expect(watch.getByText('按当前方法卡求解。')).toBeVisible({ timeout: 15000 });
  await expect(watch.locator('#watch-ai-stop')).toBeHidden({ timeout: 15000 });
  await expect(watch.locator('.watch-tool-history').first()).toContainText('rg 卡片 --files');
  await expect(watch.locator('summary').filter({ hasText: '原始解析' })).toBeVisible();
  const favoriteNavigation = watch.locator('nav a').filter({ hasText: /上一题|下一题/ }).first();
  await expect(favoriteNavigation).toHaveAttribute('href', /\?source=favorites/);
  await favoriteNavigation.click();
  await expect(watch).toHaveURL(/\?source=favorites/);
  await context.close();
  expect((await request.delete(`${harnessOrigin}/ai-practice-fixtures`)).ok()).toBeTruthy();
});

test('watch streams AI practice replies over SSE and can stop', async ({ page, browser, request }, testInfo) => {
  test.setTimeout(90_000);
  await resetHarness(request);
  const seed = await (await request.put(`${harnessOrigin}/ai-practice-fixtures`)).json() as { sessions: string[] };
  await loginAsAdmin(page);
  const { csrf_token } = await (await page.request.get('/api/v1/panel')).json() as { csrf_token: string };
  const headers = { Origin: webOrigin, 'X-HYZ-CSRF': csrf_token };
  const id = { module: 'quantitative_relations', session_id: seed.sessions[2], question: 0 };
  expect((await page.request.post('/api/v1/study/ai-practice/favorites', { headers, data: { id, favorite: true } })).ok()).toBeTruthy();
  expect((await page.request.post('/api/v1/study/ai-practice/agent/messages', { headers, data: { id, message: '请解释' } })).ok()).toBeTruthy();
  const query = new URLSearchParams({ module: id.module, session_id: id.session_id, question: '0' });
  await expect.poll(async () => (await (await page.request.get(`/api/v1/study/ai-practice/agent?${query}`)).json()).status).toBe('complete');

  const context = await browser.newContext({ baseURL: webOrigin, viewport: { width: 200, height: 250 } });
  await context.addCookies(await page.context().cookies());
  const watch = await context.newPage();
  const errors: string[] = [];
  watch.on('pageerror', error => errors.push(error.message));
  await watch.goto('/watch/quantitative/favorites');
  await watch.getByRole('link', { name: 'quantitative模拟题', exact: true }).first().click();
  await watch.locator('summary').filter({ hasText: 'AI 解析与追问' }).click();
  await expect(watch.getByText('按当前方法卡求解。')).toBeVisible();
  await expect(watch.locator('.watch-tool-history summary').first()).toContainText('rg 卡片 --files');
  await expect(watch.locator('.watch-tool-history .watch-tool-command').first()).toHaveCSS('overflow', 'hidden');

  await watch.locator('#watch-ai-message').fill('阻塞模式');
  await watch.getByRole('button', { name: '发送' }).click();
  await expect(watch.getByText('已开始解题。')).toBeVisible({ timeout: 15000 });
  await expect(watch.locator('#watch-ai-stop')).toBeVisible();
  await expect(watch.getByRole('button', { name: '发送', exact: true })).toBeHidden();
  await watch.locator('#watch-ai-stop').click();
  await expect(watch.locator('#watch-ai-stop')).toBeHidden({ timeout: 15000 });

  await watch.locator('#watch-ai-message').fill('继续');
  await watch.getByRole('button', { name: '发送' }).click();
  await expect.poll(() => watch.locator('.watch-tool-history').count()).toBeGreaterThan(1);
  await expect(watch.locator('.watch-tool-history summary').last()).toContainText('rg 卡片 --files');
  await watch.locator('.watch-tool-history summary').last().click();
  const toolFontSizes = await watch.locator('.watch-tool-history').last().evaluate((tools) => {
    const summary = tools.querySelector('.watch-tool-command')!;
    const name = tools.querySelector('.watch-tool-name')!;
    return [getComputedStyle(summary).fontSize, getComputedStyle(name).fontSize];
  });
  expect(toolFontSizes).toEqual(['12px', '12px']);
  await expect(watch.locator('#watch-ai-stop')).toBeHidden({ timeout: 15000 });
  expect(errors).toEqual([]);
  await watch.screenshot({ path: testInfo.outputPath('watch-ai-sse.png'), fullPage: true });
  await context.close();
  expect((await request.delete(`${harnessOrigin}/ai-practice-fixtures`)).ok()).toBeTruthy();
});

test('watch renders math with KaTeX and keeps layered sections distinct', async ({ page, browser, request }, testInfo) => {
  await resetHarness(request);
  const seed = await (await request.put(`${harnessOrigin}/ai-practice-fixtures`)).json() as { sessions: string[] };
  await loginAsAdmin(page);
  const { csrf_token } = await (await page.request.get('/api/v1/panel')).json() as { csrf_token: string };
  const headers = { Origin: webOrigin, 'X-HYZ-CSRF': csrf_token };
  const id = { module: 'quantitative_relations', session_id: seed.sessions[2], question: 0 };
  expect((await page.request.post('/api/v1/study/ai-practice/agent/messages', { headers, data: { id, message: '请解释' } })).ok()).toBeTruthy();
  const query = new URLSearchParams({ module: id.module, session_id: id.session_id, question: '0' });
  await expect.poll(async () => (await (await page.request.get(`/api/v1/study/ai-practice/agent?${query}`)).json()).status).toBe('complete');
  const context = await browser.newContext({ baseURL: webOrigin, viewport: { width: 200, height: 250 } });
  await context.addCookies(await page.context().cookies());
  const watch = await context.newPage();
  const errors: string[] = [];
  watch.on('pageerror', error => errors.push(error.message));
  watch.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
  await watch.goto('/watch/quantitative/history');
  await watch.getByRole('link', { name: /练习记录 ·/ }).first().click();
  await watch.getByRole('link', { name: /1 · quantitative模拟题/ }).click();
  await expect(watch.locator('.katex').first()).toBeVisible();
  const firstOption = watch.locator('.watch-options li').first();
  await expect(firstOption.locator('.watch-option-label')).toHaveText('A');
  await expect(firstOption).toContainText('甲');
  await expect(firstOption.locator('p')).toHaveCount(0);
  await expect(watch.locator('.watch-answer')).toBeVisible();
  const longFormula = watch.locator('.watch-fold[open] .katex-display').last();
  await expect(longFormula).toBeVisible();
  expect(await longFormula.evaluate(element => element.scrollWidth > element.clientWidth)).toBeTruthy();
  expect(await watch.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBeTruthy();
  expect(await watch.evaluate(() => Array.from(document.querySelectorAll('img, svg, .katex-display, .watch-table')).filter(element => {
    const rect = element.getBoundingClientRect();
    return rect.left < -1 || rect.right > document.documentElement.clientWidth + 1;
  }).length)).toBe(0);
  await expect(watch.locator('.watch-fold[open] summary').filter({ hasText: '原始解析' })).toBeVisible();
  await expect(watch.locator('.watch-fold').filter({ hasText: 'AI 解析与追问' })).not.toHaveAttribute('open', '');
  await expect(watch.locator('.watch-fold').filter({ hasText: '卡片正面' })).not.toHaveAttribute('open', '');
  expect(await watch.locator('main').innerText()).toMatch(/原始解析[\s\S]*AI 解析与追问[\s\S]*卡片正面/);
  await watch.locator('summary').filter({ hasText: 'AI 解析与追问' }).click();
  await expect(watch.getByText('按当前方法卡求解。')).toBeVisible();
  const foldWidths = await watch.locator('.watch-fold').evaluateAll(elements => elements.map(element => ({
    width: element.getBoundingClientRect().width,
    parentWidth: element.parentElement!.getBoundingClientRect().width,
  })));
  for (const { width, parentWidth } of foldWidths) {
    expect(width).toBeGreaterThan(parentWidth - 25);
  }
  await expect(watch.locator('.watch-fold').filter({ hasText: 'AI 解析与追问' }).locator('.watch-ai-role').filter({ hasText: 'AI' })).toHaveCount(1);
  await expect(watch.locator('.watch-diagram svg').first()).toBeVisible();
  const diagramInnerWidth = await watch.locator('.watch-diagram').first().evaluate(element => {
    const style = getComputedStyle(element);
    return element.getBoundingClientRect().width - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
  });
  const diagramSvgBox = await watch.locator('.watch-diagram svg').first().boundingBox();
  expect(diagramSvgBox!.width).toBeGreaterThan(diagramInnerWidth - 2);
  await expect(watch.locator('.watch-diagram').first()).toHaveCSS('background-color', 'rgb(255, 255, 255)');
  const cardFold = watch.locator('.watch-fold').filter({ hasText: '卡片正面' }).first();
  const cardBox = await cardFold.boundingBox();
  const cardSummaryBox = await cardFold.locator('summary').boundingBox();
  expect(Math.abs(cardBox!.height - cardSummaryBox!.height)).toBeLessThan(3);
  await expect(watch.locator('.watch-table table').first()).toBeVisible();
  await watch.screenshot({ path: testInfo.outputPath('watch-math.png'), fullPage: true });
  expect(errors).toEqual([]);
  await context.close();
  expect((await request.delete(`${harnessOrigin}/ai-practice-fixtures`)).ok()).toBeTruthy();
});
