use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Instant;

use clap::{Parser, Subcommand};
use serde::Serialize;

use inferra_api::serve;
use inferra_core::{
    DocumentMutationInput, FactInput, FactStatus, PredicateInput, Projection, Span, TypedQueryInput,
};
use inferra_engine::{Engine, EngineConfig, QuerySummary, DEFAULT_MAX_ACTIVE_QUERIES};

#[derive(Parser)]
#[command(
    name = "inferra",
    version,
    about = "Inferra v0.1.0-alpha versioned retrieval & exact query-delta engine"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the localhost HTTP server backed by SQLite.
    Serve {
        #[arg(long)]
        db: PathBuf,
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        #[arg(long, default_value_t = DEFAULT_MAX_ACTIVE_QUERIES)]
        max_queries: usize,
    },
    /// Run the end-to-end executable demonstration against a real SQLite engine.
    Demo {
        #[arg(long)]
        db: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Replay a JSONL mutation stream (and optional JSON query definitions) against SQLite.
    Replay {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        workload: PathBuf,
        #[arg(long)]
        queries: Option<PathBuf>,
        #[arg(long, default_value_t = 256)]
        max_queries: usize,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, default_value_t = 1)]
        snapshot_every: usize,
    },
    /// Inspect current or historical database state, queries, and changes.
    Inspect {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        watermark: Option<i64>,
        #[arg(long)]
        query_id: Option<String>,
        #[arg(long, default_value_t = 256)]
        max_queries: usize,
    },
}

#[derive(Serialize)]
struct ReplayEvent {
    watermark: i64,
    receipt_watermark: i64,
    document_id: String,
    entity_id: Option<String>,
    version: i64,
    deduplicated: bool,
    fallback_all_queries: bool,
    candidate_queries: usize,
    reevaluated_queries: usize,
    entity_evaluations: usize,
    apply_ns: u128,
    single_query_read_ns: u128,
    query_summaries: Vec<QuerySummary>,
    query_answers: Vec<inferra_core::QueryAnswer>,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    let res = match cli.command {
        Commands::Serve {
            db,
            listen,
            max_queries,
        } => cmd_serve(db, listen, max_queries).await,
        Commands::Demo { db, json } => cmd_demo(db, json),
        Commands::Replay {
            db,
            workload,
            queries,
            max_queries,
            out,
            snapshot_every,
        } => cmd_replay(
            db,
            workload,
            queries,
            max_queries,
            out,
            snapshot_every.max(1),
        ),
        Commands::Inspect {
            db,
            watermark,
            query_id,
            max_queries,
        } => cmd_inspect(db, watermark, query_id, max_queries),
    };

    if let Err(err) = res {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

async fn cmd_serve(
    db: PathBuf,
    listen: SocketAddr,
    max_queries: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::open(
        &db,
        EngineConfig {
            max_active_queries: max_queries,
        },
    )?;
    let listener = tokio::net::TcpListener::bind(listen).await?;
    tracing::info!("inferra listening on http://{listen} (db={})", db.display());
    serve(listener, engine).await?;
    Ok(())
}

fn cmd_demo(db_opt: Option<PathBuf>, json_output: bool) -> Result<(), Box<dyn std::error::Error>> {
    let _temp_dir = if db_opt.is_none() {
        Some(tempfile::tempdir()?)
    } else {
        None
    };
    let db_path = match db_opt {
        Some(p) => p,
        None => _temp_dir.as_ref().unwrap().path().join("inferra_demo.db"),
    };

    let engine = Engine::open(&db_path, EngineConfig::default())?;
    let mut steps = Vec::new();

    // 1. Insert supplier A (qualifying) and supplier B (qualifying)
    let doc_a = DocumentMutationInput {
        document_id: "doc-A".into(),
        entity_id: Some("A".into()),
        version: 1,
        source_timestamp: "2026-12-18T09:00:00Z".into(),
        content: "Supplier A certification_active=true contract_expiry=2027-06-30 country=IN"
            .into(),
        tombstone: false,
        facts: vec![
            FactInput {
                attribute: "certification_active".into(),
                status: FactStatus::Known,
                value: Some(serde_json::json!(true)),
                span: Span { start: 11, end: 36 },
                valid_from: Some("2026-01-01".into()),
                valid_to: Some("2028-01-01".into()),
            },
            FactInput {
                attribute: "contract_expiry".into(),
                status: FactStatus::Known,
                value: Some(serde_json::json!("2027-06-30")),
                span: Span { start: 37, end: 63 },
                valid_from: None,
                valid_to: None,
            },
            FactInput {
                attribute: "country".into(),
                status: FactStatus::Known,
                value: Some(serde_json::json!("IN")),
                span: Span { start: 64, end: 74 },
                valid_from: None,
                valid_to: None,
            },
        ],
        extractor_version: "manual-fixture-v1".into(),
        idempotency_key: "demo-doc-a-v1".into(),
    };
    let r_a = engine.apply_mutation(doc_a)?;

    let doc_b = DocumentMutationInput {
        document_id: "doc-B".into(),
        entity_id: Some("B".into()),
        version: 1,
        source_timestamp: "2026-12-18T09:05:00Z".into(),
        content: "Supplier B certification_active=true contract_expiry=2026-12-31 country=IN"
            .into(),
        tombstone: false,
        facts: vec![
            FactInput {
                attribute: "certification_active".into(),
                status: FactStatus::Known,
                value: Some(serde_json::json!(true)),
                span: Span { start: 11, end: 36 },
                valid_from: None,
                valid_to: None,
            },
            FactInput {
                attribute: "contract_expiry".into(),
                status: FactStatus::Known,
                value: Some(serde_json::json!("2026-12-31")),
                span: Span { start: 37, end: 63 },
                valid_from: None,
                valid_to: None,
            },
        ],
        extractor_version: "manual-fixture-v1".into(),
        idempotency_key: "demo-doc-b-v1".into(),
    };
    let r_b = engine.apply_mutation(doc_b)?;

    // 2. Register eligible-suppliers query at W=2
    let (ans_w2, _) = engine.register_query(TypedQueryInput {
        query_id: "eligible-suppliers".into(),
        as_of: "2026-12-18".into(),
        predicates: vec![
            PredicateInput {
                field: "certification_active".into(),
                op: "eq".into(),
                value: serde_json::json!(true),
            },
            PredicateInput {
                field: "contract_expiry".into(),
                op: "gte".into(),
                value: serde_json::json!("2026-12-18"),
            },
        ],
        projection: Projection::Entities,
    })?;
    steps.push(("register_at_w2", serde_json::to_value(&ans_w2)?));

    // 3. Insert unseen qualifying supplier C (A and B unchanged -> citation-only misses C!)
    let doc_c_v1 = DocumentMutationInput {
        document_id: "doc-C".into(),
        entity_id: Some("C".into()),
        version: 1,
        source_timestamp: "2026-12-18T09:10:00Z".into(),
        content: "Supplier C certification_active=true contract_expiry=2027-01-15".into(),
        tombstone: false,
        facts: vec![
            FactInput {
                attribute: "certification_active".into(),
                status: FactStatus::Known,
                value: Some(serde_json::json!(true)),
                span: Span { start: 11, end: 36 },
                valid_from: None,
                valid_to: None,
            },
            FactInput {
                attribute: "contract_expiry".into(),
                status: FactStatus::Known,
                value: Some(serde_json::json!("2027-01-15")),
                span: Span { start: 37, end: 63 },
                valid_from: None,
                valid_to: None,
            },
        ],
        extractor_version: "manual-fixture-v1".into(),
        idempotency_key: "demo-doc-c-v1".into(),
    };
    let r_c = engine.apply_mutation(doc_c_v1.clone())?;
    let ans_w3 = engine.get_query_answer("eligible-suppliers", None)?;
    steps.push(("insert_c_w3", serde_json::to_value(&ans_w3)?));

    // 4. Replay identical retry of C
    let r_c_retry = engine.apply_mutation(doc_c_v1)?;

    // 5. Insert irrelevant lexical-only memo
    let memo = DocumentMutationInput {
        document_id: "memo-01".into(),
        entity_id: None,
        version: 1,
        source_timestamp: "2026-12-18T09:15:00Z".into(),
        content: "Quarterly procurement policy memo discussing supplier audits.".into(),
        tombstone: false,
        facts: vec![],
        extractor_version: "manual-fixture-v1".into(),
        idempotency_key: "demo-memo-1".into(),
    };
    let r_memo = engine.apply_mutation(memo)?;
    let search_res = engine.search("procurement policy supplier", 5, None)?;

    // 6. Correct C (disqualify: certification_active=false)
    let r_c_v2 = engine.apply_mutation(DocumentMutationInput {
        document_id: "doc-C".into(),
        entity_id: Some("C".into()),
        version: 2,
        source_timestamp: "2026-12-18T09:20:00Z".into(),
        content: "Supplier C certification_active=false contract_expiry=2027-01-15".into(),
        tombstone: false,
        facts: vec![
            FactInput {
                attribute: "certification_active".into(),
                status: FactStatus::Known,
                value: Some(serde_json::json!(false)),
                span: Span { start: 11, end: 37 },
                valid_from: None,
                valid_to: None,
            },
            FactInput {
                attribute: "contract_expiry".into(),
                status: FactStatus::Known,
                value: Some(serde_json::json!("2027-01-15")),
                span: Span { start: 38, end: 64 },
                valid_from: None,
                valid_to: None,
            },
        ],
        extractor_version: "manual-fixture-v1".into(),
        idempotency_key: "demo-doc-c-v2".into(),
    })?;
    let ans_w5 = engine.get_query_answer("eligible-suppliers", None)?;
    steps.push(("disqualify_c_w5", serde_json::to_value(&ans_w5)?));

    // 7. Delete C via tombstone
    let r_c_v3 = engine.apply_mutation(DocumentMutationInput {
        document_id: "doc-C".into(),
        entity_id: Some("C".into()),
        version: 3,
        source_timestamp: "2026-12-18T09:25:00Z".into(),
        content: String::new(),
        tombstone: true,
        facts: vec![],
        extractor_version: "manual-fixture-v1".into(),
        idempotency_key: "demo-doc-c-v3".into(),
    })?;

    // 8. Historical query at W=3 (should still show A, B, C!)
    let ans_hist_w3 = engine.get_query_answer("eligible-suppliers", Some(r_c.receipt.watermark))?;
    steps.push(("historical_w3", serde_json::to_value(&ans_hist_w3)?));

    // 9. Restart engine from disk
    drop(engine);
    let reopened = Engine::open(&db_path, EngineConfig::default())?;
    let ans_after_restart = reopened.get_query_answer("eligible-suppliers", None)?;
    let changes = reopened.changes_after(0, 50)?;

    if json_output {
        let payload = serde_json::json!({
            "db_path": db_path.display().to_string(),
            "watermarks": {
                "doc_a": r_a.receipt.watermark,
                "doc_b": r_b.receipt.watermark,
                "doc_c_v1": r_c.receipt.watermark,
                "doc_c_retry_dedup": r_c_retry.receipt.deduplicated,
                "doc_c_retry_watermark": r_c_retry.receipt.watermark,
                "memo_candidate_queries": r_memo.candidate_queries,
                "memo_watermark": r_memo.receipt.watermark,
                "doc_c_v2": r_c_v2.receipt.watermark,
                "doc_c_v3_tombstone": r_c_v3.receipt.watermark,
            },
            "steps": steps,
            "search_memo": search_res,
            "after_restart": ans_after_restart,
            "changes": changes,
        });
        println!("{}", serde_json::to_string_pretty(&payload)?);
    } else {
        println!(
            "Inferra v0.1.0-alpha Executable Demo (db={})",
            db_path.display()
        );
        println!(
            "1. Inserted A (W={}) & B (W={}); registered 'eligible-suppliers' -> confirmed={:?}",
            r_a.receipt.watermark, r_b.receipt.watermark, ans_w2.confirmed_entities
        );
        println!(
            "2. Inserted unseen qualifying C (W={}) -> confirmed={:?} (A/B citations unchanged)",
            r_c.receipt.watermark, ans_w3.confirmed_entities
        );
        println!(
            "3. Replayed identical retry of C -> deduplicated={}, watermark={}",
            r_c_retry.receipt.deduplicated, r_c_retry.receipt.watermark
        );
        println!(
            "4. Inserted irrelevant lexical memo (W={}) -> candidate_queries={}, top_search_hit={:?}",
            r_memo.receipt.watermark,
            r_memo.candidate_queries,
            search_res.hits.first().map(|h| (&h.document_id, h.score))
        );
        println!(
            "5. Disqualified C (W={}) -> confirmed={:?}",
            r_c_v2.receipt.watermark, ans_w5.confirmed_entities
        );
        println!(
            "6. Deleted C via tombstone (W={}); historical query at W={} -> confirmed={:?}",
            r_c_v3.receipt.watermark,
            ans_hist_w3.requested_watermark,
            ans_hist_w3.confirmed_entities
        );
        println!(
            "7. Reopened SQLite DB from disk -> current W={}, confirmed={:?}, change_groups={}",
            reopened.current_watermark()?,
            ans_after_restart.confirmed_entities,
            changes.len()
        );
    }

    Ok(())
}

fn cmd_replay(
    db: PathBuf,
    workload: PathBuf,
    queries_path: Option<PathBuf>,
    max_queries: usize,
    out_path: Option<PathBuf>,
    snapshot_every: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::open(
        &db,
        EngineConfig {
            max_active_queries: max_queries,
        },
    )?;

    if let Some(qpath) = queries_path {
        let content = std::fs::read_to_string(&qpath)?;
        let queries: Vec<TypedQueryInput> = serde_json::from_str(&content)?;
        for q in queries {
            engine.register_query(q)?;
        }
    }

    let file = File::open(&workload)?;
    let reader = BufReader::new(file);
    let raw_lines: Vec<String> = reader
        .lines()
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|l| l.trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();

    let mut writer: Option<BufWriter<File>> = match out_path {
        Some(p) => Some(BufWriter::new(File::create(p)?)),
        None => None,
    };

    let query_ids = engine.list_query_ids()?;
    let mut applied = 0usize;
    let total_lines = raw_lines.len();

    for (step_idx, trimmed) in raw_lines.into_iter().enumerate() {
        let mut_input: DocumentMutationInput = serde_json::from_str(&trimmed)?;
        let t0 = Instant::now();
        let res = engine.apply_mutation(mut_input)?;
        let elapsed_ns = t0.elapsed().as_nanos();
        applied += 1;

        if let Some(ref mut w) = writer {
            let current_wm = engine.current_watermark()?;
            let single_query_read_ns = if let Some(first_qid) = query_ids.first() {
                let qt0 = Instant::now();
                let _ = engine.get_query_answer(first_qid, None)?;
                qt0.elapsed().as_nanos()
            } else {
                0
            };
            let query_summaries = engine.get_all_query_summaries()?;
            let include_full = (step_idx % snapshot_every == 0) || (step_idx + 1 == total_lines);
            let mut answers = Vec::new();
            if include_full {
                answers.reserve(query_ids.len());
                for qid in &query_ids {
                    answers.push(engine.get_query_answer(qid, None)?);
                }
            } else if query_ids.iter().any(|q| q == "eligible-suppliers") {
                answers.push(engine.get_query_answer("eligible-suppliers", None)?);
            }
            let ev = ReplayEvent {
                watermark: current_wm,
                receipt_watermark: res.receipt.watermark,
                document_id: res.receipt.document_id,
                entity_id: res.receipt.entity_id,
                version: res.receipt.version,
                deduplicated: res.receipt.deduplicated,
                fallback_all_queries: res.fallback_all_queries,
                candidate_queries: res.candidate_queries,
                reevaluated_queries: res.reevaluated_queries,
                entity_evaluations: res.entity_evaluations,
                apply_ns: elapsed_ns,
                single_query_read_ns,
                query_summaries,
                query_answers: answers,
            };
            serde_json::to_writer(&mut *w, &ev)?;
            w.write_all(b"\n")?;
        }
    }
    if let Some(ref mut w) = writer {
        w.flush()?;
    }
    println!(
        "replayed {applied} mutations; current_watermark={}",
        engine.current_watermark()?
    );
    Ok(())
}

fn cmd_inspect(
    db: PathBuf,
    watermark: Option<i64>,
    query_id: Option<String>,
    max_queries: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let engine = Engine::open(
        &db,
        EngineConfig {
            max_active_queries: max_queries,
        },
    )?;
    let current_w = engine.current_watermark()?;
    if let Some(qid) = query_id {
        let ans = engine.get_query_answer(&qid, watermark)?;
        println!("{}", serde_json::to_string_pretty(&ans)?);
    } else {
        let qids = engine.list_query_ids()?;
        let mut answers = Vec::new();
        for qid in &qids {
            answers.push(engine.get_query_answer(qid, watermark)?);
        }
        let changes = engine.changes_after(0, 500)?;
        let out = serde_json::json!({
            "current_watermark": current_w,
            "requested_watermark": watermark.unwrap_or(current_w),
            "queries": answers,
            "changes": changes,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    }
    Ok(())
}
