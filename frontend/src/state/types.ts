/** Wire types for the /api/v1 surface (spec §5). Field names are camelCase on the
 * wire; snake_case survives only as DB column names inside SQL. Money crosses it as
 * integer cents and is formatted client-side (§4) — no float drift, ever. */

export type StageName = 'Lead' | 'Qualified' | 'Proposal' | 'Won' | 'Lost';

export interface Deal {
  id: string; // ULID
  company: string;
  contact: string;
  valueCents: number;
  stage: StageName;
  /** Last non-terminal stage, remembered for "Return to pipeline"; null when unknown. */
  fromStage?: string | null;
  /** ISO-8601. Doubles as the optimistic-lock token (`If-Match`) for PATCH (§5). */
  createdAt: string;
  updatedAt: string;
}

/** GET /api/v1/pipeline payload: every live deal plus per-stage count and totals. */
export interface PipelinePayload {
  data: Deal[];
  summary: StageSummary[];
}

export interface StageSummary {
  stage: StageName;
  count: number;
  totalCents: number;
}

export interface Pagination {
  page: number;
  pageSize: number;
  total: number;
  pageCount: number;
}

export interface ListResponse {
  data: Deal[];
  pagination: Pagination;
}

/** Field-level validation detail from the §5 error envelope. */
export interface FieldDetail {
  field: string;
  reason: string;
}

/** POST /api/v1/deals body (§5): stage always starts at Lead server-side. */
export interface DealInput {
  company: string;
  contact: string;
  valueCents: number;
}

/** PATCH /api/v1/deals/{id} body: all fields optional, validated field-by-field. */
export type DealPatch = Partial<DealInput>;
