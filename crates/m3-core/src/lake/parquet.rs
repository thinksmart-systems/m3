use super::{
    LakeDb, PARQUET_GEN_SEQ, ParquetExportManifest, ParquetFileManifestEntry, escape_sql_literal,
};
use crate::store::{self, WorkspacePaths};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::Ordering as AtomicOrdering,
};

impl LakeDb {
    pub fn export_parquet_atomic(&self, select_sql: &str, dest_path: &Path) -> Result<()> {
        let tmp_path = self.stage_parquet_tmp(select_sql, dest_path)?;
        if let Err(err) = fs::rename(&tmp_path, dest_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err)
                .with_context(|| format!("atomic rename failed for {}", dest_path.display()));
        }
        Ok(())
    }

    fn stage_parquet_tmp(&self, select_sql: &str, dest_path: &Path) -> Result<PathBuf> {
        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = store::atomic_temp_path(dest_path);
        let escaped_tmp = escape_sql_literal(&tmp_path.to_string_lossy());
        let copy_sql =
            format!("COPY ({select_sql}) TO '{escaped_tmp}' (FORMAT PARQUET, COMPRESSION ZSTD)");
        if let Err(err) = self.conn.execute_batch(&copy_sql) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err).with_context(|| {
                format!("DuckDB COPY PARQUET failed for {}", dest_path.display())
            });
        }
        Ok(tmp_path)
    }

    pub(crate) fn export_all_parquets(&self, paths: &WorkspacePaths) -> Result<()> {
        let dir = paths.lake_parquet_dir();
        fs::create_dir_all(&dir)?;
        let prev_generation = Self::read_parquet_manifest(paths)
            .ok()
            .flatten()
            .map(|m| m.generation_id);
        cleanup_stale_parquet_staging_dirs(&dir);

        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        let seq = PARQUET_GEN_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
        let generation_id = format!("gen-{}-{now_ms}-{seq}", std::process::id());
        let staging_dir = dir.join(format!(".staging-{generation_id}"));
        let gen_dir = dir.join(&generation_id);
        fs::create_dir_all(&staging_dir)
            .with_context(|| format!("create parquet staging dir {}", staging_dir.display()))?;

        let specs = [
            (
                "companies.parquet",
                "SELECT COUNT(*) FROM companies",
                "SELECT cik, ticker, name, exchange, sic, sic_description, is_financial, is_active FROM companies ORDER BY cik",
            ),
            (
                "facts_annual.parquet",
                "SELECT COUNT(*) FROM facts_annual",
                "SELECT cik, ticker, fiscal_year, label, period_end, filed, revenue, gross_profit, gross_margin_pct, ebit, nopat, invested_capital, roic_pct, roic_note, roic_total_capital_pct, ocf, capex, fcf, sbc, strict_owner_earnings, sbc_to_ocf_pct, buybacks, cash_and_st, total_debt, net_debt, equity, diluted_shares, ending_shares, raw_sha256, provenance_json, exact_decimals_json FROM facts_annual ORDER BY cik, fiscal_year, period_end",
            ),
            (
                "facts_ttm.parquet",
                "SELECT COUNT(*) FROM facts_ttm",
                "SELECT cik, ticker, label, period_end, revenue, gross_profit, gross_margin_pct, ebit, nopat, invested_capital, roic_pct, roic_note, roic_total_capital_pct, ocf, capex, fcf, sbc, strict_owner_earnings, sbc_to_ocf_pct, buybacks, cash_and_st, total_debt, net_debt, equity, diluted_shares, ytd_period_label, ytd_start, ytd_end, ytd_revenue, ytd_ocf, ytd_capex, ytd_sbc, ytd_buybacks, raw_sha256, provenance_json, exact_decimals_json, latest_quarter_label, latest_quarter_ocf, latest_quarter_capex FROM facts_ttm ORDER BY cik",
            ),
            (
                "prices_daily.parquet",
                "SELECT COUNT(*) FROM prices_daily",
                "SELECT symbol, trade_date, price, previous_close, currency, exchange, market_time_ms, fetched_at_ms, source_url FROM prices_daily ORDER BY symbol, trade_date",
            ),
        ];

        // Stage all 4 Parquets into staging_dir, publish immutable gen-<id>/ dir, then atomically swap manifest.json.
        let manifest_res = (|| -> Result<ParquetExportManifest> {
            let mut entries: Vec<ParquetFileManifestEntry> = Vec::with_capacity(specs.len());
            for (file_name, count_sql, select_sql) in specs {
                let stage_path = staging_dir.join(file_name);
                let escaped_stage = escape_sql_literal(&stage_path.to_string_lossy());
                let copy_sql = format!(
                    "COPY ({select_sql}) TO '{escaped_stage}' (FORMAT PARQUET, COMPRESSION ZSTD)"
                );
                self.conn
                    .execute_batch(&copy_sql)
                    .with_context(|| format!("DuckDB COPY PARQUET failed for {file_name}"))?;
                let meta = fs::metadata(&stage_path)
                    .with_context(|| format!("stat staged parquet {}", stage_path.display()))?;
                ensure!(meta.len() > 0, "staged parquet {file_name} is empty");
                let sha256 = file_sha256_hex(&stage_path)?;
                let rows_i64: i64 = self.conn.query_row(count_sql, [], |r| r.get(0))?;
                entries.push(ParquetFileManifestEntry {
                    file: file_name.to_owned(),
                    rel_path: format!("{generation_id}/{file_name}"),
                    rows: usize::try_from(rows_i64.max(0)).unwrap_or(0),
                    bytes: meta.len(),
                    sha256,
                });
            }
            Ok(ParquetExportManifest {
                schema_version: 2,
                generation_id: generation_id.clone(),
                generation_dir: generation_id.clone(),
                exported_at_ms: now_ms,
                files: entries,
            })
        })();
        let manifest = match manifest_res {
            Ok(m) => m,
            Err(err) => {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(err);
            }
        };

        if let Err(err) = fs::rename(&staging_dir, &gen_dir) {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err).with_context(|| {
                format!(
                    "publish immutable parquet generation dir {}",
                    gen_dir.display()
                )
            });
        }

        let manifest_dest = dir.join("manifest.json");
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
        if let Err(err) = store::write_atomic(&manifest_dest, &manifest_bytes) {
            let _ = fs::remove_dir_all(&gen_dir);
            return Err(err)
                .with_context(|| format!("atomically update {}", manifest_dest.display()));
        }

        self.refresh_parquet_views(paths)?;
        cleanup_old_parquet_generations(&dir, &generation_id, prev_generation.as_deref());
        Ok(())
    }
    pub(crate) fn read_parquet_manifest(
        paths: &WorkspacePaths,
    ) -> Result<Option<ParquetExportManifest>> {
        let p = paths.lake_parquet_dir().join("manifest.json");
        if !p.exists() {
            return Ok(None);
        }
        let bytes = fs::read(&p).with_context(|| format!("read {}", p.display()))?;
        let parsed: ParquetExportManifest =
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", p.display()))?;
        Ok(Some(parsed))
    }
}

pub(super) fn cleanup_stale_parquet_staging_dirs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if (name_str.starts_with(".staging-") || name_str.starts_with(".manifest.json.tmp"))
            && entry.path().is_dir()
        {
            let _ = fs::remove_dir_all(entry.path());
        } else if name_str.starts_with(".manifest.") && entry.path().is_file() {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(super) fn cleanup_old_parquet_generations(
    dir: &Path,
    current_gen: &str,
    prev_gen: Option<&str>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if path.is_dir() && name_str.starts_with("gen-") {
            if name_str != current_gen && prev_gen != Some(name_str.as_ref()) {
                let _ = fs::remove_dir_all(&path);
            }
        } else if path.is_file()
            && matches!(
                name_str.as_ref(),
                "companies.parquet"
                    | "facts_annual.parquet"
                    | "facts_ttm.parquet"
                    | "prices_daily.parquet"
            )
        {
            // Remove legacy flat files once immutable generation + manifest.json is live.
            let _ = fs::remove_file(&path);
        }
    }
}

pub(super) fn file_sha256_hex(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}
