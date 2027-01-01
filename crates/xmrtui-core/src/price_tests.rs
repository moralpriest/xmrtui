use super::*;

#[test]
fn retry_after_header_is_seconds_and_zero_is_ignored() {
    assert_eq!(
        parse_retry_after(Some("120")),
        Some(Duration::from_secs(120))
    );
    assert_eq!(
        parse_retry_after(Some(" 45 ")),
        Some(Duration::from_secs(45))
    );
    assert_eq!(parse_retry_after(Some("0")), None);
    assert_eq!(
        parse_retry_after(Some("Wed, 21 Oct 2015 07:28:00 GMT")),
        None
    );
    assert_eq!(parse_retry_after(None), None);
}

#[test]
fn a_quote_is_read_out_of_the_answer() {
    let body = r#"{"monero":{"usd":123.4,"eur":110.2}}"#;
    assert_eq!(parse(body, "usd").unwrap(), 123.4);
    assert_eq!(parse(body, "eur").unwrap(), 110.2);
    assert!(parse(body, "gbp").is_err(), "no invented currency");
    assert!(parse(r#"{"monero":{"usd":0}}"#, "usd").is_err(), "zero");
    assert!(parse("not json", "usd").is_err());
    assert_eq!(currency("USD"), Some("usd"));
    assert_eq!(currency("Cad"), Some("cad"), "a code in any case");
    assert_eq!(currency("canadian dollar"), Some("cad"), "or by name");
    assert_eq!(currency("dogecoin"), None);
}

/// Every row is reachable and correctly spelled, and the dollar family
/// does not all print `$`: a CAD rate labelled `$` is a wrong number
/// with a confident sign in front of it.
#[test]
fn each_currency_prints_its_own_prefix() {
    let p = |c: &str| Price {
        currency: c.to_string(),
        per_xmr: 123.4,
        at: 0,
    };
    assert_eq!(p("usd").label(0), "1 XMR ≈ $123.40");
    assert_eq!(p("cad").label(0), "1 XMR ≈ CA$123.40");
    // A code prefix keeps a space: `CHF123.40` reads as one word.
    assert_eq!(p("chf").label(0), "1 XMR ≈ CHF 123.40");
    assert_eq!(name("cad"), "Canadian dollar");
    let mut seen = std::collections::HashSet::new();
    for (code, sym, named) in CURRENCIES {
        assert_eq!(currency(code), Some(*code), "{code} is not accepted");
        assert!(!sym.is_empty(), "{code} has no prefix");
        assert!(!named.is_empty(), "{code} has no name");
        assert!(seen.insert(*code), "{code} is listed twice");
    }
}

/// Fresh quotes are just the number; an old one carries its age so
/// nobody trades on a rate fetched an hour ago.
#[test]
fn an_old_quote_says_how_old_it_is() {
    let p = Price {
        currency: "usd".to_string(),
        per_xmr: 123.4,
        at: 1_000,
    };
    assert_eq!(p.label(1_000), "1 XMR ≈ $123.40");
    assert_eq!(p.label(1_000 + STALE_AFTER - 1), "1 XMR ≈ $123.40");
    assert_eq!(p.label(1_000 + STALE_AFTER), "1 XMR ≈ $123.40 (15m)");
    assert_eq!(p.label(1_000 + 3_600), "1 XMR ≈ $123.40 (1h)");
    assert_eq!(
        Price {
            currency: "eur".to_string(),
            per_xmr: 110.2,
            at: 0
        }
        .label(2 * 86_400),
        "1 XMR ≈ €110.20 (2d)"
    );
}

/// The hero balance is priced at the same rate as the title, so the
/// two can never disagree; and both say when the rate is old.
#[test]
fn a_balance_is_worth_what_the_rate_says() {
    let p = Price {
        currency: "usd".to_string(),
        per_xmr: 100.0,
        at: 1_000,
    };
    assert_eq!(p.amount_label(PICO, 1_000), "≈ $100.00");
    assert_eq!(p.amount_label(0, 1_000), "≈ $0.00");
    // 12.345678 XMR at $100 is $1,234.56, grouped and rounded once.
    assert_eq!(p.amount_label(12_345_678_000_000, 1_000), "≈ $1,234.57");
    assert_eq!(p.amount_label(PICO, 1_000 + STALE_AFTER), "≈ $100.00 (15m)");
    // A row figure carries no `≈` and no age: the card head is where
    // the quote is described, and a suffix on every row is noise.
    assert_eq!(p.value(PICO), "$100.00");
    assert_eq!(p.value(500_000_000_000), "$50.00");
    assert_eq!(
        Price {
            currency: "cad".to_string(),
            per_xmr: 100.0,
            at: 0
        }
        .value(1_500_000_000_000),
        "CA$150.00"
    );
    assert_eq!(money(0.0), "0.00");
}

/// A typed fiat amount converts at the quote; a plain number is
/// XMR untouched; anything ambiguous is refused rather than
/// guessed — `$50` read as 50 XMR is the expensive typo this
/// exists to prevent.
#[test]
fn a_fiat_amount_converts_at_the_quote() {
    let p = Price {
        currency: "usd".to_string(),
        per_xmr: 100.0,
        at: 1_000,
    };
    assert_eq!(p.parse_amount("0.5").unwrap(), 500_000_000_000);
    assert_eq!(p.parse_amount("$50").unwrap(), 500_000_000_000);
    assert_eq!(p.parse_amount("$ 50").unwrap(), 500_000_000_000);
    assert_eq!(p.parse_amount("50 USD").unwrap(), 500_000_000_000);
    assert_eq!(p.parse_amount("10 us").unwrap(), 100_000_000_000);
    assert_eq!(p.parse_amount("10us").unwrap(), 100_000_000_000);
    assert_eq!(detect_currency("10 us"), Some("usd"));
    assert_eq!(detect_currency("10 cad"), Some("cad"));
    assert!(Price::looks_fiat("10 us"));
    assert_eq!(p.parse_amount("50usd").unwrap(), 500_000_000_000);
    assert_eq!(p.parse_amount("$1,250.50").unwrap(), 12_505_000_000_000);
    // A foreign symbol against a USD quote is not a USD amount.
    assert!(p.parse_amount("€50").is_err());
    assert!(p.parse_amount("$0").is_err());
    assert!(Price::looks_fiat("$50"));
    assert!(Price::looks_fiat("50 EUR"));
    assert!(!Price::looks_fiat("0.5"));
    assert!(!Price::looks_fiat(""));
    // The code-keyed prefix keeps its own space when printed.
    let chf = Price {
        currency: "chf".to_string(),
        per_xmr: 110.0,
        at: 0,
    };
    assert!(chf.parse_amount("CHF 110").is_ok());
    assert!(chf.parse_amount("110 chf").is_ok());
}

#[test]
fn pyg_brl_and_ars_lookup_by_code_name_and_case() {
    for (code, named) in [
        ("pyg", "Paraguayan guarani"),
        ("brl", "Brazilian real"),
        ("ars", "Argentine peso"),
    ] {
        assert_eq!(currency(code), Some(code));
        assert_eq!(currency(&code.to_uppercase()), Some(code));
        assert_eq!(currency(named), Some(code));
        assert_eq!(currency(&named.to_uppercase()), Some(code));
    }
    assert_eq!(currency("PyG"), Some("pyg"));
    assert_eq!(currency("BRL"), Some("brl"));
    assert_eq!(currency("ArS"), Some("ars"));

    let p = |c: &str| Price {
        currency: c.to_string(),
        per_xmr: 123.4,
        at: 0,
    };
    assert_eq!(p("pyg").label(0), "1 XMR ≈ ₲123.40");
    assert_eq!(p("brl").label(0), "1 XMR ≈ R$123.40");
    assert_eq!(p("ars").label(0), "1 XMR ≈ AR$123.40");
}

#[test]
fn pyg_brl_and_ars_amounts_parse_and_are_detected() {
    let p = |c: &str| Price {
        currency: c.to_string(),
        per_xmr: 100.0,
        at: 0,
    };
    let pyg = p("pyg");
    assert_eq!(pyg.parse_amount("₲50").unwrap(), 500_000_000_000);
    assert_eq!(pyg.parse_amount("₲ 50").unwrap(), 500_000_000_000);
    assert_eq!(pyg.parse_amount("50 PYG").unwrap(), 500_000_000_000);
    assert_eq!(pyg.parse_amount("PYG 50").unwrap(), 500_000_000_000);
    assert_eq!(detect_currency("₲50"), Some("pyg"));
    assert_eq!(detect_currency("50 PYG"), Some("pyg"));
    assert!(Price::looks_fiat("₲50"));
    assert!(Price::looks_fiat("50 PYG"));

    let brl = p("brl");
    assert_eq!(brl.parse_amount("R$50").unwrap(), 500_000_000_000);
    assert_eq!(brl.parse_amount("50 brl").unwrap(), 500_000_000_000);
    assert_eq!(detect_currency("R$50"), Some("brl"));
    assert_eq!(detect_currency("50 brl"), Some("brl"));
    assert!(Price::looks_fiat("R$50"));
    assert!(Price::looks_fiat("50 brl"));

    let ars = p("ars");
    assert_eq!(ars.parse_amount("ARS 50").unwrap(), 500_000_000_000);
    assert_eq!(ars.parse_amount("50 ars").unwrap(), 500_000_000_000);
    assert_eq!(detect_currency("ARS 50"), Some("ars"));
    assert_eq!(detect_currency("50 ars"), Some("ars"));
    assert_eq!(detect_currency("AR$50"), Some("ars"));
    assert!(Price::looks_fiat("ARS 50"));
    assert!(Price::looks_fiat("50 ars"));
}

#[test]
fn every_currency_has_a_symbol_and_shared_ones_need_their_code() {
    for (code, sym, _) in CURRENCIES {
        let p = Price {
            currency: code.to_string(),
            per_xmr: 100.0,
            at: 0,
        };
        let marker = parse_symbol(code);
        let typed = if marker.is_empty() {
            format!("50 {code}")
        } else {
            format!("{marker}50")
        };
        if !marker.is_empty()
            && CURRENCIES
                .iter()
                .filter(|(_, s, _)| s.trim() == sym.trim())
                .count()
                == 1
        {
            assert_eq!(detect_currency(&typed), Some(*code), "{code} via {typed}");
        }
        assert_eq!(
            p.parse_amount(&typed).unwrap(),
            500_000_000_000,
            "{code} via {typed}"
        );
    }
    // Nordic kroner share `kr`; only the code names one of them.
    assert_eq!(detect_currency("kr 50"), None);
    assert_eq!(detect_currency("50 sek"), Some("sek"));
    assert_eq!(detect_currency("50 ISK"), Some("isk"));
    assert_eq!(detect_currency("₨50"), Some("pkr"));
    assert_eq!(detect_currency("৳50"), Some("bdt"));
    assert_eq!(detect_currency("₵50"), Some("ghs"));
    assert_eq!(detect_currency("₴50"), Some("uah"));
    assert_eq!(detect_currency("€50"), Some("eur"));
    assert_eq!(detect_currency("50 cad"), Some("cad"));
    assert_eq!(detect_currency("£50"), Some("gbp"));
    assert_eq!(detect_currency("E£50"), Some("egp"));
    // A bare `R` is display only: it would swallow `Rs50` (rupee)
    // and a plain `r50`.
    assert_eq!(detect_currency("r50"), None);
    assert_eq!(detect_currency("Rs50"), None);
    assert_eq!(detect_currency("R50"), None);
    assert_eq!(detect_currency("50 zar"), Some("zar"));
}

#[test]
fn usd_cross_rates_are_parsed_strictly() {
    let body = r#"{"result":"success","base_code":"USD","rates":{"PYG":6215.443238,"BRL":5.1}}"#;
    assert_eq!(parse_usd_cross(body, "pyg").unwrap(), 6215.443238);
    assert_eq!(parse_usd_cross(body, "PYG").unwrap(), 6215.443238);
    assert_eq!(
        parse_usd_cross(r#"{"rates":{"PYG":6215.0}}"#, "pyg").unwrap(),
        6215.0,
        "result may be absent"
    );
    assert!(
        parse_usd_cross(r#"{"result":"success","rates":{}}"#, "PYG").is_err(),
        "missing rate"
    );
    assert!(
        parse_usd_cross(r#"{"result":"success","rates":{"PYG":0}}"#, "PYG").is_err(),
        "zero rate"
    );
    assert!(
        parse_usd_cross(r#"{"result":"success","rates":{"PYG":-1}}"#, "PYG").is_err(),
        "negative rate"
    );
    assert!(
        parse_usd_cross(r#"{"result":"error","rates":{"PYG":6215.0}}"#, "PYG").is_err(),
        "error result"
    );
    assert!(
        parse_usd_cross(
            r#"{"result":"error","error-type":"unsupported-code"}"#,
            "PYG"
        )
        .is_err(),
        "error without rates"
    );
    assert!(
        parse_usd_cross("not json", "PYG").is_err(),
        "malformed json"
    );
}

#[test]
fn scale_series_crosses_usd_points_and_drops_invalid() {
    let pts = vec![(1000, 200.0), (2000, 350.0), (3000, 0.0), (4000, -5.0)];
    let scaled = scale_series(pts, 6000.0);
    assert_eq!(scaled, vec![(1000, 1_200_000.0), (2000, 2_100_000.0)]);
    assert!(scale_series(vec![(1000, 200.0)], 0.0).is_empty());
    assert!(scale_series(vec![(1000, 200.0)], f64::NAN).is_empty());
}

#[test]
fn fx_and_hist_disk_caches_round_trip() {
    let mut rates = HashMap::new();
    rates.insert("pyg".to_string(), 6215.44);
    rates.insert("cad".to_string(), 1.43);
    rates.insert("inr".to_string(), 92.91);
    let text = render_fx_cache(1_798_000_000, &rates);
    let (at, parsed) = parse_fx_cache(&text).expect("fx cache parses");
    assert_eq!(at, 1_798_000_000);
    assert_eq!(parsed.get("pyg"), Some(&6215.44));
    assert_eq!(parsed.get("cad"), Some(&1.43));
    assert_eq!(parsed.get("inr"), Some(&92.91));

    let series = HistSeries {
        currency: "usd".to_string(),
        from: 1000,
        to: 5000,
        points: vec![(1500, 200.0), (3500, 375.0)],
    };
    let htext = render_hist_cache(&series);
    let hparsed = parse_hist_cache(&htext).expect("hist cache parses");
    assert_eq!(hparsed, series);
}

#[test]
fn all_currencies_resolve_synchronously_once_caches_are_warm() {
    let mut rates = HashMap::new();
    for (i, &(code, _, _)) in CURRENCIES.iter().enumerate() {
        rates.insert(code.to_string(), (i as f64) + 1.5);
    }
    *FX_CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap() = Some(FxTable {
        rates,
        fetched: Instant::now(),
    });
    *USD_HIST_CACHE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap() = Some(HistSeries {
        currency: "usd".to_string(),
        from: 1000,
        to: 5000,
        points: vec![(2000, 300.0), (4000, 375.0)],
    });

    let start = Instant::now();
    for &(code, _, _) in CURRENCIES {
        let s = cached_historical_series(code, 1500, 4500)
            .unwrap_or_else(|| panic!("missing cached series for {code}"));
        assert_eq!(s.currency, code);
        assert_eq!(s.points.len(), 2);
        assert!(s.rate_at(2000).unwrap() > 0.0);
    }
    assert!(
        start.elapsed() < Duration::from_millis(50),
        "51 currency switches took {:?}",
        start.elapsed()
    );
}

#[test]
fn a_history_series_is_read_and_matched_to_a_time() {
    let body = r#"{"prices":[[1704067200000,120.5],[1704153600000,130.0],[1704240000000,125.0]]}"#;
    let pts = parse_range(body).unwrap();
    assert_eq!(pts.len(), 3);
    assert_eq!(pts[0], (1_704_067_200, 120.5));
    let s = HistSeries {
        currency: "usd".to_string(),
        from: 1_704_000_000,
        to: 1_704_300_000,
        points: pts,
    };
    assert_eq!(s.rate_at(1_704_067_200 + 60), Some(120.5), "nearest point");
    assert_eq!(s.rate_at(1_704_153_600), Some(130.0));
    assert_eq!(s.rate_at(0), None, "no time, no price");
    assert_eq!(s.rate_at(1_704_067_200 + 5 * 86_400), None, "too far away");
    assert!(s.covers("usd", 1_704_100_000, 1_704_200_000));
    assert!(
        !s.covers("eur", 1_704_100_000, 1_704_200_000),
        "other currency"
    );
    assert!(
        !s.covers("usd", 1_703_000_000, 1_704_200_000),
        "range not covered"
    );
    assert!(
        parse_range(r#"{"prices":[]}"#).is_err(),
        "empty is an error"
    );
    assert!(parse_range("not json").is_err());
    let skipped = parse_range(r#"{"prices":[[1704067200000,0],[1704153600000,5]]}"#).unwrap();
    assert_eq!(
        skipped,
        vec![(1_704_153_600, 5.0)],
        "zero rates are dropped"
    );
}

#[test]
fn kraken_fallback_answers_are_read_and_range_filtered() {
    assert_eq!(kraken_pair("xmr", "USD"), Some("XMRUSD"));
    assert_eq!(kraken_pair("xmr", "eur"), Some("XMREUR"));
    assert_eq!(kraken_pair("xmr", "cad"), None);
    assert_eq!(kraken_pair("btc", "usd"), None);

    let ticker =
        r#"{"error":[],"result":{"XXMRZUSD":{"a":["355","1","1"],"c":["354.62","0.013"]}}}"#;
    assert_eq!(parse_kraken_ticker(ticker).unwrap(), 354.62);
    assert!(parse_kraken_ticker(r#"{"error":["EQuery:Unknown asset pair"],"result":{}}"#).is_err());

    let ohlc = r#"{"error":[],"result":{"XXMRZUSD":[[1704153600,"1","1","1","130.0","1","1","1"],[1704067200,"1","1","1","120.0","1","1","1"],[1704240000,"1","1","1","140.0","1","1","1"]],"last":1704240000}}"#;
    assert_eq!(
        parse_kraken_ohlc(ohlc, 1_704_067_200, 1_704_153_600).unwrap(),
        vec![(1_704_067_200, 120.0), (1_704_153_600, 130.0)]
    );
}

#[test]
fn cached_quotes_round_trip_and_skip_bad_rows() {
    let rows = vec![
        Price {
            currency: "usd".to_string(),
            per_xmr: 354.61,
            at: 1_700_000_000,
        },
        Price {
            currency: "cad".to_string(),
            per_xmr: 480.25,
            at: 1_700_000_005,
        },
    ];
    let text = render_cached(&rows);
    let parsed = parse_cached(&text);
    assert_eq!(parsed, rows);
    let dirty =
        format!("{text}eur\t110.2\tbad\nchf\t0\t12\nnot a row\ngbp\t-1\t12\njpy\tNaN\t12\n");
    assert_eq!(parse_cached(&dirty), rows, "bad cache rows are skipped");
    assert!(parse_cached("").is_empty());
}

#[test]
fn legacy_money_cases_still_hold() {
    assert_eq!(money(0.0), "0.00");
    // Grouping runs after rounding, so a carry across the boundary
    // still gets its comma.
    assert_eq!(money(999.999), "1,000.00");
    assert_eq!(money(1_000_000.0), "1,000,000.00");
    assert_eq!(money(-100.0), "-100.00");
    assert_eq!(money(-1_000.0), "-1,000.00");
    assert_eq!(money(-0.5), "-0.50");
    assert_eq!(money(-1_234_567.89), "-1,234,567.89");
}

#[test]
fn parse_amount_rejects_invalid_quote_rates() {
    for bad in [0.0, -50.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let p = Price {
            currency: "usd".to_string(),
            per_xmr: bad,
            at: 1_000,
        };
        assert!(
            p.parse_amount("$50").is_err(),
            "expected invalid rate {bad} to fail"
        );
    }
}
