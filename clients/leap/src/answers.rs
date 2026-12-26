//! Numbers and charts for a question: Leap fetches them, does the sums and shows them in its panel. The model only
//! chooses what to get and tells what came out.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// Yahoo's own chart data. It is not a published interface: it can change or stop.
const YAHOO: &str = "https://query1.finance.yahoo.com/v8/finance/chart";
const SEARCH: &str = "https://query1.finance.yahoo.com/v1/finance/search";
const OWID: &str = "https://ourworldindata.org";
const RANGES: [&str; 7] = ["1h", "1d", "5d", "20d", "1y", "5y", "all"];
const MAX_SERIES: usize = 4;
const MAX_POINTS: usize = 400;

/// For the planner, and for the panel when there is something to see.
#[derive(Debug)]
pub struct Found {
    pub text: String,
    /// Null: close the panel.
    pub panel: Option<Value>,
}

/// The line asks for numbers or a chart.
pub fn is_line(line: &str) -> bool {
    let verb = line.split_whitespace().next().unwrap_or_default();
    ["stock", "stats", "data", "chart", "captions"].contains(&verb)
}

/// `seen` is what `read` gave in this task.
pub fn run(line: &str, seen: &str) -> Result<Found, String> {
    let (verb, rest) = line.trim().split_once(' ').ok_or("say what to get")?;
    if verb == "chart" {
        return chart(rest.trim(), seen);
    }
    if verb == "captions" {
        let to = if rest.trim() == "stop" {
            None
        } else {
            Some(crate::captions::language(rest.trim().trim_matches('"'))?)
        };
        return Ok(Found {
            text: (to.as_ref()).map_or("The subtitles are off.".into(), |to| {
                format!("Live subtitles in {to} are on.")
            }),
            panel: Some(json!({ "captions": to })),
        });
    }
    let args = words(rest);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match (verb, &args[..]) {
        ("stock", [symbol]) => stock(symbol, "20d"),
        ("stock", [symbol, range]) => stock(symbol, range),
        ("stats", [what]) => stats(what),
        ("data", [id, place]) => data(id, place, None),
        ("data", [id, place, from, to]) => {
            let year = |y: &str| y.parse::<i64>().map_err(|_| "FROM and TO are years".to_string());
            data(id, place, Some((year(from)?, year(to)?)))
        }
        ("stock", _) => {
            Err("write stock \"QQQ\" or the company's name, then perhaps 1h, 1d, 5d, 20d, 1y, 5y or all".into())
        }
        ("stats", _) => Err("write stats \"what to look for\"".into()),
        _ => Err("write data \"id\" \"place\", then perhaps the first and last year".into()),
    }
}

/// Words, where quotes keep some together.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, part) in text.split('"').enumerate() {
        if i % 2 == 1 {
            out.push(part.trim().to_string());
        } else {
            out.extend(part.split_whitespace().map(String::from));
        }
    }
    out
}

/// Only from the fixed addresses above.
fn get(url: &str) -> Result<String, String> {
    let http: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .https_only(true)
        .user_agent("Mozilla/5.0")
        .http_status_as_error(false)
        .build()
        .into();
    let mut r = http.get(url).call().map_err(|e| format!("no answer: {e}"))?;
    match r.status().as_u16() {
        200 => {}
        404 => return Err("not found there".into()),
        429 => return Err("too many requests, try again later".into()),
        code => return Err(format!("the server answered {code}")),
    }
    (r.body_mut().with_config().limit(40 << 20).read_to_string()).map_err(|e| e.to_string())
}

fn get_json(url: &str) -> Result<Value, String> {
    serde_json::from_str(&get(url)?).map_err(|_| "the server sent something else than numbers".into())
}

/// For an address: everything but letters, digits and `-_.~` as %XX.
fn escape(text: &str) -> String {
    (text.bytes())
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// 2026-12-24 for seconds since 1970.
fn date(seconds: i64) -> String {
    // Days to a date, by Howard Hinnant's civil_from_days.
    let z = seconds.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{:02}", doy - (153 * mp + 2) / 5 + 1)
}

#[derive(Debug, Clone, Copy)]
struct Bar {
    at: i64,
    high: f64,
    low: f64,
    close: f64,
}

/// Yahoo leaves holes (null) where nothing was traded.
fn bars(result: &Value) -> Vec<Bar> {
    let q = &result["indicators"]["quote"][0];
    let times = result["timestamp"].as_array().map_or(&[][..], |t| t);
    (times.iter().enumerate())
        .filter_map(|(i, t)| {
            let at = |k: &str| q[k][i].as_f64();
            Some(Bar {
                at: t.as_i64()?,
                high: at("high")?,
                low: at("low")?,
                close: at("close")?,
            })
        })
        .collect()
}

fn mean(bars: &[Bar]) -> f64 {
    bars.iter().map(|b| b.close).sum::<f64>() / bars.len() as f64
}

fn last(bars: &[Bar], n: usize) -> &[Bar] {
    &bars[bars.len().saturating_sub(n)..]
}

/// The average of the last `n`, as it was `ago` bars before the end.
fn average(bars: &[Bar], n: usize, ago: usize) -> Option<f64> {
    let upto = &bars[..bars.len().checked_sub(ago)?];
    (upto.len() >= n).then(|| mean(last(upto, n)))
}

fn trend(price: f64, now: Option<f64>, before: Option<f64>) -> &'static str {
    match (now, before) {
        (Some(n), Some(b)) if price > n && n > b => "up",
        (Some(n), Some(b)) if price < n && n < b => "down",
        (Some(_), Some(_)) => "no clear direction",
        _ => "too little history",
    }
}

/// "QQQ" and "BTC-USD" are symbols; "Anthropic" is a name.
fn is_symbol(text: &str) -> bool {
    !text.contains(' ')
        && text.len() <= 9
        && text.chars().any(|c| c.is_ascii_uppercase())
        && text.to_uppercase() == text
}

/// The symbol for a company's name, from what Yahoo's search answered.
fn best(found: &Value) -> Option<&str> {
    found["quotes"].as_array()?.iter().find_map(|q| q["symbol"].as_str())
}

/// `name` is a symbol, or the company as the user said it: a model that guesses the symbol gets another company.
fn stock(name: &str, range: &str) -> Result<Found, String> {
    let symbol = if is_symbol(name) {
        name.to_string()
    } else {
        let v = get_json(&format!("{SEARCH}?q={}&quotesCount=5&newsCount=0", escape(name)))
            .map_err(|e| format!("Yahoo Finance: {e}"))?;
        best(&v).ok_or(format!("Yahoo Finance knows no {name:?}"))?.to_string()
    };
    let odd = |c: char| !c.is_ascii_alphanumeric() && !"^.-=".contains(c);
    if symbol.is_empty() || symbol.len() > 15 || symbol.contains(odd) || symbol.contains("..") {
        return Err("use the ticker symbol, such as QQQ, AAPL, BTC-USD or ^GSPC".into());
    }
    let range = RANGES
        .iter()
        .find(|r| r.eq_ignore_ascii_case(range))
        .ok_or(format!("the range is one of {}", RANGES.join(", ")))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let of = |query: String| {
        let v = get_json(&format!("{YAHOO}/{}?{query}", escape(&symbol)))
            .map_err(|e| format!("Yahoo Finance, {symbol}: {e}"))?;
        Ok::<_, String>(v["chart"]["result"][0].clone())
    };
    let (days, minutes) = std::thread::scope(|s| {
        let days = s.spawn(|| of(format!("interval=1d&period1=0&period2={now}")));
        let minutes = of("interval=1m&range=5d".into());
        (days.join().unwrap_or(Err("Yahoo Finance failed".into())), minutes)
    });
    study(&symbol, range, now, &days?, &minutes?)
}

/// All sums are done here, so a model cannot get them wrong.
fn study(symbol: &str, range: &str, now: i64, daily: &Value, minute: &Value) -> Result<Found, String> {
    let (days, minutes) = (bars(daily), bars(minute));
    let meta = &minute["meta"];
    let (Some(newest), Some(today)) = (minutes.last(), days.last()) else {
        return Err(format!("Yahoo Finance has no prices for {symbol}"));
    };
    let price = meta["regularMarketPrice"].as_f64().unwrap_or(newest.close);
    let offset = meta["gmtoffset"].as_i64().unwrap_or(0);
    let day = |t: i64| date(t + offset);
    let session: Vec<Bar> = (minutes.iter().copied())
        .filter(|b| day(b.at) == day(newest.at))
        .collect();
    let since = |seconds: i64| -> Vec<Bar> {
        (session.iter().copied())
            .filter(|b| b.at > newest.at - seconds)
            .collect()
    };
    let clock = |t: i64| {
        let s = (t + offset).rem_euclid(86_400);
        format!("{} {:02}:{:02}", day(t), s / 3600, s % 3600 / 60)
    };
    let regular = &meta["currentTradingPeriod"]["regular"];
    let open = regular["start"].as_i64().is_some_and(|s| s <= now) && regular["end"].as_i64().is_some_and(|e| now < e);

    let unit = meta["currency"].as_str().unwrap_or("");
    let digits = if price.abs() < 1.0 { 5 } else { 2 };
    let money = |v: f64| format!("{v:.digits$}");
    let change = |from: f64| format!("{:+.2}%", (price / from - 1.0) * 100.0);
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut row = |k: &str, v: String| rows.push((k.into(), v));
    row("Average, last 5 minutes", money(mean(&since(300))));
    row("Average, last hour", money(mean(&since(3600))));
    row("Average, last trading day", money(mean(&session)));
    for n in [20, 50, 200] {
        if let Some(a) = average(&days, n, 0) {
            row(
                &format!("Average, last {n} trading days"),
                format!("{} (price is {} from it)", money(a), change(a)),
            );
        }
    }
    let high = |b: &[Bar]| b.iter().copied().max_by(|a, b| a.high.total_cmp(&b.high));
    let low = |b: &[Bar]| b.iter().copied().min_by(|a, b| a.low.total_cmp(&b.low));
    if let (Some(h), Some(l)) = (high(&days), low(&days)) {
        row(
            "All-time high",
            format!("{} on {} (now {})", money(h.high), day(h.at), change(h.high)),
        );
        row("All-time low", format!("{} on {}", money(l.low), day(l.at)));
    }
    for (name, n) in [("20 trading days", 20), ("52 weeks", 252)] {
        if let (Some(h), Some(l)) = (high(last(&days, n)), low(last(&days, n))) {
            row(
                &format!("Range, {name}"),
                format!("{} to {}", money(l.low), money(h.high)),
            );
        }
    }
    for (name, n) in [
        ("day", 1),
        ("5 trading days", 5),
        ("20 trading days", 20),
        ("year", 252),
    ] {
        if let Some(b) = days.len().checked_sub(n + 1).map(|i| days[i]) {
            row(&format!("Change, last {name}"), change(b.close));
        }
    }
    let moves: Vec<f64> = (last(&days, 21).windows(2))
        .map(|w| (w[1].close / w[0].close - 1.0).abs() * 100.0)
        .collect();
    if !moves.is_empty() {
        row(
            "Typical move in a day",
            format!("{:.2}% (20 days)", moves.iter().sum::<f64>() / moves.len() as f64),
        );
    }
    let hour = since(3600);
    let trends = [
        (
            "Trend, last hour",
            trend(price, Some(mean(&hour)), hour.first().map(|b| b.close)),
        ),
        (
            "Trend, weeks",
            trend(price, average(&days, 20, 0), average(&days, 20, 5)),
        ),
        (
            "Trend, long",
            trend(price, average(&days, 200, 0), average(&days, 200, 20)),
        ),
    ];
    for (k, v) in trends {
        row(k, v.into());
    }

    let name = meta["longName"].as_str().unwrap_or(symbol);
    let state = if open { "market open" } else { "market closed" };
    let zone = meta["exchangeTimezoneName"].as_str().unwrap_or("UTC");
    let at = format!(
        "{} {zone}, {state}",
        clock(meta["regularMarketTime"].as_i64().unwrap_or(newest.at))
    );
    let list: String = rows.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
    let text = format!(
        "{symbol}, {name}: {} {unit} at {at}. Data from {}.\n{list}\
         Averages are of closing prices, not counting dividends. For weeks and long, the trend is up when the price is \
         above its 20 or 200 day average and that average is rising, down when both are the other way round.",
        money(price),
        day(days[0].at),
    );
    let line = |b: &[Bar]| -> Vec<Value> { b.iter().map(|b| json!([b.at, b.close])).collect() };
    let mut history = line(&days);
    if let Some(end) = history.last_mut() {
        *end = json!([today.at, price]);
    }
    let panel = json!({
        "kind": "stock", "title": format!("{symbol}: {} {unit}", money(price)), "note": format!("{name}. {at}"),
        "unit": unit, "digits": digits, "zone": zone, "range": range, "days": history, "minutes": line(&minutes),
        "rows": rows, "source": "Yahoo Finance",
    });
    Ok(Found {
        text,
        panel: Some(panel),
    })
}

fn stats(what: &str) -> Result<Found, String> {
    let v = get_json(&format!("{OWID}/api/search?type=charts&q={}", escape(what)))
        .map_err(|e| format!("Our World in Data: {e}"))?;
    let list: String = (v["results"].as_array().into_iter().flatten().take(10))
        .filter_map(|r| Some(format!("{} : {}\n", r["slug"].as_str()?, r["title"].as_str()?)))
        .collect();
    if list.is_empty() {
        return Err("Our World in Data has nothing on that: use fewer or other words".into());
    }
    Ok(Found {
        text: format!("Statistics found, as id : title. Get the best one with data \"id\" \"place\":\n{list}"),
        panel: None,
    })
}

/// The cells of a CSV line. The files used here have no line breaks inside a cell.
fn cells(line: &str) -> Vec<String> {
    let (mut out, mut cell, mut quoted) = (Vec::new(), String::new(), false);
    for c in line.trim_end_matches('\r').chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cell)),
            _ => cell.push(c),
        }
    }
    out.push(cell);
    out
}

fn data(id: &str, place: &str, years: Option<(i64, i64)>) -> Result<Found, String> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("use an id from stats".into());
    }
    let (csv, about) = std::thread::scope(|s| {
        let about = s.spawn(|| get_json(&format!("{OWID}/grapher/{id}.metadata.json")));
        let csv = get(&format!("{OWID}/grapher/{id}.csv?csvType=full"));
        (csv, about.join().unwrap_or(Err("failed".into())))
    });
    let say = |e| format!("Our World in Data, {id}: {e}");
    table(id, place, years, &csv.map_err(say)?, &about.map_err(say)?)
}

fn table(id: &str, place: &str, years: Option<(i64, i64)>, csv: &str, about: &Value) -> Result<Found, String> {
    let mut lines = csv.lines();
    let head = cells(lines.next().unwrap_or_default());
    if head.get(2).is_none_or(|h| h != "Year") {
        return Err("this one is not a table by year: choose another id".into());
    }
    let unit_of = |name: &str| {
        let c = &about["columns"][name];
        let s = |k: &str| c[k].as_str().filter(|u| !u.is_empty());
        s("shortUnit").or(s("unit")).unwrap_or_default().to_string()
    };
    let mine: Vec<Vec<String>> = (lines.map(cells))
        .filter(|r| r.len() == head.len() && [&r[0], &r[1]].iter().any(|n| n.eq_ignore_ascii_case(place)))
        .filter(|r| {
            r[2].parse()
                .is_ok_and(|y: i64| years.is_none_or(|(a, b)| (a..=b).contains(&y)))
        })
        .collect();
    if mine.is_empty() {
        return Err(format!(
            "no numbers for {place:?} in those years: write the country in full, or World"
        ));
    }
    let number = |r: &[String], i: usize| r[i].parse::<f64>().ok().filter(|v| v.is_finite());
    let mut used: Vec<usize> = (3..head.len())
        .filter(|i| mine.iter().filter(|r| number(r, *i).is_some()).count() > 1)
        .collect();
    let Some(first) = used.first() else {
        return Err("no numbers over time there: choose another id".into());
    };
    // One axis: only what is measured in the same unit.
    let unit = unit_of(&head[*first]);
    used.retain(|i| unit_of(&head[*i]) == unit);
    used.truncate(MAX_SERIES);

    let show = |v: f64| {
        let n = format!("{} {unit}", short(v));
        if unit != "cm" {
            return n.trim().to_string();
        }
        let inches = (v / 2.54 * 10.0).round() / 10.0;
        format!("{n} ({} ft {:.1} in)", (inches / 12.0).floor(), inches % 12.0)
    };
    let mut text = String::new();
    let mut series = Vec::new();
    for i in used {
        let points: Vec<(i64, f64)> = (mine.iter())
            .filter_map(|r| Some((r[2].parse().ok()?, number(r, i)?)))
            .collect();
        let (a, b) = (points[0], points[points.len() - 1]);
        let by = |x: &&(i64, f64), y: &&(i64, f64)| x.1.total_cmp(&y.1);
        let low = points.iter().min_by(by).unwrap_or(&a);
        let high = points.iter().max_by(by).unwrap_or(&a);
        let sign = if b.1 >= a.1 { "+" } else { "-" };
        text.push_str(&format!(
            "{}: {} in {}, {} in {}, a change of {sign}{}. Lowest {} in {}, highest {} in {}.\n",
            head[i],
            show(a.1),
            a.0,
            show(b.1),
            b.0,
            format!("{} {unit}", short((b.1 - a.1).abs())).trim_end(),
            show(low.1),
            low.0,
            show(high.1),
            high.0,
        ));
        series.push(json!({ "name": head[i], "points": points }));
    }
    let title = about["chart"]["title"].as_str().unwrap_or(id);
    let note = about["chart"]["subtitle"].as_str().unwrap_or_default();
    let from = about["chart"]["citation"].as_str().unwrap_or_default();
    let place = &mine[0][0];
    let source = format!("{from}, through Our World in Data");
    Ok(Found {
        text: format!("{title}, {place}. {note}\n{text}Source: {source}."),
        panel: Some(json!({
            "kind": "line", "title": format!("{title}, {place}"), "note": note, "unit": unit, "series": series,
            "source": source,
        })),
    })
}

/// At most two digits behind the point.
fn short(v: f64) -> String {
    ((v * 100.0).round() / 100.0).to_string()
}

/// The numbers in a text, without the commas in thousands.
fn numbers(text: &str) -> Vec<f64> {
    (text.replace(',', "").split(|c: char| !c.is_ascii_digit() && c != '.'))
        .filter_map(|w| w.trim_matches('.').parse().ok())
        .collect()
}

/// A chart of numbers the model read on the screen.
fn chart(spec: &str, seen: &str) -> Result<Found, String> {
    if spec == "close" {
        return Ok(Found {
            text: "The chart is closed.".into(),
            panel: Some(Value::Null),
        });
    }
    if let "left" | "right" = spec {
        return Ok(Found {
            text: format!("The chart is on the {spec}."),
            panel: Some(json!({ "side": spec })),
        });
    }
    let example = r#"write it on one line: chart {"title":"Rent","kind":"bar","unit":"$","x":["2024","2025"],"series":[{"name":"Rent","values":[900,950]}]}"#;
    let v: Value = serde_json::from_str(spec).map_err(|e| format!("{e}; {example}"))?;
    let label = |v: &Value| v.as_str().map(String::from).or_else(|| Some(v.as_f64()?.to_string()));
    let x: Vec<String> = (v["x"].as_array().ok_or(example)?.iter())
        .map(|l| label(l).ok_or(example.to_string()))
        .collect::<Result<_, _>>()?;
    let given = v["series"].as_array().ok_or(example)?;
    if !(1..=MAX_POINTS).contains(&x.len()) || !(1..=MAX_SERIES).contains(&given.len()) {
        return Err(format!("1 to {MAX_POINTS} points and 1 to {MAX_SERIES} series"));
    }
    let known = numbers(seen);
    let (mut series, mut unread) = (Vec::new(), 0);
    for s in given {
        let values: Vec<f64> = (s["values"].as_array().ok_or(example)?.iter())
            .map(|n| n.as_f64().ok_or("every value must be a number".to_string()))
            .collect::<Result<_, _>>()?;
        if values.len() != x.len() {
            return Err(format!("{} names in x, but {} values", x.len(), values.len()));
        }
        unread += (values.iter())
            .filter(|n| !known.iter().any(|k| (k - n.abs()).abs() < 1e-9))
            .count();
        let points: Vec<Value> = x.iter().zip(&values).map(|(x, y)| json!([x, y])).collect();
        series.push(json!({ "name": label(&s["name"]).unwrap_or_default(), "points": points }));
    }
    let source = if unread == 0 {
        "Numbers from the text on your screen"
    } else {
        "Read from your screen by the AI. Check important numbers"
    };
    Ok(Found {
        text: format!(
            "The chart is shown. {unread} of its {} numbers are not in the text you got from read.",
            x.len() * given.len()
        ),
        panel: Some(json!({
            "kind": if v["kind"] == "bar" { "bar" } else { "line" },
            "title": label(&v["title"]).unwrap_or_default(), "note": "",
            "unit": label(&v["unit"]).unwrap_or_default(), "series": series, "source": source,
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    fn prices(from: i64, step: i64, close: &[f64]) -> Value {
        let times: Vec<i64> = (0..close.len() as i64).map(|i| from + i * step).collect();
        let by = |d: f64| close.iter().map(|c| c + d).collect::<Vec<f64>>();
        json!({ "timestamp": times,
            "indicators": { "quote": [{ "close": close, "high": by(1.0), "low": by(-1.0) }] },
            "meta": { "currency": "USD", "regularMarketPrice": close.last(), "longName": "Test", "gmtoffset": -18000 } })
    }

    #[test]
    fn dates() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(date(1_798_135_200), "2026-12-24");
        assert_eq!(date(-1), "1969-12-31");
    }

    #[test]
    fn a_stock_is_studied_by_leap_and_not_by_the_model() {
        // 300 days: up by one each day. The last day has 100 minutes, up by 0.01 each.
        let close: Vec<f64> = (1..=300).map(f64::from).collect();
        let start = 15 * 3600;
        let minute: Vec<f64> = (0..100).map(|i| 299.01 + f64::from(i) * 0.01).collect();
        let f = study(
            "T",
            "1y",
            0,
            &prices(start, DAY, &close),
            &prices(start + 299 * DAY, 60, &minute),
        )
        .unwrap();
        for part in [
            "T, Test: 300.00 USD",
            "Average, last 5 minutes: 299.98",
            "Average, last hour: 299.7",
            "Average, last 20 trading days: 290.50 (price is +3.27% from it)",
            "Average, last 200 trading days: 200.50",
            "All-time high: 301.00 on 1970-10-27",
            "All-time low: 0.00 on 1970-01-01",
            "Change, last 20 trading days: +7.14%",
            "Trend, last hour: up",
            "Trend, weeks: up",
            "Trend, long: up",
            "market closed",
        ] {
            assert!(f.text.contains(part), "{part}\n{}", f.text);
        }
        let panel = f.panel.unwrap();
        assert_eq!(
            (panel["range"].as_str(), panel["days"][299][1].as_f64()),
            (Some("1y"), Some(300.0))
        );
    }

    #[test]
    fn a_new_stock_and_holes_in_the_prices() {
        let mut day = prices(0, DAY, &[5.0, 6.0, 4.0]);
        day["indicators"]["quote"][0]["close"][1] = Value::Null;
        let f = study("N", "20d", 0, &day, &prices(2 * DAY, 60, &[4.0])).unwrap();
        assert!(
            f.text.contains("Trend, weeks: too little history") && !f.text.contains("NaN"),
            "{}",
            f.text
        );
        assert!(study("N", "20d", 0, &Value::Null, &Value::Null).is_err());
    }

    #[test]
    fn men_and_women_come_from_one_table() {
        let csv = "Entity,Code,Year,Men (cm),Women (cm),Population,Region\n\
            United States,USA,1896,171.07927,158.51492,70,\"America, North\"\n\
            United States,USA,1996,177.1304,163.53813,265,\"America, North\"\n\
            Zimbabwe,ZWE,1996,168.5,158.2,11,Africa\n";
        let cm = json!({ "shortUnit": "cm" });
        let about = json!({ "chart": { "title": "Height", "subtitle": "By birth year.", "citation": "NCD" },
            "columns": { "Men (cm)": cm, "Women (cm)": cm, "Population": { "unit": "people" } } });
        let f = table("h", "usa", None, csv, &about).unwrap();
        let men = "Men (cm): 171.08 cm (5 ft 7.4 in) in 1896, 177.13 cm (5 ft 9.7 in) in 1996, a change of +6.05 cm.";
        assert!(f.text.contains(men), "{}", f.text);
        let panel = f.panel.unwrap();
        assert_eq!(
            panel["series"].as_array().unwrap().len(),
            2,
            "people are not on the same axis"
        );
        assert!(table("h", "Atlantis", None, csv, &about).is_err());
        assert!(table("h", "USA", Some((1996, 1996)), csv, &about).is_err());
    }

    #[test]
    fn a_chart_says_whether_its_numbers_were_read() {
        let line = r#"chart {"title":"Sales","kind":"bar","unit":"$","x":["Q1","Q2"],"series":[{"name":"2026","values":[1200,-3.5]}]}"#;
        let read = run(line, "Q1 $1,200 and Q2 (3.5)").unwrap();
        assert!(read.text.contains(" 0 of its 2 numbers"), "{}", read.text);
        let guessed = run(line, "Q1 $1,200").unwrap();
        assert!(guessed.panel.unwrap()["source"].as_str().unwrap().contains("Check"));
        assert_eq!(run("chart close", "").unwrap().panel, Some(Value::Null));
        for bad in [
            "chart sales",
            r#"chart {"x":["a"],"series":[{"name":"b","values":[1,2]}]}"#,
            r#"chart {"x":[],"series":[]}"#,
        ] {
            assert!(run(bad, "").is_err(), "{bad}");
        }
    }

    #[test]
    fn only_a_symbol_or_an_id_gets_into_an_address() {
        assert_eq!(words(r#""a b" 1 2"#), ["a b", "1", "2"]);
        assert_eq!(escape("a b&c=/"), "a%20b%26c%3D%2F");
        for bad in [
            r#"stock "../../x?y""#,
            r#"stock "..""#,
            r#"stock "QQQ" 3w"#,
            "stock",
            r#"data "../x" "World""#,
            r#"data "x""#,
        ] {
            assert!(run(bad, "").is_err(), "{bad}");
        }
        assert!(is_line("stock \"QQQ\"") && !is_line("stocks"));
    }

    #[test]
    fn a_company_is_looked_up_and_a_symbol_is_not() {
        for symbol in ["QQQ", "BTC-USD", "^GSPC", "BRK.B"] {
            assert!(is_symbol(symbol), "{symbol}");
        }
        for name in ["Anthropic", "nvidia", "Berkshire Hathaway", "S AND P 500", ""] {
            assert!(!is_symbol(name), "{name}");
        }
        let v = json!({"quotes": [{"name": "a page"}, {"symbol": "ANT"}, {"symbol": "ANTD"}]});
        assert_eq!(best(&v), Some("ANT"));
        assert_eq!(best(&json!({})), None);
    }

    /// The real sources: `cargo test -p plexar-leap --lib real_numbers -- --ignored --nocapture`
    #[test]
    #[ignore = "uses the internet"]
    fn real_numbers() {
        for line in [
            r#"stock "QQQ" 1d"#,
            r#"stock "Anthropic""#,
            r#"stats "height men women""#,
            r#"data "mean-height-males-vs-females" "United States""#,
        ] {
            let f = run(line, "").unwrap();
            println!("{line}\n{}\n", f.text);
            if let (Ok(dir), Some(p)) = (std::env::var("LEAP_PANELS"), f.panel) {
                let name = line.split(' ').next().unwrap();
                std::fs::write(format!("{dir}/{name}.json"), p.to_string()).unwrap();
            }
        }
    }
}
