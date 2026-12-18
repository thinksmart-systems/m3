use super::*;

pub(super) fn require_object_or_empty(
    value: Option<&Value>,
) -> std::result::Result<&Map<String, Value>, JsonRpcError> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    match value {
        None | Some(Value::Null) => Ok(EMPTY.get_or_init(Map::new)),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err(JsonRpcError::invalid_params(
            "tools/call `arguments` must be an object",
        )),
    }
}

pub(super) fn reject_unknown_keys(
    map: &Map<String, Value>,
    allowed: &[&str],
) -> std::result::Result<(), JsonRpcError> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(JsonRpcError::invalid_params(format!(
                "unexpected argument `{key}`"
            )));
        }
    }
    Ok(())
}

pub(super) fn require_non_empty_string(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<String, JsonRpcError> {
    let raw = map
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            JsonRpcError::invalid_params(format!("argument `{key}` must be a non-empty string"))
        })?;
    Ok(raw.to_owned())
}

pub(super) fn optional_trimmed_string(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<String>, JsonRpcError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
        }
        Some(_) => Err(JsonRpcError::invalid_params(format!(
            "argument `{key}` must be a string"
        ))),
    }
}

pub(super) fn optional_bool(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<bool>, JsonRpcError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(v)) => Ok(Some(*v)),
        Some(_) => Err(JsonRpcError::invalid_params(format!(
            "argument `{key}` must be a boolean"
        ))),
    }
}

pub(super) fn optional_usize_range(
    map: &Map<String, Value>,
    key: &str,
    min: usize,
    max: usize,
) -> std::result::Result<Option<usize>, JsonRpcError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(raw_u64) = val.as_u64() else {
        return Err(JsonRpcError::invalid_params(format!(
            "argument `{key}` must be an integer between {min} and {max}"
        )));
    };
    let parsed = usize::try_from(raw_u64).map_err(|_| {
        JsonRpcError::invalid_params(format!(
            "argument `{key}` must be an integer between {min} and {max}"
        ))
    })?;
    if parsed < min || parsed > max {
        return Err(JsonRpcError::invalid_params(format!(
            "argument `{key}` must be between {min} and {max}, got {parsed}"
        )));
    }
    Ok(Some(parsed))
}

pub(super) fn optional_decimal_range(
    map: &Map<String, Value>,
    key: &str,
    min_i64: i64,
    max_i64: i64,
) -> std::result::Result<Option<Decimal>, JsonRpcError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let token = match val {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => {
            return Err(JsonRpcError::invalid_params(format!(
                "argument `{key}` must be a number"
            )));
        }
    };
    let parsed = parse_decimal_token(&token).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid `{key}` decimal value: {err}"))
    })?;
    let min = Decimal::from(min_i64);
    let max = Decimal::from(max_i64);
    if parsed < min || parsed > max {
        return Err(JsonRpcError::invalid_params(format!(
            "argument `{key}` must be between {min} and {max}, got {parsed}"
        )));
    }
    Ok(Some(parsed))
}

pub(super) fn optional_briefing_period(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<BriefingPeriod>, JsonRpcError> {
    match optional_trimmed_string(map, key)? {
        None => Ok(None),
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "daily" => Ok(Some(BriefingPeriod::Daily)),
            "weekly" => Ok(Some(BriefingPeriod::Weekly)),
            _ => Err(JsonRpcError::invalid_params(format!(
                "invalid `{key}`: expected `daily` or `weekly`, got `{raw}`"
            ))),
        },
    }
}

pub(super) fn parse_mcp_triage_verdict(
    raw: &str,
) -> std::result::Result<TriageVerdict, JsonRpcError> {
    serde_json::from_value(json!(raw.trim().to_ascii_lowercase()))
        .map_err(|e| JsonRpcError::invalid_params(format!("invalid `verdict`: {e}")))
}

pub(super) fn parse_mcp_alan_scope(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<AlanScope, JsonRpcError> {
    let raw = require_non_empty_string(map, key)?;
    parse_alan_scope(&raw).map_err(|err| JsonRpcError::invalid_params(format!("{err:#}")))
}

pub(super) fn parse_mcp_feynman_scope(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<FeynmanScope, JsonRpcError> {
    let parsed = parse_mcp_alan_scope(map, key)?;
    match parsed {
        AlanScope::Company(ticker) => Ok(FeynmanScope::Company { ticker }),
        AlanScope::Industry(slug) => Ok(FeynmanScope::Industry { slug }),
        _ => Err(JsonRpcError::invalid_params(
            "feynman scope must be `company:TICKER` or `industry:SLUG`",
        )),
    }
}

pub(super) fn optional_string_allow_empty(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<String>, JsonRpcError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => Ok(Some(raw.clone())),
        Some(_) => Err(JsonRpcError::invalid_params(format!(
            "argument `{key}` must be a string"
        ))),
    }
}

pub(super) fn optional_app_timeout_secs(
    map: &Map<String, Value>,
) -> std::result::Result<u64, JsonRpcError> {
    Ok(
        optional_usize_range(map, "timeout_secs", 1, MAX_APP_TIMEOUT_SECS)?
            .map(|s| s as u64)
            .unwrap_or(app_control::DEFAULT_APP_CONTROL_TIMEOUT.as_secs()),
    )
}

pub(super) fn optional_decimal_any(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<Decimal>, JsonRpcError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let token = match val {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => {
            return Err(JsonRpcError::invalid_params(format!(
                "argument `{key}` must be a number or decimal string"
            )));
        }
    };
    let parsed = parse_decimal_token(&token).map_err(|err| {
        JsonRpcError::invalid_params(format!("invalid `{key}` decimal value: {err}"))
    })?;
    Ok(Some(parsed))
}

pub(super) fn required_usize_index(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<usize, JsonRpcError> {
    let val = map.get(key).ok_or_else(|| {
        JsonRpcError::invalid_params(format!(
            "argument `{key}` is required as a non-negative integer"
        ))
    })?;
    let raw_u64 = val.as_u64().ok_or_else(|| {
        JsonRpcError::invalid_params(format!("argument `{key}` must be a non-negative integer"))
    })?;
    usize::try_from(raw_u64)
        .map_err(|_| JsonRpcError::invalid_params(format!("argument `{key}` integer out of range")))
}

pub(super) fn required_string_array(
    map: &Map<String, Value>,
    key: &str,
) -> std::result::Result<Vec<String>, JsonRpcError> {
    let arr = map.get(key).and_then(Value::as_array).ok_or_else(|| {
        JsonRpcError::invalid_params(format!("argument `{key}` must be an array of strings"))
    })?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().ok_or_else(|| {
            JsonRpcError::invalid_params(format!("every element of `{key}` must be a string"))
        })?;
        out.push(s.to_owned());
    }
    Ok(out)
}
