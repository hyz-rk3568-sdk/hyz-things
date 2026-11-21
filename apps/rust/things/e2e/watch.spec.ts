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
  const sessionResponse = await page.request.post('/api/v1/question-bank/practice/sessions', { headers, data: {
    mode: 'module', paper_id: null, module: '资料分析', category: null, collection_id: null, filters: {},
  } });
  expect(sessionResponse.ok()).toBeTruthy();
  const drillResponse = await page.request.post('/api/v1/question-bank/practice/sessions', { headers, data: {
    mode: 'drill', paper_id: null, module: null, category: null, collection_id: 'xiaop-2026-shuliang', filters: {},
  } });
  expect(drillResponse.ok()).toBeTruthy();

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
  await expect(watch.getByText('材料中的正确选项是什么？')).toBeVisible();
  await expect(watch.getByText('原始解析：B 是正确项。')).toBeVisible();
  await expect(watch.locator('li').filter({ hasText: '正确项' })).toBeVisible();
  expect(await watch.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBeTruthy();
  await watch.screenshot({ path: testInfo.outputPath('watch-mobile.png'), fullPage: true });
  await watch.goto('/watch/module/history');
  await watch.getByRole('link', { name: /资料分析/ }).click();
  await watch.getByRole('link', { name: /第 26 题/ }).click();
  await expect(watch.getByText('原始解析：B 是正确项。')).toBeVisible();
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

test('watch shows saved AI practice favorites, history, cards, and AI review', async ({ page, browser, request }) => {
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
    await expect(watch.getByText('按当前方法卡求解。')).toBeVisible();
    if (item.path === 'data-analysis') await expect(watch.getByText('共享统计材料')).toBeVisible();
    await watch.goto(`/watch/${item.path}/history`);
    await watch.getByRole('link', { name: /练习记录 ·/ }).first().click();
    await expect(watch.getByRole('link', { name: `1 · ${item.question}`, exact: true })).toBeVisible();
  }
  await context.close();
  expect((await request.delete(`${harnessOrigin}/ai-practice-fixtures`)).ok()).toBeTruthy();
});
