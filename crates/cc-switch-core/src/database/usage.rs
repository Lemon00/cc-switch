//! 使用统计数据访问
//!
//! 提供使用量数据的聚合查询功能

use crate::database::sql_helpers::{
    fresh_input_sql, real_total_tokens_sql, INPUT_TOKEN_SEMANTICS_FRESH,
    INPUT_TOKEN_SEMANTICS_LEGACY, INPUT_TOKEN_SEMANTICS_TOTAL,
};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::pricing::ModelPricing;
use chrono::{Local, NaiveDate, TimeZone, Timelike};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
use std::collections::{HashMap, VecDeque};
use std::str::FromStr;
use std::sync::LazyLock;

mod attribution;
pub(crate) use attribution::agy_usage_key;

/// 使用量汇总
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub total_requests: u64,
    pub total_cost: String,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_creation_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub success_rate: f32,
    /// input + output + cache_creation + cache_read — the total tokens
    /// actually processed by the model (including cache hits). Used as the
    /// headline "real consumption" number in the usage hero.
    pub real_total_tokens: u64,
    /// cache_read / (input + cache_creation + cache_read). Range 0.0–1.0.
    /// Reported as a fraction; multiply by 100 in UI for percentage display.
    pub cache_hit_rate: f64,
}

/// Per-app-type usage summary used by the dashboard breakdown rail.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummaryByApp {
    pub app_type: String,
    pub summary: UsageSummary,
}

/// Helper: compute (real_total, hit_rate) from the four token counters.
/// All inputs must already be cache-normalized (i.e. input excludes cache).
fn derive_real_total_and_hit_rate(
    fresh_input: u64,
    output: u64,
    cache_creation: u64,
    cache_read: u64,
) -> (u64, f64) {
    let cacheable_input =
        u128::from(fresh_input) + u128::from(cache_creation) + u128::from(cache_read);
    let real_total = u64::try_from(cacheable_input + u128::from(output)).unwrap_or(u64::MAX);
    let hit_rate = if cacheable_input > 0 {
        cache_read as f64 / cacheable_input as f64
    } else {
        0.0
    };
    (real_total, hit_rate)
}

/// 汇总查询的一行（请求数、花费、四类 Token、成功数）转成 [`UsageSummary`]。
/// 列顺序须与 `get_usage_summary` / `get_session_usage_summary` 的 SELECT 一致。
fn usage_summary_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UsageSummary> {
    let total_requests: u64 = row.get(0)?;
    let total_cost: f64 = row.get(1)?;
    let total_input_tokens: u64 = row.get(2)?;
    let total_output_tokens: u64 = row.get(3)?;
    let total_cache_creation_tokens: u64 = row.get(4)?;
    let total_cache_read_tokens: u64 = row.get(5)?;
    let success_count: i64 = row.get(6)?;

    let success_rate = if total_requests > 0 {
        (success_count as f32 / total_requests as f32) * 100.0
    } else {
        0.0
    };

    let (real_total_tokens, cache_hit_rate) = derive_real_total_and_hit_rate(
        total_input_tokens,
        total_output_tokens,
        total_cache_creation_tokens,
        total_cache_read_tokens,
    );

    Ok(UsageSummary {
        total_requests,
        total_cost: format!("{total_cost:.6}"),
        total_input_tokens,
        total_output_tokens,
        total_cache_creation_tokens,
        total_cache_read_tokens,
        success_rate,
        real_total_tokens,
        cache_hit_rate,
    })
}

/// 每日统计
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyStats {
    pub date: String,
    pub request_count: u64,
    pub total_cost: String,
    pub total_tokens: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cache_creation_tokens: u64,
    pub total_cache_read_tokens: u64,
}

/// Provider 统计
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStats {
    pub provider_id: String,
    pub app_type: String,
    pub provider_name: String,
    pub request_count: u64,
    /// 真实消耗 Tokens（新增输入 + 输出 + 缓存写入 + 缓存命中），与指标卡同口径。
    pub total_tokens: u64,
    pub total_cost: String,
    pub success_rate: f32,
    pub avg_latency_ms: u64,
    /// 速度的分子：满足条件（有首字、输出 >= 100 token、耗时 > 首字）的明细请求的输出 token 之和。
    /// 汇总速度 = speed_output_tokens / (speed_generation_ms / 1000)，不是逐条平均。
    /// 日汇总（rollup）没有逐条计时，不计入。
    pub speed_output_tokens: u64,
    /// 速度的分母：同一批请求的 (latency_ms - first_token_ms) 之和，单位毫秒。
    pub speed_generation_ms: u64,
    /// 估算速度的分子：会话日志导入的请求里，有估算耗时、输出 >= 200 token 的那些的输出之和。
    /// 和上面那组分开累计：估算的耗时含首字等待，口径不同，不能加在一起。
    pub est_speed_output_tokens: u64,
    /// 估算速度的分母：同一批请求的 latency_ms 之和，单位毫秒。
    pub est_speed_duration_ms: u64,
    /// 首字时间中位数（毫秒）：经路由服务、成功的流式明细请求；没有这样的请求时为 None。
    pub first_token_median_ms: Option<u64>,
    /// 估算首字中位数（毫秒）：会话日志导入、按时间戳推出了首字的明细请求。
    /// 和上面分开：口径不同，界面上只在没有精确值时显示，带 ≈。
    pub est_first_token_median_ms: Option<u64>,
}

/// 计速度的门槛：输出少于这个数的请求（工具调用这类）不算速度，避免 0.1 秒回 15 个 token 算出离谱的数。
pub const SPEED_MIN_OUTPUT_TOKENS: i64 = 100;

/// 生成窗口（耗时 − 首字）短于这个毫秒数时不算速度：中转站缓冲后一次性吐出、
/// 或短回复整段落在同一个网络包里，算出来的是传输突发而不是生成速度。
pub const SPEED_MIN_GENERATION_MS: i64 = 100;

/// 速度上限（tok/s）：超过该值的样本属于整包突发或异常计时（如整段工具调用末帧一次吐出），
/// 不应计入速度或拉高汇总。
pub const SPEED_MAX_TPS: i64 = 10_000;

/// 明细行能不能计速度的 SQL 条件（和前端 `isSpeedEligible` 同口径）。会话日志导入的行
/// 也可能有首字（按时间戳推出来的），所以先按来源分开，不能只看有没有首字。
fn speed_eligible_sql(alias: &str) -> String {
    let data_source = data_source_expr(alias);
    format!(
        "{data_source} = 'proxy' \
         AND {alias}.status_code >= 200 AND {alias}.status_code < 300 \
         AND {alias}.first_token_ms IS NOT NULL \
         AND {alias}.first_token_ms >= 0 \
         AND {alias}.output_tokens >= {SPEED_MIN_OUTPUT_TOKENS} \
         AND ({alias}.latency_ms - {alias}.first_token_ms) >= {SPEED_MIN_GENERATION_MS} \
         AND {alias}.output_tokens * 1000 <= {SPEED_MAX_TPS} * ({alias}.latency_ms - {alias}.first_token_ms)"
    )
}

/// 估算速度的输出门槛：估算的耗时含首字等待，输出越少首字占比越大、算出来越偏低，
/// 所以比精确口径的门槛高。实测 200–300 token 的请求比长请求低约四分之一，
/// 100–200 的低约四成；而 Codex 的请求只有四分之一超过 500，门槛再高大半行都是空的。
pub const SPEED_ESTIMATE_MIN_OUTPUT_TOKENS: i64 = 200;

/// 估算耗时短于这个毫秒数时不估速度：输出 200 token 以上却不到 1 秒，多半是起点取晚了。
pub const SPEED_ESTIMATE_MIN_DURATION_MS: i64 = 1000;

/// 明细行能不能估速度的 SQL 条件（和前端 `isSpeedEstimateEligible` 同口径）：
/// 会话日志导入的行，耗时是导入时按日志时间戳估的。估算速度仍按整段耗时算（含首字
/// 等待），不减推出来的首字：只有部分请求推得出首字，减了会让同一行里两种算法混在一起。
fn speed_estimate_eligible_sql(alias: &str) -> String {
    let data_source = data_source_expr(alias);
    format!(
        "{data_source} <> 'proxy' \
         AND {alias}.status_code >= 200 AND {alias}.status_code < 300 \
         AND {alias}.output_tokens >= {SPEED_ESTIMATE_MIN_OUTPUT_TOKENS} \
         AND {alias}.latency_ms >= {SPEED_ESTIMATE_MIN_DURATION_MS} \
         AND {alias}.output_tokens * 1000 <= {SPEED_MAX_TPS} * {alias}.latency_ms"
    )
}

/// 明细行能不能计首字时间的 SQL 条件：经路由服务、成功、有首字计时（流式请求）。
fn first_token_eligible_sql(alias: &str) -> String {
    let data_source = data_source_expr(alias);
    format!(
        "{data_source} = 'proxy' AND {alias}.first_token_ms IS NOT NULL \
         AND {alias}.status_code >= 200 AND {alias}.status_code < 300"
    )
}

/// 估算首字的 SQL 条件：会话日志导入、导入时按时间戳推出了首字的行。
/// 和路由的精确首字分开取中位数：估算的起点是上一条日志写盘的时刻，含客户端
/// 组装请求的时间，系统性偏高。
fn est_first_token_eligible_sql(alias: &str) -> String {
    let data_source = data_source_expr(alias);
    format!(
        "{data_source} <> 'proxy' AND {alias}.first_token_ms IS NOT NULL \
         AND {alias}.status_code >= 200 AND {alias}.status_code < 300"
    )
}

/// Grouping key expression for [`first_token_medians`].
/// `Pair` selects two columns separately and formats them into a reused scratch
/// buffer with `\u{1f}` instead of doing SQLite `|| char(31) ||` per row.
enum MedianKey<'a> {
    Single(&'a str),
    Pair(&'a str, &'a str),
}

/// Read exact and estimated samples together, then select each median in O(n).
/// SQL need not sort either population or scan the same detail rows twice.
/// Borrows the grouping key directly from SQLite and only allocates a `String`
/// the first time each distinct group is seen, avoiding tens of thousands of
/// per-row heap allocations on large request logs.
type MedianGroups = HashMap<String, u64>;
fn first_token_medians(
    conn: &Connection,
    key: MedianKey<'_>,
    from_sql: &str,
    detail_where: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<(MedianGroups, MedianGroups), AppError> {
    let connector = if detail_where.is_empty() {
        "WHERE"
    } else {
        "AND"
    };
    let exact = first_token_eligible_sql("l");
    let estimated = est_first_token_eligible_sql("l");
    let sql = match key {
        MedianKey::Single(col_sql) => format!(
            "SELECT {col_sql}, l.first_token_ms, ({exact}) {from_sql} {detail_where}
             {connector} (({exact}) OR ({estimated}))"
        ),
        MedianKey::Pair(col1_sql, col2_sql) => format!(
            "SELECT {col1_sql}, {col2_sql}, l.first_token_ms, ({exact}) {from_sql} {detail_where}
             {connector} (({exact}) OR ({estimated}))"
        ),
    };
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params)?;
    let mut exact_groups: HashMap<String, Vec<u64>> = HashMap::new();
    let mut estimated_groups: HashMap<String, Vec<u64>> = HashMap::new();
    let mut scratch = String::new();
    while let Some(row) = rows.next()? {
        let (group_key, ms, is_exact) = match key {
            MedianKey::Single(_) => {
                let k = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
                let ms = row.get::<_, i64>(1)?.max(0) as u64;
                let is_exact = row.get::<_, bool>(2)?;
                (k, ms, is_exact)
            }
            MedianKey::Pair(_, _) => {
                let part1 = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
                let part2 = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
                let ms = row.get::<_, i64>(2)?.max(0) as u64;
                let is_exact = row.get::<_, bool>(3)?;
                scratch.clear();
                scratch.push_str(part1);
                scratch.push('\u{1f}');
                scratch.push_str(part2);
                (scratch.as_str(), ms, is_exact)
            }
        };
        let groups = if is_exact {
            &mut exact_groups
        } else {
            &mut estimated_groups
        };
        if let Some(bucket) = groups.get_mut(group_key) {
            bucket.push(ms);
        } else {
            groups.insert(group_key.to_owned(), vec![ms]);
        }
    }
    let medians = |groups: HashMap<String, Vec<u64>>| {
        groups
            .into_iter()
            .map(|(key, mut values)| (key, select_median(&mut values)))
            .collect()
    };
    Ok((medians(exact_groups), medians(estimated_groups)))
}

fn select_median(values: &mut [u64]) -> u64 {
    let mid = values.len() / 2;
    let even = values.len() % 2 == 0;
    let (lower, middle, _) = values.select_nth_unstable(mid);
    if even {
        let low = *lower.iter().max().expect("nonempty lower half");
        low + (*middle - low) / 2
    } else {
        *middle
    }
}

/// 模型统计
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStats {
    pub model: String,
    pub request_count: u64,
    /// 真实消耗 Tokens（新增输入 + 输出 + 缓存写入 + 缓存命中），与指标卡同口径。
    pub total_tokens: u64,
    pub total_cost: String,
    pub avg_cost_per_request: String,
    pub success_rate: f32,
    /// 速度的分子分母，口径同 [`ProviderStats::speed_output_tokens`] 那四个字段。
    pub speed_output_tokens: u64,
    pub speed_generation_ms: u64,
    pub est_speed_output_tokens: u64,
    pub est_speed_duration_ms: u64,
    /// 首字时间中位数，口径同 [`ProviderStats`] 的那两个字段。
    pub first_token_median_ms: Option<u64>,
    pub est_first_token_median_ms: Option<u64>,
}

/// 请求日志过滤器
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogFilters {
    #[serde(default)]
    pub attempts: bool,
    pub app_type: Option<String>,
    pub provider_name: Option<String>,
    pub model: Option<String>,
    pub status_code: Option<u16>,
    /// 状态码类别（首位数字）：`Some(4)` 匹配 400–499；和 `status_code` 同时给时两个条件都要满足
    pub status_class: Option<u8>,
    pub start_date: Option<i64>,
    pub end_date: Option<i64>,
}

/// 分页请求日志响应
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaginatedLogs {
    pub data: Vec<RequestLogDetail>,
    pub total: u32,
    pub page: u32,
    pub page_size: u32,
}

/// 请求日志详情
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestLogDetail {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_decision: Option<crate::proxy::routing_decision::RoutingDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    pub request_id: String,
    pub provider_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    /// 会话用量行与代理用量唯一匹配时的供应商名（仅展示参考）。
    /// `provider_name` 始终是筛选/统计分组共用的规范名，筛选键不能使用本字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributed_provider_name: Option<String>,
    pub app_type: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_model: Option<String>,
    pub cost_multiplier: String,
    pub input_tokens: u32,
    #[serde(default)]
    pub fresh_input_tokens: u32,
    pub output_tokens: u32,
    pub cache_read_tokens: u32,
    pub cache_creation_tokens: u32,
    /// Internal storage semantics; omitted from the UI/API payload.
    #[serde(skip)]
    pub cache_creation_1h_tokens: u32,
    #[serde(skip)]
    pub input_token_semantics: i64,
    pub input_cost_usd: String,
    pub output_cost_usd: String,
    pub cache_read_cost_usd: String,
    pub cache_creation_cost_usd: String,
    pub total_cost_usd: String,
    pub is_streaming: bool,
    pub latency_ms: u64,
    pub first_token_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub status_code: u16,
    pub error_message: Option<String>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_source: Option<String>,
    /// 写入时实际用于计价的模型名。None = v11 前的历史行，"" = 未计价的错误行。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pricing_model: Option<String>,
}

/// 把 28 列的查询结果映射为 `RequestLogDetail`。
///
/// 调用方的 SELECT **必须**按以下顺序返回 28 列：
/// `request_id, provider_id, provider_name, app_type, model, request_model,
///  cost_multiplier, input_tokens, output_tokens, cache_read_tokens,
///  cache_creation_tokens, input_cost_usd, output_cost_usd, cache_read_cost_usd,
///  cache_creation_cost_usd, total_cost_usd, is_streaming, latency_ms,
///  first_token_ms, duration_ms, status_code, error_message, created_at,
///  data_source, pricing_model, input_token_semantics, cache_creation_1h_tokens, fresh_input_tokens`
///
/// 不需要 provider_name 时（如 backfill）SELECT `NULL AS provider_name` 占位即可。
fn row_to_request_log_detail(row: &rusqlite::Row<'_>) -> rusqlite::Result<RequestLogDetail> {
    Ok(RequestLogDetail {
        routing_decision: None,
        client_request_id: None,
        attempt_number: None,
        http_status: None,
        outcome: None,
        request_id: row.get(0)?,
        provider_id: row.get(1)?,
        provider_name: row.get(2)?,
        attributed_provider_name: None,
        app_type: row.get(3)?,
        model: row.get(4)?,
        request_model: row.get(5)?,
        cost_multiplier: row
            .get::<_, Option<String>>(6)?
            .unwrap_or_else(|| "1".to_string()),
        input_tokens: row.get::<_, u32>(7)?,
        output_tokens: row.get::<_, u32>(8)?,
        cache_read_tokens: row.get::<_, u32>(9)?,
        cache_creation_tokens: row.get::<_, u32>(10)?,
        input_cost_usd: row.get(11)?,
        output_cost_usd: row.get(12)?,
        cache_read_cost_usd: row.get(13)?,
        cache_creation_cost_usd: row.get(14)?,
        total_cost_usd: row.get(15)?,
        is_streaming: row.get::<_, i64>(16)? != 0,
        latency_ms: row.get::<_, u64>(17)?,
        first_token_ms: row.get::<_, Option<u64>>(18)?,
        duration_ms: row.get::<_, Option<u64>>(19)?,
        status_code: row.get::<_, u16>(20)?,
        error_message: row.get(21)?,
        created_at: row.get(22)?,
        data_source: row.get(23)?,
        pricing_model: row.get(24)?,
        input_token_semantics: row.get::<_, i64>(25)?,
        cache_creation_1h_tokens: row.get(26)?,
        fresh_input_tokens: row.get(27)?,
    })
}

/// SQL fragment: resolve provider_name with fallback for session-based entries.
/// Session logs use placeholder provider_ids (e.g., `_session`, `_<app>_session`)
/// that don't exist in the providers table — the CASE expression below is the
/// authoritative mapping from placeholder to readable name.
fn provider_name_coalesce(log_alias: &str, provider_alias: &str) -> String {
    format!(
        "COALESCE({provider_alias}.name, CASE {log_alias}.provider_id \
         WHEN '_session' THEN 'Claude (Session)' \
         WHEN '_codex_session' THEN 'Codex (Session)' \
         WHEN '_opencode_session' THEN 'OpenCode (Session)' \
         WHEN '_agy_session' THEN 'Antigravity (Session)' \
         WHEN '_dsh_session' THEN 'DeepSeek Harness (Session)' \
         WHEN '_dsh_account_session' THEN 'DeepSeek Harness (OAuth)' \
         ELSE {log_alias}.provider_id END)"
    )
}

pub const SESSION_PROXY_DEDUP_WINDOW_SECONDS: i64 = 10 * 60;

/// SQL 片段：把指定别名的 `data_source` 包成 COALESCE，NULL 视作 'proxy'。
///
/// 防御 schema v9 之前可能写入的 NULL data_source 行（见
/// `tests::create_legacy_nullable_logs_table`）。所有用到 data_source 的查询
/// 都应通过此 helper 生成片段，避免遗漏。
fn data_source_expr(log_alias: &str) -> String {
    format!("COALESCE({log_alias}.data_source, 'proxy')")
}

fn dedup_app_type_match_sql(left: &str, right: &str) -> String {
    format!("{left} = {right}")
}

pub(crate) fn supported_usage_apps_sql(column: &str) -> String {
    let apps = crate::app::AppType::all()
        .map(|app| format!("'{}'", app.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{column} IN ({apps})")
}

/// SQL 片段：把日志/汇总行 LEFT JOIN 到 providers 表以取得供应商名称。
/// `proxy_request_logs` 与 `usage_daily_rollups` 的 (provider_id, app_type)
/// 形状相同，两者皆可作为 `log_alias`。providers 主键即 (id, app_type)，
/// 连接至多 1:1，不会放大行数。
fn providers_join(log_alias: &str, provider_alias: &str) -> String {
    format!(
        "LEFT JOIN providers {provider_alias} \
         ON {log_alias}.provider_id = {provider_alias}.id \
         AND {log_alias}.app_type = {provider_alias}.app_type"
    )
}

/// SQL 标量表达式：行的「有效计价模型」—— pricing_model 非空优先，NULL/'' 回落
/// model。统计展示可合并同价的推理档位，原始请求仍保留此计价基准。
fn effective_model_sql(alias: &str) -> String {
    format!("COALESCE(NULLIF({alias}.pricing_model, ''), {alias}.model)")
}

/// 一条查询的 `WHERE` 条件和按 `?` 出现顺序绑定的参数，两者一起追加，顺序不会错开。
#[derive(Default)]
struct SqlWhere {
    conditions: Vec<String>,
    params: Vec<Box<dyn rusqlite::ToSql>>,
}

impl SqlWhere {
    fn push_condition(&mut self, condition: impl Into<String>) {
        self.conditions.push(condition.into());
    }

    fn push(&mut self, condition: impl Into<String>, param: impl rusqlite::ToSql + 'static) {
        self.conditions.push(condition.into());
        self.params.push(Box::new(param));
    }

    /// `WHERE a AND b`；没有条件时是空串。
    fn into_where(self) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        let clause = if self.conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", self.conditions.join(" AND "))
        };
        (clause, self.params)
    }

    /// 接在已有 `WHERE` 后面的 `AND a AND b`；没有条件时是空串。
    fn into_and(self) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        let clause = self
            .conditions
            .iter()
            .map(|c| format!("AND {c}"))
            .collect::<Vec<_>>()
            .join(" ");
        (clause, self.params)
    }
}

struct UsageFilter<'a> {
    app_type: Option<&'a str>,
    provider_name: Option<&'a str>,
    model: Option<&'a str>,
    pricing: OnceCell<PricingCatalog>,
}

impl UsageFilter<'_> {
    fn pricing(&self, conn: &Connection) -> Result<&PricingCatalog, AppError> {
        if self.pricing.get().is_none() {
            let _ = self.pricing.set(PricingCatalog::load(conn)?);
        }
        Ok(self.pricing.get().expect("loaded above"))
    }

    /// 追加筛选条件。传了 `provider_name` 时 FROM 里必须有 [`Self::join`]（或同样的
    /// `LEFT JOIN providers`），否则 `{provider_alias}.name` 无法解析。
    fn push_to(
        &self,
        conn: &Connection,
        conditions: &mut SqlWhere,
        log_alias: &str,
        provider_alias: &str,
    ) -> Result<(), AppError> {
        let column = format!("{log_alias}.app_type");
        conditions.push_condition(supported_usage_apps_sql(&column));
        if let Some(app_type) = self.app_type {
            conditions.push(format!("{column} = ?"), app_type.to_string());
        }
        if let Some(name) = self.provider_name {
            conditions.push(
                format!("{} = ?", provider_name_coalesce(log_alias, provider_alias)),
                name.to_string(),
            );
        }
        if let Some(model) = self.model {
            let expr = effective_model_sql(log_alias);
            let suffixes = merged_reasoning_suffixes_for_filter(self.pricing(conn)?, model)?;
            if suffixes.is_empty() {
                conditions.push(format!("{expr} = ?"), model.to_string());
            } else {
                let char_len = i64::try_from(model.chars().count()).unwrap_or(i64::MAX);
                let placeholders = vec!["?"; suffixes.len()].join(", ");
                conditions.push_condition(format!(
                    "({expr} = ? OR (SUBSTR({expr}, 1, ?) = ? AND LOWER(SUBSTR({expr}, ?)) IN ({placeholders})))"
                ));
                conditions.params.push(Box::new(model.to_string()));
                conditions.params.push(Box::new(char_len));
                conditions.params.push(Box::new(model.to_string()));
                conditions.params.push(Box::new(char_len.saturating_add(1)));
                for suffix in suffixes {
                    conditions.params.push(Box::new(suffix));
                }
            }
        }
        Ok(())
    }

    /// 只有按 Provider 筛选时才需要连 providers 表。
    fn join(&self, log_alias: &str, provider_alias: &str) -> String {
        if self.provider_name.is_some() {
            providers_join(log_alias, provider_alias)
        } else {
            String::new()
        }
    }

    /// 明细表 `l`（providers 别名 `p`）：跨源去重、时间范围、筛选。
    fn detail_where(
        &self,
        conn: &Connection,
        start_date: Option<i64>,
        end_date: Option<i64>,
    ) -> Result<SqlWhere, AppError> {
        let mut conditions = SqlWhere::default();
        conditions.push_condition(effective_usage_log_filter_for_range(
            conn, "l", start_date, end_date,
        )?);
        if let Some(start) = start_date {
            conditions.push("l.created_at >= ?", start);
        }
        if let Some(end) = end_date {
            conditions.push("l.created_at <= ?", end);
        }
        self.push_to(conn, &mut conditions, "l", "p")?;
        Ok(conditions)
    }

    /// 汇总表 `r`（providers 别名 `p2`）：只算被范围完整覆盖的本地自然日，再加筛选。
    fn rollup_where(
        &self,
        conn: &Connection,
        bounds: &RollupDateBounds,
    ) -> Result<SqlWhere, AppError> {
        let mut conditions = SqlWhere::default();
        push_rollup_date_filters(&mut conditions, "r.date", bounds);
        self.push_to(conn, &mut conditions, "r", "p2")?;
        Ok(conditions)
    }
}

/// 仅合并四项 token 单价完全一致且基础模型本身有明确价格的推理档位；
/// 缺失基础定价、或任意一项存在自定义差价时保持独立。
fn statistics_model_with(conn: &impl PricingLookup, model: &str) -> Result<String, AppError> {
    let targets = reasoning_tier_merge_targets(model);
    if targets.is_empty() {
        return Ok(model.to_string());
    }
    let parse = |row: (String, String, String, String)| {
        ModelPricing::from_strings(&row.0, &row.1, &row.2, &row.3).ok()
    };
    let Some(pricing) = lookup_model_pricing(conn, model)?.and_then(parse) else {
        return Ok(model.to_string());
    };
    for target in targets {
        if let Some(base_pricing) = find_direct_model_pricing_row(conn, target)?.and_then(parse) {
            if pricing.input_cost_per_million == base_pricing.input_cost_per_million
                && pricing.output_cost_per_million == base_pricing.output_cost_per_million
                && pricing.cache_read_cost_per_million == base_pricing.cache_read_cost_per_million
                && pricing.cache_creation_cost_per_million
                    == base_pricing.cache_creation_cost_per_million
            {
                return Ok(target.to_string());
            }
        }
    }
    Ok(model.to_string())
}

fn merged_reasoning_suffixes_for_filter(
    conn: &impl PricingLookup,
    model: &str,
) -> Result<Vec<String>, AppError> {
    if statistics_model_with(conn, model)? != model {
        return Ok(Vec::new());
    }
    let mut candidate_suffixes: Vec<String> = REASONING_EFFORT_SUFFIXES
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let tiered_probe = format!("{model}-tiered");
    if strip_statistics_tiered_suffix(&tiered_probe).is_some() {
        candidate_suffixes.push("-tiered".to_string());
        for effort in REASONING_EFFORT_SUFFIXES {
            candidate_suffixes.push(format!("-tiered{effort}"));
        }
    }
    let mut matched = Vec::new();
    for suffix in candidate_suffixes {
        let variant = format!("{model}{suffix}");
        if statistics_model_with(conn, &variant)? == model {
            matched.push(suffix);
        }
    }
    Ok(matched)
}

fn strip_model_prefix_sql(expr: &str) -> String {
    format!("REPLACE(TRIM({expr}), RTRIM(TRIM({expr}), REPLACE(TRIM({expr}), '/', '')), '')")
}

/// 跨来源去重的模型匹配条件。
///
/// 常规路径按上游回显模型匹配（支持剥离 `provider/` 等命名空间前缀，如 `antigravity/`）。
/// Codex 和 Claude 会话还允许匹配代理记录的请求模型（`request_model`）：
/// - Codex rollout 保留客户端别名，而代理 `model` 可能已被映射为实际上游模型；
/// - Claude 代理会把响应里的 `model` 回写为客户端请求模型（避免客户端丢弃带 signature 的
///   thinking 块），会话 jsonl 随之记录客户端模型名，而代理日志的 `model` 仍记录上游真实模型。
///   若 Claude 代理行本身已带 `session:{message_id}` 主键，则同一请求会直接命中主键去重，
///   此时不再放宽别名启发式匹配，避免把不同 `message_id` 的独立请求误判为重复。
///
/// 空白或 `unknown` 请求模型不能放宽匹配，避免无有效别名时扩大启发式去重范围。
fn session_proxy_model_match_sql(
    proxy_request_id: &str,
    proxy_model: &str,
    proxy_request_model: &str,
    session_model: &str,
    session_app_type: &str,
    session_data_source: &str,
) -> String {
    let p_model = strip_model_prefix_sql(proxy_model);
    let s_model = strip_model_prefix_sql(session_model);
    let p_req_model = strip_model_prefix_sql(proxy_request_model);
    format!(
        "NOT ({session_app_type} = 'claude' AND {proxy_request_id} GLOB 'session:*')
         AND NOT ({session_data_source} = 'dsh_session'
              AND ({proxy_request_id} GLOB 'session:dsh:?*:?*'
                   OR {proxy_request_id} GLOB 'dsh:?*')) AND (
            (
                NULLIF({p_model}, '') IS NOT NULL
                AND NULLIF({s_model}, '') IS NOT NULL
                AND LOWER({p_model}) = LOWER({s_model})
            )
            OR LOWER(TRIM({proxy_model})) = 'unknown'
            OR LOWER(TRIM({session_model})) = 'unknown'
            OR (
                (
                    ({session_app_type} = 'codex' AND {session_data_source} = 'codex_session')
                    OR (
                        {session_app_type} = 'claude'
                        AND {session_data_source} = 'session_log'
                        AND {proxy_request_id} NOT LIKE 'session:%'
                    )
                )
                AND NULLIF({p_req_model}, '') IS NOT NULL
                AND LOWER({p_req_model}) <> 'unknown'
                AND NULLIF({s_model}, '') IS NOT NULL
                AND LOWER({p_req_model}) = LOWER({s_model})
            )
        )"
    )
}

/// OpenCode/DSH 别名和 Codex 日期后缀只在两侧明细都存在时比较。导入时没有
/// 反向排歧所需的信息，不能因命中这些规则就永久跳过一条原生消息。
fn retained_model_match_sql(p: &str, s: &str) -> String {
    let source = data_source_expr(s);
    let matches_model = |native: &str| {
        session_proxy_model_match_sql(
            &format!("{p}.request_id"),
            &format!("{p}.model"),
            &format!("{p}.request_model"),
            &format!("{native}.model"),
            &format!("{native}.app_type"),
            &data_source_expr(native),
        )
    };
    let ordinary = matches_model(s);
    let base = strip_model_prefix_sql(&format!("{s}.model"));
    let upstream = strip_model_prefix_sql(&format!("{p}.model"));
    let requested = strip_model_prefix_sql(&format!("{p}.request_model"));
    // 只把固定的日期格式当作模式，模型名中的通配符必须按字面值比较。
    let dated = |model: &str| {
        format!(
            "(SUBSTR({model},1,LENGTH({base})) = {base} COLLATE NOCASE AND (
            SUBSTR({model},LENGTH({base})+1) GLOB '-[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'
            OR SUBSTR({model},LENGTH({base})+1) GLOB '-[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'))"
        )
    };
    let upstream_date = dated(&upstream);
    let requested_date = dated(&requested);
    // 依赖外层按应用、时间和三项计数的等值连接。扩展匹配还要求第四项相同，
    // 同一会话的计数在两个方向都唯一。不同会话的同量请求不参与排歧。
    let unique = |row: &str, center: &str, session: &str| {
        // 写入量完全一致的配对优先。Codex 缺报时，排歧也要覆盖能匹配另一端的写入量，
        // 否则一条代理可能同时抵消写入量为 0 和 7 的两条原生记录。
        format!(
        "NOT EXISTS (SELECT 1 FROM proxy_request_logs other
          WHERE other.app_type={row}.app_type AND COALESCE(other.data_source,'proxy')=COALESCE({row}.data_source,'proxy')
            AND other.input_tokens={row}.input_tokens AND other.output_tokens={row}.output_tokens
            AND other.cache_read_tokens={row}.cache_read_tokens
            AND (other.cache_creation_tokens={row}.cache_creation_tokens
                 OR ({s}.app_type='codex' AND {s}.cache_creation_tokens<>{p}.cache_creation_tokens
                     AND ({center}.cache_creation_tokens=0 OR other.cache_creation_tokens={center}.cache_creation_tokens)))
            AND other.created_at BETWEEN {center}.created_at-{SESSION_PROXY_DEDUP_WINDOW_SECONDS}
                                     AND {center}.created_at+{SESSION_PROXY_DEDUP_WINDOW_SECONDS}
            AND other.status_code BETWEEN 200 AND 299 AND other.request_id<>{row}.request_id
            AND {session})")
    };
    let same_session = |proxy: &str| {
        format!(
            "({proxy}.session_id={s}.session_id OR
        ({s}.app_type='codex' AND {proxy}.session_id='codex_'||{s}.session_id) OR
        ({s}.app_type='dsh' AND CASE WHEN SUBSTR({s}.session_id,1,8)='session-'
             THEN {proxy}.session_id=SUBSTR({s}.session_id,9) ELSE {proxy}.session_id='session-'||{s}.session_id END))"
        )
    };
    let session_match = same_session(p);
    // DSH uses route:provider/model in native logs, and may omit the session- prefix.
    let dsh_model =
        |column: &str| strip_model_prefix_sql(&format!("SUBSTR({column}, INSTR({column}, ':')+1)"));
    let dsh_base = dsh_model(&format!("{s}.model"));
    let dsh_upstream = dsh_model(&format!("{p}.model"));
    let dsh_requested = dsh_model(&format!("{p}.request_model"));
    // A missing proxy session cannot disambiguate either side. Require
    // uniqueness across sessions in that case, including other unlabelled proxies.
    let one_proxy = unique(
        p,
        s,
        &format!(
            "({p}.session_id IS NULL OR other.session_id IS NULL OR {})",
            same_session("other")
        ),
    );
    // 已知直连卡片不是代理的候选，不能挡住同一会话里另一次路由请求的去重。
    // 旧代理没有会话标识。只有命中同一代理模型或请求别名的原生行才会竞争。
    let legacy_one_native = unique(
        s,
        p,
        &format!(
            "other.provider_id={s}.provider_id AND ({})",
            matches_model("other")
        ),
    );
    let one_native = unique(
        s,
        p,
        &format!("({p}.session_id IS NULL OR other.session_id={s}.session_id) AND other.provider_id={s}.provider_id"),
    );
    format!("(CASE
        WHEN {s}.app_type IN ('claude','codex') AND ({ordinary}) AND (
             ({p}.session_id IS NULL AND {p}.input_token_semantics={INPUT_TOKEN_SEMANTICS_LEGACY}
                 AND ({s}.app_type<>'codex' OR {legacy_one_native}))
             OR (TRIM({s}.session_id)<>'' AND ({p}.session_id IS NULL OR {session_match})
                AND {one_proxy} AND {one_native})) THEN 1
        WHEN {s}.app_type IN ('opencode','codex','dsh') AND {source}={s}.app_type||'_session'
          AND {s}.provider_id='_'||{source} AND TRIM({s}.session_id)<>''
          AND ({session_match} OR {p}.session_id IS NULL)
          AND {s}.output_tokens>0 AND ({s}.input_tokens>0 OR {s}.cache_read_tokens>0 OR {s}.cache_creation_tokens>0)
          AND {s}.cache_creation_tokens={p}.cache_creation_tokens AND LOWER({base}) NOT IN ('','unknown')
          AND (CASE WHEN {s}.app_type='opencode' THEN
                    {base}={upstream} COLLATE NOCASE OR {base}={requested} COLLATE NOCASE
               WHEN {s}.app_type='dsh' THEN
                    ({s}.request_id GLOB 'dsh:compaction:?*' OR ({p}.request_id NOT GLOB 'dsh:*' AND {p}.request_id NOT GLOB 'session:dsh:*'))
                    AND LOWER({dsh_base}) NOT IN ('','unknown')
                    AND ({dsh_base}={dsh_upstream} COLLATE NOCASE OR {dsh_base}={dsh_requested} COLLATE NOCASE)
               ELSE {upstream_date} OR {requested_date} END)
          AND {one_proxy} AND {one_native} THEN 1
        ELSE 0 END)")
}

// Older proxies prefixed the message ID with the provider ID. Normalize the
// successful rows once per query, not once for every DSH session row.
pub(crate) const LEGACY_DSH_IDS: &str = "SELECT 'dsh:' || substr(request_id,
        length('session:dsh:' || provider_id || ':') + 1) AS native_id
    FROM proxy_request_logs
    WHERE app_type='dsh' AND COALESCE(data_source,'proxy')='proxy'
      AND status_code >= 200 AND status_code < 300
      AND request_id GLOB 'session:dsh:*'
      AND substr(request_id, 1, length('session:dsh:' || provider_id || ':'))
          = 'session:dsh:' || provider_id || ':'";

fn native_identity_filter(alias: &str) -> String {
    format!(
        "NOT ({alias}.app_type='dsh' AND {alias}.data_source IS 'dsh_session'
        AND {alias}.status_code >= 200 AND {alias}.status_code < 300
        AND {alias}.request_id GLOB 'dsh:?*' AND {alias}.request_id IN ({LEGACY_DSH_IDS}))"
    )
}

pub fn effective_usage_log_filter(log_alias: &str) -> String {
    let data_source = data_source_expr(log_alias);
    let native_filter = native_identity_filter(log_alias);
    let proxy_data_source = data_source_expr("proxy_dedup");
    let app_type_match =
        dedup_app_type_match_sql("proxy_dedup.app_type", &format!("{log_alias}.app_type"));
    let model_match = retained_model_match_sql("proxy_dedup", log_alias);
    format!(
        "{native_filter} AND COALESCE({log_alias}.prune_visible, NOT (
            {data_source} IN ({DEDUP_SESSION_SOURCES_SQL})
            AND {log_alias}.status_code >= 200 AND {log_alias}.status_code < 300
            AND EXISTS (
                SELECT 1
                FROM proxy_request_logs proxy_dedup
                WHERE {proxy_data_source} = 'proxy'
                  AND {app_type_match}
                  AND proxy_dedup.status_code >= 200
                  AND proxy_dedup.status_code < 300
                  AND proxy_dedup.input_tokens = {log_alias}.input_tokens
                  AND proxy_dedup.output_tokens = {log_alias}.output_tokens
                  AND proxy_dedup.cache_read_tokens = {log_alias}.cache_read_tokens
                  AND (
                      proxy_dedup.cache_creation_tokens = {log_alias}.cache_creation_tokens
                      OR (
                          {log_alias}.cache_creation_tokens = 0
                          AND {data_source} IN ('codex_session', 'opencode_session', 'dsh_session')
                      )
                      OR (
                          proxy_dedup.cache_creation_tokens = 0
                          AND proxy_dedup.input_token_semantics = {INPUT_TOKEN_SEMANTICS_LEGACY}
                          AND {data_source} = 'codex_session'
                      )
                  )
                  AND proxy_dedup.created_at BETWEEN
                      {log_alias}.created_at - {SESSION_PROXY_DEDUP_WINDOW_SECONDS}
                      AND {log_alias}.created_at + {SESSION_PROXY_DEDUP_WINDOW_SECONDS}
                  AND {model_match}
            )
        ))"
    )
}

/// 参与跨源去重的会话日志来源（和 [`effective_usage_log_filter`] 同口径）。
pub(crate) const DEDUP_SESSION_SOURCES_SQL: &str =
    "'session_log', 'codex_session', 'opencode_session', 'dsh_session'";

/// Dashboard 读路径用的去重条件：语义和 [`effective_usage_log_filter`] 完全一致，
/// 只是先看时间窗口里两类日志各有多少，再挑便宜的写法。
///
/// - 窗口里没有成功的代理日志、或没有会话日志：不可能有重复，直接不加条件。
/// - 代理日志更少：先从代理日志出发找出重复的会话行（一次性子查询），
///   主查询只做 `rowid NOT IN`，不再逐行关联。会话日志占绝大多数时快很多。
/// - 会话日志更少：保留原来的逐行 `EXISTS`。
///
/// 时间边界放宽 [`SESSION_PROXY_DEDUP_WINDOW_SECONDS`]，窗口外的代理行
/// 不可能匹配窗口内的会话行；边界是整数，直接拼进 SQL。
pub fn effective_usage_log_filter_for_range(
    conn: &Connection,
    log_alias: &str,
    start_date: Option<i64>,
    end_date: Option<i64>,
) -> Result<String, AppError> {
    let lo = start_date
        .map(|v| v.saturating_sub(SESSION_PROXY_DEDUP_WINDOW_SECONDS))
        .unwrap_or(i64::MIN / 2);
    let hi = end_date
        .map(|v| v.saturating_add(SESSION_PROXY_DEDUP_WINDOW_SECONDS))
        .unwrap_or(i64::MAX / 2);
    let data_source = data_source_expr("c");
    let (proxy_count, session_count): (i64, i64) = conn.query_row(
        &format!(
            "SELECT
                COALESCE(SUM(CASE WHEN {data_source} = 'proxy'
                    AND c.status_code >= 200 AND c.status_code < 300 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN {data_source} IN ({DEDUP_SESSION_SOURCES_SQL})
                    THEN 1 ELSE 0 END), 0)
             FROM proxy_request_logs c
             WHERE c.created_at BETWEEN ?1 AND ?2"
        ),
        rusqlite::params![lo, hi],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;

    if proxy_count == 0 || session_count == 0 {
        return Ok(format!(
            "{} AND COALESCE({log_alias}.prune_visible, 1)",
            native_identity_filter(log_alias)
        ));
    }
    if proxy_count > session_count {
        return Ok(effective_usage_log_filter(log_alias));
    }

    let dp_source = data_source_expr("dedup_p");
    let ds_source = data_source_expr("dedup_s");
    let model_match = retained_model_match_sql("dedup_p", "dedup_s");
    let native_filter = native_identity_filter(log_alias);
    Ok(format!(
        "{native_filter} AND COALESCE({log_alias}.prune_visible, {log_alias}.rowid NOT IN (
            SELECT dedup_s.rowid
            FROM proxy_request_logs dedup_p
            JOIN proxy_request_logs dedup_s
              ON dedup_s.app_type = dedup_p.app_type
             AND {ds_source} IN ({DEDUP_SESSION_SOURCES_SQL})
             AND dedup_s.status_code >= 200 AND dedup_s.status_code < 300
             AND dedup_s.input_tokens = dedup_p.input_tokens
             AND dedup_s.output_tokens = dedup_p.output_tokens
             AND dedup_s.cache_read_tokens = dedup_p.cache_read_tokens
             AND dedup_s.created_at BETWEEN
                 dedup_p.created_at - {SESSION_PROXY_DEDUP_WINDOW_SECONDS}
                 AND dedup_p.created_at + {SESSION_PROXY_DEDUP_WINDOW_SECONDS}
             AND (
                 dedup_p.cache_creation_tokens = dedup_s.cache_creation_tokens
                 OR (
                     dedup_s.cache_creation_tokens = 0
                     AND {ds_source} IN ('codex_session', 'opencode_session', 'dsh_session')
                 )
                 OR (
                     dedup_p.cache_creation_tokens = 0
                     AND dedup_p.input_token_semantics = {INPUT_TOKEN_SEMANTICS_LEGACY}
                     AND {ds_source} = 'codex_session'
                 )
             )
             AND {model_match}
            WHERE {dp_source} = 'proxy'
              AND dedup_p.status_code >= 200
              AND dedup_p.status_code < 300
              AND dedup_p.created_at BETWEEN {lo} AND {hi}
        ))"
    ))
}

/// 请求日志总数缓存：每次刷新都 `COUNT(*)` 一遍明细，大范围下最耗时。
/// 筛选条件、起点没变，且本连接 `total_changes` 和跨连接 `data_version` 都没变
/// 时复用上次的总数；结束时间往后推时（「当天」这类活动窗口每次刷新都会变），
/// 再确认新增的时间段里没有行。另设 [`LOG_COUNT_CACHE_TTL`] 兜底。
pub struct LogCountCache {
    key: String,
    end_date: Option<i64>,
    changes: u64,
    data_version: i64,
    computed_at: std::time::Instant,
    total: u32,
}

const LOG_COUNT_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// 这条连接打开以来增删改过的总行数（SQLite 内置函数），任何写入都会让它变。
fn connection_total_changes(conn: &Connection) -> Result<u64, AppError> {
    Ok(conn.query_row("SELECT total_changes()", [], |row| row.get::<_, i64>(0))? as u64)
}

fn log_count_cache_key(filters: &LogFilters) -> String {
    format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{}",
        filters.app_type,
        filters.provider_name,
        filters.model,
        filters.status_code,
        filters.status_class,
        filters.start_date,
        filters.attempts
    )
}

/// 能复用缓存时返回缓存的总数。
fn cached_log_count(
    cache: &Option<LogCountCache>,
    conn: &Connection,
    filters: &LogFilters,
) -> Result<Option<u32>, AppError> {
    let Some(entry) = cache.as_ref() else {
        return Ok(None);
    };
    if entry.key != log_count_cache_key(filters)
        || entry.changes != connection_total_changes(conn)?
        || entry.data_version
            != conn.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0))?
        || entry.computed_at.elapsed() > LOG_COUNT_CACHE_TTL
    {
        return Ok(None);
    }
    match (entry.end_date, filters.end_date) {
        (cached, current) if cached == current => Ok(Some(entry.total)),
        (Some(cached), Some(current)) if current > cached => {
            // 结束时间往后推了：新增区间里没有任何行，总数就不变
            let table = if filters.attempts {
                "proxy_attempt_logs"
            } else {
                "proxy_request_logs"
            };
            let has_new_rows: bool = conn.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE created_at > ?1 AND created_at <= ?2)"),
                params![cached, current],
                |row| row.get(0),
            )?;
            Ok((!has_new_rows).then_some(entry.total))
        }
        _ => Ok(None),
    }
}

/// 跨源去重指纹键。
///
/// `data_source`：会话记录的实际来源；别名匹配只对
/// `app_type = codex` 且 `data_source = codex_session` 生效。
/// `cache_creation_tokens`：Gemini/OpenCode 会话日志和旧版 Codex rollout 不暴露
/// 该字段，调用方传 0 表示"未知"，匹配器会放行 proxy 侧任意 cache_creation_tokens
/// 值。反过来，v3.17.0 之前的代理不记录 Codex 缓存写入，legacy 语义且写入量为 0
/// 的 Codex 代理行也放行任意 session 写入量。
#[derive(Debug, Clone, Copy)]
pub struct DedupKey<'a> {
    pub app_type: &'a str,
    pub data_source: &'a str,
    pub model: &'a str,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_read_tokens: u32,
    pub cache_creation_tokens: u32,
    pub created_at: i64,
}

/// session 日志写入前的统一去重判定。
///
/// 命中以下任一条件即跳过插入：① `request_id` 已存在；② 时间窗口内存在
/// 与 `key` 匹配的 proxy 日志（指纹去重）。
pub fn should_skip_session_insert(
    conn: &Connection,
    request_id: &str,
    key: &DedupKey,
) -> Result<bool, AppError> {
    if proxy_request_id_exists(conn, request_id)?
        || archived_session_request_exists(conn, key.data_source, request_id)?
    {
        return Ok(true);
    }
    if has_matching_proxy_usage_log(conn, key)? {
        remember_session_request(conn, key.data_source, request_id)?;
        return Ok(true);
    }
    Ok(false)
}

/// 失败流和成功重试可能共用一个原生步骤。失败收据只防止再导入同一次失败。
pub(crate) fn native_failure_id(native_id: &str) -> String {
    format!("failure:{native_id}")
}

pub(crate) fn remember_session_request(
    conn: &Connection,
    data_source: &str,
    request_id: &str,
) -> Result<(), AppError> {
    conn.execute(
        "INSERT OR IGNORE INTO session_usage_dedup
        (data_source, request_id, semantic_id, has_entry_id) VALUES (?1, ?2, ?2, 1)",
        params![data_source, request_id],
    )?;
    Ok(())
}

/// Receipts survive detail pruning, including a later full rescan of a session.
pub(crate) fn archived_session_request_exists(
    conn: &Connection,
    data_source: &str,
    request_id: &str,
) -> Result<bool, AppError> {
    conn.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM session_usage_dedup
         WHERE data_source = ?1 AND request_id = ?2)",
    )?
    .query_row(params![data_source, request_id], |row| row.get(0))
    .map_err(AppError::from)
}

pub(crate) fn proxy_request_id_exists(
    conn: &Connection,
    request_id: &str,
) -> Result<bool, AppError> {
    conn.prepare_cached("SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE request_id = ?1)")
        .and_then(|mut stmt| stmt.query_row(params![request_id], |row| row.get::<_, bool>(0)))
        .map_err(|e| AppError::Database(format!("查询 request_id 失败: {e}")))
}

// 会话重导每个 token 事件都要跑一次这条查询；SQL 文本静态化让
// prepare_cached 稳定命中，也省掉每行的 format! 分配。
static MATCHING_PROXY_USAGE_LOG_SQL: LazyLock<String> = LazyLock::new(|| {
    let l_data_source = data_source_expr("l");
    let app_type_match = dedup_app_type_match_sql("l.app_type", "?1");
    let model_match = session_proxy_model_match_sql(
        "l.request_id",
        "l.model",
        "l.request_model",
        "?2",
        "?1",
        "?11",
    );
    format!(
        "SELECT EXISTS (
            SELECT 1
            FROM proxy_request_logs l
            WHERE {l_data_source} = 'proxy'
              AND {app_type_match}
              AND l.status_code >= 200
              AND l.status_code < 300
              AND l.input_tokens = ?3
              AND l.output_tokens = ?4
              AND l.cache_read_tokens = ?5
              AND (
                  l.cache_creation_tokens = ?6
                  OR ?9 = 1
                  OR (
                      ?10 = 1
                      AND l.cache_creation_tokens = 0
                      AND l.input_token_semantics = {INPUT_TOKEN_SEMANTICS_LEGACY}
                  )
              )
              -- Only legacy logs use irreversible import-time matching. A modern proxy
              -- without a session must be disambiguated across sessions at read time.
              AND l.session_id IS NULL
              AND l.input_token_semantics = {INPUT_TOKEN_SEMANTICS_LEGACY}
              AND l.created_at BETWEEN ?7 - ?8 AND ?7 + ?8
              AND {model_match}
        )"
    )
});

pub fn has_matching_proxy_usage_log(conn: &Connection, key: &DedupKey) -> Result<bool, AppError> {
    let allow_missing_cache_creation =
        matches!(key.app_type, "codex" | "opencode" | "dsh") && key.cache_creation_tokens == 0;
    let allow_legacy_proxy_cache_creation = key.app_type == "codex";

    conn.prepare_cached(&MATCHING_PROXY_USAGE_LOG_SQL)
        .and_then(|mut stmt| {
            stmt.query_row(
                params![
                    key.app_type,
                    key.model,
                    key.input_tokens as i64,
                    key.output_tokens as i64,
                    key.cache_read_tokens as i64,
                    key.cache_creation_tokens as i64,
                    key.created_at,
                    SESSION_PROXY_DEDUP_WINDOW_SECONDS,
                    allow_missing_cache_creation as i64,
                    allow_legacy_proxy_cache_creation as i64,
                    key.data_source,
                ],
                |row| row.get::<_, bool>(0),
            )
        })
        .map_err(|e| AppError::Database(format!("查询重复代理用量日志失败: {e}")))
}

static SUSPECTED_CODEX_DUPLICATE_SQL: LazyLock<String> = LazyLock::new(|| {
    let data_source = data_source_expr("l");
    format!(
        "SELECT EXISTS (
            SELECT 1
            FROM proxy_request_logs l
            WHERE l.app_type = 'codex'
              AND {data_source} = 'codex_session'
              AND l.request_id <> ?1
              AND LOWER(l.model) = LOWER(?2)
              AND l.input_tokens = ?3
              AND l.output_tokens = ?4
              AND l.cache_read_tokens = ?5
              AND l.created_at BETWEEN ?6 - ?7 AND ?6 + ?7
        )"
    )
});

pub fn has_suspected_codex_session_duplicate(
    conn: &Connection,
    request_id: &str,
    key: &DedupKey,
) -> Result<bool, AppError> {
    conn.prepare_cached(&SUSPECTED_CODEX_DUPLICATE_SQL)
        .and_then(|mut stmt| {
            stmt.query_row(
                params![
                    request_id,
                    key.model,
                    key.input_tokens as i64,
                    key.output_tokens as i64,
                    key.cache_read_tokens as i64,
                    key.created_at,
                    SESSION_PROXY_DEDUP_WINDOW_SECONDS,
                ],
                |row| row.get::<_, bool>(0),
            )
        })
        .map_err(|error| AppError::Database(format!("查询疑似重复 Codex 会话用量失败: {error}")))
}

#[derive(Debug, Clone, Default)]
struct RollupDateBounds {
    start: Option<String>,
    end: Option<String>,
    is_empty: bool,
}

fn local_datetime_from_timestamp(ts: i64) -> Result<chrono::DateTime<Local>, AppError> {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .ok_or_else(|| AppError::Database(format!("无法解析本地时间戳: {ts}")))
}

fn compute_rollup_date_bounds(
    start_ts: Option<i64>,
    end_ts: Option<i64>,
) -> Result<RollupDateBounds, AppError> {
    let start = match start_ts {
        Some(ts) => {
            let local = local_datetime_from_timestamp(ts)?;
            let day = local.date_naive();
            if local.time().num_seconds_from_midnight() == 0 {
                Some(day.format("%Y-%m-%d").to_string())
            } else {
                day.succ_opt()
                    .map(|next| next.format("%Y-%m-%d").to_string())
            }
        }
        None => None,
    };

    let end = match end_ts {
        Some(ts) => {
            let local = local_datetime_from_timestamp(ts)?;
            let day = local.date_naive();
            if local.time().num_seconds_from_midnight() == 86_399 {
                Some(day.format("%Y-%m-%d").to_string())
            } else {
                day.pred_opt()
                    .map(|prev| prev.format("%Y-%m-%d").to_string())
            }
        }
        None => None,
    };

    let is_empty = matches!((&start, &end), (Some(start), Some(end)) if start > end);

    Ok(RollupDateBounds {
        start,
        end,
        is_empty,
    })
}

fn push_rollup_date_filters(conditions: &mut SqlWhere, column: &str, bounds: &RollupDateBounds) {
    if bounds.is_empty {
        conditions.push_condition("1 = 0");
        return;
    }

    if let Some(start) = &bounds.start {
        conditions.push(format!("{column} >= ?"), start.clone());
    }

    if let Some(end) = &bounds.end {
        conditions.push(format!("{column} <= ?"), end.clone());
    }
}

/// Use local calendar dates, not multiples of 24 hours across DST transitions.
pub fn usage_range_start(range: &str) -> Result<i64, String> {
    let days = match range {
        "today" => 0,
        "7d" => 6,
        "30d" => 29,
        _ => return Err("时间范围应为 today、7d 或 30d".into()),
    };
    let day = Local::now().date_naive() - chrono::Days::new(days);
    let midnight = day.and_hms_opt(0, 0, 0).unwrap();
    (0..1440)
        .find_map(|minutes| {
            Local
                .from_local_datetime(&(midnight + chrono::Duration::minutes(minutes)))
                .earliest()
        })
        .map(|time| time.timestamp())
        .ok_or_else(|| format!("无法确定本地日期 {day} 的起点"))
}

fn local_day_start_rfc3339(day: NaiveDate) -> String {
    let local_midnight = day
        .and_hms_opt(0, 0, 0)
        .and_then(|naive| match Local.from_local_datetime(&naive) {
            chrono::LocalResult::Single(dt) => Some(dt),
            chrono::LocalResult::Ambiguous(earliest, _) => Some(earliest),
            chrono::LocalResult::None => None,
        })
        .unwrap_or_else(Local::now);

    local_midnight.to_rfc3339()
}

// Keep the indexed timestamp bare. A one-day guard covers UTC offsets even on
// days with a skipped/repeated midnight; the final comparison uses local dates
// just like the original separate day/month queries. ?3 is one SQLite clock.
const PROVIDER_PERIOD_SPEND: &str = "
    WITH bounds AS (
        SELECT date(?3, 'localtime') AS today,
               date(?3, 'localtime', 'start of month') AS first_day,
               date(?3, 'localtime', 'start of month', '+1 month') AS next_month
    ), costs AS (
        SELECT date(created_at, 'unixepoch', 'localtime') AS day, total_cost_usd AS cost
        FROM proxy_request_logs, bounds
        WHERE provider_id = ?1 AND app_type = ?2
          AND created_at >= unixepoch(first_day, '-1 day')
          AND created_at < unixepoch(next_month, '+1 day')
        UNION ALL
        SELECT date, total_cost_usd FROM usage_daily_rollups, bounds
        WHERE provider_id = ?1 AND app_type = ?2 AND date >= first_day AND date < next_month
    )
    SELECT COALESCE(SUM(CASE WHEN day = today THEN CAST(cost AS REAL) ELSE 0 END), 0),
           COALESCE(SUM(CAST(cost AS REAL)), 0),
           (SELECT meta FROM providers WHERE id = ?1 AND app_type = ?2)
    FROM costs, bounds WHERE day >= first_day AND day < next_month";

impl Database {
    /// An unfiltered existence check needs no cross-source dedup: suppressing a
    /// session row requires a matching proxy row of the same supported app.
    pub fn has_usage_records(&self) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let apps = supported_usage_apps_sql("app_type");
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM proxy_request_logs WHERE {apps}
             UNION ALL SELECT 1 FROM usage_daily_rollups WHERE {apps} AND request_count > 0
             UNION ALL SELECT 1 FROM proxy_attempt_logs WHERE {apps})"
        );
        Ok(conn.query_row(&sql, [], |row| row.get(0))?)
    }

    /// 获取使用量汇总
    pub fn get_usage_summary(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<UsageSummary, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let (where_clause, params_vec) = filter
            .detail_where(&conn, start_date, end_date)?
            .into_where();
        let detail_join = filter.join("l", "p");

        // Only include rolled-up rows for full local days that are fully covered by the range.
        let rollup_bounds = compute_rollup_date_bounds(start_date, end_date)?;
        let (rollup_where, rollup_params) =
            filter.rollup_where(&conn, &rollup_bounds)?.into_where();
        let rollup_join = filter.join("r", "p2");

        let fresh_input_detail = fresh_input_sql("l");
        let fresh_input_rollup = fresh_input_sql("r");
        let sql = format!(
            "SELECT
                COALESCE(d.total_requests, 0) + COALESCE(r.total_requests, 0),
                COALESCE(d.total_cost, 0) + COALESCE(r.total_cost, 0),
                COALESCE(d.total_input_tokens, 0) + COALESCE(r.total_input_tokens, 0),
                COALESCE(d.total_output_tokens, 0) + COALESCE(r.total_output_tokens, 0),
                COALESCE(d.total_cache_creation_tokens, 0) + COALESCE(r.total_cache_creation_tokens, 0),
                COALESCE(d.total_cache_read_tokens, 0) + COALESCE(r.total_cache_read_tokens, 0),
                COALESCE(d.success_count, 0) + COALESCE(r.success_count, 0)
            FROM
                (SELECT
                    COUNT(*) as total_requests,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as total_cost,
                    COALESCE(SUM({fresh_input_detail}), 0) as total_input_tokens,
                    COALESCE(SUM(l.output_tokens), 0) as total_output_tokens,
                    COALESCE(SUM(l.cache_creation_tokens), 0) as total_cache_creation_tokens,
                    COALESCE(SUM(l.cache_read_tokens), 0) as total_cache_read_tokens,
                    COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0) as success_count
                 FROM proxy_request_logs l {detail_join} {where_clause}) d,
                (SELECT
                    COALESCE(SUM(r.request_count), 0) as total_requests,
                    COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0) as total_cost,
                    COALESCE(SUM({fresh_input_rollup}), 0) as total_input_tokens,
                    COALESCE(SUM(r.output_tokens), 0) as total_output_tokens,
                    COALESCE(SUM(r.cache_creation_tokens), 0) as total_cache_creation_tokens,
                    COALESCE(SUM(r.cache_read_tokens), 0) as total_cache_read_tokens,
                    COALESCE(SUM(r.success_count), 0) as success_count
                 FROM usage_daily_rollups r {rollup_join} {rollup_where}) r"
        );

        // Combine params: detail params first, then rollup params
        let mut all_params: Vec<Box<dyn rusqlite::ToSql>> = params_vec;
        all_params.extend(rollup_params);
        let param_refs: Vec<&dyn rusqlite::ToSql> = all_params.iter().map(|p| p.as_ref()).collect();

        let result = conn.query_row(&sql, param_refs.as_slice(), usage_summary_from_row)?;

        Ok(result)
    }

    /// 单个会话的用量汇总（会话阅读页头部）：总 Token 和花费的口径同 Dashboard。
    ///
    /// 只数会话日志导入的行：它们带客户端自己的会话 ID，经不经过路由都会导入；
    /// 代理行的会话 ID 是代理侧推断的，未必对得上，两边都数还会重复。
    /// 明细 30 天后汇总进按天表并删除（按天表没有会话维度），更早的会话查不到。
    pub fn get_session_usage_summary(
        &self,
        app_type: &str,
        session_id: &str,
    ) -> Result<UsageSummary, AppError> {
        let conn = lock_conn!(self.conn);
        let fresh_input = fresh_input_sql("l");
        let app_type_expr = "l.app_type";
        let supported_apps = supported_usage_apps_sql(app_type_expr);
        let data_source = data_source_expr("l");
        let sql = format!(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0),
                COALESCE(SUM({fresh_input}), 0),
                COALESCE(SUM(l.output_tokens), 0),
                COALESCE(SUM(l.cache_creation_tokens), 0),
                COALESCE(SUM(l.cache_read_tokens), 0),
                COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0)
             FROM proxy_request_logs l
             WHERE {supported_apps} AND l.session_id = ?1 AND {app_type_expr} = ?2 AND {data_source} <> 'proxy'"
        );

        let result = conn.query_row(
            &sql,
            rusqlite::params![session_id, app_type],
            usage_summary_from_row,
        )?;

        Ok(result)
    }

    /// 按 app_type 维度拆分的使用量汇总，用于 Dashboard 的分应用展示条。
    /// 返回所有有数据的 app_type，按 real_total_tokens 降序。
    ///
    /// Single SQL with `GROUP BY app_type` — avoids the N+1 round-trip that
    /// would result from invoking `get_usage_summary` once per app_type.
    pub fn get_usage_summary_by_app(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Vec<UsageSummaryByApp>, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type: None,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let (detail_where, detail_params) = filter
            .detail_where(&conn, start_date, end_date)?
            .into_where();
        let detail_join = filter.join("l", "p");

        let rollup_bounds = compute_rollup_date_bounds(start_date, end_date)?;
        let (rollup_where, rollup_params) =
            filter.rollup_where(&conn, &rollup_bounds)?.into_where();
        let rollup_join = filter.join("r", "p2");

        let fresh_input_detail = fresh_input_sql("l");
        let fresh_input_rollup = fresh_input_sql("r");
        let detail_app_type = "l.app_type";
        let rollup_app_type = "r.app_type";

        let sql = format!(
            "SELECT app_type,
                SUM(req_count) as req_count,
                SUM(cost) as cost,
                SUM(input_t) as input_t,
                SUM(output_t) as output_t,
                SUM(cache_create_t) as cache_create_t,
                SUM(cache_read_t) as cache_read_t,
                SUM(success_count) as success_count
            FROM (
                SELECT {detail_app_type} as app_type,
                    COUNT(*) as req_count,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as cost,
                    COALESCE(SUM({fresh_input_detail}), 0) as input_t,
                    COALESCE(SUM(l.output_tokens), 0) as output_t,
                    COALESCE(SUM(l.cache_creation_tokens), 0) as cache_create_t,
                    COALESCE(SUM(l.cache_read_tokens), 0) as cache_read_t,
                    COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0) as success_count
                FROM proxy_request_logs l {detail_join} {detail_where}
                GROUP BY l.app_type
                UNION ALL
                SELECT {rollup_app_type} as app_type,
                    COALESCE(SUM(r.request_count), 0),
                    COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0),
                    COALESCE(SUM({fresh_input_rollup}), 0),
                    COALESCE(SUM(r.output_tokens), 0),
                    COALESCE(SUM(r.cache_creation_tokens), 0),
                    COALESCE(SUM(r.cache_read_tokens), 0),
                    COALESCE(SUM(r.success_count), 0)
                FROM usage_daily_rollups r {rollup_join} {rollup_where}
                GROUP BY r.app_type
            )
            GROUP BY app_type"
        );

        let mut combined: Vec<Box<dyn rusqlite::ToSql>> = detail_params;
        combined.extend(rollup_params);
        let refs: Vec<&dyn rusqlite::ToSql> = combined.iter().map(|p| p.as_ref()).collect();

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(refs.as_slice(), |row| {
            let app_type: String = row.get(0)?;
            let total_requests: u64 = row.get(1)?;
            let total_cost: f64 = row.get(2)?;
            let total_input_tokens: u64 = row.get(3)?;
            let total_output_tokens: u64 = row.get(4)?;
            let total_cache_creation_tokens: u64 = row.get(5)?;
            let total_cache_read_tokens: u64 = row.get(6)?;
            let success_count: i64 = row.get(7)?;

            let success_rate = if total_requests > 0 {
                (success_count as f32 / total_requests as f32) * 100.0
            } else {
                0.0
            };
            let (real_total_tokens, cache_hit_rate) = derive_real_total_and_hit_rate(
                total_input_tokens,
                total_output_tokens,
                total_cache_creation_tokens,
                total_cache_read_tokens,
            );

            Ok(UsageSummaryByApp {
                app_type,
                summary: UsageSummary {
                    total_requests,
                    total_cost: format!("{total_cost:.6}"),
                    total_input_tokens,
                    total_output_tokens,
                    total_cache_creation_tokens,
                    total_cache_read_tokens,
                    success_rate,
                    real_total_tokens,
                    cache_hit_rate,
                },
            })
        })?;

        let mut summaries = Vec::new();
        for row in rows {
            let item = row?;
            if item.summary.total_requests == 0 && item.summary.real_total_tokens == 0 {
                continue;
            }
            summaries.push(item);
        }
        summaries.sort_by(|a, b| {
            b.summary
                .real_total_tokens
                .cmp(&a.summary.real_total_tokens)
        });
        Ok(summaries)
    }

    /// 获取每日趋势（滑动窗口，<=24h 按小时，>24h 按天，窗口与汇总一致）
    pub fn get_daily_trends(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Vec<DailyStats>, AppError> {
        let conn = lock_conn!(self.conn);
        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };

        let end_ts = end_date.unwrap_or_else(|| Local::now().timestamp());
        let mut start_ts = start_date.unwrap_or_else(|| end_ts - 24 * 60 * 60);

        if start_ts >= end_ts {
            start_ts = end_ts - 24 * 60 * 60;
        }

        let duration = end_ts - start_ts;
        // A full archived day has no hourly distribution. Use daily buckets only
        // when this filter actually includes a rollup, keeping live views hourly.
        let rollup_bounds = compute_rollup_date_bounds(Some(start_ts), Some(end_ts))?;
        let (rollup_where, rollup_params) =
            filter.rollup_where(&conn, &rollup_bounds)?.into_where();
        let rollup_join = filter.join("r", "p2");
        let rollup_param_refs: Vec<&dyn rusqlite::ToSql> =
            rollup_params.iter().map(|param| param.as_ref()).collect();
        if duration <= 24 * 60 * 60 && (rollup_bounds.is_empty || !conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM usage_daily_rollups r {rollup_join} {rollup_where})"),
            rollup_param_refs.as_slice(), |row| row.get::<_,bool>(0))?) {
            let bucket_seconds: i64 = 60 * 60;
            let mut bucket_count: i64 = if duration <= 0 {
                1
            } else {
                (duration + bucket_seconds - 1) / bucket_seconds
            };

            if bucket_count < 1 {
                bucket_count = 1;
            }

            let mut extra = SqlWhere::default();
            filter.push_to(&conn, &mut extra, "l", "p")?;
            let (extra_filter, extra_params) = extra.into_and();
            let detail_join = filter.join("l", "p");

            let effective_filter =
                effective_usage_log_filter_for_range(&conn, "l", Some(start_ts), Some(end_ts))?;
            let fresh_input = fresh_input_sql("l");
            let sql = format!(
                "SELECT
                    MIN(CAST((l.created_at - ?1) / ?3 AS INTEGER), {last_bucket}) as bucket_idx,
                    COUNT(*) as request_count,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as total_cost,
                    COALESCE(SUM({fresh_input} + l.output_tokens), 0) as total_tokens,
                    COALESCE(SUM({fresh_input}), 0) as total_input_tokens,
                    COALESCE(SUM(l.output_tokens), 0) as total_output_tokens,
                    COALESCE(SUM(l.cache_creation_tokens), 0) as total_cache_creation_tokens,
                    COALESCE(SUM(l.cache_read_tokens), 0) as total_cache_read_tokens
                FROM proxy_request_logs l {detail_join}
                WHERE l.created_at >= ?1 AND l.created_at <= ?2
                  AND {effective_filter} {extra_filter}
                GROUP BY bucket_idx
                ORDER BY bucket_idx ASC",
                last_bucket = bucket_count - 1,
            );

            let mut stmt = conn.prepare(&sql)?;
            let row_mapper = |row: &rusqlite::Row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    DailyStats {
                        date: String::new(),
                        request_count: row.get::<_, u64>(1)?,
                        total_cost: format!("{:.6}", row.get::<_, f64>(2)?),
                        total_tokens: row.get::<_, u64>(3)?,
                        total_input_tokens: row.get::<_, u64>(4)?,
                        total_output_tokens: row.get::<_, u64>(5)?,
                        total_cache_creation_tokens: row.get::<_, u64>(6)?,
                        total_cache_read_tokens: row.get::<_, u64>(7)?,
                    },
                ))
            };

            let mut map: HashMap<i64, DailyStats> = HashMap::new();

            let mut all_params: Vec<Box<dyn rusqlite::ToSql>> = vec![
                Box::new(start_ts),
                Box::new(end_ts),
                Box::new(bucket_seconds),
            ];
            all_params.extend(extra_params);
            let param_refs: Vec<&dyn rusqlite::ToSql> =
                all_params.iter().map(|p| p.as_ref()).collect();
            let rows = stmt.query_map(param_refs.as_slice(), row_mapper)?;
            for row in rows {
                let (mut bucket_idx, stat) = row?;
                if bucket_idx < 0 {
                    continue;
                }
                if bucket_idx >= bucket_count {
                    bucket_idx = bucket_count - 1;
                }
                map.insert(bucket_idx, stat);
            }

            let mut stats = Vec::with_capacity(bucket_count as usize);
            for i in 0..bucket_count {
                let bucket_start_ts = start_ts + i * bucket_seconds;
                let bucket_start = local_datetime_from_timestamp(bucket_start_ts)?;
                let date = bucket_start.to_rfc3339();

                if let Some(mut stat) = map.remove(&i) {
                    stat.date = date;
                    stats.push(stat);
                } else {
                    stats.push(DailyStats {
                        date,
                        request_count: 0,
                        total_cost: "0.000000".to_string(),
                        total_tokens: 0,
                        total_input_tokens: 0,
                        total_output_tokens: 0,
                        total_cache_creation_tokens: 0,
                        total_cache_read_tokens: 0,
                    });
                }
            }

            return Ok(stats);
        }

        let start_day = local_datetime_from_timestamp(start_ts)?.date_naive();
        let end_day = local_datetime_from_timestamp(end_ts)?.date_naive();
        let bucket_count = (end_day.signed_duration_since(start_day).num_days() + 1) as usize;

        let mut extra = SqlWhere::default();
        filter.push_to(&conn, &mut extra, "l", "p")?;
        let (extra_filter, extra_params) = extra.into_and();
        let detail_join = filter.join("l", "p");

        let effective_filter =
            effective_usage_log_filter_for_range(&conn, "l", Some(start_ts), Some(end_ts))?;
        let fresh_input = fresh_input_sql("l");
        let detail_sql = format!(
            "SELECT
                date(l.created_at, 'unixepoch', 'localtime') as bucket_date,
                COUNT(*) as request_count,
                COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as total_cost,
                COALESCE(SUM({fresh_input} + l.output_tokens), 0) as total_tokens,
                COALESCE(SUM({fresh_input}), 0) as total_input_tokens,
                COALESCE(SUM(l.output_tokens), 0) as total_output_tokens,
                COALESCE(SUM(l.cache_creation_tokens), 0) as total_cache_creation_tokens,
                COALESCE(SUM(l.cache_read_tokens), 0) as total_cache_read_tokens
            FROM proxy_request_logs l {detail_join}
            WHERE l.created_at >= ?1 AND l.created_at <= ?2
              AND {effective_filter} {extra_filter}
            GROUP BY bucket_date
            ORDER BY bucket_date ASC"
        );

        let mut detail_stmt = conn.prepare(&detail_sql)?;
        let detail_row_mapper = |row: &rusqlite::Row| {
            Ok((
                row.get::<_, String>(0)?,
                DailyStats {
                    date: String::new(),
                    request_count: row.get::<_, u64>(1)?,
                    total_cost: format!("{:.6}", row.get::<_, f64>(2)?),
                    total_tokens: row.get::<_, u64>(3)?,
                    total_input_tokens: row.get::<_, u64>(4)?,
                    total_output_tokens: row.get::<_, u64>(5)?,
                    total_cache_creation_tokens: row.get::<_, u64>(6)?,
                    total_cache_read_tokens: row.get::<_, u64>(7)?,
                },
            ))
        };

        let mut map: HashMap<NaiveDate, DailyStats> = HashMap::new();
        let mut detail_all_params: Vec<Box<dyn rusqlite::ToSql>> =
            vec![Box::new(start_ts), Box::new(end_ts)];
        detail_all_params.extend(extra_params);
        let detail_param_refs: Vec<&dyn rusqlite::ToSql> =
            detail_all_params.iter().map(|p| p.as_ref()).collect();
        let detail_rows = detail_stmt.query_map(detail_param_refs.as_slice(), detail_row_mapper)?;

        for row in detail_rows {
            let (bucket_date, stat) = row?;
            let date = NaiveDate::parse_from_str(&bucket_date, "%Y-%m-%d")
                .map_err(|err| AppError::Database(format!("解析趋势日期失败: {err}")))?;
            map.insert(date, stat);
        }

        let fresh_input_rollup = fresh_input_sql("r");
        let rollup_sql = format!(
            "SELECT
                r.date,
                COALESCE(SUM(r.request_count), 0),
                COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0),
                COALESCE(SUM({fresh_input_rollup} + r.output_tokens), 0),
                COALESCE(SUM({fresh_input_rollup}), 0),
                COALESCE(SUM(r.output_tokens), 0),
                COALESCE(SUM(r.cache_creation_tokens), 0),
                COALESCE(SUM(r.cache_read_tokens), 0)
            FROM usage_daily_rollups r {rollup_join}
            {rollup_where}
            GROUP BY r.date
            ORDER BY r.date ASC"
        );

        let mut rollup_stmt = conn.prepare(&rollup_sql)?;
        let rollup_row_mapper = |row: &rusqlite::Row| {
            Ok((
                row.get::<_, String>(0)?,
                (
                    row.get::<_, u64>(1)?,
                    row.get::<_, f64>(2)?,
                    row.get::<_, u64>(3)?,
                    row.get::<_, u64>(4)?,
                    row.get::<_, u64>(5)?,
                    row.get::<_, u64>(6)?,
                    row.get::<_, u64>(7)?,
                ),
            ))
        };
        let rollup_rows = rollup_stmt.query_map(rollup_param_refs.as_slice(), rollup_row_mapper)?;

        for row in rollup_rows {
            let (bucket_date, (req, cost, tok, inp, out, cc, cr)) = row?;
            let date = NaiveDate::parse_from_str(&bucket_date, "%Y-%m-%d")
                .map_err(|err| AppError::Database(format!("解析 rollup 趋势日期失败: {err}")))?;
            let entry = map.entry(date).or_insert_with(|| DailyStats {
                date: String::new(),
                request_count: 0,
                total_cost: "0.000000".to_string(),
                total_tokens: 0,
                total_input_tokens: 0,
                total_output_tokens: 0,
                total_cache_creation_tokens: 0,
                total_cache_read_tokens: 0,
            });
            entry.request_count += req;
            let existing_cost: f64 = entry.total_cost.parse().unwrap_or(0.0);
            entry.total_cost = format!("{:.6}", existing_cost + cost);
            entry.total_tokens += tok;
            entry.total_input_tokens += inp;
            entry.total_output_tokens += out;
            entry.total_cache_creation_tokens += cc;
            entry.total_cache_read_tokens += cr;
        }

        let mut stats = Vec::with_capacity(bucket_count);
        let mut current_day = start_day;
        for _ in 0..bucket_count {
            let date = local_day_start_rfc3339(current_day);

            if let Some(mut stat) = map.remove(&current_day) {
                stat.date = date;
                stats.push(stat);
            } else {
                stats.push(DailyStats {
                    date,
                    request_count: 0,
                    total_cost: "0.000000".to_string(),
                    total_tokens: 0,
                    total_input_tokens: 0,
                    total_output_tokens: 0,
                    total_cache_creation_tokens: 0,
                    total_cache_read_tokens: 0,
                });
            }

            current_day = current_day.succ_opt().unwrap_or(current_day);
        }

        Ok(stats)
    }

    /// 最早有用量记录的那一天（本地日期 `YYYY-MM-DD`），明细和日聚合一起看；没有记录时为 `None`。
    ///
    /// 给「全部」的按年热力图定起始年份用，所以不套跨源去重：被去重掉的会话行
    /// 和对应的代理行只差几分钟，不会改变最早的日期。
    pub fn get_first_usage_date(
        &self,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let mut detail = SqlWhere::default();
        detail.push_condition(effective_usage_log_filter_for_range(
            &conn, "l", None, None,
        )?);
        filter.push_to(&conn, &mut detail, "l", "p")?;
        let (detail_where, detail_params) = detail.into_where();
        let detail_join = filter.join("l", "p");
        let detail_param_refs: Vec<&dyn rusqlite::ToSql> =
            detail_params.iter().map(|p| p.as_ref()).collect();
        let first_detail_ts: Option<i64> = conn.query_row(
            &format!(
                "SELECT MIN(l.created_at) FROM proxy_request_logs l {detail_join} {detail_where}"
            ),
            detail_param_refs.as_slice(),
            |row| row.get(0),
        )?;
        let first_detail = first_detail_ts
            .map(|ts| local_datetime_from_timestamp(ts).map(|dt| dt.date_naive()))
            .transpose()?;

        let mut rollup = SqlWhere::default();
        filter.push_to(&conn, &mut rollup, "r", "p2")?;
        let (rollup_where, rollup_params) = rollup.into_where();
        let rollup_join = filter.join("r", "p2");
        let rollup_param_refs: Vec<&dyn rusqlite::ToSql> =
            rollup_params.iter().map(|p| p.as_ref()).collect();
        let first_rollup_raw: Option<String> = conn.query_row(
            &format!("SELECT MIN(r.date) FROM usage_daily_rollups r {rollup_join} {rollup_where}"),
            rollup_param_refs.as_slice(),
            |row| row.get(0),
        )?;
        let first_rollup = first_rollup_raw
            .map(|raw| {
                NaiveDate::parse_from_str(&raw, "%Y-%m-%d")
                    .map_err(|err| AppError::Database(format!("解析 rollup 日期失败: {err}")))
            })
            .transpose()?;

        let first = match (first_detail, first_rollup) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Ok(first.map(|day| day.format("%Y-%m-%d").to_string()))
    }

    /// 获取 Provider 统计
    pub fn get_provider_stats(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Vec<ProviderStats>, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let (detail_where, detail_params) = filter
            .detail_where(&conn, start_date, end_date)?
            .into_where();

        let rollup_bounds = compute_rollup_date_bounds(start_date, end_date)?;
        let (rollup_where, rollup_params) =
            filter.rollup_where(&conn, &rollup_bounds)?.into_where();

        // UNION detail logs + rollup data, then aggregate
        let detail_pname = provider_name_coalesce("l", "p");
        let rollup_pname = provider_name_coalesce("r", "p2");
        let real_total_detail = real_total_tokens_sql("l");
        let real_total_rollup = real_total_tokens_sql("r");
        let speed_ok = speed_eligible_sql("l");
        let est_ok = speed_estimate_eligible_sql("l");
        let sql = format!(
            "SELECT
                provider_id, app_type, provider_name,
                SUM(request_count) as request_count,
                SUM(total_tokens) as total_tokens,
                SUM(total_cost) as total_cost,
                SUM(success_count) as success_count,
                CASE WHEN SUM(request_count) > 0
                    THEN SUM(latency_sum) / SUM(request_count)
                    ELSE 0 END as avg_latency,
                SUM(speed_output) as speed_output,
                SUM(speed_gen_ms) as speed_gen_ms,
                SUM(est_output) as est_output,
                SUM(est_ms) as est_ms
            FROM (
                SELECT l.provider_id, l.app_type,
                    {detail_pname} as provider_name,
                    COUNT(*) as request_count,
                    COALESCE(SUM({real_total_detail}), 0) as total_tokens,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as total_cost,
                    COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0) as success_count,
                    COALESCE(SUM(l.latency_ms), 0) as latency_sum,
                    COALESCE(SUM(CASE WHEN {speed_ok} THEN l.output_tokens ELSE 0 END), 0) as speed_output,
                    COALESCE(SUM(CASE WHEN {speed_ok} THEN l.latency_ms - l.first_token_ms ELSE 0 END), 0) as speed_gen_ms,
                    COALESCE(SUM(CASE WHEN {est_ok} THEN l.output_tokens ELSE 0 END), 0) as est_output,
                    COALESCE(SUM(CASE WHEN {est_ok} THEN l.latency_ms ELSE 0 END), 0) as est_ms
                FROM proxy_request_logs l
                LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
                {detail_where}
                GROUP BY l.provider_id, l.app_type
                UNION ALL
                SELECT r.provider_id, r.app_type,
                    {rollup_pname} as provider_name,
                    COALESCE(SUM(r.request_count), 0),
                    COALESCE(SUM({real_total_rollup}), 0),
                    COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0),
                    COALESCE(SUM(r.success_count), 0),
                    COALESCE(SUM(r.avg_latency_ms * r.request_count), 0),
                    0,
                    0,
                    0,
                    0
                FROM usage_daily_rollups r
                LEFT JOIN providers p2 ON r.provider_id = p2.id AND r.app_type = p2.app_type
                {rollup_where}
                GROUP BY r.provider_id, r.app_type
            )
            GROUP BY provider_id, app_type
            ORDER BY total_cost DESC"
        );

        // 分组键用不会出现在 ID 里的 0x1F 拼接，和下面主查询的 (provider_id, app_type) 对上；
        // 与 get_model_stats 保持一致，通过 filter.join("l", "p") 按需拼接 providers 表。
        let (first_token_ms, est_first_token_ms) = {
            let detail_refs: Vec<&dyn rusqlite::ToSql> =
                detail_params.iter().map(|p| p.as_ref()).collect();
            let detail_join = filter.join("l", "p");
            let from_sql = format!("FROM proxy_request_logs l {detail_join}");
            first_token_medians(
                &conn,
                MedianKey::Pair("l.provider_id", "l.app_type"),
                &from_sql,
                &detail_where,
                &detail_refs,
            )?
        };

        let mut stmt = conn.prepare(&sql)?;
        let mut params: Vec<Box<dyn rusqlite::ToSql>> = detail_params;
        params.extend(rollup_params);
        let param_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
        let row_mapper = |row: &rusqlite::Row| {
            let request_count: u64 = row.get(3)?;
            let provider_id: String = row.get(0)?;
            let app_type: String = row.get(1)?;
            let key = format!("{provider_id}\u{1f}{app_type}");
            let first_token_median_ms = first_token_ms.get(&key).copied();
            let est_first_token_median_ms = est_first_token_ms.get(&key).copied();
            let success_count: i64 = row.get(6)?;
            let success_rate = if request_count > 0 {
                (success_count as f32 / request_count as f32) * 100.0
            } else {
                0.0
            };

            Ok(ProviderStats {
                provider_id,
                app_type,
                provider_name: row.get(2)?,
                request_count,
                total_tokens: row.get::<_, u64>(4)?,
                total_cost: format!("{:.6}", row.get::<_, f64>(5)?),
                success_rate,
                avg_latency_ms: row.get::<_, f64>(7)? as u64,
                speed_output_tokens: row.get::<_, i64>(8)?.max(0) as u64,
                speed_generation_ms: row.get::<_, i64>(9)?.max(0) as u64,
                est_speed_output_tokens: row.get::<_, i64>(10)?.max(0) as u64,
                est_speed_duration_ms: row.get::<_, i64>(11)?.max(0) as u64,
                first_token_median_ms,
                est_first_token_median_ms,
            })
        };

        let rows = stmt.query_map(param_refs.as_slice(), row_mapper)?;

        let mut stats = Vec::new();
        for row in rows {
            stats.push(row?);
        }

        Ok(stats)
    }

    /// 获取模型统计
    pub fn get_model_stats(
        &self,
        start_date: Option<i64>,
        end_date: Option<i64>,
        app_type: Option<&str>,
        provider_name: Option<&str>,
        model: Option<&str>,
    ) -> Result<Vec<ModelStats>, AppError> {
        let conn = lock_conn!(self.conn);

        let filter = UsageFilter {
            app_type,
            provider_name,
            model,
            pricing: OnceCell::new(),
        };
        let (detail_where, detail_params) = filter
            .detail_where(&conn, start_date, end_date)?
            .into_where();
        let detail_join = filter.join("l", "p");

        let rollup_bounds = compute_rollup_date_bounds(start_date, end_date)?;
        let (rollup_where, rollup_params) =
            filter.rollup_where(&conn, &rollup_bounds)?.into_where();
        let rollup_join = filter.join("r", "p2");

        // UNION detail logs + rollup data
        //
        // 分组键用「有效计价模型」：pricing_model 非空时优先（成本就是按它的
        // 定价算的，金额与定价表自洽），NULL/'' 回落 model。默认 response 计价
        // 模式下两者相同，行为不变；request 模式 + 路由接管下，钱挂在实际计价
        // 基准名下，而不是上游回显/客户端别名名下。
        let real_total_detail = real_total_tokens_sql("l");
        let real_total_rollup = real_total_tokens_sql("r");
        let detail_model = effective_model_sql("l");
        let rollup_model = effective_model_sql("r");
        let speed_ok = speed_eligible_sql("l");
        let est_ok = speed_estimate_eligible_sql("l");
        let sql = format!(
            "SELECT
                model,
                SUM(request_count) as request_count,
                SUM(total_tokens) as total_tokens,
                SUM(total_cost) as total_cost,
                SUM(success_count) as success_count,
                SUM(speed_output) as speed_output,
                SUM(speed_gen_ms) as speed_gen_ms,
                SUM(est_output) as est_output,
                SUM(est_ms) as est_ms
            FROM (
                SELECT {detail_model} as model,
                    COUNT(*) as request_count,
                    COALESCE(SUM({real_total_detail}), 0) as total_tokens,
                    COALESCE(SUM(CAST(l.total_cost_usd AS REAL)), 0) as total_cost,
                    COALESCE(SUM(CASE WHEN l.status_code >= 200 AND l.status_code < 300 THEN 1 ELSE 0 END), 0) as success_count,
                    COALESCE(SUM(CASE WHEN {speed_ok} THEN l.output_tokens ELSE 0 END), 0) as speed_output,
                    COALESCE(SUM(CASE WHEN {speed_ok} THEN l.latency_ms - l.first_token_ms ELSE 0 END), 0) as speed_gen_ms,
                    COALESCE(SUM(CASE WHEN {est_ok} THEN l.output_tokens ELSE 0 END), 0) as est_output,
                    COALESCE(SUM(CASE WHEN {est_ok} THEN l.latency_ms ELSE 0 END), 0) as est_ms
                FROM proxy_request_logs l
                {detail_join}
                {detail_where}
                GROUP BY {detail_model}
                UNION ALL
                SELECT {rollup_model},
                    COALESCE(SUM(r.request_count), 0),
                    COALESCE(SUM({real_total_rollup}), 0),
                    COALESCE(SUM(CAST(r.total_cost_usd AS REAL)), 0),
                    COALESCE(SUM(r.success_count), 0),
                    0,
                    0,
                    0,
                    0
                FROM usage_daily_rollups r
                {rollup_join}
                {rollup_where}
                GROUP BY {rollup_model}
            )
            GROUP BY model
            ORDER BY total_cost DESC"
        );

        let mut stmt = conn.prepare(&sql)?;
        let mut params: Vec<&dyn rusqlite::ToSql> =
            detail_params.iter().map(|p| p.as_ref()).collect();
        params.extend(rollup_params.iter().map(|p| p.as_ref()));
        let rows = stmt.query_map(params.as_slice(), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?.max(0) as u64,
                row.get::<_, i64>(2)?.max(0) as u64,
                row.get::<_, f64>(3)?,
                row.get::<_, i64>(4)?.max(0) as u64,
                row.get::<_, i64>(5)?.max(0) as u64,
                row.get::<_, i64>(6)?.max(0) as u64,
                row.get::<_, i64>(7)?.max(0) as u64,
                row.get::<_, i64>(8)?.max(0) as u64,
            ))
        })?;
        let mut grouped: HashMap<String, (ModelStats, f64, u64)> = HashMap::new();
        let mut model_cases = Vec::new();
        for row in rows {
            let (raw, count, tokens, cost, successes, output, ms, est_output, est_ms) = row?;
            let model = statistics_model_with(filter.pricing(&conn)?, &raw)?;
            if model != raw {
                // 来自数据库的模型名作为 SQL 字符串字面量使用。
                model_cases.push(format!(
                    "WHEN '{}' THEN '{}'",
                    raw.replace('\'', "''"),
                    model.replace('\'', "''")
                ));
            }
            let (stats, total_cost, success_count) =
                grouped.entry(model.clone()).or_insert_with(|| {
                    (
                        ModelStats {
                            model,
                            request_count: 0,
                            total_tokens: 0,
                            total_cost: String::new(),
                            avg_cost_per_request: String::new(),
                            success_rate: 0.0,
                            speed_output_tokens: 0,
                            speed_generation_ms: 0,
                            est_speed_output_tokens: 0,
                            est_speed_duration_ms: 0,
                            first_token_median_ms: None,
                            est_first_token_median_ms: None,
                        },
                        0.0,
                        0,
                    )
                });
            stats.request_count += count;
            stats.total_tokens += tokens;
            stats.speed_output_tokens += output;
            stats.speed_generation_ms += ms;
            stats.est_speed_output_tokens += est_output;
            stats.est_speed_duration_ms += est_ms;
            *total_cost += cost;
            *success_count += successes;
        }

        // 首字时间按合并后的全部样本取中位数，不能平均各档位的中位数。
        let median_model = if model_cases.is_empty() {
            detail_model
        } else {
            format!(
                "CASE {detail_model} {} ELSE {detail_model} END",
                model_cases.join(" ")
            )
        };
        let detail_refs: Vec<&dyn rusqlite::ToSql> =
            detail_params.iter().map(|p| p.as_ref()).collect();
        let from_sql = format!("FROM proxy_request_logs l {detail_join}");
        let (first_token_ms, est_first_token_ms) = first_token_medians(
            &conn,
            MedianKey::Single(&median_model),
            &from_sql,
            &detail_where,
            &detail_refs,
        )?;
        let mut stats: Vec<_> = grouped
            .into_values()
            .map(|(mut stat, cost, successes)| {
                stat.total_cost = format!("{cost:.6}");
                if stat.request_count > 0 {
                    stat.avg_cost_per_request = format!("{:.6}", cost / stat.request_count as f64);
                    stat.success_rate = successes as f32 / stat.request_count as f32 * 100.0;
                } else {
                    stat.avg_cost_per_request = "0.000000".to_string();
                }
                stat.first_token_median_ms = first_token_ms.get(&stat.model).copied();
                stat.est_first_token_median_ms = est_first_token_ms.get(&stat.model).copied();
                (stat, cost)
            })
            .collect();
        stats.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.model.cmp(&b.0.model)));
        let stats = stats.into_iter().map(|(stat, _)| stat).collect();

        Ok(stats)
    }

    /// 获取请求日志列表（分页）
    pub fn get_request_logs(
        &self,
        filters: &LogFilters,
        page: u32,
        page_size: u32,
    ) -> Result<PaginatedLogs, AppError> {
        if !(1..=1000).contains(&page_size) {
            return Err(AppError::InvalidInput(
                "Log page size must be between 1 and 1000".into(),
            ));
        }
        let conn = lock_conn!(self.conn);
        let columns = super::request_traces::attempt_columns(&conn)?;
        let table = if filters.attempts {
            super::request_traces::attempt_details_sql(&columns)
        } else {
            "proxy_request_logs"
        };

        let filter = UsageFilter {
            app_type: filters.app_type.as_deref(),
            provider_name: filters.provider_name.as_deref(),
            model: filters.model.as_deref(),
            pricing: OnceCell::new(),
        };
        let mut conditions = SqlWhere::default();
        conditions.push_condition(if filters.attempts {
            supported_usage_apps_sql("l.app_type")
        } else {
            effective_usage_log_filter_for_range(&conn, "l", filters.start_date, filters.end_date)?
        });
        filter.push_to(&conn, &mut conditions, "l", "p")?;
        if let Some(status) = filters.status_code {
            conditions.push("l.status_code = ?", status as i64);
        }
        if let Some(class) = filters.status_class {
            if !(1..=5).contains(&class) {
                return Err(AppError::InvalidInput(
                    "Status class must be between 1 and 5".into(),
                ));
            }
            conditions.push("l.status_code >= ?", i64::from(class) * 100);
            conditions.push("l.status_code <= ?", i64::from(class) * 100 + 99);
        }
        if let Some(start) = filters.start_date {
            conditions.push("l.created_at >= ?", start);
        }
        if let Some(end) = filters.end_date {
            conditions.push("l.created_at <= ?", end);
        }
        let (where_clause, mut params) = conditions.into_where();

        // 获取总数
        let count_sql = format!(
            "SELECT COUNT(*) FROM {table} l
             LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
             {where_clause}"
        );
        let mut count_cache = lock_conn!(self.log_count_cache);
        let total: u32 = match cached_log_count(&count_cache, &conn, filters)? {
            Some(total) => total,
            None => {
                // total_changes only tracks this connection. data_version also
                // detects writes committed by another GUI/CLI connection.
                let data_version = conn.query_row("PRAGMA data_version", [], |row| row.get(0))?;
                let count_params: Vec<&dyn rusqlite::ToSql> =
                    params.iter().map(|p| p.as_ref()).collect();
                let total = conn.query_row(&count_sql, count_params.as_slice(), |row| {
                    row.get::<_, u32>(0)
                })?;
                *count_cache = Some(LogCountCache {
                    key: log_count_cache_key(filters),
                    end_date: filters.end_date,
                    changes: connection_total_changes(&conn)?,
                    data_version,
                    computed_at: std::time::Instant::now(),
                    total,
                });
                total
            }
        };
        drop(count_cache);

        // 获取数据
        let offset = i64::from(page) * i64::from(page_size);
        params.push(Box::new(page_size as i64));
        params.push(Box::new(offset));

        let fresh_input = fresh_input_sql("l");
        let logs_pname = provider_name_coalesce("l", "p");
        let sql = format!(
            "SELECT l.request_id, l.provider_id, {logs_pname} as provider_name, l.app_type, l.model,
                    l.request_model, l.cost_multiplier,
                    l.input_tokens, l.output_tokens, l.cache_read_tokens, l.cache_creation_tokens,
                    l.input_cost_usd, l.output_cost_usd, l.cache_read_cost_usd, l.cache_creation_cost_usd, l.total_cost_usd,
                    l.is_streaming, l.latency_ms, l.first_token_ms, l.duration_ms,
                    l.status_code, l.error_message, l.created_at, l.data_source, l.pricing_model,
                    l.input_token_semantics, l.cache_creation_1h_tokens, {fresh_input}, l.session_id
             FROM {table} l
             LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
             {where_clause}
             ORDER BY l.created_at DESC, l.request_id DESC
             LIMIT ? OFFSET ?"
        );

        let mut stmt = conn.prepare(&sql)?;
        let params_refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
        let rows = stmt.query_map(params_refs.as_slice(), |row| {
            let mut log = row_to_request_log_detail(row)?;
            let session: Option<String> = row.get(28)?;
            log.attributed_provider_name =
                attribution::provider_name(&conn, &columns, &log, session.as_deref())?;
            Ok(log)
        })?;

        let mut logs = Vec::new();
        let mut pricing_cache = HashMap::new();

        for row in rows {
            let mut log = row?;
            super::request_traces::enrich(&conn, &mut log)?;
            Self::maybe_backfill_log_costs(&conn, &mut log, &mut pricing_cache)?;
            logs.push(log);
        }

        Ok(PaginatedLogs {
            data: logs,
            total,
            page,
            page_size,
        })
    }

    /// 获取单个请求详情
    pub fn get_request_detail(
        &self,
        request_id: &str,
    ) -> Result<Option<RequestLogDetail>, AppError> {
        let conn = lock_conn!(self.conn);

        let columns = super::request_traces::attempt_columns(&conn)?;
        let table = if request_id.starts_with("attempt:") {
            super::request_traces::attempt_details_sql(&columns)
        } else {
            "proxy_request_logs"
        };
        let fresh_input = fresh_input_sql("l");
        let detail_pname = provider_name_coalesce("l", "p");
        let supported_apps = supported_usage_apps_sql("l.app_type");
        let detail_sql = format!(
            "SELECT l.request_id, l.provider_id, {detail_pname} as provider_name, l.app_type, l.model,
                    l.request_model, l.cost_multiplier,
                    l.input_tokens, l.output_tokens, l.cache_read_tokens, l.cache_creation_tokens,
                    l.input_cost_usd, l.output_cost_usd, l.cache_read_cost_usd, l.cache_creation_cost_usd, l.total_cost_usd,
                    l.is_streaming, l.latency_ms, l.first_token_ms, l.duration_ms,
                    l.status_code, l.error_message, l.created_at, l.data_source, l.pricing_model,
                    l.input_token_semantics, l.cache_creation_1h_tokens, {fresh_input}, l.session_id
             FROM {table} l
             LEFT JOIN providers p ON l.provider_id = p.id AND l.app_type = p.app_type
             WHERE {supported_apps} AND l.request_id = ?"
        );
        let result = conn.query_row(&detail_sql, [request_id], |row| {
            let mut log = row_to_request_log_detail(row)?;
            let session: Option<String> = row.get(28)?;
            log.attributed_provider_name =
                attribution::provider_name(&conn, &columns, &log, session.as_deref())?;
            Ok(log)
        });

        match result {
            Ok(mut detail) => {
                super::request_traces::enrich(&conn, &mut detail)?;
                let mut pricing_cache = HashMap::new();
                Self::maybe_backfill_log_costs(&conn, &mut detail, &mut pricing_cache)?;
                Ok(Some(detail))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 检查 Provider 使用限额
    pub fn check_provider_limits(
        &self,
        provider_id: &str,
        app_type: &str,
    ) -> Result<ProviderLimitStatus, AppError> {
        let conn = lock_conn!(self.conn);

        // Deleted providers may still have historical spend. Only a missing row
        // means no configured limit; a damaged store must not look like $0.
        let (daily_usage, monthly_usage, meta): (f64, f64, Option<String>) = conn.query_row(
            PROVIDER_PERIOD_SPEND,
            params![provider_id, app_type, "now"],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let meta = meta
            .map(|raw| serde_json::from_str::<serde_json::Value>(&raw))
            .transpose()
            .map_err(|e| AppError::Database(format!("Invalid provider metadata: {e}")))?;
        let limit = |key: &str| -> Result<Option<f64>, AppError> {
            match meta.as_ref().and_then(|m| m.get(key)) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(value) => value
                    .as_str()
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|n| n.is_finite())
                    .map(Some)
                    .ok_or_else(|| AppError::Database(format!("Invalid provider limit: {key}"))),
            }
        };
        let (limit_daily, limit_monthly) = (limit("limitDailyUsd")?, limit("limitMonthlyUsd")?);

        let daily_exceeded = limit_daily
            .map(|limit| daily_usage >= limit)
            .unwrap_or(false);
        let monthly_exceeded = limit_monthly
            .map(|limit| monthly_usage >= limit)
            .unwrap_or(false);

        Ok(ProviderLimitStatus {
            provider_id: provider_id.to_string(),
            daily_usage: format!("{daily_usage:.6}"),
            daily_limit: limit_daily.map(|l| format!("{l:.2}")),
            daily_exceeded,
            monthly_usage: format!("{monthly_usage:.6}"),
            monthly_limit: limit_monthly.map(|l| format!("{l:.2}")),
            monthly_exceeded,
        })
    }
}

/// Provider 限额状态
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderLimitStatus {
    pub provider_id: String,
    pub daily_usage: String,
    pub daily_limit: Option<String>,
    pub daily_exceeded: bool,
    pub monthly_usage: String,
    pub monthly_limit: Option<String>,
    pub monthly_exceeded: bool,
}

type PricingInfo = ModelPricing;

impl Database {
    /// Recalculate stored zero-cost usage rows once pricing becomes available.
    pub fn backfill_missing_usage_costs(&self) -> Result<u64, AppError> {
        self.backfill_cost_pages(None)
    }

    pub fn backfill_missing_usage_costs_for_model(&self, model_id: &str) -> Result<u64, AppError> {
        self.backfill_cost_pages(Some(model_id))
    }

    fn backfill_cost_pages(&self, model_id: Option<&str>) -> Result<u64, AppError> {
        let target = model_id.map(model_pricing_candidates);
        let bounds: (Option<i64>, Option<i64>) = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT (SELECT MIN(rowid) FROM proxy_request_logs),
                                   (SELECT MAX(rowid) FROM proxy_request_logs)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?
        };
        let (Some(mut first), Some(last)) = bounds else {
            return Ok(0);
        };
        let mut updated = 0;
        loop {
            let end = {
                let conn = lock_conn!(self.conn);
                let tx = conn.unchecked_transaction()?;
                let end: Option<i64> = tx.query_row(
                    "SELECT MAX(rowid) FROM (SELECT rowid FROM proxy_request_logs
                     WHERE rowid BETWEEN ?1 AND ?2 ORDER BY rowid LIMIT 512)",
                    params![first, last],
                    |r| r.get(0),
                )?;
                let Some(end) = end else { break };
                updated += Self::backfill_cost_batch(
                    &tx,
                    "rowid BETWEEN ?1 AND ?2",
                    [first, end],
                    target.as_deref(),
                )?;
                tx.commit()?;
                end
            };
            if end >= last {
                break;
            }
            first = end + 1;
            std::thread::yield_now();
        }
        Ok(updated)
    }

    pub(super) fn backfill_cost_batch(
        conn: &Connection,
        selection: &str,
        params: impl rusqlite::Params,
        target: Option<&[PricingCandidate]>,
    ) -> Result<u64, AppError> {
        let fresh_input = fresh_input_sql("");
        let base_sql = format!(
            "SELECT request_id, provider_id, NULL AS provider_name, app_type, model, request_model,
                        cost_multiplier,
                        input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                        input_cost_usd, output_cost_usd, cache_read_cost_usd,
                        cache_creation_cost_usd, total_cost_usd, is_streaming, latency_ms,
                        first_token_ms, duration_ms, status_code, error_message, created_at,
                        data_source, pricing_model, input_token_semantics, cache_creation_1h_tokens, {fresh_input}
             FROM proxy_request_logs
             WHERE CAST(total_cost_usd AS REAL) <= 0
               AND (input_tokens > 0 OR output_tokens > 0
                    OR cache_read_tokens > 0 OR cache_creation_tokens > 0)");

        let mut logs = {
            let mut stmt = conn.prepare(&format!("{base_sql} AND ({selection})"))?;
            let rows = stmt.query_map(params, row_to_request_log_detail)?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut pricing_cache = HashMap::new();
        let mut updated = 0;
        for log in &mut logs {
            if target.is_some_and(|models| !log_pricing_scope_matches(log, models)) {
                continue;
            }
            if Self::maybe_backfill_log_costs(conn, log, &mut pricing_cache)? {
                updated += 1;
            }
        }
        Ok(updated)
    }

    /// 尝试为单条 log 回填成本字段。返回是否实际写入（true=已 UPDATE，false=跳过）。
    fn maybe_backfill_log_costs(
        conn: &Connection,
        log: &mut RequestLogDetail,
        pricing_cache: &mut HashMap<String, ModelPricing>,
    ) -> Result<bool, AppError> {
        let existing_cost = rust_decimal::Decimal::from_str(&log.total_cost_usd)
            .unwrap_or(rust_decimal::Decimal::ZERO);
        let has_cost = existing_cost > rust_decimal::Decimal::ZERO;
        let has_usage = log.input_tokens > 0
            || log.output_tokens > 0
            || log.cache_read_tokens > 0
            || log.cache_creation_tokens > 0;

        if has_cost || !has_usage {
            return Ok(false);
        }

        let mut pricing = match Self::get_log_model_pricing_cached(conn, pricing_cache, log)? {
            Some(info) => info,
            None => return Ok(false),
        };
        let model = log
            .pricing_model
            .as_deref()
            .filter(|model| !is_placeholder_pricing_model(model))
            .unwrap_or_else(|| {
                if is_placeholder_pricing_model(&log.model) {
                    log.request_model.as_deref().unwrap_or(&log.model)
                } else {
                    &log.model
                }
            });
        crate::proxy::usage::codex_pricing::adjust_context(
            &mut pricing,
            &log.app_type,
            model,
            log.input_tokens,
        );
        let multiplier =
            rust_decimal::Decimal::from_str(&log.cost_multiplier).unwrap_or_else(|e| {
                log::warn!(
                    "历史用量倍率解析失败 request_id={}: {} - {e}",
                    log.request_id,
                    log.cost_multiplier
                );
                rust_decimal::Decimal::ONE
            });

        // 与 CostCalculator::calculate_for_app 保持一致的计算逻辑：
        // 1. 历史 cache-inclusive 行只包含 cache read；新 total 行还包含 cache write。
        // 2. Claude/Anthropic 的 input_tokens 已经是 fresh input，不能再次扣减
        // 3. 各项成本是基础成本（不含倍率），倍率只作用于最终总价
        let cache_inclusive_app =
            crate::database::sql_helpers::is_cache_inclusive_app(log.app_type.as_str());
        let billable_input_tokens =
            if !cache_inclusive_app || log.input_token_semantics == INPUT_TOKEN_SEMANTICS_FRESH {
                log.input_tokens as u64
            } else if log.input_token_semantics == INPUT_TOKEN_SEMANTICS_TOTAL {
                (log.input_tokens as u64)
                    .saturating_sub(log.cache_read_tokens as u64)
                    .saturating_sub(log.cache_creation_tokens as u64)
            } else {
                // v12 and earlier: input included cache reads but excluded cache writes.
                (log.input_tokens as u64).saturating_sub(log.cache_read_tokens as u64)
            };
        // Normalize legacy input semantics first, then use the same calculator
        // as live requests, including the one-hour cache-write surcharge.
        let usage = crate::proxy::usage::parser::TokenUsage {
            input_tokens: billable_input_tokens as u32,
            output_tokens: log.output_tokens,
            cache_read_tokens: log.cache_read_tokens,
            cache_creation_tokens: log.cache_creation_tokens,
            cache_creation_1h_tokens: log.cache_creation_1h_tokens,
            ..Default::default()
        };
        let crate::proxy::usage::calculator::CostBreakdown {
            input_cost,
            output_cost,
            cache_read_cost,
            cache_creation_cost,
            total_cost,
        } = crate::proxy::usage::calculator::CostCalculator::calculate_for_app(
            "claude", &usage, &pricing, multiplier,
        );
        // 单价全为 0（免费模型）时算出来仍是 0，写回去下次照样当缺价，只是白白 UPDATE。
        if total_cost.is_zero() {
            return Ok(false);
        }

        // 至少 6 位小数、不截断：只存 6 位会把极小额（几个 token、低倍率）写成 0，
        // 下次读取又被当成缺价重算。界面显示时再舍入。
        fn cost_string(value: rust_decimal::Decimal) -> String {
            let value = value.normalize();
            if value.scale() < 6 {
                format!("{value:.6}")
            } else {
                value.to_string()
            }
        }
        log.input_cost_usd = cost_string(input_cost);
        log.output_cost_usd = cost_string(output_cost);
        log.cache_read_cost_usd = cost_string(cache_read_cost);
        log.cache_creation_cost_usd = cost_string(cache_creation_cost);
        log.total_cost_usd = cost_string(total_cost);

        conn.execute(
            "UPDATE proxy_request_logs
             SET input_cost_usd = ?1,
                 output_cost_usd = ?2,
                 cache_read_cost_usd = ?3,
                 cache_creation_cost_usd = ?4,
                 total_cost_usd = ?5
             WHERE request_id = ?6",
            params![
                log.input_cost_usd,
                log.output_cost_usd,
                log.cache_read_cost_usd,
                log.cache_creation_cost_usd,
                log.total_cost_usd,
                log.request_id
            ],
        )
        .map_err(|e| AppError::Database(format!("更新请求成本失败: {e}")))?;

        Ok(true)
    }

    fn get_model_pricing_cached(
        conn: &Connection,
        cache: &mut HashMap<String, ModelPricing>,
        model: &str,
    ) -> Result<Option<ModelPricing>, AppError> {
        if let Some(info) = cache.get(model) {
            return Ok(Some(info.clone()));
        }

        let row = find_model_pricing_row(conn, model)?;
        let Some((input, output, cache_read, cache_creation)) = row else {
            return Ok(None);
        };

        let pricing = PricingInfo {
            input_cost_per_million: rust_decimal::Decimal::from_str(&input)
                .map_err(|e| AppError::Database(format!("解析输入价格失败: {e}")))?,
            output_cost_per_million: rust_decimal::Decimal::from_str(&output)
                .map_err(|e| AppError::Database(format!("解析输出价格失败: {e}")))?,
            cache_read_cost_per_million: rust_decimal::Decimal::from_str(&cache_read)
                .map_err(|e| AppError::Database(format!("解析缓存读取价格失败: {e}")))?,
            cache_creation_cost_per_million: rust_decimal::Decimal::from_str(&cache_creation)
                .map_err(|e| AppError::Database(format!("解析缓存写入价格失败: {e}")))?,
        };

        cache.insert(model.to_string(), pricing.clone());
        Ok(Some(pricing))
    }

    fn get_log_model_pricing_cached(
        conn: &Connection,
        cache: &mut HashMap<String, ModelPricing>,
        log: &RequestLogDetail,
    ) -> Result<Option<ModelPricing>, AppError> {
        // 写入时的计价基准已落库（v11+）：回填只按它重算，找不到就保持 0 成本
        // 等补价。不能换用 model/request_model 猜——路由接管 + request 计价模式下
        // 三者可能各不相同（model=上游回显、request_model=客户端别名、
        // pricing_model=实际出站模型），换基准会按错误价格永久固化。
        // 占位符（"" = 未计价错误行 / "unknown"）视同缺失，走历史行逻辑。
        if let Some(pricing_model) = log
            .pricing_model
            .as_deref()
            .filter(|pm| !is_placeholder_pricing_model(pm))
        {
            return Self::get_model_pricing_cached(conn, cache, pricing_model);
        }

        if let Some(pricing) = Self::get_model_pricing_cached(conn, cache, &log.model)? {
            return Ok(Some(pricing));
        }

        // 仅当 model 列是占位符（解析失败留下的 ""/"unknown" 等）时才回退到
        // request_model 定价。model 是真实模型名但缺定价时必须保持 0 成本等待
        // 补价：路由接管下 request_model 是客户端别名（如 claude-sonnet-4-6），
        // 按别名回填会把真实上游模型的 tokens 按错误价格永久固化（行一旦有成本
        // 就不再进入回填范围）。
        if !is_placeholder_pricing_model(&log.model) {
            return Ok(None);
        }

        let Some(request_model) = log.request_model.as_deref() else {
            return Ok(None);
        };
        if request_model == log.model {
            return Ok(None);
        }

        Self::get_model_pricing_cached(conn, cache, request_model)
    }
}

pub fn find_model_pricing(conn: &Connection, model_id: &str) -> Option<ModelPricing> {
    find_model_pricing_row(conn, model_id)
        .ok()
        .flatten()
        .and_then(|(input, output, cache_read, cache_creation)| {
            ModelPricing::from_strings(&input, &output, &cache_read, &cache_creation).ok()
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PricingCandidate {
    model_id: String,
    allow_prefix_match: bool,
}

/// 直接定价查询：只认精确匹配及命名空间/版本/日期/点号标准化后的精确匹配，
/// 不走推理档位回退，也不走 `LIKE 'base-%'` 前缀匹配，避免缺失基础定价时借用邻近档位价格。
/// 也不查点号 Claude 别名：主查价里别名排在前缀之后，这里没有前缀层，查了会和实际计费的基础价不一致。
fn find_direct_model_pricing_row(
    conn: &impl PricingLookup,
    model_id: &str,
) -> Result<Option<(String, String, String, String)>, AppError> {
    let cleaned = clean_model_id_for_pricing(model_id);
    if is_placeholder_pricing_model(&cleaned) {
        return Ok(None);
    }

    let mut candidates = Vec::new();
    let mut queue = VecDeque::from([cleaned]);
    while let Some(candidate) = queue.pop_front() {
        if candidate.is_empty() || candidates.iter().any(|existing| existing == &candidate) {
            continue;
        }
        candidates.push(candidate.clone());
        if let Some(stripped) = strip_known_model_namespace(&candidate) {
            queue.push_back(stripped);
        }
        if let Some(stripped) = strip_bedrock_model_version_suffix(&candidate) {
            queue.push_back(stripped);
        }
        if candidate.starts_with("claude-") && candidate.contains('.') {
            queue.push_back(candidate.replace('.', "-"));
        }
        if let Some(stripped) = strip_model_date_suffix(&candidate) {
            queue.push_back(stripped);
        }
    }

    for candidate in &candidates {
        if let Some(row) = conn.exact(candidate)? {
            return Ok(Some(row));
        }
    }

    Ok(None)
}

pub fn find_model_pricing_row(
    conn: &Connection,
    model: &str,
) -> Result<Option<PricingRow>, AppError> {
    lookup_model_pricing(conn, model)
}
#[cfg(test)]
fn statistics_model(conn: &Connection, model: &str) -> Result<String, AppError> {
    statistics_model_with(conn, model)
}
fn lookup_model_pricing(
    conn: &impl PricingLookup,
    model_id: &str,
) -> Result<Option<(String, String, String, String)>, AppError> {
    let candidates = model_pricing_candidates(model_id);
    if candidates.is_empty() {
        return Ok(None);
    }

    for candidate in &candidates {
        if let Some(row) = conn.exact(&candidate.model_id)? {
            return Ok(Some(row));
        }
    }

    for candidate in &candidates {
        if candidate.allow_prefix_match && should_try_pricing_prefix_match(&candidate.model_id) {
            if let Some(row) = conn.prefix(&candidate.model_id)? {
                return Ok(Some(row));
            }
        }
    }

    for candidate in &candidates {
        if let Some(row) = conn.dotted_claude_alias(&candidate.model_id)? {
            return Ok(Some(row));
        }
    }

    Ok(None)
}

/// 精准回填的行筛选：log 的任一模型字段归一化后与目标模型的 candidates 相交，
/// 或可按查价层的前缀规则命中目标，即视为相关。镜像 find_model_pricing_row 的
/// 匹配语义，宁可误纳（后续查价会兜底）不可漏筛。
fn log_pricing_scope_matches(
    log: &RequestLogDetail,
    target_candidates: &[PricingCandidate],
) -> bool {
    [
        Some(log.model.as_str()),
        log.request_model.as_deref(),
        log.pricing_model.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|field| {
        model_pricing_candidates(field).iter().any(|candidate| {
            target_candidates.iter().any(|target| {
                target.model_id == candidate.model_id
                    || (candidate.allow_prefix_match
                        && should_try_pricing_prefix_match(&candidate.model_id)
                        && target
                            .model_id
                            .strip_prefix(candidate.model_id.as_str())
                            .is_some_and(|rest| rest.starts_with('-')))
            })
        })
    })
}

pub fn is_placeholder_pricing_model(model_id: &str) -> bool {
    let normalized = model_id.trim().to_ascii_lowercase();
    normalized.is_empty() || matches!(normalized.as_str(), "unknown" | "null" | "none")
}

type PricingRow = (String, String, String, String);

trait PricingLookup {
    fn exact(&self, model: &str) -> Result<Option<PricingRow>, AppError>;
    fn prefix(&self, model: &str) -> Result<Option<PricingRow>, AppError>;
    /// Exact match against a dotted Claude row's dashed alias; see
    /// [`dotted_claude_pricing_alias`].
    fn dotted_claude_alias(&self, model: &str) -> Result<Option<PricingRow>, AppError>;
}

impl PricingLookup for Connection {
    fn exact(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        query_model_pricing_exact(self, model)
    }
    fn prefix(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        query_model_pricing_prefix(self, model)
    }
    fn dotted_claude_alias(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        query_model_pricing_dotted_claude_alias(self, model)
    }
}

/// models.dev aggregators (OpenRouter, Kilo, Vercel, ...) spell Claude versions with a
/// dot (`claude-mythos-5.2`), and importing them keeps that spelling, while Anthropic and
/// Claude Code use dashes (`claude-mythos-5-2`). Such a row answers to its dashed form,
/// but only after every real exact and prefix match has failed, so it never replaces a
/// price that already matched. Only `claude-*`: a dot is the official spelling of
/// `gpt-5.2`, `gemini-2.5` and the non-Anthropic models Claude Desktop prefixes with
/// `claude-`, mirroring the dot rule in [`model_pricing_candidates`].
fn dotted_claude_pricing_alias(model_id: &str) -> Option<String> {
    let model_id = model_id.to_ascii_lowercase();
    let rest = model_id.strip_prefix("claude-")?;
    let other_family = [
        "abab",
        "ark-code",
        "arctic",
        "astron",
        "codex",
        "command-r",
        "deepseek",
        "doubao",
        "ernie",
        "gemini",
        "gemma",
        "glm",
        "gpt",
        "grok",
        "hermes",
        "hy3",
        "hunyuan",
        "jamba",
        "kimi",
        "lfm",
        "llama",
        "longcat",
        "mercury",
        "mimo",
        "minimax",
        "mistral",
        "mixtral",
        "moonshot",
        "nemotron",
        "nova-",
        "openai",
        "qianfan",
        "qwen",
        "seed-",
        "solar",
        "stepfun",
    ]
    .iter()
    .any(|marker| rest.starts_with(marker));
    (rest.contains('.') && !other_family).then(|| model_id.replace('.', "-"))
}

/// A statistics request owns one immutable pricing snapshot. Every reasoning
/// suffix lookup is then a hash lookup, and subsequent requests see all edits,
/// imports and transaction rollbacks without a second invalidation protocol.
struct PricingCatalog {
    exact: HashMap<String, PricingRow>,
    prefixes: HashMap<String, PricingRow>,
    dotted_claude_aliases: HashMap<String, PricingRow>,
}

impl PricingCatalog {
    fn load(conn: &Connection) -> Result<Self, AppError> {
        let mut stmt = conn.prepare(
            "SELECT model_id, input_cost_per_million, output_cost_per_million,
            cache_read_cost_per_million, cache_creation_cost_per_million FROM model_pricing
            ORDER BY LENGTH(model_id), rowid",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ),
            ))
        })?;
        let mut catalog = Self {
            exact: HashMap::new(),
            prefixes: HashMap::new(),
            dotted_claude_aliases: HashMap::new(),
        };
        for row in rows {
            let (model, pricing) = row?;
            let model = model.to_ascii_lowercase();
            // Rows sharing an alias have the same length, so the first by rowid wins,
            // as in `query_model_pricing_dotted_claude_alias`.
            if let Some(alias) = dotted_claude_pricing_alias(&model) {
                catalog
                    .dotted_claude_aliases
                    .entry(alias)
                    .or_insert_with(|| pricing.clone());
            }
            for (at, _) in model.match_indices('-') {
                catalog
                    .prefixes
                    .entry(model[..at].to_string())
                    .or_insert_with(|| pricing.clone());
            }
            catalog.exact.entry(model).or_insert(pricing);
        }
        Ok(catalog)
    }
}

impl PricingLookup for PricingCatalog {
    fn exact(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        Ok(self.exact.get(&model.to_ascii_lowercase()).cloned())
    }
    fn prefix(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        Ok(self.prefixes.get(&model.to_ascii_lowercase()).cloned())
    }
    fn dotted_claude_alias(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        Ok(self
            .dotted_claude_aliases
            .get(&model.to_ascii_lowercase())
            .cloned())
    }
}

fn query_model_pricing_dotted_claude_alias(
    conn: &Connection,
    model_id: &str,
) -> Result<Option<PricingRow>, AppError> {
    let model_id = model_id.to_ascii_lowercase();
    if !model_id.starts_with("claude-") {
        return Ok(None);
    }
    let mut stmt = conn.prepare(
        "SELECT model_id, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
         FROM model_pricing
         WHERE model_id LIKE 'claude-%' AND instr(model_id, '.') > 0
         ORDER BY rowid",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            (
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ),
        ))
    })?;
    for row in rows {
        let (row_model, pricing) = row?;
        if dotted_claude_pricing_alias(&row_model).as_deref() == Some(model_id.as_str()) {
            return Ok(Some(pricing));
        }
    }
    Ok(None)
}

fn query_model_pricing_exact(
    conn: &Connection,
    model_id: &str,
) -> Result<Option<(String, String, String, String)>, AppError> {
    conn.query_row(
        "SELECT input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
         FROM model_pricing
         WHERE model_id = ?1 COLLATE NOCASE ORDER BY rowid LIMIT 1",
        [model_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    )
    .optional()
    .map_err(|e| AppError::Database(format!("查询模型定价失败: {e}")))
}

fn query_model_pricing_prefix(
    conn: &Connection,
    model_id: &str,
) -> Result<Option<(String, String, String, String)>, AppError> {
    let escaped = model_id
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let pattern = format!("{escaped}-%");
    conn.query_row(
        "SELECT input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
         FROM model_pricing
         WHERE model_id LIKE ?1 ESCAPE '\\'
         ORDER BY LENGTH(model_id) ASC, rowid
         LIMIT 1",
        [pattern],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    )
    .optional()
    .map_err(|e| AppError::Database(format!("查询模型前缀定价失败: {e}")))
}

fn model_pricing_candidates(model_id: &str) -> Vec<PricingCandidate> {
    let cleaned = clean_model_id_for_pricing(model_id);
    if is_placeholder_pricing_model(&cleaned) {
        return Vec::new();
    }

    // Only known snapshot and gateway spellings. Never let an inferred ID
    // pick up a longer sibling's price through the prefix fallback.
    let raw = model_id.trim().to_ascii_lowercase();
    let alias = match cleaned.as_str() {
        "deepseek-v4.1-flash-1017" | "deepseek-v4p1-flash" => Some("deepseek-v4.1-flash"),
        "glm-5p3" => Some("glm-5.3"),
        "m3.1-flash"
            if raw
                .rsplit_once('/')
                .is_some_and(|(path, _)| path.rsplit('/').next() == Some("minimax")) =>
        {
            Some("minimax-m3.1-flash")
        }
        _ => None,
    };
    let mut candidates = Vec::new();
    if alias.is_some() && raw != cleaned {
        candidates.push(PricingCandidate {
            model_id: raw,
            allow_prefix_match: false,
        });
    }
    let mut queue = VecDeque::from([PricingCandidate {
        model_id: cleaned,
        allow_prefix_match: alias.is_none(),
    }]);
    if let Some(model_id) = alias {
        queue.push_back(PricingCandidate {
            model_id: model_id.to_owned(),
            allow_prefix_match: false,
        });
    }

    while let Some(candidate) = queue.pop_front() {
        let allow_prefix_match = candidate.allow_prefix_match;
        if !push_unique_candidate(&mut candidates, candidate.clone()) {
            continue;
        }
        let candidate = candidate.model_id;
        let push_derived = |queue: &mut VecDeque<PricingCandidate>, model_id: String| {
            queue.push_back(PricingCandidate {
                model_id,
                allow_prefix_match,
            });
        };

        if let Some(stripped) = strip_known_model_namespace(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_bedrock_model_version_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if let Some(alias) = dotted_claude_pricing_alias(&candidate) {
            push_derived(&mut queue, alias);
        }
        if let Some(stripped) = strip_model_date_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_reasoning_effort_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        // AGY's built-in subagents (such as browser) and native generations report
        // Gemini Flash thinking-level endpoints as `gemini-<ver>-flash-tiered`.
        // Keep the raw ID and any exact custom price; otherwise fall back only to an
        // exact `gemini-<ver>-flash` row so missing base Flash models never prefix-match
        // sibling `gemini-<ver>-flash-lite` or custom sub-tier entries.
        if let Some(stripped) = strip_gemini_flash_tiered_suffix(&candidate) {
            queue.push_back(PricingCandidate {
                model_id: stripped,
                allow_prefix_match: false,
            });
        }
        // AGY records "Claude Opus 4.6 (Thinking)" as `claude-opus-4.6-thinking`. Extended
        // thinking is billed at the model's own rates, so price it exactly like the base
        // Claude ID, including the usual short-ID-to-dated-row match (Sonnet 4.5 only has a
        // dated row). Only Claude: other `-thinking` IDs (such as `kimi-k2-thinking`) are
        // separately priced models.
        if let Some(stripped) = strip_claude_thinking_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
    }

    candidates
}

pub(crate) fn codex_pricing_model(model: &str) -> String {
    let model = clean_model_id_for_pricing(model);
    let model = strip_reasoning_effort_suffix(&model).unwrap_or(model);
    strip_model_date_suffix(&model).unwrap_or(model)
}

fn clean_model_id_for_pricing(model_id: &str) -> String {
    let normalized = model_id
        .rsplit_once('/')
        .map_or(model_id, |(_, r)| r)
        .split(':')
        .next()
        .unwrap_or(model_id)
        .trim()
        .replace('@', "-")
        .to_ascii_lowercase();

    normalized.trim_end_matches("[1m]").trim().to_string()
}

fn push_unique_candidate(
    candidates: &mut Vec<PricingCandidate>,
    candidate: PricingCandidate,
) -> bool {
    if candidate.model_id.is_empty() {
        return false;
    }
    if let Some(existing) = candidates
        .iter_mut()
        .find(|existing| existing.model_id == candidate.model_id)
    {
        if !existing.allow_prefix_match && candidate.allow_prefix_match {
            existing.allow_prefix_match = true;
            return true;
        }
        return false;
    }
    candidates.push(candidate);
    true
}

fn strip_known_model_namespace(model_id: &str) -> Option<String> {
    if let Some(pos) = model_id.rfind("claude-") {
        if pos > 0 {
            return Some(model_id[pos..].to_string());
        }
    }

    for marker in [
        "openai.",
        "anthropic.",
        "google.",
        "moonshot.",
        "moonshotai.",
        "bedrock.",
        "global.",
    ] {
        if let Some(stripped) = model_id.strip_prefix(marker) {
            return Some(stripped.to_string());
        }
    }

    None
}

fn strip_bedrock_model_version_suffix(model_id: &str) -> Option<String> {
    let (base, suffix) = model_id.rsplit_once("-v")?;
    (!base.is_empty() && !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()))
        .then(|| base.to_string())
}

fn strip_model_date_suffix(model_id: &str) -> Option<String> {
    let bytes = model_id.as_bytes();
    if bytes.len() > 11 {
        let start = bytes.len() - 11;
        let suffix = &bytes[start..];
        let is_iso_date = suffix[0] == b'-'
            && suffix[1..5].iter().all(|b| b.is_ascii_digit())
            && suffix[5] == b'-'
            && suffix[6..8].iter().all(|b| b.is_ascii_digit())
            && suffix[8] == b'-'
            && suffix[9..11].iter().all(|b| b.is_ascii_digit());
        if is_iso_date {
            return Some(model_id[..start].to_string());
        }
    }

    let (base, suffix) = model_id.rsplit_once('-')?;
    if base.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // 8 位 YYYYMMDD（如 -20250615；OpenAI / Claude / 通义千问等）。
    if suffix.len() == 8 {
        return Some(base.to_string());
    }
    // 6 位 YYMMDD（如 -260628；火山方舟 doubao-seed-*、部分国产厂商）。
    // 6 位比 8 位更易误伤非日期尾巴（如 -123456 的版本号），故额外校验
    // 月 01-12、日 01-31 才剥离；剥不动时退回 None 由上层精确匹配兜底。
    if suffix.len() == 6 {
        let month: u32 = suffix[2..4].parse().unwrap_or(0);
        let day: u32 = suffix[4..6].parse().unwrap_or(0);
        if (1..=12).contains(&month) && (1..=31).contains(&day) {
            return Some(base.to_string());
        }
    }
    None
}

const REASONING_EFFORT_SUFFIXES: &[&str] = &["-minimal", "-low", "-medium", "-high", "-xhigh"];

fn strip_ascii_case_insensitive_suffix<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    if s.len() <= suffix.len() {
        return None;
    }
    let split = s.len() - suffix.len();
    if !s.is_char_boundary(split) {
        return None;
    }
    s[split..]
        .eq_ignore_ascii_case(suffix)
        .then_some(&s[..split])
}

fn strip_reasoning_effort_suffix(model_id: &str) -> Option<String> {
    for suffix in REASONING_EFFORT_SUFFIXES {
        if let Some(stripped) = strip_ascii_case_insensitive_suffix(model_id, suffix) {
            return Some(stripped.to_string());
        }
    }
    None
}

fn strip_statistics_tiered_suffix(model_id: &str) -> Option<&str> {
    let stripped = strip_ascii_case_insensitive_suffix(model_id, "-tiered")?;
    let tail = model_id.rsplit_once('/').map_or(model_id, |(_, r)| r);
    let lower_tail = tail.to_ascii_lowercase();
    let normalized_tail = strip_known_model_namespace(&lower_tail).unwrap_or(lower_tail);
    let is_known_tiered = normalized_tail == "gemini-4-hydrogen-tiered"
        || strip_gemini_flash_tiered_suffix(&normalized_tail).is_some();
    is_known_tiered.then_some(stripped)
}

fn reasoning_tier_merge_targets(model_id: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let after_effort = REASONING_EFFORT_SUFFIXES
        .iter()
        .find_map(|suffix| strip_ascii_case_insensitive_suffix(model_id, suffix));
    if let Some(base_after_effort) = after_effort {
        if let Some(base_after_tiered) = strip_statistics_tiered_suffix(base_after_effort) {
            targets.push(base_after_tiered);
        }
        targets.push(base_after_effort);
    } else if let Some(base_after_tiered) = strip_statistics_tiered_suffix(model_id) {
        targets.push(base_after_tiered);
    }
    targets
}

fn strip_claude_thinking_suffix(model_id: &str) -> Option<String> {
    if !model_id.starts_with("claude-") {
        return None;
    }
    let base = model_id.strip_suffix("-thinking")?;
    (base.len() > "claude-".len()).then(|| base.to_string())
}

fn should_try_pricing_prefix_match(model_id: &str) -> bool {
    if strip_gemini_flash_tiered_suffix(model_id).is_some() {
        return false;
    }

    let dash_count = model_id.matches('-').count();

    if model_id.starts_with("claude-") {
        return dash_count >= 3;
    }

    if ["o1", "o3", "o4", "o5"]
        .iter()
        .any(|prefix| model_id.starts_with(prefix))
    {
        return dash_count >= 1;
    }

    const PREFIX_MATCH_FAMILIES: &[&str] = &[
        "gpt-",
        "gemini-",
        "deepseek-",
        "qwen-",
        "glm-",
        "kimi-",
        "minimax-",
    ];

    PREFIX_MATCH_FAMILIES
        .iter()
        .any(|prefix| model_id.starts_with(prefix))
        && dash_count >= 2
}

#[cfg(test)]
mod tests {
    #[test]
    fn hourly_trends_include_endpoint_without_overwriting_the_last_bucket() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for (id, created) in [("before-end", 3599), ("at-end", 3600)] {
                conn.execute(
                    "INSERT INTO proxy_request_logs
                    (request_id, provider_id, app_type, model, input_tokens, output_tokens,
                     latency_ms, status_code, created_at, total_cost_usd)
                    VALUES (?1, 'p', 'claude', 'm', 10, 2, 0, 200, ?2, '0.25')",
                    params![id, created],
                )?;
            }
        }
        let stats = db.get_daily_trends(Some(0), Some(3600), None, None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].request_count, 2);
        assert_eq!(stats[0].total_input_tokens, 20);
        assert_eq!(stats[0].total_cost, "0.500000");
        Ok(())
    }

    use super::*;

    #[test]
    fn successful_zero_token_proxy_rows_never_hide_session_failures() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for (id, source, status) in [
                ("proxy", "proxy", 200),
                ("failure1", "codex_session", 429),
                ("failure2", "codex_session", 0),
                ("success", "codex_session", 200),
            ] {
                insert_usage_log(
                    &conn, id, "codex", "provider", "test", source, 1000, 0, 0, 0, 0, status, "0",
                )?;
            }
            for filter in [
                effective_usage_log_filter("l"),
                effective_usage_log_filter_for_range(&conn, "l", None, None)?,
            ] {
                assert_eq!(
                    conn.query_row(
                        &format!("SELECT COUNT(*) FROM proxy_request_logs l WHERE {filter}"),
                        [],
                        |r| r.get::<_, i64>(0)
                    )?,
                    3
                );
            }
        }
        let logs = db.get_request_logs(
            &LogFilters {
                status_code: Some(429),
                ..Default::default()
            },
            0,
            100,
        )?;
        assert_eq!(logs.total, 1);
        assert_eq!(logs.data[0].request_id, "failure1");
        Ok(())
    }

    #[test]
    fn status_class_filter_matches_the_whole_class_and_keeps_its_own_count_cache_key(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let statuses = [
            ("none", 0),
            ("ok", 200),
            ("created", 201),
            ("bad-request", 400),
            ("not-found", 404),
            ("limited", 429),
            ("server", 500),
            ("unavailable", 503),
        ];
        {
            let conn = lock_conn!(db.conn);
            for (id, status) in statuses {
                insert_usage_log(
                    &conn, id, "claude", "provider", "test", "proxy", 1000, 10, 2, 0, 0, status,
                    "0",
                )?;
            }
        }
        let query = |filters: &LogFilters| -> Result<(u32, Vec<String>), AppError> {
            let page = db.get_request_logs(filters, 0, 100)?;
            let mut ids: Vec<String> = page.data.into_iter().map(|log| log.request_id).collect();
            ids.sort();
            Ok((page.total, ids))
        };
        let class = |class: u8| LogFilters {
            status_class: Some(class),
            ..Default::default()
        };
        let exact = |status: u16| LogFilters {
            status_code: Some(status),
            ..Default::default()
        };

        assert_eq!(query(&class(4))?.1, ["bad-request", "limited", "not-found"]);
        assert_eq!(query(&class(5))?.1, ["server", "unavailable"]);
        // 精确匹配仍然只认这一个状态码，200 不带上 201
        assert_eq!(query(&exact(200))?.1, ["ok"]);
        assert_eq!(query(&exact(0))?.1, ["none"]);
        // 不同条件交替查询：总数缓存不能把别的条件数出来的总数还回来
        assert_eq!(query(&LogFilters::default())?.0, 8);
        assert_eq!(query(&class(4))?.0, 3);
        assert_eq!(query(&class(5))?.0, 2);
        assert_eq!(query(&exact(429))?.0, 1);
        assert_eq!(query(&class(4))?.0, 3);
        for invalid in [0, 6, 255] {
            assert!(matches!(
                db.get_request_logs(&class(invalid), 0, 10),
                Err(AppError::InvalidInput(_))
            ));
        }
        let parsed: LogFilters = serde_json::from_str(r#"{"statusClass":4}"#)
            .map_err(|e| AppError::InvalidInput(e.to_string()))?;
        assert_eq!(parsed.status_class, Some(4));
        assert_eq!(parsed.status_code, None);
        assert_eq!(query(&parsed)?.1, ["bad-request", "limited", "not-found"]);
        Ok(())
    }

    #[test]
    fn usage_presence_matches_unfiltered_summary_for_detail_and_rollup() -> Result<(), AppError> {
        let db = Database::memory()?;
        let check = |expected| -> Result<(), AppError> {
            assert_eq!(db.has_usage_records()?, expected);
            assert_eq!(
                db.get_usage_summary(None, None, None, None, None)?
                    .total_requests
                    > 0,
                expected
            );
            Ok(())
        };
        check(false)?;
        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn, "retired", "gemini", "p", "m", "proxy", 100, 1, 1, 0, 0, 200, "1",
            )?;
            conn.execute("INSERT INTO usage_daily_rollups (date, app_type, provider_id, model) VALUES ('2026-01-01','claude','p','m')", [])?;
        }
        check(false)?;
        lock_conn!(db.conn).execute("UPDATE usage_daily_rollups SET request_count=3", [])?;
        check(true)?;
        {
            let conn = lock_conn!(db.conn);
            conn.execute("DELETE FROM usage_daily_rollups", [])?;
            for (id, source) in [("local", "session_log"), ("proxied", "proxy")] {
                insert_usage_log(
                    &conn, id, "claude", "p", "m", source, 100, 1, 1, 0, 0, 200, "1",
                )?;
            }
        }
        check(true)
    }

    #[test]
    fn provider_period_spend_respects_local_boundaries_and_scope() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        for (id, app, provider, day, hour, cost) in [
            ("last-month", "claude", "p", (2026, 2, 28), 23, "100"),
            ("first", "claude", "p", (2026, 3, 1), 0, "2.25"),
            ("today", "claude", "p", (2026, 3, 8), 0, "0.50"),
            ("late-today", "claude", "p", (2026, 3, 8), 23, "0.75"),
            ("next", "claude", "p", (2026, 4, 1), 0, "100"),
            ("other-app", "codex", "p", (2026, 3, 8), 12, "100"),
            ("other-id", "claude", "q", (2026, 3, 8), 12, "100"),
        ] {
            insert_usage_log(
                &conn,
                id,
                app,
                provider,
                "m",
                "proxy",
                local_ts(day.0, day.1, day.2, hour, 0, 0),
                1,
                1,
                0,
                0,
                200,
                cost,
            )?;
        }
        for (day, cost) in [
            ("2026-02-28", "100"),
            ("2026-03-08", "3"),
            ("2026-03-31", "5"),
            ("2026-04-01", "100"),
        ] {
            conn.execute("INSERT INTO usage_daily_rollups(date,app_type,provider_id,model,total_cost_usd) VALUES (?1,'claude','p','m',?2)", params![day,cost])?;
        }
        let now = Local
            .timestamp_opt(local_ts(2026, 3, 8, 12, 0, 0), 0)
            .unwrap()
            .to_rfc3339();
        let spend: (f64, f64) =
            conn.query_row(PROVIDER_PERIOD_SPEND, params!["p", "claude", now], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
        assert_eq!(spend, (4.25, 11.5));
        Ok(())
    }

    #[test]
    fn provider_limits_distinguish_missing_provider_from_failed_read() -> Result<(), AppError> {
        let db = Database::memory()?;
        let missing = db.check_provider_limits("deleted", "claude")?;
        assert_eq!(missing.daily_usage, "0.000000");
        assert!(missing.monthly_limit.is_none());
        lock_conn!(db.conn).execute("INSERT INTO providers(id,app_type,name,settings_config,meta) VALUES ('p','claude','P','{}',?1)", [r#"{"limitDailyUsd":"0","limitMonthlyUsd":"2"}"#])?;
        let valid = db.check_provider_limits("p", "claude")?;
        assert!(valid.daily_exceeded);
        assert_eq!(valid.monthly_limit.as_deref(), Some("2.00"));
        lock_conn!(db.conn).execute("UPDATE providers SET meta='not JSON' WHERE id='p'", [])?;
        assert!(db.check_provider_limits("p", "claude").is_err());
        lock_conn!(db.conn).execute("DROP TABLE usage_daily_rollups", [])?;
        assert!(db.check_provider_limits("deleted", "claude").is_err());
        Ok(())
    }

    #[test]
    fn request_log_pagination_rejects_unbounded_pages_and_avoids_overflow() {
        let db = Database::memory().unwrap();
        let filters = LogFilters::default();
        for page_size in [0, 1001, u32::MAX] {
            assert!(matches!(
                db.get_request_logs(&filters, 0, page_size),
                Err(AppError::InvalidInput(_))
            ));
        }
        let logs = db.get_request_logs(&filters, u32::MAX, 1000).unwrap();
        assert!(logs.data.is_empty());
        assert_eq!(logs.page, u32::MAX);
    }

    #[test]
    fn request_log_pages_have_stable_order_for_equal_timestamps() {
        let db = Database::memory().unwrap();
        {
            let conn = db.conn.lock().unwrap();
            for request in ["a", "b", "c"] {
                insert_usage_log(
                    &conn, request, "claude", "provider", "model", "proxy", 1000, 1, 1, 0, 0, 200,
                    "0",
                )
                .unwrap();
            }
        }
        let filters = LogFilters::default();
        let first = db.get_request_logs(&filters, 0, 2).unwrap();
        let second = db.get_request_logs(&filters, 1, 2).unwrap();
        assert_eq!(
            first
                .data
                .iter()
                .map(|row| row.request_id.as_str())
                .collect::<Vec<_>>(),
            ["c", "b"]
        );
        assert_eq!(second.data[0].request_id, "a");
    }

    fn local_ts(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> i64 {
        match Local.with_ymd_and_hms(year, month, day, hour, minute, second) {
            chrono::LocalResult::Single(dt) => dt.timestamp(),
            chrono::LocalResult::Ambiguous(earliest, _) => earliest.timestamp(),
            chrono::LocalResult::None => {
                // Some zones advance clocks at midnight. Use the next real
                // time on this date instead of constructing a nonexistent hour.
                let day = NaiveDate::from_ymd_opt(year, month, day).unwrap();
                let nominal = day.and_hms_opt(hour, minute, second).unwrap();
                (1..1440)
                    .filter_map(|m| {
                        Local
                            .from_local_datetime(&(nominal + chrono::Duration::minutes(m)))
                            .earliest()
                    })
                    .find(|dt| dt.date_naive() == day)
                    .expect("local date must exist")
                    .timestamp()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_usage_log(
        conn: &Connection,
        request_id: &str,
        app_type: &str,
        provider_id: &str,
        model: &str,
        data_source: &str,
        created_at: i64,
        input_tokens: i64,
        output_tokens: i64,
        cache_read_tokens: i64,
        cache_creation_tokens: i64,
        status_code: i64,
        total_cost_usd: &str,
    ) -> Result<(), AppError> {
        conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                total_cost_usd, latency_ms, status_code, created_at, data_source
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, '0', '0', '0', '0', ?, 100, ?, ?, ?)",
            params![
                request_id,
                provider_id,
                app_type,
                model,
                model,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_creation_tokens,
                total_cost_usd,
                status_code,
                created_at,
                data_source
            ],
        )?;
        Ok(())
    }

    fn create_legacy_nullable_logs_table(conn: &Connection) -> Result<(), AppError> {
        conn.execute(
            "CREATE TABLE proxy_request_logs (
                request_id TEXT PRIMARY KEY,
                provider_id TEXT NOT NULL DEFAULT 'p',
                session_id TEXT,
                prune_visible INTEGER,
                app_type TEXT NOT NULL,
                model TEXT NOT NULL,
                request_model TEXT,
                input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL,
                cache_creation_tokens INTEGER NOT NULL,
                status_code INTEGER NOT NULL,
                created_at INTEGER NOT NULL,
                data_source TEXT,
                input_token_semantics INTEGER NOT NULL DEFAULT 0
            )",
            [],
        )?;
        Ok(())
    }

    #[test]
    fn codex_missing_write_does_not_choose_between_two_proxies() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for (id, write) in [("p1", 7), ("p2", 9)] {
                insert_usage_log(
                    &conn, id, "codex", "relay", "m", "proxy", 1000, 100, 20, 25, write, 200, "1",
                )?;
            }
            insert_usage_log(
                &conn,
                "native",
                "codex",
                "_codex_session",
                "m",
                "codex_session",
                1001,
                100,
                20,
                25,
                0,
                200,
                "1",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET session_id='thread',input_token_semantics=?1",
                [INPUT_TOKEN_SEMANTICS_TOTAL],
            )?;
        }
        assert_eq!(
            db.get_usage_summary(None, None, None, None, None)?
                .total_requests,
            3
        );
        assert_eq!(db.rollup_and_prune(30)?, 3);
        assert_eq!(
            db.get_usage_summary(None, None, None, None, None)?
                .total_requests,
            3
        );
        Ok(())
    }

    #[test]
    fn codex_missing_writes_cannot_reuse_a_proxy_across_prune_batches() -> Result<(), AppError> {
        for (native, proxy, legacy, session, expected) in [
            ([7, 0], 7, false, Some("codex_thread"), 2),
            ([0, 7], 7, false, None, 2),
            ([7, 9], 0, true, Some("thread"), 3),
            ([7, 9], 0, true, None, 3),
            ([0, 7], 0, true, Some("thread"), 2),
            ([0, 0], 7, false, Some("thread"), 3),
        ] {
            let db = Database::memory()?;
            {
                let conn = lock_conn!(db.conn);
                // Put the first candidate at the end of a 256-row pruning batch.
                for i in 0..255 {
                    insert_usage_log(
                        &conn,
                        &format!("pad-{i}"),
                        "claude",
                        "relay",
                        "m",
                        "proxy",
                        500 + i,
                        3,
                        1,
                        0,
                        0,
                        200,
                        "1",
                    )?;
                }
                for (id, at, w) in [("first", 999, native[0]), ("second", 1001, native[1])] {
                    insert_usage_log(
                        &conn,
                        id,
                        "codex",
                        "_codex_session",
                        "m",
                        "codex_session",
                        at,
                        100,
                        20,
                        25,
                        w,
                        200,
                        "1",
                    )?;
                }
                insert_usage_log(
                    &conn, "p", "codex", "relay", "m", "proxy", 1000, 100, 20, 25, proxy, 200, "1",
                )?;
                conn.execute("UPDATE proxy_request_logs SET session_id='thread',input_token_semantics=?1 WHERE app_type='codex'", [INPUT_TOKEN_SEMANTICS_TOTAL])?;
                conn.execute("UPDATE proxy_request_logs SET session_id=?1,input_token_semantics=?2 WHERE request_id='p'", params![session, if legacy {INPUT_TOKEN_SEMANTICS_LEGACY} else {INPUT_TOKEN_SEMANTICS_TOTAL}])?;
                for filter in [
                    effective_usage_log_filter("l"),
                    effective_usage_log_filter_for_range(&conn, "l", Some(998), Some(1002))?,
                ] {
                    let count: u64=conn.query_row(&format!("SELECT count(*) FROM proxy_request_logs l WHERE l.app_type='codex' AND {filter}"),[],|r|r.get(0))?;
                    assert_eq!(count, expected, "native={native:?} proxy={proxy}");
                }
            }
            let count = || {
                db.get_usage_summary(None, None, Some("codex"), None, None)
                    .map(|v| v.total_requests)
            };
            assert_eq!(count()?, expected);
            let logs = db.get_request_logs(
                &LogFilters {
                    app_type: Some("codex".into()),
                    ..Default::default()
                },
                0,
                10,
            )?;
            assert_eq!(logs.total as u64, expected);
            if expected == 2 {
                let surviving = if native[0] == proxy {
                    "second"
                } else {
                    "first"
                };
                assert!(logs.data.iter().any(|r| r.request_id == surviving));
            }
            assert_eq!(db.rollup_and_prune(30)?, 258);
            assert_eq!(count()?, expected);
        }
        Ok(())
    }

    #[test]
    fn pruning_keeps_ambiguous_matches_across_batches() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for i in 0..255 {
                insert_usage_log(
                    &conn,
                    &format!("pad-{i}"),
                    "opencode",
                    "direct",
                    "m",
                    "opencode_session",
                    500 + i,
                    3,
                    1,
                    0,
                    0,
                    200,
                    "1",
                )?;
            }
            for (id, t) in [("n1", 1000), ("n2", 1010)] {
                insert_usage_log(
                    &conn,
                    id,
                    "opencode",
                    "_opencode_session",
                    "m",
                    "opencode_session",
                    t,
                    100,
                    20,
                    25,
                    0,
                    200,
                    "1",
                )?;
            }
            insert_usage_log(
                &conn, "proxy", "opencode", "relay", "m", "proxy", 1005, 100, 20, 25, 0, 200, "1",
            )?;
            conn.execute("UPDATE proxy_request_logs SET session_id='thread'", [])?;
        }
        let before = db.get_usage_summary(None, None, None, None, None)?;
        assert_eq!(before.total_requests, 258);
        assert_eq!(db.rollup_and_prune(30)?, 258);
        let after = db.get_usage_summary(None, None, None, None, None)?;
        assert_eq!(after.total_requests, before.total_requests);
        assert_eq!(after.real_total_tokens, before.real_total_tokens);
        assert_eq!(after.total_cost, before.total_cost);
        Ok(())
    }

    #[test]
    fn pruning_an_unrelated_session_allows_a_late_proxy_match() -> Result<(), AppError> {
        let db = Database::memory()?;
        let yesterday = Local::now().date_naive().pred_opt().unwrap();
        let t = chrono::DateTime::parse_from_rfc3339(&local_day_start_rfc3339(yesterday))
            .unwrap()
            .timestamp();
        {
            let conn = lock_conn!(db.conn);
            for (id, timestamp) in [("a", t - 1), ("b", t + 1)] {
                insert_usage_log(
                    &conn,
                    id,
                    "opencode",
                    "_opencode_session",
                    "m",
                    "opencode_session",
                    timestamp,
                    100,
                    20,
                    25,
                    0,
                    200,
                    "1",
                )?;
            }
            conn.execute("UPDATE proxy_request_logs SET session_id=request_id", [])?;
        }
        assert_eq!(db.rollup_and_prune(2)?, 1);
        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "proxy",
                "opencode",
                "relay",
                "m",
                "proxy",
                t + 2,
                100,
                20,
                25,
                0,
                200,
                "1",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET session_id='b' WHERE request_id='proxy'",
                [],
            )?;
        }
        assert_eq!(
            db.get_usage_summary(None, None, None, None, None)?
                .total_requests,
            2
        );
        assert_eq!(db.get_request_logs(&LogFilters::default(), 0, 10)?.total, 1);
        Ok(())
    }

    #[test]
    fn pruning_only_the_proxy_keeps_the_native_hidden() -> Result<(), AppError> {
        let db = Database::memory()?;
        let yesterday = Local::now().date_naive().pred_opt().unwrap();
        let t = chrono::DateTime::parse_from_rfc3339(&local_day_start_rfc3339(yesterday))
            .unwrap()
            .timestamp();
        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "n1",
                "opencode",
                "_opencode_session",
                "alias",
                "opencode_session",
                t + 1,
                100,
                20,
                25,
                0,
                200,
                "1",
            )?;
            insert_usage_log(
                &conn,
                "proxy",
                "opencode",
                "relay",
                "dep",
                "proxy",
                t - 1,
                100,
                20,
                25,
                0,
                200,
                "1",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET session_id='thread',request_model='alias'",
                [],
            )?;
        }
        assert_eq!(
            db.get_usage_summary(None, None, None, None, None)?
                .total_requests,
            1
        );
        assert_eq!(db.rollup_and_prune(2)?, 1);
        assert!(db.get_request_detail("n1")?.is_some());
        assert_eq!(db.get_request_logs(&LogFilters::default(), 0, 10)?.total, 0);
        let after = db.get_usage_summary(None, None, None, None, None)?;
        assert_eq!(after.total_requests, 1);
        assert_eq!(after.real_total_tokens, 145);
        assert_eq!(db.rollup_and_prune(1)?, 1);
        assert_eq!(
            db.get_usage_summary(None, None, None, None, None)?
                .total_requests,
            1
        );
        Ok(())
    }

    #[test]
    fn unlabelled_proxy_needs_a_unique_native_turn_across_sessions() -> Result<(), AppError> {
        for app in ["opencode", "dsh", "claude", "codex"] {
            let db = Database::memory()?;
            let (source, placeholder) = if app == "claude" {
                ("session_log".to_owned(), "_session".to_owned())
            } else {
                (format!("{app}_session"), format!("_{app}_session"))
            };
            {
                let conn = lock_conn!(db.conn);
                insert_usage_log(
                    &conn,
                    "n1",
                    app,
                    &placeholder,
                    "m",
                    &source,
                    999,
                    100,
                    20,
                    25,
                    0,
                    200,
                    "1",
                )?;
                insert_usage_log(
                    &conn, "proxy", app, "relay", "m", "proxy", 1000, 100, 20, 25, 0, 200, "1",
                )?;
                conn.execute(
                    "UPDATE proxy_request_logs SET session_id='ses_1' WHERE request_id='n1'",
                    [],
                )?;
                let semantics = if app == "codex" {
                    INPUT_TOKEN_SEMANTICS_TOTAL
                } else {
                    INPUT_TOKEN_SEMANTICS_FRESH
                };
                conn.execute("UPDATE proxy_request_logs SET input_token_semantics=?1 WHERE request_id='proxy'", [semantics])?;
                if matches!(app, "claude" | "codex") {
                    let key = DedupKey {
                        app_type: app,
                        data_source: &source,
                        model: "m",
                        input_tokens: 100,
                        output_tokens: 20,
                        cache_read_tokens: 25,
                        cache_creation_tokens: 0,
                        created_at: 1001,
                    };
                    assert!(
                        !should_skip_session_insert(&conn, "n2", &key)?,
                        "{app} must keep both turns for disambiguation"
                    );
                }
            }
            assert_eq!(
                db.get_usage_summary(None, None, None, None, None)?
                    .total_requests,
                1
            );
            assert_eq!(
                db.get_request_detail("n1")?
                    .unwrap()
                    .attributed_provider_name
                    .as_deref(),
                Some("relay")
            );
            {
                let conn = lock_conn!(db.conn);
                insert_usage_log(
                    &conn,
                    "n2",
                    app,
                    &placeholder,
                    "m",
                    &source,
                    1001,
                    100,
                    20,
                    25,
                    0,
                    200,
                    "1",
                )?;
                conn.execute(
                    "UPDATE proxy_request_logs SET session_id='ses_2' WHERE request_id='n2'",
                    [],
                )?;
            }
            assert_eq!(
                db.get_usage_summary(None, None, None, None, None)?
                    .total_requests,
                3
            );
            assert_eq!(
                db.get_request_detail("n1")?
                    .unwrap()
                    .attributed_provider_name,
                None
            );
        }
        Ok(())
    }

    #[test]
    fn partial_last_minute_does_not_gain_requests_after_pruning() -> Result<(), AppError> {
        let db = Database::memory()?;
        let start = local_ts(2024, 1, 2, 0, 0, 0);
        let end = local_ts(2024, 1, 2, 23, 59, 59);
        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn, "late", "claude", "relay", "m", "proxy", end, 100, 20, 25, 0, 200, "1",
            )?;
        }
        let check = || -> Result<(), AppError> {
            for (until, expected) in [(end - 59, 0), (end - 1, 0), (end, 1)] {
                let summary = db.get_usage_summary(Some(start), Some(until), None, None, None)?;
                let trends = db.get_daily_trends(Some(start), Some(until), None, None, None)?;
                assert_eq!(summary.total_requests, expected);
                assert_eq!(
                    trends.iter().map(|r| r.request_count).sum::<u64>(),
                    expected
                );
            }
            Ok(())
        };
        check()?;
        assert_eq!(db.rollup_and_prune(30)?, 1);
        check()
    }

    #[test]
    fn archived_full_day_trends_follow_the_summary_and_filters() -> Result<(), AppError> {
        let db = Database::memory()?;
        let start = local_ts(2024, 1, 2, 0, 0, 0);
        let end = local_ts(2024, 1, 2, 23, 59, 59);
        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "archived",
                "claude",
                "relay",
                "m",
                "proxy",
                start + 1,
                100,
                20,
                25,
                0,
                200,
                "1",
            )?;
        }
        assert_eq!(db.rollup_and_prune(30)?, 1);
        let stats = db.get_daily_trends(Some(start), Some(end), Some("claude"), None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].request_count, 1);
        assert_eq!(stats[0].total_tokens, 120);
        assert_eq!(stats[0].total_cache_read_tokens, 25);
        assert_eq!(
            db.get_daily_trends(Some(start), Some(end), Some("codex"), None, None)?
                .len(),
            24
        );
        Ok(())
    }

    #[test]
    fn serialized_fresh_tokens_follow_the_summary_for_every_storage_semantics(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn, "row", "codex", "relay", "m", "proxy", 1000, 1000, 20, 300, 600, 200, "1",
            )?;
        }
        for (semantics, fresh) in [
            (INPUT_TOKEN_SEMANTICS_LEGACY, 700u32),
            (INPUT_TOKEN_SEMANTICS_TOTAL, 100),
            (INPUT_TOKEN_SEMANTICS_FRESH, 1000),
        ] {
            lock_conn!(db.conn).execute(
                "UPDATE proxy_request_logs SET input_token_semantics=?1",
                [semantics],
            )?;
            let detail = db.get_request_detail("row")?.unwrap();
            let json = serde_json::to_value(&detail).unwrap();
            assert_eq!(json["freshInputTokens"], fresh);
            assert_eq!(json["inputTokens"], 1000);
            assert_eq!(
                db.get_request_logs(&LogFilters::default(), 0, 10)?.data[0].fresh_input_tokens,
                fresh
            );
            assert_eq!(
                db.get_usage_summary(None, None, None, None, None)?
                    .total_input_tokens,
                u64::from(fresh)
            );
        }
        Ok(())
    }

    #[test]
    fn distinct_dsh_message_ids_survive_matching_usage_fingerprints() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for (id, source) in [("dsh:one", "proxy"), ("dsh:two", "dsh_session")] {
                insert_usage_log(
                    &conn,
                    id,
                    "dsh",
                    if source == "proxy" {
                        "p"
                    } else {
                        "_dsh_session"
                    },
                    "same",
                    source,
                    1000,
                    4,
                    2,
                    0,
                    0,
                    200,
                    "1",
                )?;
            }
            conn.execute("UPDATE proxy_request_logs SET session_id='session-t'", [])?;
            let key = DedupKey {
                app_type: "dsh",
                data_source: "dsh_session",
                model: "same",
                created_at: 1000,
                input_tokens: 4,
                output_tokens: 2,
                cache_read_tokens: 0,
                cache_creation_tokens: 0,
            };
            assert!(!has_matching_proxy_usage_log(&conn, &key)?);
        }
        assert_eq!(
            db.get_usage_summary(None, None, Some("dsh"), None, None)?
                .total_requests,
            2
        );
        Ok(())
    }

    #[test]
    fn dsh_dedup_requires_the_same_native_request_in_both_query_paths() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        create_legacy_nullable_logs_table(&conn)?;
        for (id, source, app, timestamp) in [
            ("session:dsh:p:one", "proxy", "dsh", 1000),
            ("dsh:one", "dsh_session", "dsh", 9000),
            ("dsh:two", "dsh_session", "dsh", 1000),
            ("session:dsh:p:two", "proxy", "codex", 1000),
        ] {
            conn.execute(
                "INSERT INTO proxy_request_logs
                (request_id, app_type, model, input_tokens, output_tokens, cache_read_tokens,
                 cache_creation_tokens, status_code, created_at, data_source)
                VALUES (?1, ?2, 'same', 4, 2, 0, 0, 200, ?3, ?4)",
                params![id, app, timestamp, source],
            )?;
        }
        for filter in [
            effective_usage_log_filter("l"),
            effective_usage_log_filter_for_range(&conn, "l", None, None)?,
        ] {
            let ids: String = conn.query_row(&format!("SELECT group_concat(request_id) FROM proxy_request_logs l WHERE data_source='dsh_session' AND {filter}"), [], |row| row.get(0))?;
            assert_eq!(ids, "dsh:two");
        }
        Ok(())
    }

    #[test]
    fn test_effective_filter_keeps_legacy_null_data_source_proxy_rows() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        create_legacy_nullable_logs_table(&conn)?;
        conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, app_type, model, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, status_code, created_at, data_source
            ) VALUES ('legacy-proxy', 'codex', 'gpt-5.5', 10, 2, 1, 0, 200, 1000, NULL)",
            [],
        )?;

        let filter = effective_usage_log_filter("l");
        let sql = format!("SELECT COUNT(*) FROM proxy_request_logs l WHERE {filter}");
        let count: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
        assert_eq!(count, 1);

        Ok(())
    }

    /// 日志总数缓存：没有写入时复用；插入、删除或结束时间推后有新行时都要重数。
    #[test]
    fn test_request_log_total_cache_invalidates_on_writes() -> Result<(), AppError> {
        let db = Database::memory()?;
        let insert = |id: &str, created_at: i64| -> Result<(), AppError> {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                id,
                "claude",
                "anthropic",
                "claude-sonnet-4-5",
                "proxy",
                created_at,
                10,
                2,
                0,
                0,
                200,
                "0.01",
            )
        };
        insert("a", 1_000)?;
        insert("b", 2_000)?;

        let mut filters = LogFilters {
            start_date: Some(0),
            end_date: Some(5_000),
            ..LogFilters::default()
        };
        assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);
        // 没有写入：复用缓存，结果不变
        assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);

        // 插入后必须重数
        insert("c", 3_000)?;
        assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 3);

        // 删除后也要重数
        {
            let conn = lock_conn!(db.conn);
            conn.execute("DELETE FROM proxy_request_logs WHERE request_id = 'a'", [])?;
        }
        assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);

        // 结束时间往后推：新增区间里没有行就复用，有行（之前就存在的未来时间行）就重数
        filters.end_date = Some(6_000);
        assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);
        insert("d", 9_000)?;
        filters.end_date = Some(5_000);
        assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 2);
        filters.end_date = Some(10_000);
        assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 3);

        Ok(())
    }

    /// 范围版去重条件不管选哪种写法，结果都必须和逐行 EXISTS 的原写法一致。
    #[test]
    fn test_range_filter_matches_original_dedup() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        create_legacy_nullable_logs_table(&conn)?;
        // request_id, app_type, model, input, output, cache_read, cache_creation,
        // status_code, created_at, data_source
        type LogRow = (
            &'static str,
            &'static str,
            &'static str,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            Option<&'static str>,
        );
        let rows: &[LogRow] = &[
            // 和 proxy-1 重复（应被去掉）
            (
                "p1",
                "claude",
                "opus",
                10,
                2,
                1,
                5,
                200,
                1000,
                Some("proxy"),
            ),
            (
                "s1",
                "claude",
                "opus",
                10,
                2,
                1,
                5,
                200,
                1100,
                Some("session_log"),
            ),
            (
                "p2",
                "claude-desktop",
                "sonnet",
                20,
                3,
                0,
                0,
                200,
                5000,
                Some("proxy"),
            ),
            (
                "s2",
                "claude",
                "SONNET",
                20,
                3,
                0,
                0,
                200,
                5300,
                Some("session_log"),
            ),
            // codex 会话没有 cache_creation：0 视作未知
            ("p3", "codex", "gpt", 30, 4, 2, 9, 200, 9000, Some("proxy")),
            (
                "s3",
                "codex",
                "gpt",
                30,
                4,
                2,
                0,
                200,
                9100,
                Some("codex_session"),
            ),
            // 超出 10 分钟窗口：保留
            (
                "s4",
                "claude",
                "opus",
                10,
                2,
                1,
                5,
                200,
                1000 + 601,
                Some("session_log"),
            ),
            // 代理行失败：不参与去重，会话行保留
            (
                "p5",
                "claude",
                "haiku",
                7,
                7,
                7,
                7,
                500,
                20000,
                Some("proxy"),
            ),
            (
                "s5",
                "claude",
                "haiku",
                7,
                7,
                7,
                7,
                200,
                20010,
                Some("session_log"),
            ),
            // 模型名 unknown 也算匹配
            ("p6", "claude", "unknown", 8, 8, 8, 8, 200, 30000, None),
            (
                "s6",
                "claude",
                "opus",
                8,
                8,
                8,
                8,
                200,
                30010,
                Some("session_log"),
            ),
            // 不相关的会话行，让会话行多于代理行
            (
                "s7",
                "claude",
                "opus",
                1,
                1,
                1,
                1,
                200,
                40000,
                Some("session_log"),
            ),
            (
                "s8",
                "claude",
                "opus",
                2,
                2,
                2,
                2,
                200,
                40001,
                Some("session_log"),
            ),
            (
                "s9",
                "claude",
                "opus",
                3,
                3,
                3,
                3,
                200,
                40002,
                Some("session_log"),
            ),
        ];
        for r in rows {
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, app_type, model, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, status_code, created_at, data_source
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![r.0, r.1, r.2, r.3, r.4, r.5, r.6, r.7, r.8, r.9],
            )?;
        }

        let ids = |filter: &str, start: i64, end: i64| -> Result<Vec<String>, AppError> {
            let sql = format!(
                "SELECT request_id FROM proxy_request_logs l
                 WHERE l.created_at BETWEEN ?1 AND ?2 AND {filter}
                 ORDER BY request_id"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![start, end], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        };

        let original = effective_usage_log_filter("l");
        // 全量（代理少于会话 → NOT IN）、只含代理行、只含会话行（直接跳过）
        for (start, end) in [(0, 50000), (900, 1050), (40000, 40002), (1100, 9100)] {
            let ranged = effective_usage_log_filter_for_range(&conn, "l", Some(start), Some(end))?;
            assert_eq!(
                ids(&ranged, start, end)?,
                ids(&original, start, end)?,
                "range {start}..{end}"
            );
        }
        let all = effective_usage_log_filter_for_range(&conn, "l", None, None)?;
        assert!(all.contains("rowid NOT IN"));
        assert_eq!(ids(&all, 0, 50000)?, ids(&original, 0, 50000)?);
        assert_eq!(
            ids(&all, 0, 50000)?,
            // Retired Claude Desktop rows no longer deduplicate Claude Code.
            vec!["p1", "p2", "p3", "p5", "p6", "s2", "s4", "s5", "s7", "s8", "s9"]
        );

        Ok(())
    }

    #[test]
    fn test_matching_proxy_log_treats_legacy_null_data_source_as_proxy() -> Result<(), AppError> {
        let conn = Connection::open_in_memory()?;
        create_legacy_nullable_logs_table(&conn)?;
        conn.execute(
            "INSERT INTO proxy_request_logs (
                request_id, app_type, model, input_tokens, output_tokens,
                cache_read_tokens, cache_creation_tokens, status_code, created_at, data_source
            ) VALUES ('legacy-proxy', 'codex', 'gpt-5.5', 10, 2, 1, 0, 200, 1000, NULL)",
            [],
        )?;

        let key = DedupKey {
            app_type: "codex",
            data_source: "codex_session",
            model: "gpt-5.5",
            input_tokens: 10,
            output_tokens: 2,
            cache_read_tokens: 1,
            cache_creation_tokens: 0,
            created_at: 1000,
        };
        assert!(has_matching_proxy_usage_log(&conn, &key)?);

        Ok(())
    }

    #[test]
    fn test_matching_proxy_log_matches_codex_request_model_alias() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "codex-proxy-alias",
            "codex",
            "provider-1",
            "gpt-5.6-sol",
            "proxy",
            1_000,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params!["gpt-5.6-sol-joybuilder", "codex-proxy-alias"],
        )?;

        let key = DedupKey {
            app_type: "codex",
            data_source: "codex_session",
            model: "GPT-5.6-Sol-JoyBuilder",
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: 10,
            cache_creation_tokens: 0,
            created_at: 1_060,
        };
        assert!(has_matching_proxy_usage_log(&conn, &key)?);
        assert!(should_skip_session_insert(
            &conn,
            "codex-session-alias",
            &key
        )?);

        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params![" gpt-5.6-sol-joybuilder ", "codex-proxy-alias"],
        )?;
        assert!(has_matching_proxy_usage_log(&conn, &key)?);
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params!["gpt-5.6-sol-joybuilder", "codex-proxy-alias"],
        )?;

        let mut outside_window = key;
        outside_window.created_at = 1_601;
        assert!(!has_matching_proxy_usage_log(&conn, &outside_window)?);

        let mut different_tokens = key;
        different_tokens.input_tokens += 1;
        assert!(!has_matching_proxy_usage_log(&conn, &different_tokens)?);

        let mut different_app = key;
        different_app.app_type = "gemini";
        different_app.data_source = "gemini_session";
        assert!(!has_matching_proxy_usage_log(&conn, &different_app)?);

        let mut mismatched_codex_source = key;
        mismatched_codex_source.app_type = "gemini";
        mismatched_codex_source.data_source = "codex_session";
        assert!(!has_matching_proxy_usage_log(
            &conn,
            &mismatched_codex_source
        )?);

        let mut non_codex_session = key;
        non_codex_session.data_source = "session_log";
        assert!(!has_matching_proxy_usage_log(&conn, &non_codex_session)?);

        for invalid_request_model in [
            None,
            Some(""),
            Some("  "),
            Some("unknown"),
            Some(" UNKNOWN "),
        ] {
            conn.execute(
                "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
                params![invalid_request_model, "codex-proxy-alias"],
            )?;
            assert!(!has_matching_proxy_usage_log(&conn, &key)?);
        }

        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1, status_code = 400 WHERE request_id = ?2",
            params!["gpt-5.6-sol-joybuilder", "codex-proxy-alias"],
        )?;
        assert!(!has_matching_proxy_usage_log(&conn, &key)?);

        Ok(())
    }

    #[test]
    fn opencode_alias_alone_never_creates_a_permanent_receipt() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "opencode-proxy-alias",
            "opencode",
            "provider-1",
            "vendor/model-deployment",
            "proxy",
            1_000,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params!["model-alias", "opencode-proxy-alias"],
        )?;

        let key = DedupKey {
            app_type: "opencode",
            data_source: "opencode_session",
            model: "MODEL-ALIAS",
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: 10,
            cache_creation_tokens: 0,
            created_at: 1_060,
        };
        assert!(!has_matching_proxy_usage_log(&conn, &key)?);
        assert!(!should_skip_session_insert(
            &conn,
            "opencode_session:s1:message-1",
            &key
        )?);
        assert!(!archived_session_request_exists(
            &conn,
            "opencode_session",
            "opencode_session:s1:message-1"
        )?);

        let mut different_tokens = key;
        different_tokens.output_tokens += 1;
        assert!(!has_matching_proxy_usage_log(&conn, &different_tokens)?);

        Ok(())
    }

    #[test]
    fn retained_proxy_sessions_resolve_native_models_without_overriding_accounts(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        for (app, native, client, session) in [
            (
                "codex",
                "gpt-test",
                "vendor/gpt-test-2026-01-01",
                "codex_thread",
            ),
            ("dsh", "global:vendor/m", "m", "session-thread"),
            ("opencode", "group/alias", "group/alias", "thread"),
        ] {
            let conn = lock_conn!(db.conn);
            conn.execute("INSERT INTO providers(id,app_type,name,settings_config) VALUES ('card',?1,?1,'{}')",[app])?;
            insert_usage_log(
                &conn,
                app,
                app,
                &format!("_{app}_session"),
                native,
                &format!("{app}_session"),
                1000,
                200,
                90,
                30,
                0,
                200,
                "1",
            )?;
            let proxy = format!("proxy-{app}");
            insert_usage_log(
                &conn,
                &proxy,
                app,
                "card",
                "deployment",
                "proxy",
                1001,
                202,
                91,
                30,
                0,
                200,
                "1",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET session_id='thread' WHERE request_id=?1",
                [app],
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET session_id=?1, request_model=?2 WHERE request_id=?3",
                params![session, client, proxy],
            )?;
            drop(conn);
            // 同会话、同模型的相邻直连请求，用量不同就不能借用代理供应商。
            assert_eq!(
                db.get_request_detail(app)?
                    .unwrap()
                    .attributed_provider_name,
                None,
                "{app}"
            );
            lock_conn!(db.conn).execute(
                "UPDATE proxy_request_logs SET input_tokens=200,output_tokens=90 WHERE request_id=?1",
                [&proxy],
            )?;
            assert_eq!(
                db.get_request_detail(app)?
                    .unwrap()
                    .attributed_provider_name
                    .as_deref(),
                Some(app)
            );
        }
        let list = db.get_request_logs(&LogFilters::default(), 0, 10)?;
        assert_eq!(list.total, 3);
        assert_eq!(
            db.get_usage_summary(None, None, None, None, None)?
                .total_requests,
            3
        );
        for app in ["codex", "opencode", "dsh"] {
            assert!(!list.data.iter().any(|row| row.request_id == app));
            assert!(list
                .data
                .iter()
                .any(|row| row.request_id == format!("proxy-{app}")
                    && row.provider_name.as_deref() == Some(app)));
        }
        lock_conn!(db.conn).execute(
            "UPDATE proxy_request_logs SET session_id='elsewhere' WHERE request_id='proxy-dsh'",
            [],
        )?;
        assert_eq!(db.get_request_logs(&LogFilters::default(), 0, 10)?.total, 4);
        lock_conn!(db.conn).execute("UPDATE proxy_request_logs SET session_id='session-thread' WHERE request_id='proxy-dsh'",[])?;
        lock_conn!(db.conn).execute_batch("UPDATE proxy_request_logs SET provider_id='_dsh_account_session' WHERE request_id='dsh';
            UPDATE proxy_request_logs SET created_at=1601 WHERE request_id='proxy-codex';
            UPDATE proxy_request_logs SET session_id='codex_thread' WHERE request_id='proxy-opencode';")?;
        for app in ["codex", "opencode", "dsh"] {
            assert_eq!(
                db.get_request_detail(app)?
                    .unwrap()
                    .attributed_provider_name,
                None
            );
        }
        Ok(())
    }

    #[test]
    fn attempts_count_tracks_the_visible_time_range() -> Result<(), AppError> {
        let db = Database::memory()?;
        lock_conn!(db.conn).execute_batch(
            "INSERT INTO proxy_attempt_logs(request_id,client_request_id,attempt_number,app_type,
                provider_id,model,request_model,status_code,latency_ms,is_streaming,created_at,outcome)
             VALUES('attempt:one','one',1,'codex','p','m','m',200,1,0,123,'completed');",
        )?;
        let mut filters = LogFilters {
            attempts: true,
            end_date: Some(122),
            ..Default::default()
        };
        assert_eq!(db.get_request_logs(&filters, 0, 10)?.total, 0);
        filters.end_date = Some(124);
        let rows = db.get_request_logs(&filters, 0, 10)?;
        assert_eq!(rows.data.len(), 1);
        assert_eq!(rows.total, 1);
        Ok(())
    }

    #[test]
    fn retained_matches_require_one_candidate_in_each_direction() -> Result<(), AppError> {
        for (app, client) in [
            ("opencode", "alias"),
            ("codex", "alias-2026-03-05"),
            ("codex", "alias"),
            ("dsh", "global:alias"),
        ] {
            let db = Database::memory()?;
            let source = format!("{app}_session");
            let placeholder = format!("_{source}");
            let input = if app == "codex" { 125 } else { 100 };
            {
                let conn = lock_conn!(db.conn);
                for (id, origin, provider, model) in [
                    ("proxy", "proxy", "relay", client),
                    ("turn", source.as_str(), placeholder.as_str(), "alias"),
                    ("extra", source.as_str(), placeholder.as_str(), "alias"),
                ] {
                    insert_usage_log(
                        &conn, id, app, provider, model, origin, 1000, input, 20, 25, 0, 200, "1",
                    )?;
                }
                conn.execute("UPDATE proxy_request_logs SET session_id='thread'", [])?;
            }
            let check = |count: u32, name: Option<&str>| -> Result<(), AppError> {
                let logs = db.get_request_logs(&LogFilters::default(), 0, 10)?;
                assert_eq!(logs.total, count, "{app}");
                assert!(logs.data.iter().any(|row| row.request_id == "extra"));
                assert_eq!(
                    db.get_usage_summary(None, None, None, None, None)?
                        .real_total_tokens,
                    u64::from(count) * 145,
                    "{app}"
                );
                assert_eq!(
                    db.get_request_detail("turn")?
                        .unwrap()
                        .attributed_provider_name
                        .as_deref(),
                    name,
                    "{app}"
                );
                Ok(())
            };
            check(3, None)?; // Two native turns for one proxy.
            lock_conn!(db.conn).execute(
                "UPDATE proxy_request_logs SET session_id='other' WHERE request_id='extra'",
                [],
            )?;
            check(2, Some("relay"))?;
            if matches!(app, "opencode" | "dsh") {
                lock_conn!(db.conn).execute("UPDATE proxy_request_logs SET session_id='thread',provider_id='direct' WHERE request_id='extra'", [])?;
                check(2, Some("relay"))?;
            }
            lock_conn!(db.conn).execute(
                "UPDATE proxy_request_logs SET session_id='thread',provider_id='relay',
                data_source='proxy',model=?1,request_model=?1 WHERE request_id='extra'",
                [client],
            )?;
            check(3, None)?; // Two proxy requests for one native turn.
        }
        Ok(())
    }

    #[test]
    fn ambiguous_usage_and_conflicting_native_ids_never_supply_a_provider() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        for (id, source, provider) in [
            ("turn", "codex_session", "_codex_session"),
            ("first", "proxy", "a"),
            ("second", "proxy", "a"),
        ] {
            insert_usage_log(
                &conn, id, "codex", provider, "gpt-test", source, 1000, 200, 90, 30, 1, 200, "1",
            )?;
        }
        conn.execute("UPDATE proxy_request_logs SET session_id='thread'", [])?;
        drop(conn);
        let name = || {
            db.get_request_detail("turn")
                .unwrap()
                .unwrap()
                .attributed_provider_name
        };
        assert_eq!(name(), None, "two turns on the same provider");
        lock_conn!(db.conn).execute(
            "UPDATE proxy_request_logs SET provider_id='b' WHERE request_id='second'",
            [],
        )?;
        assert_eq!(name(), None, "two providers");
        lock_conn!(db.conn).execute(
            "UPDATE proxy_request_logs SET output_tokens=92 WHERE request_id='second'",
            [],
        )?;
        assert_eq!(name().as_deref(), Some("a"));
        lock_conn!(db.conn).execute("UPDATE proxy_request_logs SET data_source='codex_session', provider_id='_codex_session',output_tokens=90 WHERE request_id='second'",[])?;
        assert_eq!(name(), None, "one proxy row cannot label two native turns");
        lock_conn!(db.conn).execute_batch("DELETE FROM proxy_request_logs WHERE request_id='second';
            UPDATE proxy_request_logs SET request_id='dsh:other',app_type='dsh' WHERE request_id='first';
            UPDATE proxy_request_logs SET request_id='dsh:turn',app_type='dsh',provider_id='_dsh_session',data_source='dsh_session' WHERE request_id='turn';")?;
        assert_eq!(
            db.get_request_detail("dsh:turn")?
                .unwrap()
                .attributed_provider_name,
            None
        );
        Ok(())
    }

    #[test]
    fn nearby_completed_attempts_cannot_label_unrelated_native_turns() -> Result<(), AppError> {
        let db = Database::memory()?;
        for (app, source, placeholder) in [
            ("claude", "session_log", "_session"),
            ("codex", "codex_session", "_codex_session"),
            ("opencode", "opencode_session", "_opencode_session"),
            ("dsh", "dsh_session", "_dsh_session"),
            ("agy", "agy_session", "_agy_session"),
        ] {
            let conn = lock_conn!(db.conn);
            let session = format!("{app}-session");
            let request = format!("{app}-session-row");
            let routed_session = if app == "codex" {
                format!("codex_{session}")
            } else {
                session.clone()
            };
            conn.execute("INSERT INTO providers(id,app_type,name,settings_config) VALUES ('card',?1,'Routed','{}')", [app])?;
            insert_usage_log(
                &conn,
                &request,
                app,
                placeholder,
                "shared-model",
                source,
                1000,
                251,
                83,
                20,
                0,
                200,
                "0.0284",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET session_id=?1 WHERE request_id=?2",
                params![session, request],
            )?;
            conn.execute(
                "INSERT INTO proxy_attempt_logs (
                    request_id,client_request_id,attempt_number,app_type,session_id,provider_id,
                    model,request_model,status_code,latency_ms,is_streaming,created_at,outcome,http_status
                 ) VALUES (?1,?2,1,?3,?4,'card','shared-model','shared-model',200,10,1,999,'completed',200)",
                params![format!("attempt-{app}"), format!("client-{app}"), app, routed_session],
            )?;
            drop(conn);
            let detail = db.get_request_detail(&request)?.unwrap();
            assert_eq!(detail.attributed_provider_name, None, "{app}");
        }
        let logs = db.get_request_logs(&LogFilters::default(), 0, 10)?;
        assert_eq!(logs.total, 5);
        assert!(logs
            .data
            .iter()
            .all(|row| row.attributed_provider_name.is_none()));
        // An AGY attempt with usage is evidence only for the matching step.
        let agy = || {
            db.get_request_detail("agy-session-row")
                .unwrap()
                .unwrap()
                .attributed_provider_name
        };
        for key in ["250:83:20:0", "251:82:20:0", "251:83:19:0", "251:83:20:1"] {
            lock_conn!(db.conn).execute(
                "UPDATE proxy_attempt_logs SET usage_key=?1 WHERE app_type='agy'",
                [key],
            )?;
            assert_eq!(agy(), None, "{key}");
        }
        lock_conn!(db.conn).execute(
            "UPDATE proxy_attempt_logs SET usage_key='251:83:20:0' WHERE app_type='agy'",
            [],
        )?;
        assert_eq!(agy().as_deref(), Some("Routed"));
        let filtered = |provider: &str| {
            db.get_request_logs(
                &LogFilters {
                    provider_name: Some(provider.into()),
                    ..Default::default()
                },
                0,
                10,
            )
        };
        let group = filtered("Antigravity (Session)")?;
        assert_eq!(group.total, 1);
        assert_eq!(
            group.data[0].provider_name.as_deref(),
            Some("Antigravity (Session)")
        );
        assert_eq!(
            group.data[0].attributed_provider_name.as_deref(),
            Some("Routed")
        );
        assert_eq!(filtered("Routed")?.total, 0);
        let stats = db.get_provider_stats(None, None, None, None, None)?;
        let agy_stat = stats
            .iter()
            .find(|stat| stat.provider_id == "_agy_session" && stat.app_type == "agy")
            .unwrap();
        assert_eq!(agy_stat.provider_name, "Antigravity (Session)");
        lock_conn!(db.conn).execute(
            "UPDATE proxy_attempt_logs SET outcome='cancelled' WHERE app_type='agy'",
            [],
        )?;
        assert_eq!(agy(), None);
        lock_conn!(db.conn).execute("UPDATE proxy_attempt_logs SET outcome='completed',model='other',request_model='other' WHERE app_type='agy'",[])?;
        assert_eq!(agy(), None);
        lock_conn!(db.conn).execute(
            "UPDATE proxy_attempt_logs SET model='shared-model' WHERE app_type='agy'",
            [],
        )?;
        assert_eq!(agy().as_deref(), Some("Routed"));

        lock_conn!(db.conn).execute("INSERT INTO proxy_attempt_logs (request_id,client_request_id,attempt_number,app_type,session_id,provider_id,model,request_model,status_code,latency_ms,is_streaming,created_at,outcome,usage_key)
            VALUES ('attempt-agy-2','client-agy-2',1,'agy',NULL,'card','shared-model','shared-model',200,1,0,1000,'completed','251:83:20:0')",[])?;
        assert_eq!(agy(), None, "multiple identical gateway attempts");
        lock_conn!(db.conn).execute(
            "DELETE FROM proxy_attempt_logs WHERE request_id='attempt-agy-2'",
            [],
        )?;

        // Deleted provider's attempt row must NOT be misattributed to another provider in the same session.
        db.insert_attempt(&crate::database::request_traces::AttemptLog {
            request_id: "attempt:deleted-provider:0001".into(),
            client_request_id: "client-deleted-provider".into(),
            attempt_number: 1,
            app_type: "claude".into(),
            session_id: Some("claude-session".into()),
            provider_id: "deleted-provider".into(),
            model: "shared-model".into(),
            request_model: "shared-model".into(),
            status_code: 200,
            http_status: Some(200),
            error_message: None,
            latency_ms: 10,
            is_streaming: false,
            created_at: 1_004,
            outcome: "cancelled".into(),
        })?;
        let attempt_detail = db
            .get_request_detail("attempt:deleted-provider:0001")?
            .expect("attempt detail exists");
        assert_eq!(
            attempt_detail.provider_name.as_deref(),
            Some("deleted-provider")
        );
        let attempt_logs = db.get_request_logs(
            &LogFilters {
                attempts: true,
                app_type: Some("claude".into()),
                ..Default::default()
            },
            0,
            10,
        )?;
        let deleted_row = attempt_logs
            .data
            .iter()
            .find(|log| log.request_id == "attempt:deleted-provider:0001")
            .expect("deleted provider attempt row exists");
        assert_eq!(
            deleted_row.provider_name.as_deref(),
            Some("deleted-provider")
        );

        lock_conn!(db.conn).execute(
            "UPDATE proxy_attempt_logs SET session_id='unrelated-session' WHERE app_type='agy'",
            [],
        )?;
        let unmatched = db.get_request_logs(&LogFilters::default(), 0, 10)?;
        let agy = unmatched
            .data
            .iter()
            .find(|log| log.request_id == "agy-session-row")
            .expect("AGY session usage remains visible");
        assert_eq!(agy.provider_name.as_deref(), Some("Antigravity (Session)"));
        assert_eq!(agy.attributed_provider_name.as_deref(), None);

        Ok(())
    }

    #[test]
    fn test_matching_proxy_log_matches_claude_request_model_after_response_rewrite(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "claude-proxy-rewritten",
            "claude",
            "provider-cpa",
            "grok-4.5-build-free",
            "proxy",
            1_000,
            100,
            20,
            10,
            5,
            200,
            "0.02",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params!["claude-fable-5", "claude-proxy-rewritten"],
        )?;

        let key = DedupKey {
            app_type: "claude",
            data_source: "session_log",
            model: "claude-fable-5",
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: 10,
            cache_creation_tokens: 5,
            created_at: 1_005,
        };
        assert!(has_matching_proxy_usage_log(&conn, &key)?);
        assert!(should_skip_session_insert(
            &conn,
            "session:msg_rewritten",
            &key
        )?);

        // 无效 request_model（空或 unknown）不能放宽匹配
        for invalid_request_model in [
            None,
            Some(""),
            Some("  "),
            Some("unknown"),
            Some(" UNKNOWN "),
        ] {
            conn.execute(
                "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
                params![invalid_request_model, "claude-proxy-rewritten"],
            )?;
            assert!(!has_matching_proxy_usage_log(&conn, &key)?);
        }

        // 恢复后验证读路径去重过滤（effective_usage_log_filter）也同样命中
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params!["claude-fable-5", "claude-proxy-rewritten"],
        )?;
        insert_usage_log(
            &conn,
            "session:msg_rewritten",
            "claude",
            "session_log",
            "claude-fable-5",
            "session_log",
            1_005,
            100,
            20,
            10,
            5,
            200,
            "0.05",
        )?;
        let filter = effective_usage_log_filter("l");
        let visible_count: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM proxy_request_logs l WHERE {filter}"),
            [],
            |row| row.get(0),
        )?;
        assert_eq!(visible_count, 1);

        // 若代理行自身已携带 session:{message_id} 主键，则不同 message_id 的独立直连请求不应被别名启发式误去重
        conn.execute("DELETE FROM proxy_request_logs", [])?;
        insert_usage_log(
            &conn,
            "session:msg_proxied",
            "claude",
            "provider-cpa",
            "grok-4.5-build-free",
            "proxy",
            2_000,
            100,
            20,
            10,
            5,
            200,
            "0.02",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params!["claude-fable-5", "session:msg_proxied"],
        )?;
        let distinct_native = DedupKey {
            created_at: 2_005,
            ..key
        };
        assert!(!has_matching_proxy_usage_log(&conn, &distinct_native)?);
        assert!(should_skip_session_insert(
            &conn,
            "session:msg_proxied",
            &distinct_native
        )?);
        assert!(!should_skip_session_insert(
            &conn,
            "session:msg_native",
            &distinct_native
        )?);

        insert_usage_log(
            &conn,
            "session:msg_native",
            "claude",
            "session_log",
            "claude-fable-5",
            "session_log",
            2_005,
            100,
            20,
            10,
            5,
            200,
            "0.05",
        )?;
        let distinct_visible: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM proxy_request_logs l WHERE {filter}"),
            [],
            |row| row.get(0),
        )?;
        assert_eq!(distinct_visible, 2);

        Ok(())
    }

    #[test]
    fn test_matching_proxy_log_matches_codex_prefix_model() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "codex-proxy-prefix",
            "codex",
            "provider-cpa",
            "antigravity/gemini-3.8-flash-high",
            "proxy",
            1_000,
            2_341,
            228,
            116_000,
            0,
            200,
            "0.08",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params!["antigravity/gemini-3.8-flash-high", "codex-proxy-prefix"],
        )?;

        // 会话日志经过 normalize_codex_model 剥离了前缀
        let key = DedupKey {
            app_type: "codex",
            data_source: "codex_session",
            model: "gemini-3.8-flash-high",
            input_tokens: 2_341,
            output_tokens: 228,
            cache_read_tokens: 116_000,
            cache_creation_tokens: 0,
            created_at: 1_001,
        };

        assert!(has_matching_proxy_usage_log(&conn, &key)?);
        assert!(should_skip_session_insert(
            &conn,
            "codex-session-prefix-initial",
            &key
        )?);

        // 如果代理的 request_model 带有前缀，而实际 model 被路由改写，也能识别
        conn.execute(
            "UPDATE proxy_request_logs SET model = ?1, request_model = ?2 WHERE request_id = ?3",
            params![
                "upstream-routed-model",
                "antigravity/gemini-3.8-flash-high",
                "codex-proxy-prefix"
            ],
        )?;
        assert!(has_matching_proxy_usage_log(&conn, &key)?);

        // 多级前缀在 request_model 回退分支中也能正确识别
        conn.execute(
            "UPDATE proxy_request_logs SET model = ?1, request_model = ?2 WHERE request_id = ?3",
            params![
                "upstream-routed-model",
                "cpa/antigravity/gemini-3.8-flash-high",
                "codex-proxy-prefix"
            ],
        )?;
        assert!(has_matching_proxy_usage_log(&conn, &key)?);

        // request_model 剥离前缀后为 unknown 时不放宽匹配
        conn.execute(
            "UPDATE proxy_request_logs SET model = ?1, request_model = ?2 WHERE request_id = ?3",
            params!["upstream-routed-model", "cpa/unknown", "codex-proxy-prefix"],
        )?;
        assert!(!has_matching_proxy_usage_log(&conn, &key)?);

        // 多级前缀（如 cpa/antigravity/gemini-3.8-flash-high）同样与最后一个 '/' 之后的模型对齐
        conn.execute(
            "UPDATE proxy_request_logs SET model = ?1, request_model = ?1 WHERE request_id = ?2",
            params![
                "cpa/antigravity/gemini-3.8-flash-high",
                "codex-proxy-prefix"
            ],
        )?;
        assert!(has_matching_proxy_usage_log(&conn, &key)?);
        assert!(should_skip_session_insert(
            &conn,
            "codex-session-prefix",
            &key
        )?);

        // 模型名不同则不误伤
        let mut different_model = key;
        different_model.model = "gemini-2.5-pro";
        assert!(!has_matching_proxy_usage_log(&conn, &different_model)?);

        Ok(())
    }

    #[test]
    fn test_effective_filter_dedups_codex_prefix_model() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "codex-proxy-prefix",
            "codex",
            "provider-cpa",
            "antigravity/gemini-3.8-flash-high",
            "proxy",
            1_000,
            2_341,
            228,
            116_000,
            0,
            200,
            "0.08",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params!["antigravity/gemini-3.8-flash-high", "codex-proxy-prefix"],
        )?;
        insert_usage_log(
            &conn,
            "codex-session-prefix",
            "codex",
            "_codex_session",
            "gemini-3.8-flash-high",
            "codex_session",
            1_001,
            2_341,
            228,
            116_000,
            0,
            200,
            "0.08",
        )?;

        let filter = effective_usage_log_filter("l");
        let sql = format!(
            "SELECT request_id FROM proxy_request_logs l WHERE {filter} ORDER BY request_id"
        );
        let request_ids = conn
            .prepare(&sql)?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(request_ids, vec!["codex-proxy-prefix".to_string()]);

        // range filter (JOIN 路径) 同样正确去重
        let range_filter = effective_usage_log_filter_for_range(&conn, "l", None, None)?;
        let range_sql = format!(
            "SELECT request_id FROM proxy_request_logs l WHERE {range_filter} ORDER BY request_id"
        );
        let range_ids = conn
            .prepare(&range_sql)?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(range_ids, vec!["codex-proxy-prefix".to_string()]);

        // 多级前缀在单行过滤与 range JOIN 中也能正确去重
        conn.execute(
            "UPDATE proxy_request_logs SET model = ?1, request_model = ?1 WHERE request_id = ?2",
            params![
                "cpa/antigravity/gemini-3.8-flash-high",
                "codex-proxy-prefix"
            ],
        )?;
        let filter = effective_usage_log_filter("l");
        let sql = format!(
            "SELECT request_id FROM proxy_request_logs l WHERE {filter} ORDER BY request_id"
        );
        let request_ids = conn
            .prepare(&sql)?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(request_ids, vec!["codex-proxy-prefix".to_string()]);

        let range_filter = effective_usage_log_filter_for_range(&conn, "l", None, None)?;
        let range_sql = format!(
            "SELECT request_id FROM proxy_request_logs l WHERE {range_filter} ORDER BY request_id"
        );
        let range_ids = conn
            .prepare(&range_sql)?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(range_ids, vec!["codex-proxy-prefix".to_string()]);

        // 当代理的 model 被上游路由改写、依赖多级 request_model 回退去重时，单行过滤与 range JOIN 同样正确去重
        conn.execute(
            "UPDATE proxy_request_logs SET model = ?1, request_model = ?2 WHERE request_id = ?3",
            params![
                "upstream-routed-model",
                "cpa/antigravity/gemini-3.8-flash-high",
                "codex-proxy-prefix"
            ],
        )?;
        let filter = effective_usage_log_filter("l");
        let sql = format!(
            "SELECT request_id FROM proxy_request_logs l WHERE {filter} ORDER BY request_id"
        );
        let request_ids = conn
            .prepare(&sql)?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(request_ids, vec!["codex-proxy-prefix".to_string()]);

        let range_filter = effective_usage_log_filter_for_range(&conn, "l", None, None)?;
        let range_sql = format!(
            "SELECT request_id FROM proxy_request_logs l WHERE {range_filter} ORDER BY request_id"
        );
        let range_ids = conn
            .prepare(&range_sql)?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(range_ids, vec!["codex-proxy-prefix".to_string()]);

        Ok(())
    }

    #[test]
    fn test_effective_filter_dedups_only_codex_request_model_alias() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        insert_usage_log(
            &conn,
            "codex-proxy-alias",
            "codex",
            "provider-1",
            "gpt-5.6-sol",
            "proxy",
            1_000,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "codex-session-alias",
            "codex",
            "_codex_session",
            "gpt-5.6-sol-joybuilder",
            "codex_session",
            1_060,
            100,
            20,
            10,
            0,
            200,
            "0.10",
        )?;
        insert_usage_log(
            &conn,
            "gemini-proxy-alias",
            "gemini",
            "provider-2",
            "gemini-2.5-pro",
            "proxy",
            2_000,
            200,
            40,
            30,
            0,
            200,
            "0.20",
        )?;
        insert_usage_log(
            &conn,
            "gemini-session-alias",
            "gemini",
            "_gemini_session",
            "gemini-logical-alias",
            "gemini_session",
            2_060,
            200,
            40,
            30,
            0,
            200,
            "0.20",
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params![" gpt-5.6-sol-joybuilder ", "codex-proxy-alias"],
        )?;
        conn.execute(
            "UPDATE proxy_request_logs SET request_model = ?1 WHERE request_id = ?2",
            params!["gemini-logical-alias", "gemini-proxy-alias"],
        )?;

        let filter = effective_usage_log_filter("l");
        let sql = format!(
            "SELECT request_id FROM proxy_request_logs l WHERE {filter} ORDER BY request_id"
        );
        let request_ids = conn
            .prepare(&sql)?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(
            request_ids,
            vec![
                "codex-proxy-alias".to_string(),
                "gemini-proxy-alias".to_string(),
                "gemini-session-alias".to_string(),
            ]
        );

        Ok(())
    }

    #[test]
    fn snapshot_aliases_are_exact_last_resorts_and_backfill_is_stable() -> Result<(), AppError> {
        let db = Database::memory()?;
        let snapshot = "deepseek-v4.1-flash-1017";
        {
            let conn = lock_conn!(db.conn);
            conn.execute("DELETE FROM model_pricing", [])?;
            let price = |model: &str, cost: &str| {
                conn.execute(
                "INSERT INTO model_pricing (model_id,display_name,input_cost_per_million,output_cost_per_million) VALUES (?1,?1,?2,'0')", params![model,cost])
            };
            for (alias, base) in [
                (snapshot, "deepseek-v4.1-flash"),
                ("accounts/fireworks/models/glm-5p3", "glm-5.3"),
                ("minimax/m3.1-flash", "minimax-m3.1-flash"),
            ] {
                price(&format!("{base}-other"), "9")?;
                assert!(find_model_pricing_row(&conn, alias)?.is_none());
                price(base, "2")?;
                assert_eq!(find_model_pricing_row(&conn, alias)?.unwrap().0, "2");
                insert_usage_log(
                    &conn,
                    alias,
                    "dsh",
                    "_dsh_session",
                    alias,
                    "dsh_session",
                    1000,
                    1_000_000,
                    0,
                    0,
                    0,
                    200,
                    "0",
                )?;
            }
            assert!(find_model_pricing_row(&conn, "deepseek-v4.1-flash-9999")?.is_none());
            assert!(find_model_pricing_row(&conn, "other/m3.1-flash")?.is_none());
            price("minimax/m3.1-flash", "3")?;
            price(snapshot, "4")?;
            assert_eq!(find_model_pricing_row(&conn, snapshot)?.unwrap().0, "4");
        }
        for _ in 0..2 {
            db.backfill_missing_usage_costs()?;
            let sum = db.get_usage_summary(None, None, Some("dsh"), None, None)?;
            assert_eq!(sum.total_cost.parse::<f64>().unwrap(), 9.0);
        }
        Ok(())
    }

    #[test]
    fn test_backfill_missing_usage_costs_uses_new_gpt_5_5_pricing() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "codex-gpt-5-5-zero-cost",
                "codex",
                "_codex_session",
                "gpt-5.5",
                "codex_session",
                1000,
                1_000_000,
                1_000_000,
                0,
                0,
                200,
                "0",
            )?;
        }

        assert_eq!(db.backfill_missing_usage_costs()?, 1);

        let conn = lock_conn!(db.conn);
        let (input_cost, output_cost, total_cost): (String, String, String) = conn.query_row(
            "SELECT input_cost_usd, output_cost_usd, total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'codex-gpt-5-5-zero-cost'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(input_cost, "5.000000");
        assert_eq!(output_cost, "30.000000");
        assert_eq!(total_cost, "35.000000");

        Ok(())
    }

    #[test]
    fn test_backfill_new_anthropic_openai_pricing_after_upgrade() -> Result<(), AppError> {
        let db = Database::memory()?;
        let cases = [
            (
                "anthropic/claude-opus-5.5",
                "claude",
                1_000_000,
                ["4.000000", "20.000000", "0.200000", "5.000000", "29.200000"],
            ),
            (
                "OpenAI/GPT-6-SOL@HIGH",
                "codex",
                3_000_000,
                ["4.000000", "15.000000", "0.400000", "5.000000", "24.400000"],
            ),
            (
                "OpenAI/GPT-6.1-SOL@HIGH",
                "codex",
                3_000_000,
                ["4.000000", "15.000000", "0.200000", "5.000000", "24.200000"],
            ),
            (
                "gpt-6.3-astra",
                "codex",
                3_000_000,
                [
                    "16.000000",
                    "60.000000",
                    "0.800000",
                    "20.000000",
                    "96.800000",
                ],
            ),
            (
                "gpt-6-luna",
                "codex",
                3_000_000,
                ["0.200000", "0.750000", "0.020000", "0.250000", "1.220000"],
            ),
            (
                "gpt-5.6-cyber",
                "codex",
                3_000_000,
                [
                    "12.500000",
                    "75.000000",
                    "1.250000",
                    "15.625000",
                    "104.375000",
                ],
            ),
            // Pro 系列无缓存折扣，缓存列记 0
            (
                "gpt-5.5-pro",
                "codex",
                3_000_000,
                [
                    "30.000000",
                    "180.000000",
                    "0.000000",
                    "0.000000",
                    "210.000000",
                ],
            ),
            // 剥日期后缀后精确命中 gpt-4o-mini，不会落到更短的 gpt-4o
            (
                "gpt-4o-mini-2024-07-18",
                "codex",
                3_000_000,
                ["0.150000", "0.600000", "0.075000", "0.000000", "0.825000"],
            ),
        ];
        {
            let conn = lock_conn!(db.conn);
            // Simulate an existing database with unpriced usage before the update.
            conn.execute(
                "DELETE FROM model_pricing WHERE model_id IN
                 ('claude-opus-5-5', 'gpt-6-sol', 'gpt-6.1-sol', 'gpt-6-luna', 'gpt-5.6-cyber',
                  'gpt-6.3-astra', 'gpt-5.5-pro', 'gpt-4o-mini')",
                [],
            )?;
            for (model, app, input, _) in &cases {
                insert_usage_log(
                    &conn, model, app, "p1", model, "proxy", 1000, *input, 1_000_000, 1_000_000,
                    1_000_000, 200, "0",
                )?;
            }
            conn.execute(
                "UPDATE proxy_request_logs SET input_token_semantics = ?1",
                [INPUT_TOKEN_SEMANTICS_TOTAL],
            )?;
        }
        assert_eq!(db.backfill_missing_usage_costs()?, 0);
        db.ensure_model_pricing_seeded()?;
        assert_eq!(db.backfill_missing_usage_costs()?, cases.len() as u64);

        let conn = lock_conn!(db.conn);
        for (model, _, _, expected) in cases {
            let costs: [String; 5] = conn.query_row(
                "SELECT input_cost_usd, output_cost_usd, cache_read_cost_usd,
                        cache_creation_cost_usd, total_cost_usd
                 FROM proxy_request_logs WHERE request_id = ?1",
                [model],
                |row| {
                    Ok([
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ])
                },
            )?;
            assert_eq!(costs, expected, "{model}");
        }
        Ok(())
    }

    #[test]
    fn test_backfill_distinguishes_legacy_and_total_cache_semantics() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            // v12 mirror row: input = fresh + read; creation was reported separately.
            insert_usage_log(
                &conn,
                "legacy-cache-semantics",
                "codex",
                "p1",
                "gpt-5.5",
                "proxy",
                1000,
                800_000,
                0,
                600_000,
                200_000,
                200,
                "0",
            )?;
            // v13 proxy row: input = fresh + read + creation.
            insert_usage_log(
                &conn,
                "total-cache-semantics",
                "codex",
                "p1",
                "gpt-5.5",
                "proxy",
                1001,
                1_000_000,
                0,
                600_000,
                200_000,
                200,
                "0",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs
                 SET input_token_semantics = ?1
                 WHERE request_id = 'total-cache-semantics'",
                [INPUT_TOKEN_SEMANTICS_TOTAL],
            )?;
        }

        assert_eq!(db.backfill_missing_usage_costs()?, 2);

        let conn = lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT request_id, input_cost_usd
             FROM proxy_request_logs
             WHERE request_id IN ('legacy-cache-semantics', 'total-cache-semantics')
             ORDER BY request_id",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(
            rows,
            vec![
                ("legacy-cache-semantics".to_string(), "1.000000".to_string()),
                ("total-cache-semantics".to_string(), "1.000000".to_string()),
            ]
        );

        Ok(())
    }

    #[test]
    fn test_backfill_missing_usage_costs_uses_stored_multiplier() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "codex-gpt-5-5-multiplier",
                "codex",
                "_codex_session",
                "gpt-5.5",
                "codex_session",
                1000,
                1_000_000,
                0,
                0,
                0,
                200,
                "0",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs
                 SET cost_multiplier = '1.5'
                 WHERE request_id = 'codex-gpt-5-5-multiplier'",
                [],
            )?;
        }

        assert_eq!(db.backfill_missing_usage_costs()?, 1);

        let conn = lock_conn!(db.conn);
        let (input_cost, total_cost): (String, String) = conn.query_row(
            "SELECT input_cost_usd, total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'codex-gpt-5-5-multiplier'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        assert_eq!(input_cost, "5.000000");
        assert_eq!(total_cost, "7.500000");

        Ok(())
    }

    #[test]
    fn test_backfill_keeps_sub_micro_dollar_costs() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT OR REPLACE INTO model_pricing
                 (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('tiny-model', 'Tiny', '2', '0')",
                [],
            )?;
            insert_usage_log(
                &conn,
                "tiny-request",
                "claude",
                "relay",
                "tiny-model",
                "proxy",
                1000,
                3,
                0,
                0,
                0,
                200,
                "0",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET cost_multiplier = '0.07'
                 WHERE request_id = 'tiny-request'",
                [],
            )?;
        }

        // 3 token × $2/M × 0.07 = $0.00000042：按 6 位小数存会变成 0，下次读取又被当成缺价重算。
        assert_eq!(db.backfill_missing_usage_costs()?, 1);
        let detail = db.get_request_detail("tiny-request")?.expect("row exists");
        assert_eq!(detail.input_cost_usd, "0.000006");
        assert_eq!(detail.total_cost_usd, "0.00000042");
        assert_eq!(db.backfill_missing_usage_costs()?, 0);

        Ok(())
    }

    #[test]
    fn test_backfill_missing_usage_costs_falls_back_to_request_model() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (
                    'codex-request-model-fallback', '_codex_session', 'codex', 'unknown', 'gpt-5.5',
                    1000000, 0, 0, 0,
                    '0', '0', '0', '0',
                    '0', 100, 200, 1000, 'codex_session'
                )",
                [],
            )?;
        }

        assert_eq!(db.backfill_missing_usage_costs()?, 1);

        let conn = lock_conn!(db.conn);
        let total_cost: String = conn.query_row(
            "SELECT total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'codex-request-model-fallback'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(total_cost, "5.000000");

        Ok(())
    }

    #[test]
    fn test_backfill_skips_request_model_fallback_for_real_unpriced_model() -> Result<(), AppError>
    {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            // 路由接管场景：model 是上游回显的真实模型（缺定价），request_model
            // 是客户端别名（有定价）。回填不得按别名定价，必须保持 0 成本等待补价。
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (
                    'takeover-unpriced-model', 'provider-1', 'claude',
                    'takeover-real-model-unpriced', 'claude-sonnet-4-6',
                    1000000, 0, 0, 0,
                    '0', '0', '0', '0',
                    '0', 100, 200, 1000, 'proxy'
                )",
                [],
            )?;
        }

        // request_model（claude-sonnet-4-6）有定价，但 model 是真实模型名：不得回退
        assert_eq!(db.backfill_missing_usage_costs()?, 0);

        {
            let conn = lock_conn!(db.conn);
            let total_cost: String = conn.query_row(
                "SELECT total_cost_usd
                 FROM proxy_request_logs WHERE request_id = 'takeover-unpriced-model'",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(total_cost, "0");

            // 补上真实模型定价后，回填必须按真实模型价格修复（0 成本行未被污染固化）
            conn.execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('takeover-real-model-unpriced', 'Takeover Real Model', '0.6', '2.5')",
                [],
            )?;
        }

        assert_eq!(db.backfill_missing_usage_costs()?, 1);

        let conn = lock_conn!(db.conn);
        let total_cost: String = conn.query_row(
            "SELECT total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'takeover-unpriced-model'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(total_cost, "0.600000");

        Ok(())
    }

    #[test]
    fn test_backfill_uses_persisted_pricing_model() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            // request 计价模式 + 接管：写入时锚定出站模型 kimi-k2-novel（当时缺价），
            // 但上游回显了别名 → model/request_model 都是 claude-sonnet-4-6（有定价）。
            // 回填必须按落库的 pricing_model 重算，不得换用 model 列的别名价格。
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, request_model, pricing_model,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd,
                    total_cost_usd, latency_ms, status_code, created_at, data_source
                ) VALUES (
                    'persisted-pricing-model', 'provider-1', 'claude',
                    'claude-sonnet-4-6', 'claude-sonnet-4-6', 'kimi-k2-novel',
                    1000000, 0, 0, 0,
                    '0', '0', '0', '0',
                    '0', 100, 200, 1000, 'proxy'
                )",
                [],
            )?;
        }

        // pricing_model（kimi-k2-novel）缺价：不得回退到 model 列的别名价格
        assert_eq!(db.backfill_missing_usage_costs()?, 0);

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('kimi-k2-novel', 'Kimi K2 Novel', '0.6', '2.5')",
                [],
            )?;
        }

        // 按 pricing_model 也能定位到该行（model/request_model 都不是 kimi-k2-novel）
        assert_eq!(
            db.backfill_missing_usage_costs_for_model("kimi-k2-novel")?,
            1
        );

        let conn = lock_conn!(db.conn);
        let total_cost: String = conn.query_row(
            "SELECT total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'persisted-pricing-model'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(total_cost, "0.600000");

        Ok(())
    }

    #[test]
    fn test_scoped_backfill_matches_raw_alias_rows() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            // 代理日志按上游原文落库：带路由前缀和 :free 后缀的别名形式。
            // 精准回填的筛选必须归一化后匹配，否则这类行要等全量回填才更新。
            insert_usage_log(
                &conn,
                "openrouter-alias-zero-cost",
                "claude",
                "provider-1",
                "openrouter/moonshot/kimi-k2-novel:free",
                "proxy",
                1000,
                1_000_000,
                0,
                0,
                0,
                200,
                "0",
            )?;
        }

        // 定价缺失时不应回填
        assert_eq!(db.backfill_missing_usage_costs()?, 0);

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('kimi-k2-novel', 'Kimi K2 Novel', '0.6', '2.5')",
                [],
            )?;
        }

        // 按归一化 ID 精准回填，应命中以原始别名落库的行
        assert_eq!(
            db.backfill_missing_usage_costs_for_model("kimi-k2-novel")?,
            1
        );

        let conn = lock_conn!(db.conn);
        let total_cost: String = conn.query_row(
            "SELECT total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'openrouter-alias-zero-cost'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(total_cost, "0.600000");

        Ok(())
    }

    #[test]
    fn test_backfill_missing_usage_costs_keeps_claude_fresh_input() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "claude-cache-fresh-input",
                "claude",
                "_session",
                "claude-haiku-4-5",
                "session_log",
                1000,
                100,
                0,
                200,
                0,
                200,
                "0",
            )?;
        }

        assert_eq!(db.backfill_missing_usage_costs()?, 1);

        let conn = lock_conn!(db.conn);
        let (input_cost, cache_read_cost, total_cost): (String, String, String) = conn.query_row(
            "SELECT input_cost_usd, cache_read_cost_usd, total_cost_usd
             FROM proxy_request_logs WHERE request_id = 'claude-cache-fresh-input'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(input_cost, "0.000100");
        assert_eq!(cache_read_cost, "0.000020");
        assert_eq!(total_cost, "0.000120");

        Ok(())
    }

    #[test]
    fn test_get_usage_summary() -> Result<(), AppError> {
        let db = Database::memory()?;

        // 插入测试数据
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params!["req1", "p1", "claude", "claude-3", 100, 50, "0.01", 100, 200, 1000],
            )?;
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params!["req2", "p1", "claude", "claude-3", 200, 100, "0.02", 150, 200, 2000],
            )?;
        }

        let summary = db.get_usage_summary(None, None, None, None, None)?;
        assert_eq!(summary.total_requests, 2);
        assert_eq!(summary.success_rate, 100.0);

        Ok(())
    }

    #[test]
    fn test_get_session_usage_summary_counts_only_session_log_rows() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            // (request_id, app_type, session_id, data_source, input, output, cache_read, cost)
            let rows = [
                (
                    "s1",
                    "claude",
                    "sess-a",
                    "session_log",
                    10,
                    200,
                    5000,
                    "0.10",
                ),
                (
                    "s2",
                    "claude-desktop",
                    "sess-a",
                    "session_log",
                    20,
                    300,
                    7000,
                    "0.20",
                ),
                // 代理行即便会话 ID 相同也不数，避免与会话日志重复
                ("p1", "claude", "sess-a", "proxy", 10, 200, 5000, "0.10"),
                ("s3", "claude", "sess-b", "session_log", 1, 1, 1, "9.00"),
                ("s4", "codex", "sess-a", "codex_session", 1, 1, 0, "9.00"),
            ];
            for (id, app, session, source, input, output, cache_read, cost) in rows {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, cache_read_tokens, total_cost_usd,
                        latency_ms, status_code, created_at, session_id, data_source
                    ) VALUES (?, 'p1', ?, 'claude-x', ?, ?, ?, ?, 0, 200, 1000, ?, ?)",
                    params![id, app, input, output, cache_read, cost, session, source],
                )?;
            }
        }

        let summary = db.get_session_usage_summary("claude", "sess-a")?;
        assert_eq!(summary.total_requests, 1);
        assert_eq!(summary.real_total_tokens, 10 + 200 + 5000);
        assert_eq!(summary.total_cost, "0.100000");

        let empty = db.get_session_usage_summary("claude", "missing")?;
        assert_eq!(empty.total_requests, 0);

        Ok(())
    }

    #[test]
    fn test_get_first_usage_date_spans_rollups_and_logs() -> Result<(), AppError> {
        let db = Database::memory()?;
        assert_eq!(db.get_first_usage_date(None, None, None)?, None);

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES ('2024-03-05', 'claude', 'p1', 'claude-3', 1, 1, 10, 5, 0, 0, '0', 100)",
                [],
            )?;
            insert_usage_log(
                &conn,
                "codex-1",
                "codex",
                "p2",
                "gpt-5.5",
                "proxy",
                local_ts(2025, 1, 2, 10, 0, 0),
                10,
                5,
                0,
                0,
                200,
                "0",
            )?;
            insert_usage_log(
                &conn,
                "desktop-1",
                "claude-desktop",
                "p3",
                "claude-3",
                "proxy",
                local_ts(2023, 12, 31, 23, 30, 0),
                10,
                5,
                0,
                0,
                200,
                "0",
            )?;
        }

        assert_eq!(
            db.get_first_usage_date(None, None, None)?.as_deref(),
            Some("2024-03-05")
        );
        assert_eq!(
            db.get_first_usage_date(Some("claude"), None, None)?
                .as_deref(),
            Some("2024-03-05")
        );
        assert_eq!(
            db.get_first_usage_date(Some("codex"), None, None)?
                .as_deref(),
            Some("2025-01-02")
        );
        assert_eq!(
            db.get_first_usage_date(None, None, Some("claude-3"))?
                .as_deref(),
            Some("2024-03-05")
        );
        assert_eq!(db.get_first_usage_date(Some("gemini"), None, None)?, None);

        Ok(())
    }

    #[test]
    fn test_get_usage_summary_excludes_partial_rollup_boundary_days() -> Result<(), AppError> {
        let db = Database::memory()?;
        let start = local_ts(2024, 1, 1, 12, 0, 0);
        let end = local_ts(2024, 1, 3, 12, 0, 0);

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-01-01",
                    "claude",
                    "p1",
                    "claude-3",
                    10,
                    10,
                    1000,
                    500,
                    0,
                    0,
                    "1.00",
                    100
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-01-02",
                    "claude",
                    "p1",
                    "claude-3",
                    20,
                    19,
                    2000,
                    1000,
                    0,
                    0,
                    "2.00",
                    120
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-01-03",
                    "claude",
                    "p1",
                    "claude-3",
                    30,
                    29,
                    3000,
                    1500,
                    0,
                    0,
                    "3.00",
                    140
                ],
            )?;
        }

        let summary = db.get_usage_summary(Some(start), Some(end), Some("claude"), None, None)?;
        assert_eq!(summary.total_requests, 20);
        assert_eq!(summary.total_input_tokens, 2000);
        assert_eq!(summary.total_output_tokens, 1000);

        Ok(())
    }

    #[test]
    fn test_get_request_detail_reads_proxy_and_session_rows() -> Result<(), AppError> {
        let db = Database::memory()?;
        let ts = local_ts(2026, 6, 10, 12, 0, 0);

        {
            let conn = lock_conn!(db.conn);
            // providers 也有 created_at / cost_multiplier 列：详情查询的列必须带表别名，
            // 否则 SQLite 报 ambiguous column name，整个命令失败。
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config, created_at) VALUES
                 ('prov-a', 'claude', 'Packy', '{}', 1)",
                [],
            )?;
            insert_usage_log(
                &conn,
                "a-1",
                "claude",
                "prov-a",
                "claude-sonnet-4-6",
                "proxy",
                ts,
                100,
                10,
                0,
                0,
                200,
                "1.0",
            )?;
            insert_usage_log(
                &conn,
                "session:msg_1",
                "claude",
                "_session",
                "claude-sonnet-4-6",
                "session_log",
                ts,
                999,
                99,
                0,
                0,
                200,
                "0.5",
            )?;
        }

        let proxy = db.get_request_detail("a-1")?.expect("proxy row");
        assert_eq!(proxy.provider_name.as_deref(), Some("Packy"));
        assert_eq!(proxy.created_at, ts);
        assert_eq!(proxy.input_tokens, 100);

        let session = db
            .get_request_detail("session:msg_1")?
            .expect("session row");
        assert_eq!(session.provider_name.as_deref(), Some("Claude (Session)"));
        assert_eq!(session.created_at, ts);

        assert!(db.get_request_detail("missing")?.is_none());

        Ok(())
    }

    #[test]
    fn test_provider_and_model_filters_cover_detail_and_rollup() -> Result<(), AppError> {
        let db = Database::memory()?;
        let detail_ts = local_ts(2026, 6, 10, 12, 0, 0);

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config) VALUES
                 ('prov-a', 'claude', 'Packy', '{}'),
                 ('prov-b', 'claude', 'DeepSeek', '{}')",
                [],
            )?;

            insert_usage_log(
                &conn,
                "a-1",
                "claude",
                "prov-a",
                "claude-sonnet-4-6",
                "proxy",
                detail_ts,
                100,
                10,
                0,
                0,
                200,
                "1.0",
            )?;
            insert_usage_log(
                &conn,
                "b-1",
                "claude",
                "prov-b",
                "deepseek-v3",
                "proxy",
                detail_ts,
                200,
                20,
                0,
                0,
                200,
                "2.0",
            )?;
            // 会话占位行：providers 表无此 id，展示名走 CASE 映射。
            insert_usage_log(
                &conn,
                "s-1",
                "claude",
                "_session",
                "claude-sonnet-4-6",
                "session_log",
                detail_ts,
                999,
                99,
                0,
                0,
                200,
                "0.5",
            )?;
            // 计价模型与请求模型不同的行：模型筛选必须按有效计价模型命中。
            insert_usage_log(
                &conn,
                "a-2",
                "claude",
                "prov-a",
                "alias-model",
                "proxy",
                detail_ts,
                50,
                5,
                0,
                0,
                200,
                "0.3",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET pricing_model = 'real-model' WHERE request_id = 'a-2'",
                [],
            )?;

            // rollup 历史日行：无范围过滤时全部计入。
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES
                ('2026-06-08', 'claude', 'prov-a', 'claude-sonnet-4-6', 5, 5, 500, 50, 0, 0, '5.0', 100),
                ('2026-06-08', 'claude', 'prov-b', 'deepseek-v3', 7, 7, 700, 70, 0, 0, '7.0', 100)",
                [],
            )?;
        }

        // ① 汇总按 Provider 展示名过滤：明细 + rollup 都命中。
        let packy = db.get_usage_summary(None, None, None, Some("Packy"), None)?;
        assert_eq!(packy.total_requests, 7, "a-1 + a-2 + rollup 5");

        // ② 汇总按模型过滤（有效计价模型口径）。
        let deepseek = db.get_usage_summary(None, None, None, None, Some("deepseek-v3"))?;
        assert_eq!(deepseek.total_requests, 8, "b-1 + rollup 7");

        // ③ pricing_model 优先于 model：alias-model 查不到，real-model 查得到。
        let by_alias = db.get_usage_summary(None, None, None, None, Some("alias-model"))?;
        assert_eq!(by_alias.total_requests, 0);
        let by_real = db.get_usage_summary(None, None, None, None, Some("real-model"))?;
        assert_eq!(by_real.total_requests, 1);

        // ④ 会话占位行可按可读名选中。
        let session = db.get_usage_summary(None, None, None, Some("Claude (Session)"), None)?;
        assert_eq!(session.total_requests, 1);

        // ⑤ Provider 统计 + 模型过滤：只剩 DeepSeek 一行。
        let provider_stats = db.get_provider_stats(None, None, None, None, Some("deepseek-v3"))?;
        assert_eq!(provider_stats.len(), 1);
        assert_eq!(provider_stats[0].provider_name, "DeepSeek");
        assert_eq!(provider_stats[0].request_count, 8);

        // ⑥ 模型统计 + Provider 过滤：只剩 Packy 名下的模型。
        let model_stats = db.get_model_stats(None, None, None, Some("Packy"), None)?;
        let models: Vec<&str> = model_stats.iter().map(|m| m.model.as_str()).collect();
        assert!(models.contains(&"claude-sonnet-4-6"));
        assert!(models.contains(&"real-model"));
        assert!(!models.contains(&"deepseek-v3"));

        // ⑦ 分应用汇总（Hero 卡片数据源）同样受过滤影响。
        let by_app = db.get_usage_summary_by_app(None, None, Some("Packy"), None)?;
        assert_eq!(by_app.len(), 1);
        assert_eq!(by_app[0].app_type, "claude");
        assert_eq!(by_app[0].summary.total_requests, 7);

        // ⑧ 趋势（>24h 走天分桶 + rollup 分支）。
        let t_start = local_ts(2026, 6, 8, 0, 0, 0);
        let t_end = local_ts(2026, 6, 10, 23, 59, 59);
        let trends = db.get_daily_trends(Some(t_start), Some(t_end), None, Some("Packy"), None)?;
        let total_req: u64 = trends.iter().map(|d| d.request_count).sum();
        assert_eq!(total_req, 7, "明细 2 + rollup 5");

        // ⑨ 趋势 ≤24h 走小时分桶分支（?1/?2/?3 编号参数与追加过滤混用的路径），
        //    同时验证 Provider + 模型组合过滤。
        let h_start = local_ts(2026, 6, 10, 0, 0, 0);
        let h_end = local_ts(2026, 6, 10, 20, 0, 0);
        let hourly = db.get_daily_trends(
            Some(h_start),
            Some(h_end),
            None,
            Some("Packy"),
            Some("claude-sonnet-4-6"),
        )?;
        let hourly_req: u64 = hourly.iter().map(|d| d.request_count).sum();
        assert_eq!(hourly_req, 1, "仅 a-1 命中（a-2 计价模型不同）");

        // ⑩ 请求日志列表与下拉同口径：精确名 + 有效计价模型。
        let logs = db.get_request_logs(
            &LogFilters {
                provider_name: Some("Packy".to_string()),
                model: Some("real-model".to_string()),
                ..Default::default()
            },
            0,
            10,
        )?;
        assert_eq!(logs.total, 1);
        assert_eq!(logs.data[0].request_id, "a-2");

        Ok(())
    }

    #[test]
    fn test_get_usage_summary_includes_end_day_rollup_only_for_full_days() -> Result<(), AppError> {
        let db = Database::memory()?;
        let start = local_ts(2024, 1, 1, 0, 0, 0);
        let end = local_ts(2024, 1, 2, 23, 59, 59);

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-01-01",
                    "claude",
                    "p1",
                    "claude-3",
                    10,
                    10,
                    1000,
                    500,
                    0,
                    0,
                    "1.00",
                    100
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-01-02",
                    "claude",
                    "p1",
                    "claude-3",
                    20,
                    19,
                    2000,
                    1000,
                    0,
                    0,
                    "2.00",
                    120
                ],
            )?;
        }

        let summary = db.get_usage_summary(Some(start), Some(end), Some("claude"), None, None)?;
        assert_eq!(summary.total_requests, 30);
        assert_eq!(summary.total_input_tokens, 3000);
        assert_eq!(summary.total_output_tokens, 1500);
        for partial_end in [end - 59, end - 1] {
            let partial =
                db.get_usage_summary(Some(start), Some(partial_end), Some("claude"), None, None)?;
            assert_eq!(partial.total_requests, 10);
        }
        Ok(())
    }

    #[test]
    #[cfg(feature = "session-monitor")]
    fn test_effective_usage_dedup_prefers_proxy_for_session_sources() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "codex-proxy",
                "codex",
                "openai",
                "GPT-5.4",
                "proxy",
                10_000,
                100,
                20,
                10,
                7,
                200,
                "0.10",
            )?;
            insert_usage_log(
                &conn,
                "codex-session-dup",
                "codex",
                "_codex_session",
                "gpt-5.4",
                "codex_session",
                10_060,
                100,
                20,
                10,
                0,
                200,
                "0.10",
            )?;
            insert_usage_log(
                &conn,
                "claude-proxy",
                "claude",
                "openai-compatible",
                "claude-sonnet-4-5",
                "proxy",
                25_000,
                300,
                60,
                20,
                5,
                200,
                "0.30",
            )?;
            insert_usage_log(
                &conn,
                "claude-session-dup",
                "claude",
                "_session",
                "claude-sonnet-4-5",
                "session_log",
                25_060,
                300,
                60,
                20,
                5,
                200,
                "0.30",
            )?;
            insert_usage_log(
                &conn,
                "gemini-proxy",
                "gemini",
                "google",
                "gemini-2.5-pro",
                "proxy",
                20_000,
                200,
                40,
                30,
                0,
                200,
                "0.20",
            )?;
            insert_usage_log(
                &conn,
                "gemini-session-dup",
                "gemini",
                "_gemini_session",
                "gemini-2.5-pro",
                "gemini_session",
                20_060,
                200,
                40,
                30,
                0,
                200,
                "0.20",
            )?;
            insert_usage_log(
                &conn,
                "codex-session-only",
                "codex",
                "_codex_session",
                "gpt-5.4",
                "codex_session",
                30_000,
                50,
                5,
                0,
                0,
                200,
                "0.02",
            )?;
        }

        let summary = db.get_usage_summary(None, None, None, None, None)?;
        assert_eq!(summary.total_requests, 3);
        assert_eq!(summary.total_input_tokens, 440);
        assert_eq!(summary.total_output_tokens, 85);
        assert_eq!(summary.total_cache_read_tokens, 30);
        assert_eq!(summary.total_cache_creation_tokens, 12);
        assert_eq!(summary.real_total_tokens, 567);
        let expected_hit_rate = 30.0_f64 / 482.0_f64;
        assert!((summary.cache_hit_rate - expected_hit_rate).abs() < 1e-9);

        let trends = db.get_daily_trends(Some(0), Some(40_000), None, None, None)?;
        assert_eq!(trends.iter().map(|stat| stat.request_count).sum::<u64>(), 3);

        let provider_stats = db.get_provider_stats(None, None, None, None, None)?;
        assert_eq!(
            provider_stats
                .iter()
                .map(|stat| stat.request_count)
                .sum::<u64>(),
            3
        );
        assert!(provider_stats
            .iter()
            .any(|stat| stat.provider_id == "_codex_session" && stat.request_count == 1));
        assert!(!provider_stats
            .iter()
            .any(|stat| stat.provider_id == "_gemini_session"));
        assert!(!provider_stats
            .iter()
            .any(|stat| stat.provider_id == "_session"));

        let model_stats = db.get_model_stats(None, None, None, None, None)?;
        assert_eq!(
            model_stats
                .iter()
                .map(|stat| stat.request_count)
                .sum::<u64>(),
            3
        );

        let logs = db.get_request_logs(&LogFilters::default(), 0, 10)?;
        let request_ids: Vec<&str> = logs
            .data
            .iter()
            .map(|log| log.request_id.as_str())
            .collect();
        assert_eq!(logs.total, 3);
        assert!(request_ids.contains(&"codex-proxy"));
        assert!(request_ids.contains(&"claude-proxy"));
        assert!(!request_ids.contains(&"gemini-proxy"));
        assert!(request_ids.contains(&"codex-session-only"));
        assert!(!request_ids.contains(&"codex-session-dup"));
        assert!(!request_ids.contains(&"claude-session-dup"));
        assert!(!request_ids.contains(&"gemini-session-dup"));

        let breakdown = crate::services::session_usage::get_data_source_breakdown(&db)?;
        let proxy_count = breakdown
            .iter()
            .find(|item| item.data_source == "proxy")
            .map(|item| item.request_count);
        let codex_session_count = breakdown
            .iter()
            .find(|item| item.data_source == "codex_session")
            .map(|item| item.request_count);
        let gemini_session_count = breakdown
            .iter()
            .find(|item| item.data_source == "gemini_session")
            .map(|item| item.request_count);
        let session_log_count = breakdown
            .iter()
            .find(|item| item.data_source == "session_log")
            .map(|item| item.request_count);
        assert_eq!(proxy_count, Some(2));
        assert_eq!(codex_session_count, Some(1));
        assert_eq!(gemini_session_count, None);
        assert_eq!(session_log_count, None);

        Ok(())
    }

    #[test]
    fn test_effective_usage_dedup_keeps_non_matching_session_rows() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "proxy-base",
                "codex",
                "openai",
                "gpt-5.4",
                "proxy",
                10_000,
                100,
                20,
                10,
                0,
                200,
                "0.10",
            )?;
            insert_usage_log(
                &conn,
                "session-outside-window",
                "codex",
                "_codex_session",
                "gpt-5.4",
                "codex_session",
                10_601,
                100,
                20,
                10,
                0,
                200,
                "0.10",
            )?;
            insert_usage_log(
                &conn,
                "session-token-mismatch",
                "codex",
                "_codex_session",
                "gpt-5.4",
                "codex_session",
                10_060,
                101,
                20,
                10,
                0,
                200,
                "0.10",
            )?;
            insert_usage_log(
                &conn,
                "session-app-mismatch",
                "opencode",
                "_opencode_session",
                "gpt-5.4",
                "opencode_session",
                10_060,
                100,
                20,
                10,
                0,
                200,
                "0.10",
            )?;
            insert_usage_log(
                &conn,
                "session-model-mismatch",
                "codex",
                "_codex_session",
                "different-model",
                "codex_session",
                10_060,
                100,
                20,
                10,
                0,
                200,
                "0.10",
            )?;
            insert_usage_log(
                &conn,
                "proxy-error",
                "codex",
                "openai",
                "gpt-5.4",
                "proxy",
                20_000,
                300,
                60,
                0,
                0,
                500,
                "0.00",
            )?;
            insert_usage_log(
                &conn,
                "session-matches-error-proxy",
                "codex",
                "_codex_session",
                "gpt-5.4",
                "codex_session",
                20_060,
                300,
                60,
                0,
                0,
                200,
                "0.30",
            )?;
            insert_usage_log(
                &conn,
                "claude-proxy-cache-creation",
                "claude",
                "anthropic",
                "claude-sonnet-4-5",
                "proxy",
                30_000,
                100,
                20,
                10,
                5,
                200,
                "0.10",
            )?;
            insert_usage_log(
                &conn,
                "claude-session-cache-creation-mismatch",
                "claude",
                "_session",
                "claude-sonnet-4-5",
                "session_log",
                30_060,
                100,
                20,
                10,
                0,
                200,
                "0.10",
            )?;
        }

        let summary = db.get_usage_summary(None, None, None, None, None)?;
        assert_eq!(summary.total_requests, 9);

        let logs = db.get_request_logs(&LogFilters::default(), 0, 10)?;
        let request_ids: Vec<&str> = logs
            .data
            .iter()
            .map(|log| log.request_id.as_str())
            .collect();
        assert_eq!(logs.total, 9);
        assert!(request_ids.contains(&"session-outside-window"));
        assert!(request_ids.contains(&"session-token-mismatch"));
        assert!(request_ids.contains(&"session-app-mismatch"));
        assert!(request_ids.contains(&"session-model-mismatch"));
        assert!(request_ids.contains(&"session-matches-error-proxy"));
        assert!(request_ids.contains(&"claude-session-cache-creation-mismatch"));

        Ok(())
    }

    #[test]
    fn test_effective_usage_dedup_matches_legacy_codex_proxy_without_cache_writes(
    ) -> Result<(), AppError> {
        // v3.17.0 之前的代理不记录 Codex 缓存写入；新语义代理行仍要求写入量一致。
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for (request_id, provider_id, data_source, created_at, cache_creation) in [
                ("legacy-proxy", "openai", "proxy", 10_000, 0),
                (
                    "session-vs-legacy",
                    "_codex_session",
                    "codex_session",
                    10_060,
                    600,
                ),
                ("total-proxy", "openai", "proxy", 20_000, 0),
                (
                    "session-vs-total",
                    "_codex_session",
                    "codex_session",
                    20_060,
                    600,
                ),
            ] {
                insert_usage_log(
                    &conn,
                    request_id,
                    "codex",
                    provider_id,
                    "gpt-5.6",
                    data_source,
                    created_at,
                    1000,
                    50,
                    300,
                    cache_creation,
                    200,
                    "0.01",
                )?;
            }
            conn.execute(
                "UPDATE proxy_request_logs SET input_token_semantics = ?1
                 WHERE request_id != 'legacy-proxy'",
                [INPUT_TOKEN_SEMANTICS_TOTAL],
            )?;
        }

        // 逐行 EXISTS 和按窗口的 rowid NOT IN 两种写法都要去掉 session-vs-legacy。
        let conn = lock_conn!(db.conn);
        let ranged = effective_usage_log_filter_for_range(&conn, "l", None, None)?;
        assert!(ranged.contains("rowid NOT IN"));
        for filter in [effective_usage_log_filter("l"), ranged] {
            let mut stmt = conn.prepare(&format!(
                "SELECT request_id FROM proxy_request_logs l WHERE {filter} ORDER BY request_id"
            ))?;
            let request_ids = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(
                request_ids,
                ["legacy-proxy", "session-vs-total", "total-proxy"]
            );
        }

        Ok(())
    }

    #[test]
    fn test_get_model_stats() -> Result<(), AppError> {
        let db = Database::memory()?;

        // 插入测试数据
        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "req1",
                    "p1",
                    "claude",
                    "claude-3-sonnet",
                    100,
                    50,
                    "0.01",
                    100,
                    200,
                    1000
                ],
            )?;
        }

        let stats = db.get_model_stats(None, None, None, None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].model, "claude-3-sonnet");
        assert_eq!(stats[0].request_count, 1);

        Ok(())
    }

    #[test]
    fn test_get_model_stats_success_rate_and_speed_per_model() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            let insert = |id: &str,
                          model: &str,
                          output: i64,
                          latency: i64,
                          first: Option<i64>,
                          status: i64,
                          source: &str| {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, first_token_ms, status_code, created_at, data_source
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        id, "p1", "claude", model, 10, output, "0", latency, first, status, 1000,
                        source
                    ],
                )
            };
            // fast：精确速度 1000 token / 10000 ms，另有一条失败请求
            insert("fast-ok", "fast", 1_000, 11_000, Some(1_000), 200, "proxy")?;
            insert("fast-err", "fast", 0, 500, None, 500, "proxy")?;
            // slow：只有会话日志，估算速度 400 token / 8000 ms
            insert("slow-a", "slow", 400, 8_000, None, 200, "session_log")?;
        }

        let stats = db.get_model_stats(None, None, None, None, None)?;
        let fast = stats.iter().find(|s| s.model == "fast").expect("fast");
        assert_eq!(fast.request_count, 2);
        assert!((fast.success_rate - 50.0).abs() < f32::EPSILON);
        assert_eq!(fast.speed_output_tokens, 1_000);
        assert_eq!(fast.speed_generation_ms, 10_000);
        assert_eq!(fast.est_speed_output_tokens, 0);

        let slow = stats.iter().find(|s| s.model == "slow").expect("slow");
        assert!((slow.success_rate - 100.0).abs() < f32::EPSILON);
        assert_eq!(slow.speed_output_tokens, 0);
        assert_eq!(slow.est_speed_output_tokens, 400);
        assert_eq!(slow.est_speed_duration_ms, 8_000);

        Ok(())
    }

    #[test]
    fn test_stats_first_token_median_only_counts_successful_proxy_streams() -> Result<(), AppError>
    {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            let insert = |id: &str,
                          provider: &str,
                          model: &str,
                          first: Option<i64>,
                          status: i64,
                          source: &str| {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, first_token_ms, status_code, created_at, data_source
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        id,
                        provider,
                        "codex",
                        model,
                        10,
                        // 会话日志的用量和路由的一样会被当成重复记录滤掉，错开
                        if source == "proxy" { 500 } else { 777 },
                        "0",
                        20_000,
                        first,
                        status,
                        1000,
                        source
                    ],
                )
            };
            // p1 / m1：奇数个样本取中间那个，长尾不拉高
            insert("a", "p1", "m1", Some(1_000), 200, "proxy")?;
            insert("b", "p1", "m1", Some(2_000), 200, "proxy")?;
            insert("c", "p1", "m1", Some(15_000), 200, "proxy")?;
            // 不计：失败、非流式、会话日志
            insert("err", "p1", "m1", Some(100), 500, "proxy")?;
            insert("non-stream", "p1", "m1", None, 200, "proxy")?;
            insert("session", "p1", "m1", Some(50), 200, "codex_session")?;
            // 会话日志推出来的首字：单独取中位数
            insert("est-a", "p1", "m1", Some(3_000), 200, "codex_session")?;
            // p2 / m2：偶数个样本取中间两个的平均
            insert("d", "p2", "m2", Some(1_000), 200, "proxy")?;
            insert("e", "p2", "m2", Some(3_000), 200, "proxy")?;
            // p3 / m3：没有可计的请求
            insert("f", "p3", "m3", None, 200, "proxy")?;
        }

        let providers = db.get_provider_stats(None, None, None, None, None)?;
        let median_of = |id: &str| {
            providers
                .iter()
                .find(|s| s.provider_id == id)
                .expect(id)
                .first_token_median_ms
        };
        assert_eq!(median_of("p1"), Some(2_000));
        assert_eq!(median_of("p2"), Some(2_000));
        assert_eq!(median_of("p3"), None);
        let p1 = providers.iter().find(|s| s.provider_id == "p1").unwrap();
        // 会话日志两条：50 和 3000
        assert_eq!(p1.est_first_token_median_ms, Some(1_525));
        // 会话日志推出来的首字与失败请求（err, status 500）都不算精确速度：只计 a、b、c 三条
        assert_eq!(p1.speed_output_tokens, 1_500);

        let models = db.get_model_stats(None, None, None, None, None)?;
        let median_of = |m: &str| {
            models
                .iter()
                .find(|s| s.model == m)
                .expect(m)
                .first_token_median_ms
        };
        assert_eq!(median_of("m1"), Some(2_000));
        assert_eq!(median_of("m2"), Some(2_000));
        assert_eq!(median_of("m3"), None);

        // 带筛选条件时 WHERE 要接上，不能拼出两个 WHERE
        let filtered = db.get_provider_stats(None, None, Some("codex"), None, Some("m2"))?;
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].first_token_median_ms, Some(2_000));

        Ok(())
    }

    #[test]
    fn test_get_provider_stats_with_time_filter() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params!["old", "p1", "claude", "claude-3", 100, 50, "0.01", 100, 200, 1000],
            )?;
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params!["new", "p1", "claude", "claude-3", 200, 75, "0.02", 120, 200, 2000],
            )?;
        }

        let stats = db.get_provider_stats(Some(1500), Some(2500), Some("claude"), None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].provider_id, "p1");
        assert_eq!(stats[0].app_type, "claude");
        assert_eq!(stats[0].request_count, 1);
        assert_eq!(stats[0].total_tokens, 275);

        Ok(())
    }

    #[test]
    fn test_get_provider_stats_preserves_app_type_identity_across_apps() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?, ?, ?, '{}')",
                params!["shared-p1", "claude", "Shared Provider"],
            )?;
            conn.execute(
                "INSERT INTO providers (id, app_type, name, settings_config) VALUES (?, ?, ?, '{}')",
                params!["shared-p1", "claude-desktop", "Shared Provider"],
            )?;

            insert_usage_log(
                &conn,
                "retired-request",
                "claude-desktop",
                "shared-p1",
                "m1",
                "proxy",
                1000,
                100,
                50,
                0,
                0,
                200,
                "0.1",
            )?;
            // Detail log under claude
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "req-1",
                    "shared-p1",
                    "claude",
                    "m1",
                    100,
                    50,
                    "0.01",
                    100,
                    200,
                    1000
                ],
            )?;

            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, input_tokens, output_tokens,
                    cache_creation_tokens, cache_read_tokens, total_cost_usd,
                    success_count, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2026-10-08",
                    "claude-desktop",
                    "shared-p1",
                    "m1",
                    10,
                    1000,
                    500,
                    0,
                    0,
                    "0.10",
                    10,
                    120
                ],
            )?;
        }

        let stats = db.get_provider_stats(None, None, Some("claude"), None, None)?;
        assert_eq!(stats.len(), 1);

        let claude_stat = stats
            .iter()
            .find(|s| s.app_type == "claude")
            .expect("claude stat");
        assert_eq!(claude_stat.provider_id, "shared-p1");
        assert_eq!(claude_stat.provider_name, "Shared Provider");
        assert_eq!(claude_stat.request_count, 1);

        assert!(db
            .get_provider_stats(None, None, Some("claude-desktop"), None, None)?
            .is_empty());
        assert_eq!(
            db.get_usage_summary(None, None, None, None, None)?
                .total_requests,
            1
        );
        assert!(db.get_request_detail("retired-request")?.is_none());

        Ok(())
    }

    #[test]
    fn test_get_provider_stats_speed_sums_only_eligible_requests() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            let insert = |id: &str, output: i64, latency: i64, first: Option<i64>| {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, first_token_ms, status_code, created_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![id, "p1", "claude", "m", 10, output, "0", latency, first, 200, 1000],
                )
            };
            // 计入：1000 token / (11000 - 1000) ms
            insert("ok-a", 1000, 11_000, Some(1_000))?;
            // 计入：300 token / (4000 - 1000) ms
            insert("ok-b", 300, 4_000, Some(1_000))?;
            // 不计：输出不到 100
            insert("short", 50, 2_000, Some(100))?;
            // 不计：没有首字（会话日志 / 非流式）
            insert("no-ttft", 5_000, 9_000, None)?;
            // 不计：耗时不大于首字
            insert("zero-gen", 500, 1_000, Some(1_000))?;
            // 不计：生成窗口不到 100ms，是传输突发
            insert("burst", 500, 1_050, Some(1_000))?;
        }

        let stats = db.get_provider_stats(None, None, None, None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].request_count, 6);
        assert_eq!(stats[0].speed_output_tokens, 1_300);
        assert_eq!(stats[0].speed_generation_ms, 13_000);
        // 路由服务的行没有首字（非流式）也不算估算速度
        assert_eq!(stats[0].est_speed_output_tokens, 0);
        assert_eq!(stats[0].est_speed_duration_ms, 0);

        Ok(())
    }

    #[test]
    fn test_speed_sums_skip_failed_requests_and_bursts() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            let insert = |id: &str,
                          provider: &str,
                          model: &str,
                          output: i64,
                          latency: i64,
                          first: Option<i64>,
                          status: i64,
                          source: &str| {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, first_token_ms, status_code, created_at, data_source
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        id, provider, "claude", model, 10, output, "0", latency, first, status,
                        1000, source
                    ],
                )
            };
            // Included: 3 normal ~100 tok/s proxy streams + 1 slow 120s stream (2 tok/s)
            insert("norm-1", "p1", "m1", 200, 2_500, Some(500), 200, "proxy")?;
            insert("norm-2", "p1", "m1", 200, 2_500, Some(500), 200, "proxy")?;
            insert("norm-3", "p1", "m1", 200, 2_500, Some(500), 200, "proxy")?;
            insert(
                "stalled",
                "p1",
                "m1",
                240,
                121_000,
                Some(1_000),
                200,
                "proxy",
            )?;
            // Excluded: failed status_code = 500
            insert("err-500", "p1", "m1", 500, 6_000, Some(1_000), 500, "proxy")?;
            // Excluded: exceeds SPEED_MAX_TPS (10_000 tok/s): 2000 tokens in 150ms = 13_333 tok/s
            insert(
                "super-burst",
                "p1",
                "m1",
                2_000,
                350,
                Some(200),
                200,
                "proxy",
            )?;
            // Included: genuine fast short reply (e.g. Haiku tool call: ttft = 2500ms, gen = 600ms, 200 tok = 333 tok/s)
            insert(
                "fast-short-ok",
                "p1",
                "m1",
                200,
                3_100,
                Some(2_500),
                200,
                "proxy",
            )?;

            // Session logs for p2 / m2:
            // Included: 2 normal (80, 120 tok/s) + 1 slow (2 tok/s)
            insert(
                "s-1",
                "_session",
                "m2",
                800,
                10_000,
                None,
                200,
                "session_log",
            )?;
            insert(
                "s-2",
                "_session",
                "m2",
                1_200,
                10_000,
                None,
                200,
                "session_log",
            )?;
            insert(
                "s-stall",
                "_session",
                "m2",
                240,
                120_000,
                None,
                200,
                "session_log",
            )?;
            // Excluded session rows: non-2xx (499 aborted) & >10_000 tok/s burst
            insert(
                "s-err",
                "_session",
                "m2",
                1_000,
                10_000,
                None,
                499,
                "session_log",
            )?;
            insert(
                "s-burst",
                "_session",
                "m2",
                20_000,
                1_500,
                None,
                200,
                "session_log",
            )?;
        }

        let providers = db.get_provider_stats(None, None, None, None, None)?;
        let p1 = providers.iter().find(|s| s.provider_id == "p1").unwrap();
        assert_eq!(p1.speed_output_tokens, 1_040);
        assert_eq!(p1.speed_generation_ms, 126_600);

        let p2 = providers
            .iter()
            .find(|s| s.provider_id == "_session")
            .unwrap();
        assert_eq!(p2.est_speed_output_tokens, 2_240);
        assert_eq!(p2.est_speed_duration_ms, 140_000);

        let models = db.get_model_stats(None, None, None, None, None)?;
        let m1 = models.iter().find(|s| s.model == "m1").unwrap();
        assert_eq!(m1.speed_output_tokens, 1_040);
        assert_eq!(m1.speed_generation_ms, 126_600);
        let m2 = models.iter().find(|s| s.model == "m2").unwrap();
        assert_eq!(m2.est_speed_output_tokens, 2_240);
        assert_eq!(m2.est_speed_duration_ms, 140_000);

        Ok(())
    }

    #[test]
    fn test_get_provider_stats_estimated_speed_sums_session_rows() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            let insert = |id: &str, output: i64, latency: i64, source: &str| {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model,
                        input_tokens, output_tokens, total_cost_usd,
                        latency_ms, status_code, created_at, data_source
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        id, "_session", "claude", "m", 10, output, "0", latency, 200, 1000, source
                    ],
                )
            };
            // 计入：2000 token / 20000 ms
            insert("ok-a", 2_000, 20_000, "session_log")?;
            // 计入：200 token / 5000 ms
            insert("ok-b", 200, 5_000, "session_log")?;
            // 不计：输出不到 200
            insert("short", 199, 5_000, "session_log")?;
            // 不计：没估出耗时
            insert("no-timing", 3_000, 0, "session_log")?;
            // 不计：耗时不到 1 秒
            insert("too-fast", 800, 900, "session_log")?;
        }

        let stats = db.get_provider_stats(None, None, None, None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].est_speed_output_tokens, 2_200);
        assert_eq!(stats[0].est_speed_duration_ms, 25_000);
        // 估算的不混进精确口径
        assert_eq!(stats[0].speed_output_tokens, 0);
        assert_eq!(stats[0].speed_generation_ms, 0);

        Ok(())
    }

    #[test]
    fn test_get_provider_stats_labels_opencode_session_provider() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "opencode-session",
                "opencode",
                "_opencode_session",
                "opencode-model",
                "opencode_session",
                1000,
                100,
                50,
                0,
                0,
                200,
                "0.01",
            )?;
        }

        let stats = db.get_provider_stats(None, None, Some("opencode"), None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].provider_id, "_opencode_session");
        assert_eq!(stats[0].provider_name, "OpenCode (Session)");

        Ok(())
    }

    #[test]
    fn test_get_provider_stats_excludes_partial_rollup_boundary_days() -> Result<(), AppError> {
        let db = Database::memory()?;
        let start = local_ts(2024, 2, 1, 12, 0, 0);
        let end = local_ts(2024, 2, 3, 12, 0, 0);

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-02-01",
                    "claude",
                    "p-rollup",
                    "claude-3",
                    5,
                    5,
                    500,
                    250,
                    0,
                    0,
                    "0.50",
                    100
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-02-02",
                    "claude",
                    "p-rollup",
                    "claude-3",
                    8,
                    7,
                    800,
                    400,
                    0,
                    0,
                    "0.80",
                    120
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-02-03",
                    "claude",
                    "p-rollup",
                    "claude-3",
                    12,
                    11,
                    1200,
                    600,
                    0,
                    0,
                    "1.20",
                    140
                ],
            )?;
        }

        let stats = db.get_provider_stats(Some(start), Some(end), Some("claude"), None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].provider_id, "p-rollup");
        assert_eq!(stats[0].request_count, 8);
        assert_eq!(stats[0].total_tokens, 1200);

        Ok(())
    }

    #[test]
    fn test_get_daily_trends_respects_shorter_than_24_hours() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "req-short",
                    "p1",
                    "claude",
                    "claude-3",
                    100,
                    50,
                    "0.01",
                    100,
                    200,
                    10_800
                ],
            )?;
        }

        let stats = db.get_daily_trends(Some(0), Some(15 * 60 * 60), Some("claude"), None, None)?;
        assert_eq!(stats.len(), 15);
        assert_eq!(stats[3].request_count, 1);

        Ok(())
    }

    #[test]
    fn test_get_daily_trends_groups_ranges_longer_than_24_hours_by_local_day(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let start = local_ts(2024, 3, 1, 12, 0, 0);
        let end = local_ts(2024, 3, 3, 12, 0, 0);

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "day-1-detail",
                    "p1",
                    "claude",
                    "claude-3",
                    100,
                    50,
                    "0.01",
                    100,
                    200,
                    local_ts(2024, 3, 1, 13, 0, 0)
                ],
            )?;
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model,
                    input_tokens, output_tokens, total_cost_usd,
                    latency_ms, status_code, created_at
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "day-3-detail",
                    "p1",
                    "claude",
                    "claude-3",
                    200,
                    75,
                    "0.02",
                    110,
                    200,
                    local_ts(2024, 3, 3, 10, 0, 0)
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-03-02",
                    "claude",
                    "p1",
                    "claude-3",
                    4,
                    4,
                    400,
                    200,
                    0,
                    0,
                    "0.40",
                    120
                ],
            )?;
        }

        let stats = db.get_daily_trends(Some(start), Some(end), Some("claude"), None, None)?;
        assert_eq!(stats.len(), 3);
        assert_eq!(stats[0].request_count, 1);
        assert_eq!(stats[0].total_tokens, 150);
        assert_eq!(stats[1].request_count, 4);
        assert_eq!(stats[1].total_tokens, 600);
        assert_eq!(stats[2].request_count, 1);
        assert_eq!(stats[2].total_tokens, 275);

        Ok(())
    }

    #[test]
    fn test_provider_and_model_stats_tokens_sum_to_summary_real_total() -> Result<(), AppError> {
        let db = Database::memory()?;

        {
            let conn = lock_conn!(db.conn);
            // Claude：input 不含缓存。真实消耗 = 100 + 200 + 1000 + 5000
            insert_usage_log(
                &conn,
                "claude-1",
                "claude",
                "p-claude",
                "claude-x",
                "session_log",
                1000,
                100,
                200,
                5000,
                1000,
                200,
                "0.10",
            )?;
            // Codex：input 已含缓存命中 600。真实消耗 = (1000 - 600) + 50 + 600
            insert_usage_log(
                &conn,
                "codex-1",
                "codex",
                "p-codex",
                "gpt-x",
                "codex_session",
                1000,
                1000,
                50,
                600,
                0,
                200,
                "0.05",
            )?;
            // 日汇总行同样要带上缓存。真实消耗 = (900 - 300) + 40 + 300 + 0
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2020-01-01",
                    "codex",
                    "p-codex",
                    "gpt-x",
                    3,
                    3,
                    900,
                    40,
                    300,
                    0,
                    "0.30",
                    100
                ],
            )?;
        }

        let summary = db.get_usage_summary(None, None, None, None, None)?;
        assert_eq!(summary.real_total_tokens, 6300 + 1050 + 940);

        let providers = db.get_provider_stats(None, None, None, None, None)?;
        let tokens_of = |id: &str| {
            providers
                .iter()
                .find(|s| s.provider_id == id)
                .map(|s| s.total_tokens)
        };
        assert_eq!(tokens_of("p-claude"), Some(6300));
        assert_eq!(tokens_of("p-codex"), Some(1050 + 940));
        let provider_sum: u64 = providers.iter().map(|s| s.total_tokens).sum();
        assert_eq!(provider_sum, summary.real_total_tokens);

        let models = db.get_model_stats(None, None, None, None, None)?;
        let model_sum: u64 = models.iter().map(|s| s.total_tokens).sum();
        assert_eq!(model_sum, summary.real_total_tokens);

        Ok(())
    }

    #[test]
    fn test_get_model_stats_excludes_partial_rollup_boundary_days() -> Result<(), AppError> {
        let db = Database::memory()?;
        let start = local_ts(2024, 4, 1, 12, 0, 0);
        let end = local_ts(2024, 4, 3, 12, 0, 0);

        {
            let conn = lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-04-01",
                    "claude",
                    "p1",
                    "claude-3-haiku",
                    6,
                    6,
                    600,
                    300,
                    0,
                    0,
                    "0.60",
                    100
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-04-02",
                    "claude",
                    "p1",
                    "claude-3-haiku",
                    9,
                    8,
                    900,
                    450,
                    0,
                    0,
                    "0.90",
                    110
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model,
                    request_count, success_count, input_tokens, output_tokens,
                    cache_read_tokens, cache_creation_tokens, total_cost_usd, avg_latency_ms
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    "2024-04-03",
                    "claude",
                    "p1",
                    "claude-3-haiku",
                    12,
                    11,
                    1200,
                    600,
                    0,
                    0,
                    "1.20",
                    130
                ],
            )?;
        }

        let stats = db.get_model_stats(Some(start), Some(end), Some("claude"), None, None)?;
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].model, "claude-3-haiku");
        assert_eq!(stats[0].request_count, 9);
        assert_eq!(stats[0].total_tokens, 1350);

        Ok(())
    }

    #[test]
    fn test_strip_model_date_suffix_is_utf8_safe() {
        assert_eq!(
            strip_model_date_suffix("模型-2026-05-14").as_deref(),
            Some("模型")
        );
        assert_eq!(strip_model_date_suffix("abc🚀12345678"), None);
    }

    #[test]
    fn test_strip_model_date_suffix_handles_six_digit_yymmdd() {
        // 火山方舟 6 位 YYMMDD 后缀应被剥离（doubao 全系都用这种格式）。
        assert_eq!(
            strip_model_date_suffix("doubao-seed-2-1-pro-260628").as_deref(),
            Some("doubao-seed-2-1-pro")
        );
        assert_eq!(
            strip_model_date_suffix("doubao-seed-1-6-250615").as_deref(),
            Some("doubao-seed-1-6")
        );
        // 8 位 YYYYMMDD 仍照旧剥离。
        assert_eq!(
            strip_model_date_suffix("claude-3-5-sonnet-20241022").as_deref(),
            Some("claude-3-5-sonnet")
        );
        // 月/日非法的 6 位尾巴（版本号等）不剥离，避免误伤。
        assert_eq!(strip_model_date_suffix("foo-bar-123456"), None); // 月=34
        assert_eq!(strip_model_date_suffix("widget-209900"), None); // 月=99
        assert_eq!(strip_model_date_suffix("gizmo-251200"), None); // 日=00
    }

    #[test]
    fn test_pricing_resolves_volcengine_dated_model_to_bare_seed_row() -> Result<(), AppError> {
        // 回归：火山真实用量带 6 位日期后缀（doubao-seed-2-1-pro-260628），
        // 必须能归一化命中定价表里的裸名 seed 行（doubao-seed-2-1-pro），否则成本显示 $0。
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);

        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES ('doubao-seed-2-1-pro', 'Doubao Seed 2.1 Pro', '0.84', '4.2', '0.17', '0')",
            [],
        )?;

        let row = find_model_pricing_row(&conn, "doubao-seed-2-1-pro-260628")?;
        assert!(
            row.is_some(),
            "带日期的火山模型应通过 6 位日期剥离命中裸名定价行"
        );
        let (input, output, ..) = row.unwrap();
        assert_eq!(input, "0.84");
        assert_eq!(output, "4.2");

        Ok(())
    }

    #[test]
    fn test_pricing_lookup_matches_custom_rows_with_uppercase_model_id() -> Result<(), AppError> {
        // 回归 #8413：自定义定价常按界面显示名原样入库（如 GLM-5.3-Flash-EXL3），
        // 而查价候选会被 clean_model_id_for_pricing 小写归一化；若精确匹配大小写
        // 敏感，这类行永远命中不了，成本恒为 0。查价必须大小写不敏感。
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);

        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES ('GLM-5.3-Flash-EXL3', 'GLM-5.3-Flash-EXL3', '1.4', '4.4', '0.26', '0')",
            [],
        )?;

        let row = find_model_pricing_row(&conn, "GLM-5.3-Flash-EXL3")?;
        assert!(row.is_some(), "小写候选应能命中按大写入库的自定义定价行");
        let (input, output, ..) = row.unwrap();
        assert_eq!(input, "1.4");
        assert_eq!(output, "4.4");

        Ok(())
    }

    #[test]
    fn test_prefix_pricing_does_not_match_short_base_model_to_variant() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);

        conn.execute("DELETE FROM model_pricing WHERE model_id LIKE 'gpt-5%'", [])?;
        for (model_id, display_name) in [("gpt-5-mini", "GPT-5 Mini"), ("gpt-5-pro", "GPT-5 Pro")] {
            conn.execute(
                "INSERT INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
                ) VALUES (?1, ?2, '1', '2', '0', '0')",
                params![model_id, display_name],
            )?;
        }

        let result = find_model_pricing_row(&conn, "gpt-5")?;
        assert!(
            result.is_none(),
            "缺少 gpt-5 基础定价时，不应前缀误匹配到 gpt-5-mini/gpt-5-pro"
        );

        Ok(())
    }

    #[test]
    fn test_claude_thinking_pricing_matches_base_model() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        let opus = find_model_pricing_row(&conn, "claude-opus-4-6")?;
        let sonnet = find_model_pricing_row(&conn, "claude-sonnet-4-6")?;
        assert!(opus.is_some() && sonnet.is_some());
        for model in [
            "claude-opus-4.6-thinking",
            "claude-opus-4-6-thinking",
            "models/claude-opus-4.6-thinking",
            "anthropic.claude-opus-4-6-thinking",
        ] {
            assert_eq!(find_model_pricing_row(&conn, model)?, opus, "{model}");
        }
        for model in ["claude-sonnet-4.6-thinking", "claude-sonnet-4-6-thinking"] {
            assert_eq!(find_model_pricing_row(&conn, model)?, sonnet, "{model}");
        }
        // A thinking variant resolves exactly like its base ID, including bases that only
        // have a dated row (short ID -> dated row is the normal Claude lookup).
        for base in [
            "claude-opus-4-1",
            "claude-opus-4-5",
            "claude-opus-4-6",
            "claude-opus-4-8",
            "claude-opus-5-5",
            "claude-sonnet-4-5",
            "claude-sonnet-4-6",
            "claude-haiku-4-5",
        ] {
            let expected = find_model_pricing_row(&conn, base)?;
            assert!(expected.is_some(), "{base}");
            let dotted = format!("{}.{}", &base[..base.len() - 2], &base[base.len() - 1..]);
            for model in [format!("{base}-thinking"), format!("{dotted}-thinking")] {
                assert_eq!(find_model_pricing_row(&conn, &model)?, expected, "{model}");
            }
        }

        // Other `-thinking` models are separately priced; never strip them to a base ID.
        let kimi_thinking = query_model_pricing_exact(&conn, "kimi-k2-thinking")?;
        assert!(kimi_thinking.is_some());
        assert_ne!(kimi_thinking, query_model_pricing_exact(&conn, "kimi-k2")?);
        assert_eq!(
            find_model_pricing_row(&conn, "kimi-k2-thinking")?,
            kimi_thinking
        );
        // The retired Claude-to-Kimi alias is no longer a supported namespace.
        assert!(find_model_pricing_row(&conn, "claude-kimi-k2-thinking")?.is_none());
        assert_eq!(strip_claude_thinking_suffix("kimi-k2-thinking"), None);
        assert_eq!(strip_claude_thinking_suffix("claude-thinking"), None);

        // An exact custom thinking price still wins over the base estimate.
        conn.execute(
            "INSERT INTO model_pricing VALUES ('claude-opus-4-6-thinking',
             'Custom Opus 4.6 Thinking', '9', '45', '0.9', '11.25')",
            [],
        )?;
        assert_eq!(
            find_model_pricing_row(&conn, "claude-opus-4.6-thinking")?,
            Some(("9".into(), "45".into(), "0.9".into(), "11.25".into()))
        );

        // Unknown Claude versions stay unpriced instead of borrowing another family's price.
        assert!(find_model_pricing_row(&conn, "claude-opus-9-9-thinking")?.is_none());
        Ok(())
    }

    #[test]
    fn test_claude_thinking_backfills_without_transcripts() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for (id, model, cost) in [
                ("thinking-history", "claude-opus-4.6-thinking", "0"),
                ("already-priced", "claude-opus-4.6-thinking", "9"),
            ] {
                insert_usage_log(
                    &conn,
                    id,
                    "agy",
                    "_agy_session",
                    model,
                    "agy_session",
                    1000,
                    1_000_000,
                    100_000,
                    1_000_000,
                    0,
                    200,
                    cost,
                )?;
            }
            conn.execute(
                "UPDATE proxy_request_logs SET request_model='Claude Opus 4.6 (Thinking)',
                 input_token_semantics=?1",
                [INPUT_TOKEN_SEMANTICS_FRESH],
            )?;
        }
        // Updating the base Opus 4.6 price must reach the retained thinking row.
        assert_eq!(
            db.backfill_missing_usage_costs_for_model("claude-opus-4-6")?,
            1
        );
        assert_eq!(db.backfill_missing_usage_costs()?, 0);
        let conn = lock_conn!(db.conn);
        for (id, expected) in [("thinking-history", "8.000000"), ("already-priced", "9")] {
            let row: (String, String, String) = conn.query_row(
                "SELECT model, request_model, total_cost_usd FROM proxy_request_logs
                 WHERE request_id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            assert_eq!(
                row,
                (
                    "claude-opus-4.6-thinking".into(),
                    "Claude Opus 4.6 (Thinking)".into(),
                    expected.into(),
                ),
                "{id}"
            );
        }
        Ok(())
    }

    #[test]
    fn test_model_pricing_matching() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);

        // 准备额外定价数据，覆盖前缀/后缀清洗场景
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES (?, ?, ?, ?, ?, ?)",
            params![
                "claude-haiku-4.5",
                "Claude Haiku 4.5",
                "1.0",
                "2.0",
                "0.0",
                "0.0"
            ],
        )?;

        // 测试精确匹配（seed_model_pricing 已预置 claude-sonnet-4-5-20250929）
        let result = find_model_pricing_row(&conn, "claude-sonnet-4-5-20250929")?;
        assert!(
            result.is_some(),
            "应该能精确匹配 claude-sonnet-4-5-20250929"
        );

        // 清洗：去除前缀和冒号后缀
        let result = find_model_pricing_row(&conn, "anthropic/claude-haiku-4.5")?;
        assert!(
            result.is_some(),
            "带前缀的模型 anthropic/claude-haiku-4.5 应能匹配到 claude-haiku-4.5"
        );
        let result = find_model_pricing_row(&conn, "moonshotai/kimi-k2-0905:exa")?;
        assert!(
            result.is_some(),
            "带前缀+冒号后缀的模型应清洗后匹配到 kimi-k2-0905"
        );

        // 清洗：@ 替换为 -（seed_model_pricing 已预置 gpt-5.2-codex-low）
        let result = find_model_pricing_row(&conn, "gpt-5.2-codex@low")?;
        assert!(
            result.is_some(),
            "带 @ 分隔符的模型 gpt-5.2-codex@low 应能匹配到 gpt-5.2-codex-low"
        );
        let result = find_model_pricing_row(&conn, "OpenAI/GPT-5.5@HIGH")?;
        assert!(
            result.is_some(),
            "大小写混合的 GPT-5.5 模型应能归一化匹配到 gpt-5.5-high"
        );
        let result = find_model_pricing_row(&conn, "OpenAI/GPT-5.5-2026-05-14")?;
        assert!(
            result.is_some(),
            "OpenAI 日期后缀模型应能回退到 gpt-5.5 基础定价"
        );
        let result = find_model_pricing_row(&conn, "google/gemini-3-pro-preview-20260514")?;
        assert!(
            result.is_some(),
            "Gemini 日期后缀模型应能回退到 gemini-3-pro-preview 基础定价"
        );

        let result = find_model_pricing_row(&conn, "claude-haiku-4-5")?;
        assert!(
            result.is_some(),
            "Claude Desktop 短路由 claude-haiku-4-5 应能匹配到 claude-haiku-4-5-20251001"
        );
        let result = find_model_pricing_row(&conn, "anthropic/claude-opus-4.8")?;
        assert!(
            result.is_some(),
            "聚合商点号格式 anthropic/claude-opus-4.8 应能匹配到 claude-opus-4-8"
        );

        // Bedrock/Vertex 常见形态：provider 前缀 + -vN 后缀 + :0 修饰
        let result =
            find_model_pricing_row(&conn, "global.anthropic.claude-haiku-4-5-20251001-v1:0")?;
        assert!(
            result.is_some(),
            "Bedrock/Vertex 风格 Claude 模型 ID 应能归一化到基础 Claude 模型定价"
        );
        let result = find_model_pricing_row(&conn, "global.anthropic.claude-opus-4-8-v1:0")?;
        assert!(
            result.is_some(),
            "Bedrock 风格 Claude Opus 4.8 模型 ID 应能归一化到基础 Claude 模型定价"
        );
        let result = find_model_pricing_row(&conn, "claude-opus-4-8@20260527")?;
        assert!(
            result.is_some(),
            "Vertex 风格 Claude Opus 4.8 模型 ID 应能归一化到基础 Claude 模型定价"
        );

        // Reasoning effort 后缀：没有专门价格时回退到基础模型
        let result = find_model_pricing_row(&conn, "gpt-5.4@low")?;
        assert!(
            result.is_some(),
            "缺少专门 effort 价格时应回退到 gpt-5.4 基础模型定价"
        );

        // Kimi Code 是订阅/额度模型，不应伪装成公开按 token 计费模型
        let result = find_model_pricing_row(&conn, "kimi-for-coding")?;
        assert!(result.is_none(), "kimi-for-coding 没有固定 token 单价");

        // 测试不存在的模型
        let result = find_model_pricing_row(&conn, "unknown-model-123")?;
        assert!(result.is_none(), "不应该匹配不存在的模型");

        Ok(())
    }

    #[test]
    fn test_range_filter_dedups_codex_request_model_alias() -> Result<(), AppError> {
        // 会话行不少于代理行时走 JOIN 写法，同样要认 Codex 的请求模型别名。
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            insert_usage_log(
                &conn,
                "proxy",
                "codex",
                "provider-1",
                "glm-5.3",
                "proxy",
                10_000,
                19_472,
                165,
                16_704,
                0,
                200,
                "0.10",
            )?;
            conn.execute(
                "UPDATE proxy_request_logs SET request_model = 'ccswitch-live-alpha'
                 WHERE request_id = 'proxy'",
                [],
            )?;
            insert_usage_log(
                &conn,
                "session-alias",
                "codex",
                "_codex_session",
                "ccswitch-live-alpha",
                "codex_session",
                10_001,
                19_472,
                165,
                16_704,
                0,
                200,
                "0.10",
            )?;
            insert_usage_log(
                &conn,
                "session-other-alias",
                "codex",
                "_codex_session",
                "other-alias",
                "codex_session",
                10_002,
                19_472,
                165,
                16_704,
                0,
                200,
                "0.10",
            )?;

            let filter = effective_usage_log_filter_for_range(&conn, "l", None, None)?;
            assert!(filter.contains("rowid NOT IN"), "应走 JOIN 写法: {filter}");
            let kept: Vec<String> = conn
                .prepare(&format!(
                    "SELECT request_id FROM proxy_request_logs l WHERE {filter} ORDER BY request_id"
                ))?
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            assert_eq!(kept, ["proxy", "session-other-alias"]);
        }
        assert_eq!(
            db.get_usage_summary(None, None, Some("codex"), None, None)?
                .total_requests,
            2
        );
        Ok(())
    }

    #[test]
    fn test_reasoning_statistics_require_equal_prices_and_known_base() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing VALUES
            ('gemini-3.8-flash', 'Flash', '0.75', '3.75', '0.075', '0'),
            ('gemini-3.8-flash-high', 'High', '0.750', '3.750', '0.0750', '0.0'),
            ('gemini-3.8-flash-low', 'Low', '0.75', '3.75', '0.15', '0'),
            ('gemini-3.8-flash-minimal', 'Minimal', '0.75', '3.75', '0.075', '1'),
            ('gemini-9-pro-low', 'Nine Low', '1', '5', '0.1', '0'),
            ('gemini-9-pro-high', 'Nine High', '2', '10', '0.2', '0'),
            ('claude-opus-5-5', 'Opus', '4', '20', '0.2', '5')",
            [],
        )?;

        for (model, expected) in [
            ("gemini-3.8-flash-high", "gemini-3.8-flash"),
            ("gemini-3.8-flash-medium", "gemini-3.8-flash"),
            ("gemini-3.8-flash-tiered", "gemini-3.8-flash"),
            ("gemini-3.8-flash-tiered-high", "gemini-3.8-flash"),
            ("models/gemini-3.8-flash-tiered", "models/gemini-3.8-flash"),
            ("google/GEMINI-3.8-FLASH-TIERED", "google/GEMINI-3.8-FLASH"),
            ("gemini-4-neon-high", "gemini-4-neon"),
            ("gemini-4-neon-xhigh", "gemini-4-neon"),
            ("claude-opus-5.5-medium", "claude-opus-5.5"),
            ("GPT-5.5-HIGH", "GPT-5.5"),
        ] {
            assert_eq!(statistics_model(&conn, model)?, expected, "{model}");
        }

        // 缺失基础模型定价（gemini-9-pro、devstral、magistral、gemini-3.1-flash）绝不能通过前缀匹配合并；
        // 自定义差价、Flash Lite 与未知模型同样保持独立。
        for model in [
            "gemini-3.8-flash-low",
            "gemini-3.8-flash-minimal",
            "gemini-9-pro-low",
            "gemini-9-pro-medium",
            "gemini-9-pro-high",
            "devstral-medium",
            "magistral-medium",
            "missing-high",
            "gemini-3.5-flash-lite",
            "gemini-3.1-flash-tiered",
            "custom-tiered",
        ] {
            assert_eq!(statistics_model(&conn, model)?, model, "{model}");
        }

        // 输入或输出差价同样不能合并。
        for column in ["input_cost_per_million", "output_cost_per_million"] {
            conn.execute(
                &format!(
                    "UPDATE model_pricing SET {column} = '99' WHERE model_id = 'gemini-3.8-flash-high'"
                ),
                [],
            )?;
            assert_eq!(
                statistics_model(&conn, "gemini-3.8-flash-high")?,
                "gemini-3.8-flash-high"
            );
            conn.execute(
                "UPDATE model_pricing SET input_cost_per_million = '0.75', output_cost_per_million = '3.75' WHERE model_id = 'gemini-3.8-flash-high'",
                [],
            )?;
        }

        // 为 `-tiered` 单独配置差价后，`-tiered` 保持独立，`-tiered-high` 只合并到 `-tiered`。
        conn.execute(
            "INSERT OR REPLACE INTO model_pricing VALUES
            ('gemini-3.8-flash-tiered', 'Custom Flash Tiered', '2', '10', '0.1', '0')",
            [],
        )?;
        assert_eq!(
            statistics_model(&conn, "gemini-3.8-flash-tiered")?,
            "gemini-3.8-flash-tiered"
        );
        assert_eq!(
            statistics_model(&conn, "gemini-3.8-flash-tiered-high")?,
            "gemini-3.8-flash-tiered"
        );
        Ok(())
    }

    #[test]
    fn test_flash_and_neon_tiered_pricing_backfill_and_grouping() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = lock_conn!(db.conn);
            for (id, model) in [
                ("flash-tiered", "gemini-3.8-flash-tiered"),
                ("flash-medium", "gemini-3.8-flash-medium"),
                ("neon-high", "gemini-4-neon-high"),
            ] {
                insert_usage_log(
                    &conn,
                    id,
                    "agy",
                    "_agy_session",
                    model,
                    "agy_session",
                    1000,
                    100,
                    200,
                    0,
                    0,
                    200,
                    "0",
                )?;
            }
        }
        assert_eq!(
            db.backfill_missing_usage_costs_for_model("gemini-3.8-flash")?,
            2
        );
        assert_eq!(
            db.backfill_missing_usage_costs_for_model("gemini-4-neon")?,
            1
        );

        let flash_stats =
            db.get_model_stats(None, None, Some("agy"), None, Some("gemini-3.8-flash"))?;
        assert_eq!(flash_stats.len(), 1);
        assert_eq!(flash_stats[0].model, "gemini-3.8-flash");
        assert_eq!(flash_stats[0].request_count, 2);
        assert_eq!(flash_stats[0].total_cost, "0.001650");

        let neon_stats =
            db.get_model_stats(None, None, Some("agy"), None, Some("gemini-4-neon"))?;
        assert_eq!(neon_stats.len(), 1);
        assert_eq!(neon_stats[0].model, "gemini-4-neon");
        assert_eq!(neon_stats[0].request_count, 1);
        assert_eq!(neon_stats[0].total_cost, "0.003300");

        let detail = db
            .get_request_detail("flash-tiered")?
            .expect("tiered request");
        assert_eq!(detail.model, "gemini-3.8-flash-tiered");
        assert_eq!(detail.total_cost_usd, "0.000825");
        Ok(())
    }

    #[test]
    fn test_merged_reasoning_models_keep_totals_filters_and_pooled_medians() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        let ts = local_ts(2026, 6, 10, 12, 0, 0);
        {
            let conn = lock_conn!(db.conn);
            // 样本分布在三个档位：base=[10]、high=[20, 30]、medium=[1000, 2000, 3000]。
            // 全样本合并中位数 = (30 + 1000) / 2 = 515；
            // 各档位中位数 [10, 25, 2000] 的中位数 = 25、均值 = 678、加权均值 = 1010，互不相同。
            for (id, model, first, cost) in [
                ("base", "gemini-4-argon", 10, "1"),
                ("high-1", "gemini-4-argon-high", 20, "2"),
                ("high-2", "gemini-4-argon-HIGH", 30, "3"),
                ("medium-1", "gemini-4-argon-medium", 1000, "4"),
                ("medium-2", "gemini-4-argon-medium", 2000, "5"),
                ("medium-3", "gemini-4-argon-medium", 3000, "6"),
            ] {
                insert_usage_log(
                    &conn,
                    id,
                    "agy",
                    "_agy_session",
                    model,
                    "proxy",
                    ts,
                    100,
                    200,
                    0,
                    0,
                    200,
                    cost,
                )?;
                conn.execute(
                    "UPDATE proxy_request_logs SET first_token_ms = ?1, latency_ms = ?1 + 1000 WHERE request_id = ?2",
                    params![first, id],
                )?;
            }
            conn.execute(
                "UPDATE proxy_request_logs SET model = 'routed-alias', pricing_model = 'gemini-4-argon-medium' WHERE request_id = 'medium-1'",
                [],
            )?;
            conn.execute(
                "INSERT INTO usage_daily_rollups (
                    date, app_type, provider_id, model, request_count, success_count,
                    input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                    total_cost_usd, avg_latency_ms
                ) VALUES ('2026-06-08', 'agy', '_agy_session', 'gemini-4-argon-high', 2, 1, 200, 400, 0, 0, '5', 1000)",
                [],
            )?;
            // 带前缀的 `-tiered` 也要支持合并及筛选回查。
            insert_usage_log(
                &conn,
                "prefixed-tiered",
                "agy",
                "_agy_session",
                "models/gemini-3.8-flash-tiered",
                "agy_session",
                ts,
                100,
                200,
                0,
                0,
                200,
                "1",
            )?;
        }

        let stats = db.get_model_stats(None, None, Some("agy"), None, None)?;
        assert_eq!(stats.len(), 2);
        let stat = stats
            .iter()
            .find(|s| s.model == "gemini-4-argon")
            .expect("merged argon stat");
        assert_eq!(stat.request_count, 8);
        assert_eq!(stat.total_tokens, 2400);
        assert_eq!(stat.total_cost, "26.000000");
        assert_eq!(stat.avg_cost_per_request, "3.250000");
        assert!((stat.success_rate - 700.0 / 8.0).abs() < 0.001);
        assert_eq!(stat.speed_output_tokens, 1200);
        assert_eq!(stat.speed_generation_ms, 6000);
        assert_eq!(stat.first_token_median_ms, Some(515));

        let model = Some("gemini-4-argon");
        let summary = db.get_usage_summary(None, None, Some("agy"), None, model)?;
        assert_eq!(summary.total_requests, 8);
        assert_eq!(summary.total_cost, "26.000000");
        assert_eq!(
            db.get_usage_summary_by_app(None, None, None, model)?[0]
                .summary
                .total_requests,
            8
        );
        assert_eq!(
            db.get_provider_stats(None, None, Some("agy"), None, model)?[0].request_count,
            8
        );
        assert_eq!(
            db.get_model_stats(None, None, Some("agy"), None, model)?[0].request_count,
            8
        );
        assert_eq!(
            db.get_first_usage_date(Some("agy"), None, model)?
                .as_deref(),
            Some("2026-06-08")
        );
        let trends = db.get_daily_trends(
            Some(local_ts(2026, 6, 8, 0, 0, 0)),
            Some(ts + 1),
            Some("agy"),
            None,
            model,
        )?;
        assert_eq!(trends.iter().map(|t| t.request_count).sum::<u64>(), 8);
        let hourly =
            db.get_daily_trends(Some(ts - 3600), Some(ts + 1), Some("agy"), None, model)?;
        assert_eq!(hourly.iter().map(|t| t.request_count).sum::<u64>(), 6);
        let logs = db.get_request_logs(
            &LogFilters {
                model: model.map(str::to_string),
                ..Default::default()
            },
            0,
            10,
        )?;
        assert_eq!(logs.total, 6);
        assert!(logs.data.iter().any(|l| l.model == "gemini-4-argon-high"));
        assert!(logs.data.iter().any(|l| l.model == "gemini-4-argon-HIGH"));
        assert!(logs.data.iter().any(|l| l.model == "routed-alias"));

        // `models/` 前缀的 `-tiered` 合并与筛选闭环。
        let prefixed = db.get_model_stats(
            None,
            None,
            Some("agy"),
            None,
            Some("models/gemini-3.8-flash"),
        )?;
        assert_eq!(prefixed.len(), 1);
        assert_eq!(prefixed[0].model, "models/gemini-3.8-flash");
        assert_eq!(prefixed[0].request_count, 1);
        Ok(())
    }

    #[test]
    fn selection_median_matches_sort_for_duplicates_and_extreme_values() {
        for len in 1..100 {
            let input: Vec<_> = (0..len)
                .map(|i| ((i * 7919 + len * 13) % 37) as u64)
                .collect();
            let mut sorted = input.clone();
            sorted.sort_unstable();
            let middle = len / 2;
            let expected = if len % 2 == 0 {
                (sorted[middle - 1] + sorted[middle]) / 2
            } else {
                sorted[middle]
            };
            assert_eq!(select_median(&mut input.clone()), expected);
        }
        assert_eq!(select_median(&mut [u64::MAX, u64::MAX - 2]), u64::MAX - 1);
    }

    #[test]
    fn app_and_pricing_filters_use_matching_indexes() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        let filter = UsageFilter {
            app_type: Some("claude"),
            provider_name: None,
            model: None,
            pricing: OnceCell::new(),
        };
        let mut conditions = SqlWhere::default();
        filter.push_to(&conn, &mut conditions, "l", "p")?;
        conditions.push("l.created_at >= ?", 100i64);
        conditions.push("l.created_at <= ?", 200i64);
        let (clause, params) = conditions.into_where();
        let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|p| p.as_ref()).collect();
        let mut stmt = conn.prepare(&format!(
            "EXPLAIN QUERY PLAN SELECT l.request_id FROM proxy_request_logs l {clause}"
        ))?;
        let plans = stmt
            .query_map(refs.as_slice(), |row| row.get::<_, String>(3))?
            .collect::<Result<Vec<_>, _>>()?;
        assert!(
            plans
                .iter()
                .any(|plan| plan.contains("idx_request_logs_app_created_at")
                    && plan.contains("app_type=?")),
            "{plans:?}"
        );
        let plan: String = conn.query_row("EXPLAIN QUERY PLAN SELECT input_cost_per_million FROM model_pricing WHERE model_id = ? COLLATE NOCASE", ["GPT-5"], |row| row.get(3))?;
        assert!(plan.contains("idx_model_pricing_nocase"), "{plan}");
        Ok(())
    }

    #[test]
    fn dotted_claude_pricing_rows_answer_to_dashed_models_without_overriding_matches(
    ) -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        // #10433: models.dev aggregators import Claude rows with a dotted version.
        conn.execute(
            "DELETE FROM model_pricing WHERE model_id = 'claude-mythos-5-2'",
            [],
        )?;
        conn.execute(
            "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
             VALUES ('claude-mythos-5.2', 'kilo', '1', '2'),
                    ('claude-dual-5.2', 'dotted', '3', '4'),
                    ('claude-dual-5-2', 'dashed', '5', '6'),
                    ('claude-pref-5.2', 'dotted', '7', '8'),
                    ('claude-pref-5-2-fast', 'prefix', '9', '10'),
                    ('claude-pref-5-2-high', 'same as dotted', '7', '8'),
                    ('Claude-Case-5.2', 'dotted', '11', '12'),
                    ('claude-case-5.2', 'later dup', '13', '14'),
                    ('gpt-novel-9.1', 'dotted', '15', '16'),
                    ('claude-gpt-9.1', 'desktop', '17', '18')",
            [],
        )?;
        let catalog = PricingCatalog::load(&conn)?;
        let input_price = |model: &str| -> Result<Option<String>, AppError> {
            let sql = find_model_pricing_row(&conn, model)?;
            assert_eq!(lookup_model_pricing(&catalog, model)?, sql, "{model}");
            Ok(sql.map(|row| row.0))
        };

        for (model, expected) in [
            ("claude-mythos-5-2", Some("1")),
            ("CLAUDE-MYTHOS-5-2", Some("1")),
            ("claude-mythos-5-2-20261201", Some("1")),
            ("anthropic/claude-mythos-5-2", Some("1")),
            ("claude-mythos-5.2", Some("1")),
            // A dashed row still wins over its dotted twin.
            ("claude-dual-5-2", Some("5")),
            // So does an existing prefix match.
            ("claude-pref-5-2", Some("9")),
            // Case variants keep the first row by rowid.
            ("claude-case-5-2", Some("11")),
            // Dots stay significant outside Anthropic's own models.
            ("gpt-novel-9-1", None),
            ("claude-gpt-9-1", None),
        ] {
            assert_eq!(input_price(model)?.as_deref(), expected, "{model}");
        }
        // The base is billed through its prefix row, so its dotted twin's price must not
        // merge an effort tier into it.
        assert_eq!(
            statistics_model(&conn, "claude-pref-5-2-high")?,
            "claude-pref-5-2-high"
        );
        Ok(())
    }

    #[test]
    fn pricing_snapshot_matches_sql_and_refreshes_after_mutations() -> Result<(), AppError> {
        let db = Database::memory()?;
        let conn = lock_conn!(db.conn);
        conn.execute("INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million) VALUES ('gpt-under_score-a', 'test', '1', '2'), ('gpt-underXscore-b', 'test', '3', '4'), ('gpt-50%-a', 'test', '5', '6'), ('gpt-500-a', 'test', '7', '8')", [])?;
        // Preserve the original rowid tie break when a user has case variants.
        conn.execute("INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million) VALUES ('gpt-CASE-a', 'test', '11', '12'), ('GPT-case-A', 'test', '13', '14')", [])?;
        let catalog = PricingCatalog::load(&conn)?;
        assert_eq!(catalog.exact("gpt-case-a")?.unwrap().0, "11");
        assert_eq!(
            query_model_pricing_exact(&conn, "gpt-case-a")?.unwrap().0,
            "11"
        );
        let models = {
            let mut stmt = conn.prepare("SELECT model_id FROM model_pricing")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for model in models {
            for candidate in [
                model.clone(),
                model.to_ascii_uppercase(),
                format!("{model}-high"),
                format!("models/{model}"),
            ] {
                assert_eq!(
                    lookup_model_pricing(&catalog, &candidate)?,
                    find_model_pricing_row(&conn, &candidate)?,
                    "{candidate}"
                );
            }
        }
        for (base, expected) in [("gpt-under_score", "1"), ("gpt-50%", "5")] {
            let row = query_model_pricing_prefix(&conn, base)?.unwrap();
            assert_eq!(row.0, expected);
            assert_eq!(catalog.prefix(base)?, Some(row));
        }
        conn.execute("UPDATE model_pricing SET input_cost_per_million='9' WHERE model_id='gpt-under_score-a'", [])?;
        assert_eq!(catalog.exact("GPT-UNDER_SCORE-A")?.unwrap().0, "1");
        assert_eq!(
            PricingCatalog::load(&conn)?
                .exact("GPT-UNDER_SCORE-A")?
                .unwrap()
                .0,
            "9"
        );
        conn.execute_batch("BEGIN; DELETE FROM model_pricing; ROLLBACK;")?;
        assert_eq!(
            PricingCatalog::load(&conn)?
                .exact("GPT-UNDER_SCORE-A")?
                .unwrap()
                .0,
            "9"
        );
        Ok(())
    }
}

fn strip_gemini_flash_tiered_suffix(model_id: &str) -> Option<String> {
    let version = model_id
        .strip_prefix("gemini-")?
        .strip_suffix("-flash-tiered")?;
    (!version.is_empty()
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())))
    .then(|| format!("gemini-{version}-flash"))
}
