import { expect, test } from '@playwright/test';
import { resetHarness } from './fixtures';

const session = '019a31b7-8c42-7c16-a6d1-0c1f0f34c821';
const card = '019a31b7-8c42-7c16-a6d1-0c1f0f34c822';
const image = 'c745c885be0f5a7e88c7729a30fa9f4b8269e00d66ae2cdcc7c7d0e11c070d65';
const sourceFile = '用户整理/数量关系/几何数推与特殊题/错题/cards.md';

test('AI practice reuses the question-bank flashcard editor for the source card', async ({ page, request }) => {
  await resetHarness(request);
  let back = '旧背面';
  let deleted = false;
  const updates: string[] = [];

  await page.route('**/api/v1/study/ai-practice/favorites', route => route.fulfill({json:[]}));
  await page.route('**/api/v1/study/cards/*/flashcard-preview', route => {
    if (deleted) return route.fulfill({status:404, json:{error:'not_found'}});
    return route.fulfill({json:{
      eligible:false,
      reason:'来源方法卡仅支持修改或删除',
      front:`基期量公式是什么？\n\n![配图](../../../../images/${image}.png)`,
      correct_answer:[],
      recommended_target:null,
      allowed_targets:[],
      requires_type_confirmation:false,
      source_revision:card,
      existing:[{
        card_id:card,
        deck_path:'用户整理/数量关系/几何数推与特殊题/错题',
        source_file:sourceFile,
        front:`基期量公式是什么？\n\n![配图](../../../../images/${image}.png)`,
        back,
        mode:'user_organized',
      }],
    }});
  });
  await page.route(`**/api/v1/study/cards/${card}`, async route => {
    if (route.request().method() === 'PUT') {
      const body = route.request().postDataJSON();
      updates.push(body.back);
      back = body.back;
      return route.fulfill({json:{status:'updated_synced',card_id:card,source_file:'用户整理/资料分析/增长率/cards.md',retryable:false}});
    }
    if (route.request().method() === 'DELETE') {
      deleted = true;
      return route.fulfill({json:{status:'deleted_synced',card_id:card,source_file:'用户整理/资料分析/增长率/cards.md',retryable:false}});
    }
    return route.fulfill({status:405, json:{}});
  });
  await page.route('**/api/v1/study/logic-judgment/**', async route => {
    const path = new URL(route.request().url()).pathname;
    let data: unknown = [];
    if (path.endsWith('/status')) data = {configured:true, eligible_cards:20, preparing_job_id:null};
    else if (path.endsWith('/user-prompt')) data = {user_prompt:'',customized:false};
    else if (path.endsWith('/history')) data = [{id:session,correct:1,total:1,answered:1,ended_at_ms:Date.now(),started_at_ms:Date.now(),elapsed_ms:1000,topics:[]}];
    else if (path.endsWith('/result')) data = {id:session,correct:1,total:1,questions:[{
      number:1, question:'基期量怎么算？', options:['甲','乙','丙','丁'], chosen:0, correct_index:0,
      explanation:'先找现期量和增长率。', skill:'增长率', evidence:'材料', card_id:card, card_path:'用户整理/资料分析/增长率/cards.md',
    }]};
    await route.fulfill({json:data});
  });

  await page.goto('/#/study/training');
  await page.getByTestId('training-mode-logic-judgment').click();
  await page.getByTestId('logic-history-open').click();
  await page.getByRole('button',{name:'查看原题与解析',exact:true}).click();

  const answerHeader = page.getByTestId('logic-answer-header');
  await expect(page.getByTestId('logic-related-card')).toHaveCount(0);
  await expect(page.getByTestId('ai-practice-flashcard-create')).toHaveCount(0);
  const manage = answerHeader.getByTestId('ai-practice-flashcard-manage');
  await expect(manage).toHaveAttribute('aria-label','管理当前题目的 1 张 Flashcard');

  await manage.click();
  await expect(page.getByTestId('logic-flashcard-pane')).toBeVisible();
  await expect(page.getByTestId('favorite-flashcard-editor')).toBeVisible();
  await expect(page.getByTestId('favorite-question-answer')).toHaveCount(0);
  const previewImage = page.getByTestId('favorite-flashcard-front-preview').locator('img');
  await expect(previewImage).toHaveAttribute('src', `/api/v1/study/assets/images/${image}.png`);
  const editor = page.getByTestId('favorite-flashcard-editor-back');
  await expect(editor).toHaveValue('旧背面');

  await editor.fill('新背面');
  await page.getByTestId('favorite-flashcard-save').click();
  expect(updates).toEqual(['新背面']);
  await expect(page.getByTestId('logic-flashcard-pane')).toHaveCount(0);
  await expect(manage).toBeVisible();

  await manage.click();
  await expect(page.getByTestId('favorite-flashcard-editor-back')).toHaveValue('新背面');
  await page.getByTestId('favorite-flashcard-delete').click();
  await page.getByTestId('favorite-flashcard-confirm-delete').click();
  await expect(page.getByTestId('logic-flashcard-pane')).toHaveCount(0);
  await expect(page.getByTestId('ai-practice-flashcard-manage')).toHaveCount(0);
  await expect(page.getByTestId('ai-practice-flashcard-create')).toHaveCount(0);
});
