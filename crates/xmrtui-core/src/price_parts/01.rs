
/// Quote through a USD cross rate: `COIN/CUR = COIN/USD * USD/CUR`.
/// Runs the USD quote and FX table lookup in parallel on a cold cache;
/// once both are warm, switching to any of the 51 currencies resolves in
/// 0 ms with 0 network requests.
async fn cross_quote(ticker: &str, currency: &str) -> Result<Price, String> {
    let cache = RATE_CACHE.get_or_init(|| Mutex::new(RateCache::default()));
    let now = Instant::now();
    if let Some(hit) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(ticker, currency, now)
    {
        return Ok(hit);
    }
    let (usd_res, cross_res) = tokio::join!(direct_quote(ticker, "usd"), fetch_usd_cross(currency));
    let usd = usd_res?;
    let cross = cross_res?;
    let price = Price {
        currency: currency.to_string(),
        per_xmr: usd.per_xmr * cross,
        at: usd.at,
    };
    cache.lock().unwrap_or_else(|e| e.into_inner()).put(
        ticker,
        &price.currency,
        price.clone(),
        Instant::now(),
    );
    Ok(price)
}

/// Quote one coin in `currency` from CoinGecko (or 1.0 immediately for USD
/// stablecoins quoted in USD). XMR/USD and XMR/EUR fall back to Kraken when
/// CoinGecko fails, so a rate limit or outage does not blank the title.
/// Non-USD XMR quotes cross the cached USD quote through the cached
/// `open.er-api.com` FX table so switching across all 51 currencies needs
/// zero extra network requests once warm.
///
/// Successful network quotes are cached in-process for five minutes
/// (`CACHE_TTL` / [`POLL_SECS`]), so the title poll, a send-form conversion
/// and a swap lookup for the same pair do not each spend a request. An
/// expired entry is refreshed; a failed refresh returns an error rather than
/// silently pretending an old rate is new, which lets the caller keep its own
/// aged quote and back off.
pub async fn quote(ticker: &str, currency: &str) -> Result<Price, String> {
    let ticker = ticker.trim().to_ascii_lowercase();
    let currency = self::currency(currency)
        .ok_or_else(|| format!("unsupported currency: {}", currency.trim()))?
        .to_string();
    if currency != "usd" && (ticker == "xmr" || needs_usd_cross(&currency)) {
        return cross_quote(&ticker, &currency).await;
    }
    direct_quote(&ticker, &currency).await
}

/// [`quote`] reduced to the rate alone.
pub async fn rate_for(ticker: &str, currency: &str) -> Result<f64, String> {
    quote(ticker, currency).await.map(|p| p.per_xmr)
}

/// Quote one currency from CoinGecko.
pub async fn rate(currency: &str) -> Result<f64, String> {
    rate_for("xmr", currency).await
}

fn price_cache_path() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("price-cache")
}

/// The last successful XMR quote for `currency` remembered on disk, if
/// any. Used to paint the title immediately on the next launch or when
/// switching back to a currency instead of leaving it blank until the
/// first network answer arrives.
pub fn cached_quote(code: &str) -> Option<Price> {
    let cur = currency(code)?;
    let rows = std::fs::read_to_string(price_cache_path())
        .ok()
        .map(|text| parse_cached(&text))
        .unwrap_or_default();
    let direct = rows
        .iter()
        .find(|p| p.currency.eq_ignore_ascii_case(cur))
        .cloned();
    if cur == "usd" {
        return direct;
    }
    let derived = rows
        .iter()
        .find(|p| p.currency.eq_ignore_ascii_case("usd"))
        .and_then(|usd| {
            let fx = cached_fx_rate(cur)?;
            let per_xmr = usd.per_xmr * fx;
            (per_xmr.is_finite() && per_xmr > 0.0).then(|| Price {
                currency: cur.to_string(),
                per_xmr,
                at: usd.at,
            })
        });
    match (direct, derived) {
        (Some(d), Some(c)) => Some(if c.at >= d.at { c } else { d }),
        (Some(d), None) => Some(d),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    }
}

/// Remember one successful XMR quote across launches. The file holds only
/// public rates and times, not wallet data.
pub fn remember_quote(quote: &Price) {
    let Some(cur) = currency(&quote.currency) else {
        return;
    };
    if !quote.per_xmr.is_finite() || quote.per_xmr <= 0.0 || quote.at == 0 {
        return;
    }
    let path = price_cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut rows = std::fs::read_to_string(&path)
        .map(|text| parse_cached(&text))
        .unwrap_or_default();
    rows.retain(|p| !p.currency.eq_ignore_ascii_case(cur));
    rows.push(Price {
        currency: cur.to_string(),
        per_xmr: quote.per_xmr,
        at: quote.at,
    });
    rows.sort_by(|a, b| a.currency.cmp(&b.currency));
    rows.truncate(MAX_CACHED_QUOTES);
    let _ = crate::write_atomic(&path, render_cached(&rows).as_bytes(), false);
}

fn parse_cached(text: &str) -> Vec<Price> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cols = line.split('\t');
        let (Some(code), Some(rate), Some(at), None) =
            (cols.next(), cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        let Some(cur) = currency(code) else {
            continue;
        };
        let Ok(per_xmr) = rate.parse::<f64>() else {
            continue;
        };
        let Ok(at) = at.parse::<u64>() else {
            continue;
        };
        if per_xmr.is_finite() && per_xmr > 0.0 && at > 0 {
            out.push(Price {
                currency: cur.to_string(),
                per_xmr,
                at,
            });
        }
    }
    out
}

fn render_cached(rows: &[Price]) -> String {
    let mut out = String::new();
    for p in rows {
        let _ = writeln!(out, "{}\t{}\t{}", p.currency, p.per_xmr, p.at);
    }
    out
}

/// A run of historical XMR/fiat prices, one fetch covering a whole
/// wallet history. Timestamps are Unix seconds, sorted ascending.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HistSeries {
    /// Currency the points are quoted in, lowercase (`usd`, `eur`).
    pub currency: String,
    /// The range the series was fetched for, Unix seconds.
    pub from: u64,
    pub to: u64,
    /// `(Unix seconds, fiat units per 1 XMR)`.
    pub points: Vec<(u64, f64)>,
}

impl HistSeries {
    /// Whether this series is for `currency` and spans a wider range
    /// than `from..=to`: a series that only covers half the list would
    /// leave the oldest rows blank forever.
    pub fn covers(&self, currency: &str, from: u64, to: u64) -> bool {
        self.currency.eq_ignore_ascii_case(currency) && self.from <= from && self.to >= to
    }

    /// The rate at or nearest to `at`, never more than two days away.
    /// `None` is an honest "no price for that block" — the screen must
    /// render blank rather than zero or the nearest week-old rate.
    pub fn rate_at(&self, at: u64) -> Option<f64> {
        if at == 0 || self.points.is_empty() {
            return None;
        }
        let i = self.points.partition_point(|(t, _)| *t <= at);
        let before = i.checked_sub(1).and_then(|j| self.points.get(j));
        let after = self.points.get(i);
        let nearest = match (before, after) {
            (Some(a), Some(b)) => {
                if at - a.0 <= b.0 - at {
                    Some(a)
                } else {
                    Some(b)
                }
            }
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }?;
        let gap = at.abs_diff(nearest.0);
        (gap <= 2 * 86_400 && nearest.1.is_finite() && nearest.1 > 0.0).then_some(nearest.1)
    }
}

/// Scale every `(timestamp, rate)` point by `factor`, dropping non-finite
/// or non-positive results.
fn scale_series(points: Vec<(u64, f64)>, factor: f64) -> Vec<(u64, f64)> {
    if !factor.is_finite() || factor <= 0.0 {
        return Vec::new();
    }
    points
        .into_iter()
        .filter_map(|(t, r)| {
            let scaled = r * factor;
            (scaled.is_finite() && scaled > 0.0).then_some((t, scaled))
        })
        .collect()
}

fn usd_hist_cache_path() -> PathBuf {
    crate::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".xmrtui")
        .join("price-history-usd")
}

fn render_hist_cache(series: &HistSeries) -> String {
    let mut out = format!("range\t{}\t{}\n", series.from, series.to);
    for (t, r) in &series.points {
        let _ = writeln!(out, "{t}\t{r}");
    }
    out
}

fn parse_hist_cache(text: &str) -> Option<HistSeries> {
    let mut lines = text.lines();
    let header = lines.next()?;
    let mut hcols = header.split('\t');
    let (Some("range"), Some(f), Some(t), None) =
        (hcols.next(), hcols.next(), hcols.next(), hcols.next())
    else {
        return None;
    };
    let from = f.parse::<u64>().ok()?;
    let to = t.parse::<u64>().ok()?;
    let mut points = Vec::new();
    for line in lines {
        let Some((ts, val)) = line.split_once('\t') else {
            continue;
        };
        let (Ok(ts), Ok(rate)) = (ts.parse::<u64>(), val.parse::<f64>()) else {
            continue;
        };
        if ts > 0 && rate.is_finite() && rate > 0.0 {
            points.push((ts, rate));
        }
    }
    points.sort_by_key(|(ts, _)| *ts);
    points.dedup_by_key(|(ts, _)| *ts);
    (!points.is_empty()).then_some(HistSeries {
        currency: "usd".to_string(),
        from,
        to,
        points,
    })
}

fn remember_usd_hist(from: u64, to: u64, points: &[(u64, f64)]) {
    if points.is_empty() {
        return;
    }
    let cell = USD_HIST_CACHE.get_or_init(|| Mutex::new(None));
    let merged = {
        let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
        let mut pts = points.to_vec();
        let (mut lo, mut hi) = (from, to);
        if let Some(prev) = guard.as_ref() {
            lo = lo.min(prev.from);
            hi = hi.max(prev.to);
            pts.extend_from_slice(&prev.points);
        }
        pts.sort_by_key(|(t, _)| *t);
        pts.dedup_by_key(|(t, _)| *t);
        let series = HistSeries {
            currency: "usd".to_string(),
            from: lo,
            to: hi,
            points: pts,
        };
        *guard = Some(series.clone());
        series
    };
    let path = usd_hist_cache_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = crate::write_atomic(&path, render_hist_cache(&merged).as_bytes(), false);
}

fn cached_usd_hist(from: u64, to: u64) -> Option<HistSeries> {
    let cell = USD_HIST_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        if let Ok(text) = std::fs::read_to_string(usd_hist_cache_path()) {
            *guard = parse_hist_cache(&text);
        }
    }
    guard
        .as_ref()
        .filter(|s| s.covers("usd", from, to) && !s.points.is_empty())
        .cloned()
}

/// Synchronously derive a historical series for any of the 51 supported
/// currencies from the cached USD base history + cached FX table.
/// Returns `None` if either cache is cold; never touches the network.
pub fn cached_historical_series(code: &str, from: u64, to: u64) -> Option<HistSeries> {
    let cur = currency(code)?;
    let usd = cached_usd_hist(from, to)?;
    if cur == "usd" {
        return Some(usd);
    }
    let cross = cached_fx_rate(cur)?;
    let points = scale_series(usd.points, cross);
    (!points.is_empty()).then_some(HistSeries {
        currency: cur.to_string(),
        from: usd.from,
        to: usd.to,
        points,
    })
}

async fn usd_historical_series(from: u64, to: u64) -> Result<Vec<(u64, f64)>, String> {
    let from = from.min(to);
    let to = to.max(from);
    if let Some(hit) = cached_usd_hist(from, to) {
        return Ok(hit.points);
    }
    let points = historical_series_direct("usd", from, to).await?;
    remember_usd_hist(from, to, &points);
    Ok(points)
}

/// Historical XMR price points in `code` (a currency code like `usd`)
/// between `from` and `to` (Unix seconds). Uses the shared USD base series
/// (CoinGecko 365-day range + Kraken daily OHLC fallback, cached in memory
/// and on disk) crossed through the cached `open.er-api.com` FX table in
/// parallel, so switching between any of the 51 currencies once warm takes
/// 0 network requests.
pub async fn historical_series(code: &str, from: u64, to: u64) -> Result<Vec<(u64, f64)>, String> {
    let cur = code.to_ascii_lowercase();
    if currency(&cur).is_none() {
        return Err(format!("price: unknown currency {cur}"));
    }
    if cur == "usd" {
        return usd_historical_series(from, to).await;
    }
    let (usd_res, cross_res) = tokio::join!(usd_historical_series(from, to), fetch_usd_cross(&cur));
    let usd_points = usd_res?;
    if usd_points.is_empty() {
        return Ok(Vec::new());
    }
    let cross = cross_res?;
    Ok(scale_series(usd_points, cross))
}

async fn historical_series_direct(
    cur: &str,
    from: u64,
    to: u64,
) -> Result<Vec<(u64, f64)>, String> {
    let from = from.min(to);
    let to = to.max(from);
    let cutoff = now_unix().saturating_sub(HISTORY_MAX_AGE_DAYS * 86_400);
    let gecko_from = from.max(cutoff);
    let mut first_err = None;
    let mut points = Vec::new();
    if gecko_from <= to {
        if let Some(remaining) = coingecko_cooldown_remaining(Instant::now()) {
            first_err = Some(format!(
                "price: coingecko cooling down ({}s)",
                remaining.as_secs().max(1)
            ));
        } else {
            let url = format!(
                "https://api.coingecko.com/api/v3/coins/monero/market_chart/range?vs_currency={cur}&from={gecko_from}&to={to}"
            );
            match get_text_checked(&url).await {
                Ok(body) => match parse_range(&body) {
                    Ok(pts) => points = pts,
                    Err(e) => first_err = Some(e),
                },
                Err(e) => {
                    set_coingecko_cooldown(e.retry_after.unwrap_or(GECKO_COOLDOWN));
                    first_err = Some(e.msg);
                }
            }
        }
    }
    if points.is_empty() || from < cutoff {
        let fallback = if let Some(pair) = kraken_pair("xmr", cur) {
            kraken_ohlc(pair, from, to).await
        } else {
            match kraken_ohlc("XMRUSD", from, to).await {
                Ok(usd_pts) => match fetch_usd_cross(cur).await {
                    Ok(cross) => Ok(scale_series(usd_pts, cross)),
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            }
        };
        match fallback {
            Ok(mut older) => {
                if let Some(&(earliest, _)) = points.first() {
                    older.retain(|(t, _)| *t < earliest);
                }
                points.append(&mut older);
                points.sort_by_key(|(t, _)| *t);
                points.dedup_by_key(|(t, _)| *t);
            }
            Err(e) => {
                if points.is_empty() && first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
    }
    if points.is_empty() {
        if let Some(e) = first_err {
            return Err(e);
        }
        // Older history the public sources cannot serve: an empty answer
        // is cached by the caller so rows stay blank without retries.
        return Ok(Vec::new());
    }
    Ok(points)
}

async fn kraken_ohlc(pair: &str, from: u64, to: u64) -> Result<Vec<(u64, f64)>, String> {
    let url =
        format!("https://api.kraken.com/0/public/OHLC?pair={pair}&interval=1440&since={from}");
    let body = get_text(&url).await?;
    parse_kraken_ohlc(&body, from, to)
}

/// Read Kraken's public `Ticker` answer: `result.<pair>.c[0]` is the last
/// trade price (a decimal string).
pub fn parse_kraken_ticker(body: &str) -> Result<f64, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    if let Some(errs) = v.get("error").and_then(|e| e.as_array()) {
        if let Some(first) = errs.first() {
            return Err(format!("kraken: {first}"));
        }
    }
    let result = v
        .get("result")
        .and_then(|r| r.as_object())
        .ok_or_else(|| "price: no kraken result".to_string())?;
    let close = result
        .values()
        .find_map(|t| {
            t.get("c")
                .and_then(|c| c.as_array())
                .and_then(|c| c.first())
        })
        .and_then(|r| r.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| "price: no kraken rate in the answer".to_string())?;
    Ok(close)
}

/// Read Kraken's daily OHLC rows into `(unix, close)` points inside the
/// requested range. Rows are `[time, open, high, low, close, vwap, …]`.
pub fn parse_kraken_ohlc(body: &str, from: u64, to: u64) -> Result<Vec<(u64, f64)>, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    if let Some(errs) = v.get("error").and_then(|e| e.as_array()) {
        if let Some(first) = errs.first() {
            return Err(format!("kraken: {first}"));
        }
    }
    let result = v
        .get("result")
        .and_then(|r| r.as_object())
        .ok_or_else(|| "price: no kraken history".to_string())?;
    let mut out = Vec::new();
    for rows in result.values().filter_map(|r| r.as_array()) {
        for row in rows {
            let Some(t) = row.get(0).and_then(|x| x.as_u64()) else {
                continue;
            };
            if t < from || t > to {
                continue;
            }
            let Some(rate) = row.get(4).and_then(|x| {
                x.as_str()
                    .and_then(|s| s.parse::<f64>().ok())
                    .or_else(|| x.as_f64())
            }) else {
                continue;
            };
            if rate.is_finite() && rate > 0.0 {
                out.push((t, rate));
            }
        }
    }
    if out.is_empty() {
        return Err("price: no kraken history in the answer".to_string());
    }
    out.sort_by_key(|(t, _)| *t);
    out.dedup_by_key(|(t, _)| *t);
    Ok(out)
}

/// Pull `{"prices":[[ms,rate],…]}` apart. Split out so the parsing can be
/// tested without a network or an API key.
pub fn parse_range(body: &str) -> Result<Vec<(u64, f64)>, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    let mut out = Vec::new();
    for p in v
        .get("prices")
        .and_then(|a| a.as_array())
        .into_iter()
        .flatten()
    {
        let (Some(ms), Some(rate)) = (
            p.get(0).and_then(|x| x.as_f64()),
            p.get(1).and_then(|x| x.as_f64()),
        ) else {
            continue;
        };
        if ms > 0.0 && rate.is_finite() && rate > 0.0 {
            out.push(((ms / 1000.0) as u64, rate));
        }
    }
    if out.is_empty() {
        return Err("price: no history in the answer".to_string());
    }
    out.sort_by_key(|(t, _)| *t);
    Ok(out)
}

/// Pull `{"<id>":{"<currency>":123.4}}` apart.
pub fn parse_id(body: &str, id: &str, currency: &str) -> Result<f64, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    v.get(id)
        .and_then(|m| m.get(currency))
        .and_then(|r| r.as_f64())
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| format!("price: no {currency} rate in the answer"))
}

/// Pull `{"monero":{"usd":123.4}}` apart. Split out so the parsing can be
/// tested without a network or an API key.
pub fn parse(body: &str, currency: &str) -> Result<f64, String> {
    parse_id(body, "monero", currency)
}

/// Pull all supported currencies out of `{"result":"success","rates":{...}}`.
pub fn parse_usd_cross_table(body: &str) -> Result<HashMap<String, f64>, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    if let Some(result) = v.get("result") {
        let status = result.as_str().unwrap_or("malformed");
        if !status.eq_ignore_ascii_case("success") {
            return Err(format!("price: usd cross result {status}"));
        }
    }
    let rates = v
        .get("rates")
        .and_then(|r| r.as_object())
        .ok_or_else(|| "price: no rates table in usd cross answer".to_string())?;
    let mut out = HashMap::with_capacity(CURRENCIES.len());
    for &(code, _, _) in CURRENCIES {
        let upper = code.to_ascii_uppercase();
        if let Some(r) = rates
            .get(&upper)
            .and_then(|v| v.as_f64())
            .filter(|r| r.is_finite() && *r > 0.0)
        {
            out.insert(code.to_string(), r);
        }
    }
    if out.is_empty() {
        return Err("price: no supported rates in usd cross answer".to_string());
    }
    Ok(out)
}

/// Pull `{"result":"success","rates":{"PYG":6215.4}}` apart. Split out so
/// the parsing can be tested without a network or an API key.
pub fn parse_usd_cross(body: &str, currency: &str) -> Result<f64, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("price json: {e}"))?;
    if let Some(result) = v.get("result") {
        let status = result.as_str().unwrap_or("malformed");
        if !status.eq_ignore_ascii_case("success") {
            return Err(format!("price: usd cross result {status}"));
        }
    }
    let code = currency.trim().to_ascii_uppercase();
    v.get("rates")
        .and_then(|r| r.get(&code))
        .and_then(|r| r.as_f64())
        .filter(|r| r.is_finite() && *r > 0.0)
        .ok_or_else(|| format!("price: no {code} usd cross rate in the answer"))
}

fn age_text(secs: u64) -> String {
    match secs {
        s if s < 3_600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3_600),
        s => format!("{}d", s / 86_400),
    }
}
