import { expect, test } from '@playwright/test'
import type { Locator, Page } from '@playwright/test'

/**
 * Spec §9 Phase 6 e2e: create → advance → totals change → reload persists.
 * Self-contained journey with unique names per run; every assertion compares
 * before/after deltas, so pre-existing deals (and leftover soft-deletes) never break it.
 *
 * "Audit row exists" has no HTTP surface by design (§5 route table) — it is asserted
 * against deal_events by scripts/e2e-local.sh and the CI `e2e-local` job.
 */
type Stage = 'Lead' | 'Qualified' | 'Proposal' | 'Won' | 'Lost'
const STAGES: Stage[] = ['Lead', 'Qualified', 'Proposal', 'Won', 'Lost']

/** "$12,750" → 12750; -1 when the header text is unparseable (fails loudly in assert). */
function money(text: string | null): number {
  if (text == null) return -1
  const n = Number(text.replace(/[^\d]/g, ''))
  return Number.isFinite(n) ? n : -1
}

async function stageTotal(page: Page, stage: Stage): Promise<number> {
  const header = page.locator(`section[data-stage="${stage}"] .stage-header`)
  await expect(header).toBeVisible()
  return money(await header.locator('.total').textContent())
}

/** Returns a plain Locator (not a Promise) so callers can use it inline in expect(). */
function cardIn(page: Page, stage: Stage, company: string): Locator {
  return page
    .locator(`section[data-stage="${stage}"] li.card`)
    .filter({ hasText: company })
    .first()
}

// Top-level beforeEach applies to every test in this file (the board is the only
// surface; each spec-order step starts from a fresh, server-truth view).
test.beforeEach(async ({ page }) => {
  await page.goto('/')
  await expect(page.locator('#board')).toBeVisible()
})

test('five stage columns render on the phone viewport', async ({ page }) => {
  // The iPhone-13 project means every test here already runs at phone size —
  // this asserts the board itself survives that layout. Full touch/target-size
  // pass happens manually at the Phase 6 checkpoint (spec §9: "phone pass"),
  // which no automated assertion can fully replace.
  for (const stage of STAGES) {
    await expect(page.locator(`section[data-stage="${stage}"]`)).toBeVisible()
  }
})

test('create → advance → totals change → reload persists (the §9 Phase 6 journey)', async ({ page }) => {
  const company = `E2E Flow ${Date.now() % 100_000}`
  const valueUsd = 5_000 // rendered "$5,000"; wire format is cents

  // Baselines (server truth before we touch anything).
  const leadBefore = await stageTotal(page, 'Lead')
  const qualifiedBefore = await stageTotal(page, 'Qualified')

  // --- create -------------------------------------------------------------
  await page.getByRole('button', { name: /^\+ Add deal$/ }).click()
  await expect(page.locator('#deal-form-title')).toBeVisible()
  await page.getByLabel(/Company/i).fill(company)
  await page.getByLabel(/Contact/i).fill('Ops Runner')
  await page.getByLabel(/Deal value/i).fill(String(valueUsd))
  await page.locator('button.sheet-save').click()

  const created = cardIn(page, 'Lead', company)
  await expect(created).toBeVisible()
  expect(await stageTotal(page, 'Lead')).toBe(leadBefore + valueUsd)

  // --- advance (single tap, no dialog — SC-4) -------------------------------
  await page.getByRole('button', { name: new RegExp(`^Advance ${company}`) }).click()

  await expect(cardIn(page, 'Qualified', company)).toBeVisible({ timeout: 10_000 })
  expect(await cardIn(page, 'Lead', company).count()).toBe(0)
  // Lead's total returns to baseline: this run added +value and moved it out −value;
  // any pre-existing deals stay counted. Totals sum stage membership — they never
  // go negative when the last deal leaves a column.
  expect(await stageTotal(page, 'Lead')).toBe(leadBefore)
  expect(await stageTotal(page, 'Qualified')).toBe(qualifiedBefore + valueUsd)

  // SC-5 spot check: a mid-pipeline card offers "back one stage" (Lead's does not).
  await expect(
    page.getByRole('button', { name: new RegExp(`Move ${company} back`) }),
  ).toBeVisible()

  // --- reload persists -------------------------------------------------------
  await page.reload()
  await expect(page.locator('#board')).toBeVisible()
  await expect(cardIn(page, 'Qualified', company)).toBeVisible()
  expect(await stageTotal(page, 'Qualified')).toBe(qualifiedBefore + valueUsd)
})
