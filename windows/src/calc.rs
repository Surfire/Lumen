//! Inline arithmetic expression evaluator, unit converter, and currency converter.
//!
//! Delegates all pure parsing, unit conversion, and 31-currency exchange logic to
//! the single-source-of-truth [`lumen_domain::calc`] crate.

pub use lumen_domain::calc::{
    CalcOptions, CalcResult, evaluate, evaluate_with_options, evaluate_with_rates,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::currency::CurrencyRateSnapshot;

    #[test]
    fn arithmetic_precedence_unicode_and_formatting() {
        let res = evaluate("1 + 2 * 3 - (4 / 2)^2").unwrap();
        assert_eq!(res.display, "3");
        assert_eq!(res.copy_value, "3");

        let unicode = evaluate("１２ × （３＋４） ÷ ２ − ５").unwrap();
        assert_eq!(unicode.display, "37");

        let grouped = evaluate("1,000 * 2.5").unwrap();
        assert_eq!(grouped.display, "2,500");
        assert_eq!(grouped.copy_value, "2500");

        let float_clean = evaluate("0.1 + 0.2").unwrap();
        assert_eq!(float_clean.display, "0.3");
        assert_eq!(float_clean.copy_value, "0.3");

        let percent = evaluate("200 * 15%").unwrap();
        assert_eq!(percent.display, "30");

        let standalone_pct = evaluate("50%").unwrap();
        assert_eq!(standalone_pct.display, "0.5");

        let unary = evaluate("-5 + +12").unwrap();
        assert_eq!(unary.display, "7");

        let explicit = evaluate("=42").unwrap();
        assert_eq!(explicit.display, "42");
    }

    #[test]
    fn rejects_plain_numbers_dates_division_by_zero_and_overflow() {
        assert!(evaluate("").is_none());
        assert!(evaluate("42").is_none());
        assert!(evaluate("-42").is_none());
        assert!(evaluate("2026-12-02").is_none());
        // Explicit `=` still evaluates hyphenated math.
        let explicit_date = evaluate("=2026-12-02").unwrap();
        assert_eq!(explicit_date.display, "2,012");
        assert_eq!(explicit_date.copy_value, "2012");
        assert!(evaluate("1 / 0").is_none());
        assert!(evaluate("10^400").is_none());
        assert!(evaluate("12,34 + 1").is_none());
        assert!(evaluate("1 + 2 foo").is_none());
        assert!(evaluate(&"1+".repeat(70)).is_none());
    }

    #[test]
    fn converts_length_mass_volume_time_and_temperature() {
        assert_eq!(evaluate("5 km to m").unwrap().display, "5,000 m");
        assert_eq!(evaluate("5公里转成米").unwrap().display, "5,000 m");
        assert_eq!(evaluate("1 千米 到 厘米").unwrap().display, "100,000 cm");
        assert_eq!(evaluate("10 in to cm").unwrap().display, "25.4 cm");
        assert_eq!(evaluate("100 cm in m").unwrap().display, "1 m");
        assert_eq!(evaluate("100毫米转换为米").unwrap().display, "0.1 m");
        assert_eq!(evaluate("1 mi to ft").unwrap().display, "5,280 ft");

        assert_eq!(evaluate("2 kg to g").unwrap().display, "2,000 g");
        assert_eq!(evaluate("1 公斤 到 毫克").unwrap().display, "1,000,000 mg");
        assert_eq!(evaluate("16 oz to lb").unwrap().display, "1 lb");
        assert_eq!(evaluate("1 磅 转成 盎司").unwrap().display, "16 oz");

        assert_eq!(evaluate("2.5 L to mL").unwrap().display, "2,500 mL");
        assert_eq!(
            evaluate("1 美制加仑 到 升").unwrap().display,
            "3.785411784 L"
        );
        assert_eq!(evaluate("1 gal in mL").unwrap().display, "3,785.411784 mL");

        assert_eq!(evaluate("2 h to min").unwrap().display, "120 min");
        assert_eq!(evaluate("3 分钟 到 秒").unwrap().display, "180 s");

        assert_eq!(evaluate("100 C to F").unwrap().display, "212 °F");
        assert_eq!(evaluate("32°F到°C").unwrap().display, "0 °C");
        assert_eq!(evaluate("-40 C to F").unwrap().display, "-40 °F");
        assert_eq!(evaluate("0 K to C").unwrap().display, "-273.15 °C");
        assert_eq!(
            evaluate("273.15开尔文转换为摄氏度").unwrap().display,
            "0 °C"
        );

        // Incompatible dimensions must return None.
        assert!(evaluate("10 km to kg").is_none());
        assert!(evaluate("100 C to min").is_none());
        assert!(evaluate("10 unknown to m").is_none());
    }

    #[test]
    fn converts_currencies_with_symbols_chinese_aliases_and_defaults() {
        let usd_cny = evaluate("$100 to cny").expect("$100 to cny");
        assert_eq!(usd_cny.display, "724.00 CNY");
        assert_eq!(usd_cny.copy_value, "724.00");
        assert!(
            usd_cny
                .detail
                .as_deref()
                .unwrap()
                .contains("1 USD = 7.24 CNY")
        );

        let usd_in_cny = evaluate("100 usd in cny").expect("100 usd in cny");
        assert_eq!(usd_in_cny.display, "724.00 CNY");

        let rmb_usd = evaluate("500 rmb to usd").expect("500 rmb to usd");
        assert_eq!(rmb_usd.display, "69.06 USD");
        assert_eq!(rmb_usd.copy_value, "69.06");

        let jpy_cny = evaluate("1000日元 转 人民币").expect("1000日元 转 人民币");
        assert_eq!(jpy_cny.display, "46.86 CNY");

        let bare_usd = evaluate("100 usd").expect("100 usd defaults to CNY");
        assert_eq!(bare_usd.display, "724.00 CNY");

        let bare_cny = evaluate("724 cny").expect("724 cny defaults to USD");
        assert_eq!(bare_cny.display, "100.00 USD");

        let eur_arrow = evaluate("€50 -> cny").expect("€50 -> cny");
        assert_eq!(eur_arrow.display, "381.05 CNY");

        // All 31 currencies resolve cleanly with custom live snapshots.
        let mut custom = CurrencyRateSnapshot::fallback();
        custom.is_fallback = false;
        custom.updated_date = "2026-12-02".to_string();
        custom.rates.insert("CNY".to_string(), 7.0);
        let live = evaluate_with_rates("100 usd to cny", &custom).expect("live rate");
        assert_eq!(live.display, "700.00 CNY");
        assert!(live.detail.as_deref().unwrap().ends_with("2026-12-02"));

        for code in custom.rates.keys() {
            let target = if code == "CNY" { "USD" } else { "CNY" };
            let query = format!("100 {code} to {target}");
            assert!(
                evaluate_with_rates(&query, &custom).is_some(),
                "currency query failed for {code}"
            );
        }

        assert!(evaluate("100 usd to").is_none());
        assert!(evaluate("100 foo to usd").is_none());
    }
}
