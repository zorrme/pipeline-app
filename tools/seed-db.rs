//! `tools/seed-db.rs` — one-shot demo-data loader (NOT a Vercel function).
//!
//! Populates a fresh database with a realistic board so the deployed app has something
//! to show on a phone: 21 deals spread across all five stages (7/5/4/3/2), backdated
//! over the last nine weeks, each carrying its own `deal_events` audit chain.
//!
//! Deliberately writes SQL directly instead of calling the HTTP API:
//!   * no rate limit (21 requests through `guarded_writes` would trip §7's 60/min),
//!   * one transaction, so a failed seed can never leave half a board behind,
//!   * timestamps can be backdated — every route through `insert()` says "now".
//!
//! The event rows still mirror `deals::move_stage`'s ADVANCED/RETURNED decision and its
//! remembered `from_stage`, so `deal_events` reads exactly like real API traffic.
//!
//! Guards: aborts when live deals already exist (unless `--force`, which appends
//! duplicates and is meant for clean dev databases), and `PIPELINE_API_KEY` in the
//! environment tags every audit row with the same actor hash the API would write.
//! Nothing here is referenced by `vercel.json`; it never ships to production.
//!
//! Usage:
//! ```sh
//! DATABASE_URL=postgresql://… cargo run --bin seed-db -- --dry-run   # preview only
//! DATABASE_URL=postgresql://… cargo run --bin seed-db                 # write (first seed)
//! ```

// NOTE: `pipeline_core::to_display` renders its argument as dollars verbatim (no /100
// step), but the wire value is cents and `frontend/src/lib/format.ts` divides by 100.
// Output here goes through [`dollars_of`] so what you see equals what the board shows.
use pipeline_core::Stage;
use pipeline_db::events::EventKind;
use pipeline_db::{Db, events, id::new_id, time::rfc3339_offset_ms};
use sha2::{Digest, Sha256};
use std::process::ExitCode;

const DAY_MS: i64 = 86_400_000;

/// Dataset values are written in whole dollars; `value_cents` is what the schema stores
/// (1e-2 of a dollar). A const fn keeps it compile-time so the dataset reads as money.
const fn usd(dollars: u64) -> u64 {
    dollars * 100
}

/// One demo deal: who it is, what it's worth in cents, and the exact stage route it took
/// (index 0 is always `Lead`, so a route of length 1 means "still a lead").
struct SeedDeal {
    company: &'static str,
    contact: &'static str,
    value_cents: u64,
    path: Vec<Stage>,
    /// How many days ago the deal was opened; every audit row is spaced inside that window.
    age_days: i64,
}

fn dataset() -> Vec<SeedDeal> {
    let lead = Stage::Lead;
    let qualified = Stage::Qualified;
    let proposal = Stage::Proposal;
    let won = Stage::Won;
    let lost = Stage::Lost;

    vec![
        // --- Still in the pipeline: untouched leads ---
        SeedDeal {
            company: "Northwind Logistics",
            contact: "Dana Whitmore",
            value_cents: usd(48_500),
            path: vec![lead],
            age_days: 3,
        },
        SeedDeal {
            company: "Bright Harbor Dental",
            contact: "Priya Ramanathan",
            value_cents: usd(12_000),
            path: vec![lead],
            age_days: 5,
        },
        SeedDeal {
            company: "Kestrel Analytics",
            contact: "Marcus Feldman",
            value_cents: usd(96_000),
            path: vec![lead],
            age_days: 8,
        },
        SeedDeal {
            company: "Atlas Field Services",
            contact: "Omar Haddad",
            value_cents: usd(27_500),
            path: vec![lead],
            age_days: 11,
        },
        SeedDeal {
            company: "Vellum Print Studio",
            contact: "Ines Kovač",
            value_cents: usd(8_900),
            path: vec![lead],
            age_days: 14,
        },
        SeedDeal {
            company: "Solace Property Group",
            contact: "Tyler Bhatt",
            value_cents: usd(132_000),
            path: vec![lead],
            age_days: 17,
        },
        SeedDeal {
            company: "Redwood & Slate Cafe",
            contact: "Ayesha Qureshi",
            value_cents: usd(4_500),
            path: vec![lead],
            age_days: 21,
        },
        // --- Qualified: one step in, still moving ---
        SeedDeal {
            company: "Halcyon Robotics",
            contact: "Grace Nakamura",
            value_cents: usd(240_000),
            path: vec![lead, qualified],
            age_days: 30,
        },
        SeedDeal {
            company: "Meridian Health Partners",
            contact: "Samuel Okonkwo",
            value_cents: usd(178_000),
            path: vec![lead, qualified],
            age_days: 34,
        },
        SeedDeal {
            company: "Cobalt Coworking",
            contact: "Lena Fischer",
            value_cents: usd(65_000),
            path: vec![lead, qualified],
            age_days: 26,
        },
        SeedDeal {
            company: "Fairwater Insurance Brokers",
            contact: "Dmitri Vasiliev",
            value_cents: usd(88_000),
            path: vec![lead, qualified],
            age_days: 41,
        },
        SeedDeal {
            company: "Orchard Lane Veterinary",
            contact: "Sofia Marchetti",
            value_cents: usd(34_900),
            path: vec![lead, qualified],
            age_days: 38,
        },
        // --- Proposal: sent out, awaiting a signature ---
        SeedDeal {
            company: "Lattice Freight",
            contact: "Anika Sorensen",
            value_cents: usd(315_000),
            path: vec![lead, qualified, proposal],
            age_days: 47,
        },
        SeedDeal {
            company: "Pinnacle Roofing Co.",
            contact: "Beau Truitt",
            value_cents: usd(72_000),
            path: vec![lead, qualified, proposal],
            age_days: 39,
        },
        SeedDeal {
            company: "Silvercrest Advisory",
            contact: "Renata Delacroix",
            value_cents: usd(156_000),
            path: vec![lead, qualified, proposal],
            age_days: 43,
        },
        SeedDeal {
            company: "Terra Nova Biotech",
            contact: "Jonas Klemm",
            value_cents: usd(940_000),
            path: vec![lead, qualified, proposal],
            age_days: 56,
        },
        // --- Won: closed deals, each remembering the stage it left Proposal from ---
        SeedDeal {
            company: "Cascade Coffee Roasters",
            contact: "Mei Lin Tan",
            value_cents: usd(118_000),
            path: vec![lead, qualified, proposal, won],
            age_days: 61,
        },
        SeedDeal {
            company: "Harborview Manufacturing",
            contact: "Arjun Patel",
            value_cents: usd(620_000),
            path: vec![lead, qualified, proposal, won],
            age_days: 49,
        },
        SeedDeal {
            company: "Quill & Press Books",
            contact: "Rosa Villanueva",
            value_cents: usd(42_000),
            path: vec![lead, qualified, proposal, won],
            age_days: 53,
        },
        // --- Lost: dead deals; `from_stage` is what the board's "Return" would use ---
        SeedDeal {
            company: "Summit Sky Aviation",
            contact: "Karim Zayed",
            value_cents: usd(512_000),
            path: vec![lead, qualified, proposal, lost],
            age_days: 63,
        },
        SeedDeal {
            company: "Ironwood Storage",
            contact: "Petra Lindqvist",
            value_cents: usd(63_000),
            path: vec![lead, qualified, proposal, lost],
            age_days: 37,
        },
    ]
}

/// Days between two audit rows inside a deal's window: spread evenly over `age_days` but
/// never less than one day, and always leaving room for the closing row to land in the past.
fn step_gap(age_days: i64, path_len: usize) -> i64 {
    let transitions = path_len.saturating_sub(1); // index 0 is CREATED
    if transitions == 0 {
        return age_days.clamp(DAY_MS, 3 * DAY_MS); // a one-step deal still gets spaced out
    }
    (age_days / transitions as i64).max(1)
}

/// Whole-dollar rendering of a cents value, matching `format.ts` exactly (`Intl`
/// currency style, no decimals): 4_850_000 -> "$48,500".
#[must_use]
fn dollars_of(cents: u64) -> String {
    // Truncation matches maximumFractionDigits: 0 on the client side.
    let digits = (cents / 100).to_string();
    let len = digits.len();

    // Grouped from the right in threes — the same separator rule core uses, on dollars.
    let mut out = String::with_capacity(len + len / 3);
    for i in 0..len {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digits.as_bytes()[i] as char);
    }
    format!("${out}")
}

/// RFC3339 for `now - offset_days`, UTC, same format the API writes.
#[must_use]
fn ts_days_ago(days: i64) -> String {
    rfc3339_offset_ms(-days * DAY_MS)
}

// ==================== Seed plan ====================

/// One row per deal + one per audit transition, computed before anything is written so
/// `--dry-run` prints the exact thing that would land.
struct Plan {
    deals: Vec<PresetDealRow>,
    events: Vec<PlanEvent>,
}

#[derive(Debug)]
struct PresetDealRow {
    company: String,
    contact: String,
    value_cents: u64,
    stage: Stage,
    from_stage: Option<Stage>,
    created_at: String,
    updated_at: String,
}

/// Audit row awaiting a write. `at` is an owned string (built per event), so this stays
/// `Clone` rather than `Copy`.
#[derive(Debug, Clone)]
struct PlanEvent {
    deal_index: usize,
    kind: EventKind,
    from_stage: Option<Stage>, // None only on CREATED
    to_stage: Option<Stage>,   // None only on DELETED
    at: String,
}

fn build_plan(deals: &[SeedDeal]) -> Plan {
    let mut rows = Vec::with_capacity(deals.len());
    let mut events = Vec::new();

    for (index, deal) in deals.iter().enumerate() {
        let target = *deal.path.last().expect("path is never empty");
        // Mirrors `deals::move_stage`: a terminal stage remembers where the deal came from,
        // and only a legal one-step forward move audits as ADVANCED.
        let remembered_from = if target.is_terminal() {
            deal.path.get(deal.path.len() - 2).copied()
        } else {
            None
        };

        let gap = step_gap(deal.age_days, deal.path.len());

        // Build the whole audit chain for this deal first: each row is stamped inside its
        // own age window, so both `created_at` and `updated_at` come straight off the
        // chain (the last event of *this* deal, never a later one's).
        let mut chain = Vec::with_capacity(deal.path.len());
        for (step, stage) in deal.path.iter().enumerate() {
            let at = ts_days_ago(deal.age_days - step as i64 * gap);
            if step == 0 {
                chain.push(PlanEvent {
                    deal_index: index,
                    kind: EventKind::Created,
                    from_stage: None,
                    to_stage: Some(*stage),
                    at,
                });
            } else {
                let prev = deal.path[step - 1];
                // Same rule the repository uses, so a seeded board and a hand-edited one
                // produce interchangeable `deal_events` rows.
                let kind = if prev.next().ok() == Some(*stage) {
                    EventKind::Advanced
                } else {
                    EventKind::Returned // the only other move shape that exists here
                };
                chain.push(PlanEvent {
                    deal_index: index,
                    kind,
                    from_stage: Some(prev),
                    to_stage: Some(*stage),
                    at,
                });
            }
        }

        let first = &chain[0]; // a path always starts at Lead, so the chain is never empty
        let last = chain.last().expect("path is never empty");

        rows.push(PresetDealRow {
            company: deal.company.to_owned(),
            contact: deal.contact.to_owned(),
            value_cents: deal.value_cents,
            stage: target,
            from_stage: remembered_from,
            created_at: first.at.clone(),
            updated_at: last.at.clone(),
        });
        events.extend(chain);
    }

    Plan {
        deals: rows,
        events,
    }
}

// ==================== Write ====================

/// Type-erased seed failure — `sqlx` errors and the guard's own messages cross one
/// boundary, so callers don't care which layer failed.
type SeedError = Box<dyn std::error::Error + Send + Sync>;

/// Inserts every planned row in one transaction, so a failed seed can never leave half a
/// board behind. Event rows are stamped with [`Db::api_key_hash`] when the caller set it
/// (see `run`: `PIPELINE_API_KEY`), which is what makes seeded edits attributable to the
/// same actor as manual API traffic.
async fn write_plan(db: &Db, plan: &Plan) -> Result<(), SeedError> {
    let d = db.dialect();
    let p = |n: usize| d.ph(n);

    let mut tx = db.pool().begin().await?;
    let deal_ids: Vec<String> = (0..plan.deals.len()).map(|_| new_id()).collect();

    for (index, row) in plan.deals.iter().enumerate() {
        let conn = tx.as_mut();
        sqlx::query(&format!(
            "INSERT INTO deals (id, company, contact, value_cents, stage, from_stage, created_at, updated_at) VALUES ({},{},{},{},{},{},{},{})",
            p(1), p(2), p(3), p(4), p(5), p(6), p(7), p(8)
        ))
        .bind(&deal_ids[index])
        .bind(&row.company)
        .bind(&row.contact)
        .bind(row.value_cents as i64) // CHECK keeps this >= 0 on both engines
        .bind(row.stage.display())
        .bind(row.from_stage.map(Stage::display))
        .bind(&row.created_at)
        .bind(&row.updated_at)
        .execute(conn)
        .await?;
    }

    for event in &plan.events {
        let conn = tx.as_mut();
        events::record(
            conn,
            db,
            &deal_ids[event.deal_index],
            event.kind,
            event.from_stage.map(Stage::display),
            event.to_stage.map(Stage::display),
        )
        .await?;
    }

    tx.commit().await?;
    Ok(())
}

// ==================== CLI ====================

#[tokio::main]
async fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()).await {
        Ok(exit) => exit,
        Err(e) => {
            eprintln!("seed failed: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Vec<String>) -> Result<ExitCode, SeedError> {
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let force = args.iter().any(|a| a == "--force");

    for arg in &args {
        if !matches!(arg.as_str(), "--dry-run" | "--force") {
            eprintln!("unknown flag `{arg}` (this tool only accepts --dry-run and --force);\n");
            eprintln!("usage: DATABASE_URL=… cargo run --bin seed-db [--dry-run] [--force]");
            return Ok(ExitCode::FAILURE);
        }
    }

    let url = std::env::var("DATABASE_URL").map_err(|_| {
        "DATABASE_URL is not set (it selects the engine: sqlite: or postgresql://)".to_string()
    })?;

    // Locked mode tags audit rows with the same actor hash the API would write, so a seed
    // and a manual edit stay attributable to one key.
    let api_key = std::env::var("PIPELINE_API_KEY")
        .ok()
        .filter(|k| !k.is_empty());

    let mut db = Db::connect(&url).await?;
    if let Some(key) = &api_key {
        let mut hasher = Sha256::new();
        hasher.update(key.as_bytes());
        db.set_api_key_hash(Some(format!("{:x}", hasher.finalize())));
    }

    let existing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM deals WHERE deleted_at IS NULL")
        .fetch_one(db.pool())
        .await
        .map_err(|_| {
            "no `deals` table yet — run migrations first (the API boots them)".to_string()
        })?;

    if existing > 0 && !force {
        eprintln!("refusing to seed: {existing} live deal(s) already exist (idempotent guard).\n");
        eprintln!("  preview with --dry-run, or point DATABASE_URL at a fresh database.");
        eprintln!(
            "  --force appends duplicates on top of what's there; use it only on a clean dev DB."
        );
        return Ok(ExitCode::FAILURE);
    }

    let seeds = dataset();
    let plan = build_plan(&seeds);

    if dry_run {
        print_dry_run(&plan, existing);
        return Ok(ExitCode::SUCCESS);
    }

    write_plan(&db, &plan).await?;
    print_written(&plan, &seeds, existing);
    // Migrations run at boot in the API/dev server; a manual tool doesn't need them.
    Ok(ExitCode::SUCCESS)
}

// ==================== Output ====================

/// Per-stage tally of the seed set, in board order — what the UI shows at the top.
fn tally(seeds: &[SeedDeal]) -> Vec<(Stage, usize, u64)> {
    pipeline_core::ALL
        .into_iter()
        .map(|stage| {
            let rows: Vec<&SeedDeal> = seeds
                .iter()
                .filter(|d| d.path.last() == Some(&stage))
                .collect();
            (
                stage,
                rows.len(),
                rows.iter().map(|d| d.value_cents).sum::<u64>(),
            )
        })
        .collect()
}

/// One line per deal: stage · company · contact · value, plus the remembered origin for
/// terminal stages (the board's "Return" button uses it).
fn print_deal(row: &PresetDealRow) {
    let from = row
        .from_stage
        .map_or(String::new(), |s| format!("  [from {}]", s.display()));
    println!(
        "  {:<10} {:<32} {:<24} {:>12}{from}",
        row.stage.display(),
        row.company,
        row.contact,
        dollars_of(row.value_cents),
    );
}

fn print_dry_run(plan: &Plan, existing: i64) {
    println!("DRY RUN — nothing will be written.\n");
    if existing > 0 {
        println!(
            "  {} live deal(s) already in this database; seeding would append to them.\n",
            existing
        );
    }
    for row in &plan.deals {
        print_deal(row);
    }
    let open: u64 = plan
        .deals
        .iter()
        .filter(|d| d.stage != Stage::Won && d.stage != Stage::Lost)
        .map(|d| d.value_cents)
        .sum();
    println!(
        "\n  {} deals · {} audit rows · open pipeline {} · all-time {}\n",
        plan.deals.len(),
        plan.events.len(),
        dollars_of(open),
        dollars_of(plan.deals.iter().map(|d| d.value_cents).sum::<u64>())
    );
}

fn print_written(plan: &Plan, seeds: &[SeedDeal], existing: i64) {
    println!(
        "wrote {} deal(s) + {} audit rows (database had {existing} live deal(s))\n",
        plan.deals.len(),
        plan.events.len()
    );
    for row in &plan.deals {
        print_deal(row);
    }
    println!();
    for (stage, count, cents) in tally(seeds) {
        println!(
            "  {:<10} {:>2} deal(s)   {}",
            stage.display(),
            count,
            dollars_of(cents)
        );
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_core::VALUE_CENTS_MAX;
    use pipeline_core::validation::{COMPANY_MAX_LEN, CONTACT_MAX_LEN};

    fn deals_of(plan: &Plan, index: usize) -> Vec<&PlanEvent> {
        plan.events
            .iter()
            .filter(|e| e.deal_index == index)
            .collect()
    }

    #[test]
    fn dataset_satisfies_the_schema_and_stage_rules() {
        let seeds = dataset();
        assert!(!seeds.is_empty(), "a board needs deals to show on it");

        for seed in &seeds {
            assert!(
                !seed.company.is_empty() && seed.company.chars().count() <= COMPANY_MAX_LEN,
                "company out of bounds: {}",
                seed.company
            );
            assert!(
                !seed.contact.is_empty() && seed.contact.chars().count() <= CONTACT_MAX_LEN,
                "contact out of bounds: {}",
                seed.contact
            );
            assert!(
                seed.value_cents <= VALUE_CENTS_MAX,
                "value too large for {}",
                seed.company
            );

            // A route starts at Lead and every step is a legal move:
            // either the next stage along the flow, or the Lost branch out of a flow stage.
            assert_eq!(
                seed.path[0],
                Stage::Lead,
                "a route must open in the pipeline"
            );
            for window in seed.path.windows(2) {
                let (from, to) = (window[0], window[1]);
                let legal =
                    from.next().ok() == Some(to) || (to == Stage::Lost && !from.is_terminal());
                assert!(
                    legal,
                    "illegal transition {} -> {}",
                    from.display(),
                    to.display()
                );
            }

            // Every audit row must land inside its own age window, so `age_days` has to
            // outlast the chain (created + one row per step).
            assert!(
                seed.age_days >= seed.path.len() as i64,
                "window too short for {}",
                seed.company
            );
        }
    }

    #[test]
    fn plan_covers_every_deal_with_a_created_event_first() {
        let seeds = dataset();
        let plan = build_plan(&seeds);
        assert_eq!(plan.deals.len(), seeds.len());
        assert_eq!(
            plan.events.len(),
            seeds.iter().map(|s| s.path.len()).sum::<usize>()
        );

        for (index, row) in plan.deals.iter().enumerate() {
            let chain = deals_of(&plan, index);
            assert_eq!(
                chain[0].kind,
                EventKind::Created,
                "deal {} has no CREATED row first",
                row.company
            );
            assert_eq!(chain[0].from_stage, None, "CREATED carries no origin");
            assert_eq!(
                row.stage,
                *seeds[index].path.last().expect("non-empty path")
            );
            // A terminal deal must remember where it came from; nothing else does.
            assert_eq!(row.from_stage.is_some(), row.stage.is_terminal());
        }
    }

    #[test]
    fn audit_rows_are_backdated_and_never_after_now() {
        let seeds = dataset();
        let plan = build_plan(&seeds);
        let now = pipeline_db::time::now_rfc3339(); // lexicographic ISO-8601 compares as time

        for (index, row) in plan.deals.iter().enumerate() {
            assert!(
                row.created_at <= now,
                "created_at is in the future: {}",
                row.company
            );
            assert!(
                row.updated_at >= row.created_at,
                "updated_at regressed on {0}",
                row.company
            );

            let chain = deals_of(&plan, index);
            for window in chain.windows(2) {
                // RFC3339 UTC strings sort like timestamps, so one comparison is enough.
                assert!(
                    window[0].at <= window[1].at,
                    "audit rows out of order on {0}",
                    row.company
                );
            }
            assert_eq!(
                row.updated_at,
                chain.last().expect("every deal has events").at
            );
        }
    }

    #[test]
    fn money_rendering_matches_the_frontend() {
        // Pinned against what `frontend/src/lib/format.ts` would print for the same cents.
        assert_eq!(dollars_of(4_850_000), "$48,500");
        assert_eq!(dollars_of(0), "$0");
        assert_eq!(dollars_of(99), "$0"); // truncated, like the client
        assert_eq!(dollars_of(62_000_000), "$620,000");
        assert_eq!(dollars_of(1_000_000_000), "$10,000,000");
    }

    #[test]
    fn printed_totals_match_the_rows_we_write() {
        let seeds = dataset();
        let plan = build_plan(&seeds);
        let (tallied, cents_total) = tally(&seeds)
            .iter()
            .fold((0usize, 0u64), |acc, (_, count, cents)| {
                (acc.0 + count, acc.1 + cents)
            });

        assert_eq!(plan.deals.len(), tallied);
        assert_eq!(
            plan.deals.iter().map(|d| d.value_cents).sum::<u64>(),
            cents_total,
            "per-stage totals drifted from the rows themselves"
        );
    }
}
