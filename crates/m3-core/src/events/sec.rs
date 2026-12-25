use super::{
    CatchupEnv, MAX_SUBMISSION_ENTRY_BYTES, WM_L1_BOOTSTRAP, WM_L1_CATCHUP, push_error_sample,
    read_bounded_reader, select_watchlist_first_rotation,
};
use crate::{
    edgar,
    lake::{LakeDb, SyncWatermark, UniverseRow},
    lake_l1::{LakeEventRow, LakeFilingRow},
    market,
    store::{self, WorkspacePaths},
};
use anyhow::{Context, Result};
use chrono::DateTime;
use reqwest::{StatusCode, blocking::Client};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::BufReader,
    path::PathBuf,
    time::Instant,
};
use zip::ZipArchive;

const LOOKBACK_DAYS_10KQ: i64 = 400;
const LOOKBACK_DAYS_8K_FORM4: i64 = 90;

#[derive(Debug, Deserialize)]
struct SecSubmissionDoc {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    filings: Option<SecSubmissionFilings>,
}

#[derive(Debug, Deserialize)]
struct SecSubmissionFilings {
    #[serde(default)]
    recent: Option<SecRecentFilings>,
}

#[derive(Debug, Deserialize)]
struct SecRecentFilings {
    #[serde(rename = "accessionNumber", default)]
    accession_number: Vec<Option<String>>,
    #[serde(rename = "filingDate", default)]
    filing_date: Vec<Option<String>>,
    #[serde(rename = "reportDate", default)]
    report_date: Vec<Option<String>>,
    #[serde(rename = "acceptanceDateTime", default)]
    acceptance_date_time: Vec<Option<String>>,
    #[serde(default)]
    form: Vec<Option<String>>,
    #[serde(default)]
    items: Vec<Option<ItemsField>>,
    #[serde(rename = "primaryDocument", default)]
    primary_document: Vec<Option<String>>,
    #[serde(rename = "primaryDocDescription", default)]
    primary_doc_description: Vec<Option<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ItemsField {
    Text(String),
    List(Vec<Option<String>>),
}

impl ItemsField {
    fn into_vec(self) -> Vec<String> {
        match self {
            Self::Text(s) => s
                .split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
            Self::List(items) => items
                .into_iter()
                .flatten()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }
}

fn resolve_submissions_zip_for_bootstrap(paths: &WorkspacePaths) -> Option<PathBuf> {
    if let Ok(Some(resolved)) = paths.resolve_active_sec_raw_file_checked("submissions.zip")
        && resolved.is_file()
    {
        return Some(resolved);
    }

    #[derive(Deserialize)]
    struct ManifestRef {
        #[serde(default)]
        generation_dir: String,
    }
    let manifest_path = paths.lake_raw_sec_manifest_path();
    if manifest_path.is_file()
        && let Ok(manifest) = store::read_json::<ManifestRef>(&manifest_path)
    {
        let gen_dir = manifest.generation_dir.trim();
        if !gen_dir.is_empty() && !gen_dir.contains("..") && !gen_dir.contains('/') {
            let candidate = paths
                .lake_raw_sec_generations_dir()
                .join(gen_dir)
                .join("submissions.zip");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let top_level = paths.lake_raw_sec_dir().join("submissions.zip");
    top_level.is_file().then_some(top_level)
}

fn match_cik_json_entry(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name).trim();
    if base.len() != 18 {
        return None;
    }
    let prefix = base.get(..3)?;
    let digits = base.get(3..13)?;
    let suffix = base.get(13..)?;
    if prefix.eq_ignore_ascii_case("CIK")
        && digits.bytes().all(|b| b.is_ascii_digit())
        && suffix.eq_ignore_ascii_case(".json")
    {
        Some(digits.to_owned())
    } else {
        None
    }
}

pub(super) fn bootstrap_from_submissions_zip(
    paths: &WorkspacePaths,
    db: &LakeDb,
    target_ciks: &HashSet<String>,
    cik_to_ticker: &HashMap<String, String>,
    env: &CatchupEnv,
    errors: &mut Vec<String>,
) -> Result<Option<usize>> {
    let Some(zip_path) = resolve_submissions_zip_for_bootstrap(paths) else {
        push_error_sample(
            errors,
            "submissions.zip not found under data/munger/lake/raw/sec/; skipping bootstrap"
                .to_owned(),
        );
        return Ok(None);
    };
    let _read_pin = paths.acquire_sec_generation_read_pin(&zip_path);
    let file = File::open(&zip_path)
        .with_context(|| format!("open submissions.zip at {}", zip_path.display()))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .with_context(|| format!("read zip archive {}", zip_path.display()))?;

    let mut matched_indices: Vec<(usize, String)> = Vec::new();
    for idx in 0..archive.len() {
        let Some(Ok(name)) = archive.name_for_index(idx) else {
            continue;
        };
        if let Some(cik) = match_cik_json_entry(&name)
            && target_ciks.contains(&cik)
        {
            matched_indices.push((idx, cik));
        }
    }

    let mut filings_batch: Vec<LakeFilingRow> = Vec::new();
    let mut events_batch: Vec<LakeEventRow> = Vec::new();

    for (idx, cik) in matched_indices {
        let ticker = cik_to_ticker
            .get(&cik)
            .cloned()
            .unwrap_or_else(|| cik.clone());
        let mut entry = match archive.by_index(idx) {
            Ok(e) => e,
            Err(err) => {
                push_error_sample(errors, format!("zip entry {cik}: {err}"));
                continue;
            }
        };
        if entry.size() > MAX_SUBMISSION_ENTRY_BYTES {
            push_error_sample(
                errors,
                format!("zip entry {cik} exceeds {MAX_SUBMISSION_ENTRY_BYTES} bytes; skipped"),
            );
            continue;
        }
        let raw_bytes = match read_bounded_reader(&mut entry, MAX_SUBMISSION_ENTRY_BYTES as usize) {
            Ok(b) => b,
            Err(err) => {
                push_error_sample(errors, format!("read zip entry {cik}: {err}"));
                continue;
            }
        };
        match parse_submissions_json_bytes(&raw_bytes, &cik, &ticker, env) {
            Ok((mut f, mut e)) => {
                filings_batch.append(&mut f);
                events_batch.append(&mut e);
            }
            Err(err) => push_error_sample(errors, format!("parse {cik} submission: {err:#}")),
        }
    }

    let ingested = filings_batch.len();
    if !filings_batch.is_empty() {
        db.upsert_filings(&filings_batch)?;
    }
    if !events_batch.is_empty() {
        db.upsert_events(&events_batch)?;
    }
    db.export_filings_parquet(paths)?;

    db.write_watermark(&SyncWatermark {
        source_key: WM_L1_BOOTSTRAP.to_owned(),
        cursor: Some(zip_path.display().to_string()),
        etag: None,
        last_modified: None,
        synced_at_ms: env.now_ms,
    })?;

    Ok(Some(ingested))
}

pub(super) type SecCatchupOutcomes = Vec<(String, std::result::Result<(), String>)>;

pub(super) fn incremental_sec_catchup(
    db: &LakeDb,
    client: &Client,
    candidates: &[UniverseRow],
    max_ciks: usize,
    env: &CatchupEnv,
    last_sec_req: &mut Option<Instant>,
    errors: &mut Vec<String>,
) -> Result<(usize, usize, SecCatchupOutcomes)> {
    let wm = db.read_watermark(WM_L1_CATCHUP)?;
    let prev_cursor = wm
        .as_ref()
        .and_then(|w| w.cursor.as_deref())
        .and_then(|c| c.trim().parse::<usize>().ok())
        .unwrap_or(0);

    let (selected, next_cursor) =
        select_watchlist_first_rotation(candidates, prev_cursor, max_ciks);
    if selected.is_empty() {
        return Ok((0, 0, Vec::new()));
    }

    let (mut checked, mut new_filings, mut new_events, mut sec_outcomes, mut rate_limited) =
        (0usize, Vec::new(), Vec::new(), Vec::new(), false);
    let mut record_err = |row: &UniverseRow, res: std::result::Result<(), String>| {
        if row.in_watchlist {
            sec_outcomes.push((row.ticker.clone(), res.clone()));
        }
        if let Err(msg) = res {
            push_error_sample(errors, msg);
        }
    };
    for row in selected {
        let Ok(norm_cik) = edgar::normalize_cik(&row.cik) else {
            continue;
        };
        let url = format!(
            "{}/CIK{norm_cik}.json",
            env.sec_submissions_base_url.trim_end_matches('/')
        );
        super::enforce_sec_rate_limit(last_sec_req, env.sec_rate_limit_ms);
        let resp = match client.get(&url).send() {
            Ok(r) => r,
            Err(err) => {
                record_err(
                    row,
                    Err(format!("SEC fetch {norm_cik} ({}): {err}", row.ticker)),
                );
                continue;
            }
        };
        let status = resp.status();
        if status == StatusCode::TOO_MANY_REQUESTS || status == StatusCode::FORBIDDEN {
            if status == StatusCode::TOO_MANY_REQUESTS {
                super::record_sec_rate_limit_backoff(&resp);
            }
            record_err(
                row,
                Err(format!(
                    "SEC HTTP {status} for {} ({norm_cik}); halting pass",
                    row.ticker
                )),
            );
            rate_limited = true;
            break;
        }
        if !status.is_success() {
            record_err(
                row,
                Err(format!("SEC HTTP {status} for {} ({norm_cik})", row.ticker)),
            );
            continue;
        }
        let body = match resp.bytes() {
            Ok(b) => b,
            Err(err) => {
                record_err(
                    row,
                    Err(format!("SEC body {} ({norm_cik}): {err}", row.ticker)),
                );
                continue;
            }
        };
        checked += 1;
        let (parsed_filings, parsed_events) =
            match parse_submissions_json_bytes(&body, &norm_cik, &row.ticker, env) {
                Ok(v) => v,
                Err(err) => {
                    record_err(
                        row,
                        Err(format!(
                            "parse SEC submission {} ({norm_cik}): {err:#}",
                            row.ticker
                        )),
                    );
                    continue;
                }
            };
        record_err(row, Ok(()));
        let existing_accs: HashSet<String> = db
            .list_filings_for_cik(&norm_cik, 500)?
            .into_iter()
            .map(|f| f.accession_no)
            .collect();
        let mut added_accs: HashSet<String> = HashSet::new();
        for filing in parsed_filings {
            if !existing_accs.contains(&filing.accession_no) {
                added_accs.insert(filing.accession_no.clone());
                new_filings.push(filing);
            }
        }
        for ev in parsed_events {
            let acc = ev.event_id.strip_prefix("sec:").unwrap_or("");
            if added_accs.contains(acc) {
                new_events.push(ev);
            }
        }
    }
    let ingested = new_filings.len();
    if !new_filings.is_empty() {
        db.upsert_filings(&new_filings)?;
    }
    if !new_events.is_empty() {
        db.upsert_events(&new_events)?;
    }
    if checked > 0 || !rate_limited {
        db.write_watermark(&SyncWatermark {
            source_key: WM_L1_CATCHUP.to_owned(),
            cursor: Some(next_cursor.to_string()),
            etag: None,
            last_modified: None,
            synced_at_ms: env.now_ms,
        })?;
    }
    Ok((checked, ingested, sec_outcomes))
}

fn normalize_target_form(raw: &str) -> Option<&'static str> {
    // Must stay a superset of `today_review::SEC_FILING_FORMS` so `SecFilingEvents` coverage
    // never marks a company complete while dropping 20-F / 6-K / DEF 14A filings.
    const FORMS: &[&str] = &[
        "10-K", "10-K/A", "10-Q", "10-Q/A", "20-F", "20-F/A", "DEF 14A", "8-K", "8-K/A", "6-K",
        "4", "4/A",
    ];
    let upper = raw.trim().to_ascii_uppercase();
    FORMS.iter().copied().find(|f| *f == upper)
}

fn form_lookback_days(form: &str) -> i64 {
    match form {
        "10-K" | "10-K/A" | "10-Q" | "10-Q/A" | "20-F" | "20-F/A" | "DEF 14A" => LOOKBACK_DAYS_10KQ,
        "8-K" | "8-K/A" | "6-K" | "4" | "4/A" => LOOKBACK_DAYS_8K_FORM4,
        _ => 0,
    }
}

fn parse_acceptance_datetime_ms(raw: Option<&str>, filing_date: &str, fallback_ms: u64) -> u64 {
    if let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(dt) = DateTime::parse_from_rfc3339(s)
        && let Ok(ms) = u64::try_from(dt.timestamp_millis())
    {
        return ms;
    }
    if let Ok(days) = edgar::parse_date_days(filing_date)
        && let Ok(d) = u64::try_from(days)
    {
        return d.saturating_mul(86_400_000).saturating_add(16 * 3_600_000);
    }
    fallback_ms
}

pub(super) fn build_sec_filing_url(
    base_archives_url: &str,
    norm_cik: &str,
    accession_no: &str,
    primary_doc: Option<&str>,
) -> String {
    let trimmed_cik = norm_cik.trim_start_matches('0');
    let cik_seg = if trimmed_cik.is_empty() {
        "0"
    } else {
        trimmed_cik
    };
    let acc_dash = accession_no.replace('-', "");
    let base = base_archives_url.trim_end_matches('/');
    match primary_doc.map(str::trim).filter(|s| !s.is_empty()) {
        Some(doc) => format!("{base}/{cik_seg}/{acc_dash}/{doc}"),
        None => format!("{base}/{cik_seg}/{acc_dash}/{accession_no}-index.htm"),
    }
}

fn parse_submissions_json_bytes(
    bytes: &[u8],
    cik: &str,
    ticker: &str,
    env: &CatchupEnv,
) -> Result<(Vec<LakeFilingRow>, Vec<LakeEventRow>)> {
    parse_submissions_json_bytes_with_lookback(bytes, cik, ticker, env, LOOKBACK_DAYS_10KQ)
}

pub(super) fn parse_submissions_json_bytes_with_lookback(
    bytes: &[u8],
    cik: &str,
    ticker: &str,
    env: &CatchupEnv,
    lookback_10kq_days: i64,
) -> Result<(Vec<LakeFilingRow>, Vec<LakeEventRow>)> {
    let norm_cik = edgar::normalize_cik(cik)?;
    let doc: SecSubmissionDoc =
        serde_json::from_slice(bytes).context("decode SEC submissions JSON")?;
    let entity_name = doc
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(ticker)
        .to_owned();

    let Some(recent) = doc.filings.and_then(|f| f.recent) else {
        return Ok((Vec::new(), Vec::new()));
    };

    let today_iso = market::civil_iso_from_unix_secs((env.now_ms / 1000) as i64);
    let today_days = edgar::parse_date_days(&today_iso)?;

    let count = recent.accession_number.len();
    let mut filings_out = Vec::new();
    let mut events_out = Vec::new();

    for idx in 0..count {
        let Some(acc) = recent
            .accession_number
            .get(idx)
            .and_then(|o| o.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(raw_form) = recent.form.get(idx).and_then(|o| o.as_deref()) else {
            continue;
        };
        let Some(form) = normalize_target_form(raw_form) else {
            continue;
        };
        let Some(filing_date) = recent
            .filing_date
            .get(idx)
            .and_then(|o| o.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Ok(filing_days) = edgar::parse_date_days(filing_date) else {
            continue;
        };
        let age_days = today_days - filing_days;
        let max_lookback = match form {
            "10-K" | "10-K/A" | "10-Q" | "10-Q/A" | "20-F" | "20-F/A" | "DEF 14A" => {
                lookback_10kq_days
            }
            _ => form_lookback_days(form),
        };
        if age_days > max_lookback || age_days < -7 {
            continue;
        }

        let report_date = recent
            .report_date
            .get(idx)
            .and_then(|o| o.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let primary_document = recent
            .primary_document
            .get(idx)
            .and_then(|o| o.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let primary_doc_description = recent
            .primary_doc_description
            .get(idx)
            .and_then(|o| o.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let items = recent
            .items
            .get(idx)
            .and_then(|o| o.as_ref())
            .map(|f| match f {
                ItemsField::Text(s) => ItemsField::Text(s.clone()).into_vec(),
                ItemsField::List(v) => ItemsField::List(v.clone()).into_vec(),
            })
            .unwrap_or_default();
        let items_json = serde_json::to_string(&items)?;

        let filing_url = build_sec_filing_url(
            &env.sec_archives_data_base_url,
            &norm_cik,
            acc,
            primary_document.as_deref(),
        );
        let acceptance_raw = recent
            .acceptance_date_time
            .get(idx)
            .and_then(|o| o.as_deref());
        let occurred_at_ms = parse_acceptance_datetime_ms(acceptance_raw, filing_date, env.now_ms);

        let title = if items.is_empty() {
            format!("{ticker} {form} · {filing_date}")
        } else {
            format!(
                "{ticker} {form} (Items {}) · {filing_date}",
                items.join(",")
            )
        };
        let summary = match (&primary_doc_description, &report_date) {
            (Some(desc), Some(rep)) => format!("{entity_name} {form} ({desc}, period {rep})"),
            (Some(desc), None) => format!("{entity_name} {form} ({desc})"),
            (None, Some(rep)) => format!("{entity_name} {form} (period {rep})"),
            (None, None) => format!("{entity_name} SEC {form} filing"),
        };
        let metadata_json = serde_json::json!({
            "accession_no": acc,
            "form": form,
            "items": items,
            "report_date": report_date,
            "primary_document": primary_document,
            "entity_name": entity_name,
        })
        .to_string();

        filings_out.push(LakeFilingRow {
            accession_no: acc.to_owned(),
            cik: norm_cik.clone(),
            ticker: ticker.to_owned(),
            form: form.to_owned(),
            filing_date: filing_date.to_owned(),
            report_date,
            primary_document,
            primary_doc_description,
            items_json,
            filing_url: filing_url.clone(),
            ingested_at_ms: env.now_ms,
        });

        events_out.push(LakeEventRow {
            event_id: format!("sec:{acc}"),
            source: "sec_edgar".to_owned(),
            cik: Some(norm_cik.clone()),
            ticker: Some(ticker.to_owned()),
            event_type: form.to_owned(),
            occurred_at_ms,
            filing_date: Some(filing_date.to_owned()),
            title,
            summary,
            url: filing_url,
            metadata_json,
            processed_mask: 0,
        });
    }

    Ok((filings_out, events_out))
}
