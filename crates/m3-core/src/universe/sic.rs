use super::sec_staging::*;
use super::*;

pub(super) fn read_zip_entry_bounded<R: Read>(
    entry: R,
    claimed_size: u64,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, String> {
    if claimed_size > max_bytes {
        return Err(format!(
            "{label}: zip uncompressed size {claimed_size} exceeds {max_bytes} byte limit"
        ));
    }
    let reserve = usize::try_from(claimed_size)
        .unwrap_or(0)
        .min(4 * 1024 * 1024);
    let mut buf = Vec::with_capacity(reserve);
    entry
        .take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{label}: zip deflate failed: {e}"))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "{label}: zip stream exceeded {max_bytes} byte limit"
        ));
    }
    Ok(buf)
}

pub(super) fn merge_fallback_sic(
    target: &mut HashMap<String, SicInfo>,
    fallback: &HashMap<String, SicInfo>,
) -> usize {
    let mut merged = 0usize;
    for (cik, info) in fallback {
        let should_insert = match target.get(cik) {
            None => info.sic.is_some() || info.sic_description.is_some(),
            Some(existing) => existing.sic.is_none() && info.sic.is_some(),
        };
        if should_insert {
            target.insert(cik.clone(), info.clone());
            merged += 1;
        }
    }
    merged
}

#[cfg(test)]
pub(super) fn merge_and_persist_sic_map(
    sic_cache_path: &Path,
    mut map: HashMap<String, SicInfo>,
    prev_sic_map: &HashMap<String, SicInfo>,
    force_persist: bool,
) -> Result<(HashMap<String, SicInfo>, usize)> {
    let merged = merge_fallback_sic(&mut map, prev_sic_map);
    if force_persist || merged > 0 {
        store::write_json_atomic(sic_cache_path, &map)
            .with_context(|| format!("persist SEC SIC cache to {}", sic_cache_path.display()))?;
    }
    Ok((map, merged))
}

pub(super) struct SicLoadOutcome {
    pub(super) map: HashMap<String, SicInfo>,
    pub(super) downloaded: bool,
    pub(super) watermark: Option<SyncWatermark>,
    pub(super) warning: Option<String>,
    pub(super) staged_submissions: StagedSecFetch,
}

#[cfg_attr(not(test), allow(dead_code))]
#[allow(clippy::too_many_arguments)]
pub(super) fn load_or_fetch_sic_map_with_url(
    sub_url: &str,
    sub_zip_path: &Path,
    sic_cache_path: &Path,
    client: &Client,
    cached_wm: Option<&SyncWatermark>,
    listed_ciks: &HashSet<String>,
    expected_sic_ciks: &HashSet<String>,
    prev_sic_map: &HashMap<String, SicInfo>,
    tickers_downloaded: bool,
    now_ms: u64,
) -> Result<SicLoadOutcome> {
    load_or_fetch_sic_map_with_url_and_progress(
        sub_url,
        sub_zip_path,
        sic_cache_path,
        client,
        cached_wm,
        listed_ciks,
        expected_sic_ciks,
        prev_sic_map,
        tickers_downloaded,
        now_ms,
        &mut |_, _| {},
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn load_or_fetch_sic_map_with_url_and_progress(
    sub_url: &str,
    sub_zip_path: &Path,
    sic_cache_path: &Path,
    client: &Client,
    cached_wm: Option<&SyncWatermark>,
    listed_ciks: &HashSet<String>,
    expected_sic_ciks: &HashSet<String>,
    prev_sic_map: &HashMap<String, SicInfo>,
    tickers_downloaded: bool,
    now_ms: u64,
    on_bytes: &mut dyn FnMut(u64, Option<u64>),
) -> Result<SicLoadOutcome> {
    let sub_cursor_ok = cached_wm
        .and_then(|w| w.cursor.as_deref())
        .is_some_and(|c| c.starts_with("len=") && verify_file_integrity_cursor(sub_zip_path, c));
    let sub_zip_valid = sub_zip_path.is_file() && sub_cursor_ok && is_valid_zip_file(sub_zip_path);

    let load_cached = || -> Option<HashMap<String, SicInfo>> {
        if sic_cache_path.is_file()
            && let Ok(cached) = store::read_json::<HashMap<String, SicInfo>>(sic_cache_path)
            && !cached.is_empty()
        {
            Some(cached)
        } else {
            None
        }
    };

    let merge_only = |mut map: HashMap<String, SicInfo>| -> (HashMap<String, SicInfo>, usize) {
        let merged = merge_fallback_sic(&mut map, prev_sic_map);
        (map, merged)
    };

    let validated_sic_map: std::cell::RefCell<Option<HashMap<String, SicInfo>>> =
        std::cell::RefCell::new(None);
    let make_outcome = |map: HashMap<String, SicInfo>,
                        downloaded: bool,
                        watermark: Option<SyncWatermark>,
                        warning: Option<String>,
                        staged_submissions: StagedSecFetch|
     -> SicLoadOutcome {
        SicLoadOutcome {
            map,
            downloaded,
            watermark,
            warning,
            staged_submissions,
        }
    };

    match fetch_sec_file_staged_with_progress(
        client,
        &ConditionalFetchSpec {
            url: sub_url,
            dest_path: sub_zip_path,
            watermark_key: WM_SUBMISSIONS_ZIP,
            cached_wm,
            now_ms,
            force_download: !sub_zip_valid,
            record_integrity_cursor: true,
        },
        |tmp_path| {
            validate_zip_file(tmp_path)?;
            let extracted = extract_sic_from_submissions_zip(tmp_path, listed_ciks)?;
            ensure!(
                !extracted.is_empty(),
                "downloaded submissions.zip yielded zero SIC entries"
            );
            if !expected_sic_ciks.is_empty() {
                let covered = expected_sic_ciks
                    .iter()
                    .filter(|cik| extracted.get(*cik).and_then(|s| s.sic).is_some())
                    .count();
                ensure!(
                    covered * 100 >= expected_sic_ciks.len() * 95,
                    "downloaded submissions.zip only covered {covered}/{} previously classified active issuers (<95%)",
                    expected_sic_ciks.len()
                );
            }
            *validated_sic_map.borrow_mut() = Some(extracted);
            Ok(())
        },
        on_bytes,
    ) {
        Ok(StagedSecFetch::NotModified) => {
            if !tickers_downloaded
                && let Some(cached) = load_cached()
                && expected_sic_ciks
                    .iter()
                    .all(|cik| cached.get(cik).and_then(|s| s.sic).is_some())
            {
                let (merged_map, merged_cnt) = merge_only(cached);
                let warn = (merged_cnt > 0).then(|| {
                    format!("SEC SIC 缓存缺失 {merged_cnt} 条记录，已从 DuckDB 历史分类补全")
                });
                return Ok(make_outcome(
                    merged_map,
                    false,
                    None,
                    warn,
                    StagedSecFetch::NotModified,
                ));
            }
            match extract_sic_from_submissions_zip(sub_zip_path, listed_ciks) {
                Ok(extracted) if !extracted.is_empty() => {
                    let (merged_map, merged_cnt) = merge_only(extracted);
                    let warn = (merged_cnt > 0).then(|| {
                        format!(
                            "SEC submissions.zip 缺失 {merged_cnt} 条已知 SIC 分类，已保留 DuckDB 历史分类"
                        )
                    });
                    Ok(make_outcome(
                        merged_map,
                        false,
                        None,
                        warn,
                        StagedSecFetch::NotModified,
                    ))
                }
                Ok(_) => {
                    if let Some(cached) = load_cached() {
                        let (merged_map, _) = merge_only(cached);
                        return Ok(make_outcome(
                            merged_map,
                            false,
                            None,
                            Some("SEC submissions.zip 未提取到新 SIC 分类，已保留本地 SIC 缓存与历史分类".to_owned()),
                            StagedSecFetch::Unavailable,
                        ));
                    }
                    let (merged_map, _) = merge_only(HashMap::new());
                    let msg = if merged_map.is_empty() {
                        "SEC submissions.zip 未提取到任何 SIC 分类，未分类公司将排除出方案 1 质量池"
                            .to_owned()
                    } else {
                        "SEC submissions.zip 未提取到新 SIC 分类，已保留 DuckDB 已验证 SIC 分类"
                            .to_owned()
                    };
                    Ok(make_outcome(
                        merged_map,
                        false,
                        None,
                        Some(msg),
                        StagedSecFetch::Unavailable,
                    ))
                }
                Err(err) => {
                    if let Some(cached) = load_cached() {
                        let (merged_map, _) = merge_only(cached);
                        return Ok(make_outcome(
                            merged_map,
                            false,
                            None,
                            Some(format!(
                                "读取本地 SEC submissions.zip 提取 SIC 失败，已回退本地缓存与历史分类: {err:#}"
                            )),
                            StagedSecFetch::Unavailable,
                        ));
                    }
                    let (merged_map, _) = merge_only(HashMap::new());
                    let msg = if merged_map.is_empty() {
                        format!(
                            "读取本地 SEC submissions.zip 提取 SIC 失败（未分类公司将排除出方案 1 质量池）: {err:#}"
                        )
                    } else {
                        format!(
                            "读取本地 SEC submissions.zip 提取 SIC 失败，已保留 DuckDB 已验证 SIC 分类: {err:#}"
                        )
                    };
                    Ok(make_outcome(
                        merged_map,
                        false,
                        None,
                        Some(msg),
                        StagedSecFetch::Unavailable,
                    ))
                }
            }
        }
        Ok(staged @ StagedSecFetch::Downloaded { .. }) => {
            let wm = match &staged {
                StagedSecFetch::Downloaded { watermark, .. } => watermark.clone(),
                StagedSecFetch::NotModified | StagedSecFetch::Unavailable => unreachable!(),
            };
            if let Some(extracted) = validated_sic_map.into_inner()
                && !extracted.is_empty()
            {
                let (merged_map, merged_cnt) = merge_only(extracted);
                let warn = (merged_cnt > 0).then(|| {
                    format!(
                        "SEC submissions.zip 缺失 {merged_cnt} 条历史 SIC 分类，已合并保留 DuckDB 已验证分类"
                    )
                });
                return Ok(make_outcome(merged_map, true, Some(wm), warn, staged));
            }
            let staged_sub_path = staged.active_path(sub_zip_path);
            match extract_sic_from_submissions_zip(staged_sub_path, listed_ciks) {
                Ok(extracted) if !extracted.is_empty() => {
                    let (merged_map, merged_cnt) = merge_only(extracted);
                    let warn = (merged_cnt > 0).then(|| {
                        format!(
                            "SEC submissions.zip 缺失 {merged_cnt} 条历史 SIC 分类，已合并保留 DuckDB 已验证分类"
                        )
                    });
                    Ok(make_outcome(merged_map, true, Some(wm), warn, staged))
                }
                Ok(_) => {
                    if let Some(cached) = load_cached() {
                        let (merged_map, _) = merge_only(cached);
                        return Ok(make_outcome(
                            merged_map,
                            false,
                            None,
                            Some("SEC submissions.zip 解析结果为空，已回退本地 SIC 缓存与历史分类（未提交新 watermark）".to_owned()),
                            StagedSecFetch::Unavailable,
                        ));
                    }
                    let (merged_map, _) = merge_only(HashMap::new());
                    Ok(make_outcome(
                        merged_map,
                        false,
                        None,
                        Some(
                            "SEC submissions.zip 解析结果为空，已保留已有 SIC 分类（未分类公司将排除出方案 1 质量池）"
                                .to_owned(),
                        ),
                        StagedSecFetch::Unavailable,
                    ))
                }
                Err(err) => {
                    if let Some(cached) = load_cached() {
                        let (merged_map, _) = merge_only(cached);
                        return Ok(make_outcome(
                            merged_map,
                            false,
                            None,
                            Some(format!(
                                "SEC submissions.zip 提取 SIC 失败，已回退本地缓存与历史分类: {err:#}"
                            )),
                            StagedSecFetch::Unavailable,
                        ));
                    }
                    let (merged_map, _) = merge_only(HashMap::new());
                    Ok(make_outcome(
                        merged_map,
                        false,
                        None,
                        Some(format!(
                            "SEC submissions.zip 提取 SIC 失败，已保留 DuckDB 历史 SIC 分类: {err:#}"
                        )),
                        StagedSecFetch::Unavailable,
                    ))
                }
            }
        }
        Ok(StagedSecFetch::Unavailable) => {
            let (merged_map, _) = merge_only(load_cached().unwrap_or_default());
            Ok(make_outcome(
                merged_map,
                false,
                None,
                None,
                StagedSecFetch::Unavailable,
            ))
        }
        Err(err) => {
            let fallback_staged = if sub_zip_valid {
                StagedSecFetch::NotModified
            } else {
                StagedSecFetch::Unavailable
            };
            if let Some(cached) = load_cached() {
                let (merged_map, _) = merge_only(cached);
                return Ok(make_outcome(
                    merged_map,
                    false,
                    None,
                    Some(format!(
                        "SEC submissions.zip 同步失败，已回退本地 SIC 缓存与历史分类: {err:#}"
                    )),
                    fallback_staged,
                ));
            }
            if sub_zip_valid
                && let Ok(extracted) = extract_sic_from_submissions_zip(sub_zip_path, listed_ciks)
                && !extracted.is_empty()
            {
                let (merged_map, _) = merge_only(extracted);
                return Ok(make_outcome(
                    merged_map,
                    false,
                    None,
                    Some(format!(
                        "SEC submissions.zip 下载失败，已回退本地历史 submissions.zip: {err:#}"
                    )),
                    StagedSecFetch::NotModified,
                ));
            }
            let (merged_map, _) = merge_only(HashMap::new());
            let msg = if merged_map.is_empty() {
                format!(
                    "SEC submissions.zip 不可用且无本地 SIC 缓存，受影响公司将标记 UNCLASSIFIED_SIC 并排除出方案 1 质量池: {err:#}"
                )
            } else {
                format!(
                    "SEC submissions.zip 不可用，已从 DuckDB 保留 {} 条已验证 SIC 分类: {err:#}",
                    merged_map.len()
                )
            };
            Ok(make_outcome(
                merged_map,
                false,
                None,
                Some(msg),
                StagedSecFetch::Unavailable,
            ))
        }
    }
}

pub(crate) fn extract_sic_from_submissions_zip(
    zip_path: &Path,
    listed_ciks: &HashSet<String>,
) -> Result<HashMap<String, SicInfo>> {
    let file = File::open(zip_path).with_context(|| format!("open {}", zip_path.display()))?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .with_context(|| format!("open submissions zip {}", zip_path.display()))?;

    let mut matched_indices: Vec<(usize, String)> = Vec::new();
    for idx in 0..archive.len() {
        let Some(Ok(name)) = archive.name_for_index(idx) else {
            continue;
        };
        if let Some(cik) = match_cik_json_entry(&name)
            && listed_ciks.contains(&cik)
        {
            matched_indices.push((idx, cik));
        }
    }

    let mut out = HashMap::with_capacity(matched_indices.len());
    let mut buffers: Vec<(String, Vec<u8>)> = Vec::with_capacity(CHUNK_SIZE);
    let mut batch_bytes: usize = 0;

    let mut corrupt_entries = 0usize;
    let mut first_corrupt_err: Option<String> = None;

    let flush_sic_batch = |batch: &mut Vec<(String, Vec<u8>)>,
                           out: &mut HashMap<String, SicInfo>,
                           corrupt_entries: &mut usize,
                           first_corrupt_err: &mut Option<String>| {
        if batch.is_empty() {
            return;
        }
        let items = std::mem::take(batch);
        let parsed: Vec<(String, std::result::Result<Option<SicInfo>, String>)> = items
            .into_par_iter()
            .map(|(cik, bytes)| {
                let res =
                    parse_submission_sic_bytes_checked(&bytes).map_err(|e| format!("{cik}: {e}"));
                (cik, res)
            })
            .collect();
        for (cik, res) in parsed {
            match res {
                Ok(Some(info)) => {
                    out.insert(cik, info);
                }
                Ok(None) => {}
                Err(err) => {
                    *corrupt_entries += 1;
                    if first_corrupt_err.is_none() {
                        *first_corrupt_err = Some(err);
                    }
                }
            }
        }
    };

    for (idx, cik) in matched_indices {
        let mut entry = match archive.by_index(idx) {
            Ok(e) => e,
            Err(err) => {
                corrupt_entries += 1;
                if first_corrupt_err.is_none() {
                    first_corrupt_err = Some(format!("{cik}: {err}"));
                }
                continue;
            }
        };
        let claimed = entry.size();
        let buf =
            match read_zip_entry_bounded(&mut entry, claimed, MAX_SUBMISSION_ENTRY_BYTES, &cik) {
                Ok(b) => b,
                Err(err) => {
                    corrupt_entries += 1;
                    if first_corrupt_err.is_none() {
                        first_corrupt_err = Some(err);
                    }
                    continue;
                }
            };
        batch_bytes += buf.len();
        buffers.push((cik, buf));
        if buffers.len() >= CHUNK_SIZE || batch_bytes >= MAX_ZIP_BATCH_BYTES {
            flush_sic_batch(
                &mut buffers,
                &mut out,
                &mut corrupt_entries,
                &mut first_corrupt_err,
            );
            batch_bytes = 0;
        }
    }
    flush_sic_batch(
        &mut buffers,
        &mut out,
        &mut corrupt_entries,
        &mut first_corrupt_err,
    );
    ensure!(
        corrupt_entries == 0,
        "submissions.zip failed decompression or JSON decode on {corrupt_entries} entries ({})",
        first_corrupt_err.as_deref().unwrap_or("unknown error")
    );
    Ok(out)
}

#[cfg(test)]
pub(crate) fn parse_submission_sic_bytes(bytes: &[u8]) -> Option<SicInfo> {
    parse_submission_sic_bytes_checked(bytes).ok().flatten()
}

pub(super) fn parse_submission_sic_bytes_checked(
    bytes: &[u8],
) -> std::result::Result<Option<SicInfo>, String> {
    #[derive(Deserialize)]
    struct SubmissionMeta {
        #[serde(default)]
        sic: Option<serde_json::Value>,
        #[serde(default, rename = "sicDescription")]
        sic_description: Option<String>,
    }

    let meta: SubmissionMeta =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid submission JSON: {e}"))?;
    let sic = meta.sic.as_ref().and_then(|v| {
        if let Some(n) = v.as_u64() {
            u32::try_from(n).ok().filter(|s| *s > 0 && *s <= 9999)
        } else if let Some(s) = v.as_str() {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                trimmed.parse::<u32>().ok().filter(|n| *n > 0 && *n <= 9999)
            }
        } else {
            None
        }
    });
    let sic_description = meta
        .sic_description
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    if sic.is_none() && sic_description.is_none() {
        return Ok(None);
    }
    Ok(Some(SicInfo {
        sic,
        sic_description,
    }))
}

pub fn is_financial_sic(sic: Option<u32>) -> bool {
    sic.is_some_and(|s| (6000..=6799).contains(&s))
}
