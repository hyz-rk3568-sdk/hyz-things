import assert from 'node:assert/strict';
import { expect, test } from '@playwright/test';
import { harnessOrigin, loginAsAdmin, resetHarness, webOrigin } from './fixtures';

test('watch login and read-only question navigation work in React', async ({ page, browser, request }, testInfo) => {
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

  const context = await browser.newContext({ baseURL: webOrigin, viewport: { width: 200, height: 250 } });
  const watch = await context.newPage();
  const errors: string[] = [];
  watch.on('pageerror', error => errors.push(error.message));
  await watch.emulateMedia({ colorScheme: 'light' });
  await watch.goto('/watch');
  await expect(watch.locator('html')).toHaveAttribute('data-theme', 'dracula');
  expect((await watch.request.get('/watch-theme.css')).ok()).toBeTruthy();
  await expect(watch.locator('html')).toHaveCSS('background-color', 'rgb(40, 42, 54)');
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
  const context = await browser.newContext({ baseURL: webOrigin, viewport: { width: 200, height: 250 } });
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
      await expect(watch.locator('.katex').first()).toHaveCount(1);
      await expect(watch.locator('.katex-display').first()).toHaveCount(1);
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
      await expect(aiFold.locator('table .katex').first()).toHaveCount(1);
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
      await expect(cardFront.locator('table .katex').first()).toHaveCount(1);
      await expect(cardFront.locator('.katex').first()).toHaveCount(1);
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
  // Playwright WebKit's screenshotter injects an empty <style> while it syncs
  // animations, which strict style-src rejects. That probe is test tooling,
  // so assert on page errors before taking the screenshot below.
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
  expect(errors).toEqual([]);
  await watch.screenshot({ path: testInfo.outputPath('watch-math.png'), fullPage: true });
  await context.close();
  expect((await request.delete(`${harnessOrigin}/ai-practice-fixtures`)).ok()).toBeTruthy();
});

test('watch swipes between drill questions without interrupting vertical scrolling', async ({ page, request }) => {
  await resetHarness(request);
  expect((await request.put(`${harnessOrigin}/reset-question-bank`)).ok()).toBeTruthy();
  await loginAsAdmin(page);
  const { csrf_token } = await (await page.request.get('/api/v1/panel')).json() as { csrf_token: string };
  const response = await page.request.post('/api/v1/question-bank/practice/sessions', {
    headers: { Origin: webOrigin, 'X-HYZ-CSRF': csrf_token },
    data: { mode: 'drill', paper_id: null, module: null, category: null, collection_id: 'xiaop-2026-shuliang', filters: {} },
  });
  expect(response.ok()).toBeTruthy();
  const session = await response.json() as { id: string; items: Array<{ question_id: string }> };
  expect(session.items.length).toBeGreaterThan(1);
  await page.setViewportSize({ width: 200, height: 250 });
  await page.goto(`/watch/drill/question/${session.items[0].question_id}?record=${session.id}`);
  const swipe = async (dx: number, dy: number) => page.locator('main').evaluate((element, delta) => {
    element.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerType: 'touch', clientX: 120, clientY: 100, pointerId: 1 }));
    element.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerType: 'touch', clientX: 120 + delta.dx, clientY: 100 + delta.dy, pointerId: 1 }));
  }, { dx, dy });
  await swipe(-15, 100);
  await expect(page).toHaveURL(new RegExp(session.items[0].question_id));
  await swipe(-90, 5);
  await expect(page).toHaveURL(new RegExp(session.items[1].question_id));
  await expect(page).toHaveURL(new RegExp(`record=${session.id}`));
  await swipe(90, 5);
  await expect(page).toHaveURL(new RegExp(session.items[0].question_id));
  await page.locator('summary').filter({ hasText: 'AI 解析与追问' }).click();
  await page.locator('textarea').evaluate(element => {
    element.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerType: 'touch', clientX: 120, clientY: 100, pointerId: 1 }));
    element.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerType: 'touch', clientX: 30, clientY: 100, pointerId: 1 }));
  });
  await expect(page).toHaveURL(new RegExp(session.items[0].question_id));
});


test('watch React preserves navigation, sanitization, and AI controls', async ({ page, request }) => {
  const response = await request.get(`${webOrigin}/watch-dist/watch-app.js`);
  expect(response.ok()).toBeTruthy();
  const script = await response.text();
  await page.setViewportSize({ width: 200, height: 250 });
    page.setDefaultTimeout(3000);
    let authenticated = false;
    let stopped = false;
    let reviewStarted = false;
    let reviewRunning = false;
    let reviewDeleted = false;
    await page.addInitScript(() => {
      class FakeEvents {
        onmessage = null;
        onerror = null;
        constructor() { setTimeout(() => this.onmessage?.({ data: JSON.stringify({ status: 'idle', messages: window.__emptyAiState ? [] : [{ role: 'assistant', content: '**既有 AI 解析**' }, { role: 'tool', content: '', tool: { name: 'command', status: 'completed', detail: '第一条命令' } }, { role: 'tool', content: '', tool: { name: 'command', status: 'running', detail: '最新命令' } }], partial: '', error: null }) }), 0); }
        addEventListener(name, callback) { if (name === 'snapshot') setTimeout(() => callback({ data: JSON.stringify({ version: 1, run_id: null, seq: 0, status: 'idle', text: '', progress: window.__questionTools ? [{ kind: 'tool_started', payload: { item_id: 't1', tool: 'command', details: { command: 'rg 卡片 --files' } } }, { kind: 'tool_finished', payload: { item_id: 't1', status: 'completed' } }] : [] }) }), 0); }
        close() {}
      }
      window.EventSource = FakeEvents;
    });
    await page.route('http://watch.test/**', async route => {
      const url = new URL(route.request().url());
      if (url.pathname === '/watch-dist/watch-app.js') return route.fulfill({ contentType: 'text/javascript', body: script });
      if (url.pathname === '/api/v1/panel') return route.fulfill({ status: 503 });
      if (url.pathname === '/api/v1/question-bank/practice/questions' && url.searchParams.get('mode') === 'favorite') return route.fulfill({ json: [{ question_id: 'q1', paper_title: '测试试卷', number: 1 }] });
      if (url.pathname === '/api/v1/question-bank/practice/questions' && url.searchParams.get('mode') === 'wrong') return route.fulfill({ json: [{ question_id: 'q2', paper_title: '错题试卷', number: 2 }] });
      if (url.pathname === '/api/v1/question-bank/practice/questions/q2/flashcard-preview') return route.fulfill({ json: { existing: [{ front: '卡片正面 ![卡图](images/a.png)', back: '卡片背面内容', source_file: '资料分析/cards.md' }] } });
      if (url.pathname === '/api/v1/question-bank/practice/questions/q2/ai/stop') { reviewRunning = false; return route.fulfill({ json: { stopped: true } }); }
      if (url.pathname === '/api/v1/question-bank/practice/questions/q2/ai') {
        if (route.request().method() === 'POST') { assert.equal(route.request().postDataJSON().instruction, '讲解这道题'); reviewStarted = true; reviewRunning = true; return route.fulfill({ json: { accepted: true } }); }
        if (route.request().method() === 'DELETE') { if (!route.request().postDataJSON().confirm_uncertain) return route.fulfill({ status: 409, json: { error: { code: 'question_bank_ai_confirmation_required' } } }); reviewDeleted = true; reviewStarted = false; return route.fulfill({ json: { deleted: true } }); }
        return route.fulfill({ json: { question_id: 'q2', status: reviewRunning ? 'running' : 'idle', error: null, messages: reviewStarted ? [{ role: 'assistant', content: '**保存的解析**' }] : [] } });
      }
      if (url.pathname === '/api/v1/question-bank/practice/questions/q2') return route.fulfill({ json: { item: { number: 2 }, question: { stem: String.raw`题目内容 $\color{red}{x}$

![题库图片](hyz-bank-asset:${'a'.repeat(64)}.png)

![外部图片](https://evil.example/track)\n\n**重点** <script>window.bad=2</script> [坏链接](javascript:alert(1))` + '\n\n`\\(not_math\\)`\n\n' + String.raw`\(b^2\) 和 \[c^2\]`, options_markdown: 'A. 选项一\n\nB. 选项二' }, materials: [], correct_answer: ['B'], explanation: '原始解析内容' } });
      if (url.pathname === '/api/v1/question-bank/practice/sessions/missing') return route.fulfill({ status: 404, json: {} });
      if (url.pathname === '/api/v1/question-bank/practice/sessions/s1') return route.fulfill({ json: { session: { mode: 'module' }, questions: [{ item: { question_id: 'q2', number: 2, answer: ['A'] }, paper_title: '记录试卷' }, { item: { question_id: 'q3', number: 3 }, paper_title: '记录试卷' }] } });
      if (url.pathname === '/api/v1/question-bank/practice/questions/q3') return route.fulfill({ json: { item: { number: 3 }, question: { stem: '下一题内容', options_markdown: 'A. 第一项' }, materials: [], correct_answer: ['A'], explanation: '第二题解析' } });
      if (url.pathname === '/api/v1/question-bank/practice/history') return route.fulfill({ json: [{ id: 's1', mode: 'module', collection_title: '测试练习', status: 'active', created_at: 0, items: [{}, {}] }] });
      if (url.pathname === '/api/v1/study/logic-judgment/runs/019a31b7-8c42-7c16-a6d1-000000000102/result') return route.fulfill({ json: { questions: [{ question: '下一道收藏题', options: ['甲'], correct_index: 0, explanation: '解析' }] } });
      if (url.pathname === '/api/v1/study/logic-judgment/runs/019a31b7-8c42-7c16-a6d1-000000000101/result') return route.fulfill({ json: { materials: [{ text: '共享练习材料' }], questions: [{ question: '逻辑测试题', options: ['甲', '乙'], correct_index: 0, explanation: '逻辑解析', front: '本题卡片内容\n\n| 项目 | 值 |\n| --- | --- |\n| 甲 | 1 |\n\n```svg\n<svg xmlns="http://www.w3.org/2000/svg"><rect width="20" height="10" style="fill:#f00;position:fixed"/></svg>\n```', related_card: { front: '关联卡片内容\n\n```svg\n<svg xmlns="http://www.w3.org/2000/svg"><script>window.bad=1</script></svg>\n```' } }, { question: '第二道逻辑题', options: ['甲'], correct_index: 0, explanation: '第二题解析' }] } });
      if (url.pathname === '/api/v1/study/logic-judgment/history') return route.fulfill({ json: [{ id: 'invalid-legacy-id', total: 9, ended_at_ms: 0 }, { id: '019a31b7-8c42-7c16-a6d1-000000000101', total: 3, ended_at_ms: 0 }] });
      if (url.pathname === '/api/v1/study/ai-practice/agent/messages') { const body = route.request().postDataJSON(); assert.equal(body.message, '继续追问'); assert.equal(body.id.module, 'logic_judgment'); assert.equal(route.request().headers()['x-hyz-csrf'], 'test-token'); return route.fulfill({ json: { accepted: true } }); }
      if (url.pathname === '/api/v1/study/ai-practice/favorites') return route.fulfill({ json: [{ module: 'logic_judgment', session_id: '019a31b7-8c42-7c16-a6d1-000000000101', question: 0 }, { module: 'logic_judgment', session_id: '019a31b7-8c42-7c16-a6d1-000000000102', question: 0 }] });
      if (url.pathname === '/api/v1/study/ai-practice/agent/stop') { assert.equal(route.request().postDataJSON().id.module, 'logic_judgment'); stopped = true; return route.fulfill({ json: { stopped: true } }); }
      if (url.pathname === '/api/v1/auth/session') return route.fulfill({ json: { authenticated, must_change: false } });
      if (url.pathname === '/api/v1/auth/login') {
        assert.equal(route.request().headers()['x-hyz-csrf'], 'test-token');
        const password = route.request().postDataJSON().password;
        if (password !== 'password') return route.fulfill({ status: 401, json: { error: {} } });
        authenticated = true;
        return route.fulfill({ json: { authenticated: true, must_change: false } });
      }
      return route.fulfill({ contentType: 'text/html', headers: { 'content-security-policy': "default-src 'self'; script-src 'self'; style-src 'self'" }, body: '<!doctype html><meta charset="utf-8"><script defer src="/watch-dist/watch-app.js"></script><main id="watch-react-root" data-csrf="test-token"></main>' });
    });
    await page.goto('http://watch.test/watch');
    await page.getByLabel('管理员密码').fill('wrong');
    await page.getByRole('button', { name: '登录' }).click();
    await page.getByRole('alert').getByText('登录失败，请检查密码').waitFor();
    await page.getByLabel('管理员密码').fill('password');
    await page.getByRole('button', { name: '登录' }).click();
    for (const title of ['模块训练', '专项练习', '资料分析', '判断推理', '数量关系']) await page.getByRole('link', { name: title }).waitFor();
    await page.getByRole('link', { name: '模块训练' }).click();
    await page.getByRole('link', { name: '我的错题' }).waitFor({ timeout: 3000 });
    for (const title of ['我的错题', '我的收藏', '练习记录']) assert.equal(await page.getByRole('link', { name: title }).count(), 1);
    assert.equal(new URL(page.url()).pathname, '/watch/module');
    assert.equal(await page.locator('#watch-react-root').count(), 1);
    await page.getByRole('link', { name: '我的收藏' }).click();
    await page.getByRole('link', { name: '测试试卷 · 第 1 题' }).waitFor({ timeout: 3000 });
    assert.equal(new URL(page.url()).pathname, '/watch/module/favorites');
    await page.getByRole('link', { name: '‹ 返回' }).click();
    await page.getByRole('link', { name: '练习记录' }).click();
    await page.getByRole('link', { name: /测试练习 · 2 题/ }).waitFor({ timeout: 3000 });
    await page.getByText('进行中').waitFor({ timeout: 3000 });
    await page.getByRole('link', { name: '‹ 返回' }).click();
    await page.getByRole('link', { name: '我的错题' }).click();
    await page.getByRole('link', { name: '错题试卷 · 第 2 题' }).waitFor({ timeout: 3000 });
    await page.getByRole('link', { name: '错题试卷 · 第 2 题' }).click();
    await page.getByText('题目内容', { exact: false }).first().waitFor({ timeout: 3000 });
    const colored = page.locator('.katex-html .mord[style]').first();
    await colored.waitFor({ timeout: 3000 });
    assert.equal(await colored.evaluate(node => getComputedStyle(node).color), 'rgb(255, 0, 0)');
    assert.notEqual(await page.locator('.katex-html .strut[style]').first().evaluate(node => (node as HTMLElement).style.height), '');
    assert.equal(await page.locator('main code').first().innerText(), String.raw`\(not_math\)`);
    assert.ok(await page.locator('.katex').count() >= 3);
    await page.locator('.katex-display').first().waitFor();
    assert.equal(await page.getByAltText('题库图片').getAttribute('src'), `/api/v1/question-bank/assets/${'a'.repeat(64)}.png`);
    assert.equal(await page.getByAltText('外部图片').getAttribute('src'), null);
    assert.equal(await page.locator('main script').count(), 0);
    assert.equal(await page.locator('a').filter({ hasText: '坏链接' }).getAttribute('href'), null);
    assert.equal(await page.locator('strong').filter({ hasText: '重点' }).count(), 1);
    assert.equal(await page.evaluate(() => window.bad), undefined);
    await page.getByText('原始解析内容').waitFor({ timeout: 3000 });
    assert.deepEqual((await page.locator('main details.watch-fold > summary').allTextContents()).slice(0, 3), ['原始解析', 'AI 解析与追问', '卡片正面']);
    assert.equal(await page.locator('details.watch-fold').filter({ has: page.getByText('原始解析内容') }).getAttribute('open'), '');
    await page.getByText('卡片正面').first().click({ timeout: 3000 });
    assert.equal(await page.getByAltText('卡图').getAttribute('src'), '/api/v1/study/assets/%E8%B5%84%E6%96%99%E5%88%86%E6%9E%90/images/a.png');
    await page.getByText('AI 解析与追问').click({ timeout: 3000 });
    await page.getByText('还没有 AI 解析。').waitFor({ timeout: 3000 });
    assert.equal(await page.getByRole('button', { name: '删除', exact: true }).count(), 0);
    await page.getByLabel('生成 AI 解析').fill('讲解这道题');
    await page.getByRole('button', { name: '生成 AI 解析' }).click();
    await page.getByText('正在生成…').waitFor({ timeout: 3000 });
    await page.getByRole('link', { name: '‹ 返回' }).click();
    await page.getByRole('link', { name: '错题试卷 · 第 2 题' }).click();
    await page.getByText('AI 解析与追问').click();
    await page.getByText('保存的解析').waitFor({ timeout: 3000 });
    assert.equal(await page.locator('strong').filter({ hasText: '保存的解析' }).count(), 1);
    await page.getByRole('button', { name: '停止' }).waitFor({ timeout: 3000 });
    assert.equal(await page.getByRole('button', { name: '删除', exact: true }).count(), 0);
    await page.getByRole('button', { name: '停止' }).click();
    await page.getByText('正在停止…').waitFor({ timeout: 3000 });
    await page.getByRole('link', { name: '‹ 返回' }).click();
    await page.getByRole('link', { name: '错题试卷 · 第 2 题' }).click();
    await page.evaluate(() => { window.__questionTools = true; });
    await page.getByText('AI 解析与追问').click();
    await page.getByText('保存的解析').waitFor({ timeout: 3000 });
    await page.locator('.watch-tool-history summary').filter({ hasText: 'rg 卡片 --files' }).waitFor({ timeout: 3000 });
    await page.getByRole('button', { name: '删除', exact: true }).click();
    await page.getByRole('button', { name: '确认删除' }).click();
    await page.getByText('远端状态不确定，再次点击确认删除').waitFor({ timeout: 3000 });
    await page.getByRole('button', { name: '确认删除' }).click();
    assert.equal(reviewDeleted, true);
    await page.getByRole('link', { name: '‹ 返回' }).click();
    await page.getByRole('link', { name: '‹ 返回' }).click();
    await page.getByRole('link', { name: '练习记录' }).click();
    await page.getByRole('link', { name: /测试练习 · 2 题/ }).click();
    await page.getByRole('link', { name: '记录试卷 · 第 2 题' }).waitFor({ timeout: 3000 });
    assert.match(await page.getByRole('link', { name: '记录试卷 · 第 2 题' }).getAttribute('href'), /\?record=s1$/);
    await page.getByRole('link', { name: '记录试卷 · 第 2 题' }).click();
    await page.getByText('题目内容', { exact: false }).first().waitFor({ timeout: 3000 });
    assert.match(await page.locator('.watch-option-correct').innerText({ timeout: 3000 }), /选项二/);
    assert.match(await page.locator('.watch-option-wrong').innerText({ timeout: 3000 }), /选项一/);
    await page.evaluate(() => { history.pushState(null, '', '?record=missing'); dispatchEvent(new PopStateEvent('popstate')); });
    await page.getByRole('alert').getByText('题目顺序暂不可用').waitFor({ timeout: 3000 });
    await page.goBack();
    await page.getByText('题目内容', { exact: false }).first().waitFor({ timeout: 3000 });
    await page.evaluate(() => { history.pushState(null, '', '?source=wrong'); dispatchEvent(new PopStateEvent('popstate')); });
    await page.waitForFunction(() => document.querySelector('a')?.getAttribute('href') === '/watch/module/wrong', null, { timeout: 3000 });
    await page.goBack();
    await page.waitForFunction(() => document.querySelector('a')?.getAttribute('href') === '/watch/module/record/s1', null, { timeout: 3000 });
    await page.locator('main').evaluate(element => {
      element.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerType: 'touch', clientX: 120, clientY: 100, pointerId: 1 }));
      element.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerType: 'touch', clientX: 30, clientY: 100, pointerId: 1 }));
    });
    await page.getByText('下一题内容').first().waitFor({ timeout: 3000 });
    assert.equal(new URL(page.url()).searchParams.get('record'), 's1');
    await page.goto('http://watch.test/watch');
    await page.getByRole('link', { name: '判断推理' }).click();
    await page.getByRole('link', { name: '练习记录' }).click();
    await page.getByRole('link', { name: /练习记录 · 3 题/ }).waitFor({ timeout: 3000 });
    assert.equal(await page.getByRole('link', { name: /练习记录 · 9 题/ }).count(), 0);
    await page.getByRole('link', { name: /练习记录 · 3 题/ }).click();
    await page.getByRole('link', { name: '1 · 逻辑测试题' }).waitFor({ timeout: 3000 });
    await page.getByRole('link', { name: '1 · 逻辑测试题' }).click();
    await page.getByText('逻辑解析').waitFor({ timeout: 3000 });
    await page.getByText('共享练习材料').waitFor({ timeout: 3000 });
    await page.getByRole('link', { name: '下一题 ›' }).waitFor({ timeout: 3000 });
    assert.equal(await page.locator('.watch-option-correct').count(), 1);
    assert.equal(await page.locator('.watch-option-wrong').count(), 0);
    assert.deepEqual((await page.locator('main details.watch-fold > summary').allTextContents()).slice(0, 3), ['原始解析', 'AI 解析与追问', '卡片正面']);
    assert.equal(await page.locator('summary').filter({ hasText: '卡片正面' }).count(), 2);
    await page.locator('summary').filter({ hasText: '卡片正面' }).first().click();
    await page.locator('.watch-table table').waitFor({ timeout: 3000 });
    await page.locator('.watch-diagram svg').waitFor({ timeout: 3000 });
    assert.equal(await page.locator('.watch-diagram rect').first().evaluate(node => getComputedStyle(node).fill), 'rgb(255, 0, 0)');
    assert.notEqual(await page.locator('.watch-diagram rect').first().evaluate(node => getComputedStyle(node).position), 'fixed');
    const beforeTableSwipe = page.url();
    await page.locator('.watch-table table').first().evaluate(element => {
      element.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerType: 'touch', clientX: 120, clientY: 100, pointerId: 1 }));
      element.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerType: 'touch', clientX: 30, clientY: 100, pointerId: 1 }));
    });
    assert.equal(page.url(), beforeTableSwipe);
    await page.locator('summary').filter({ hasText: '卡片正面' }).last().click();
    await page.getByText('关联卡片内容').waitFor({ timeout: 3000 });
    await page.getByText('此 SVG 不符合安全绘图格式，已保留源码。').waitFor({ timeout: 3000 });
    assert.equal(await page.evaluate(() => window.bad), undefined);
    await page.evaluate(() => { window.__emptyAiState = true; });
    await page.getByText('AI 解析与追问').click();
    await page.getByText('还没有 AI 解析。').waitFor({ timeout: 3000 });
    await page.getByText('AI 解析与追问').click();
    await page.evaluate(() => { window.__emptyAiState = false; });
    await page.getByText('AI 解析与追问').click();
    await page.getByText('既有 AI 解析').waitFor({ timeout: 3000 });
    assert.equal(await page.locator('strong').filter({ hasText: '既有 AI 解析' }).count(), 1);
    assert.equal(await page.locator('.watch-tool-history').count(), 1);
    assert.match(await page.locator('.watch-tool-history summary').innerText(), /最新命令/);
    await page.locator('.watch-tool-history summary').click();
    assert.equal(await page.locator('.watch-tool-item').count(), 2);
    await page.getByLabel('继续追问').fill('继续追问');
    await page.getByRole('button', { name: '发送' }).click();
    await page.getByText('正在生成…').waitFor({ timeout: 3000 });
    await page.getByRole('button', { name: '停止' }).click();
    await page.getByText('正在停止…').waitFor({ timeout: 3000 });
    assert.equal(stopped, true);
    await page.goto('http://watch.test/watch');
    await page.getByRole('link', { name: '判断推理' }).click();
    await page.getByRole('link', { name: '我的收藏' }).click();
    await page.getByRole('link', { name: '逻辑测试题' }).waitFor({ timeout: 3000 });
    await page.getByRole('link', { name: '逻辑测试题' }).click();
    await page.getByText('逻辑解析').waitFor({ timeout: 3000 });
    await page.locator('main').evaluate(element => {
      element.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerType: 'touch', clientX: 120, clientY: 100, pointerId: 1 }));
      element.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerType: 'touch', clientX: 30, clientY: 100, pointerId: 1 }));
    });
    await page.getByText('下一道收藏题').waitFor({ timeout: 3000 });
    assert.equal(new URL(page.url()).searchParams.get('source'), 'favorites');
});
