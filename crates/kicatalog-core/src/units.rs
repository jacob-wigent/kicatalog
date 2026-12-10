//! Units for numeric part parameters: parsing what people type ("4k7", "100nF") into base
//! units, and formatting base values back into readable text ("4.7k", "100nF").

/// A unit known to the registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unit {
    /// Name used in `registry/parameters.toml` (e.g. "ohm").
    pub name: &'static str,
    /// Symbol appended when formatting (e.g. "Ω").
    pub symbol: &'static str,
    /// Extra suffixes accepted when parsing (e.g. "ohm", "R").
    pub aliases: &'static [&'static str],
    /// Whether SI prefixes (n, u, k, M, ...) apply.
    pub prefixed: bool,
}

pub const UNITS: &[Unit] = &[
    Unit { name: "ohm", symbol: "Ω", aliases: &["ohms", "ohm", "Ohm", "R", "Ω"], prefixed: true },
    Unit { name: "F", symbol: "F", aliases: &["F"], prefixed: true },
    Unit { name: "H", symbol: "H", aliases: &["H"], prefixed: true },
    Unit { name: "A", symbol: "A", aliases: &["A"], prefixed: true },
    Unit { name: "V", symbol: "V", aliases: &["V"], prefixed: true },
    Unit { name: "W", symbol: "W", aliases: &["W"], prefixed: true },
    Unit { name: "Hz", symbol: "Hz", aliases: &["Hz", "hz"], prefixed: true },
    Unit { name: "m", symbol: "m", aliases: &["m"], prefixed: true },
    Unit { name: "%", symbol: "%", aliases: &["%"], prefixed: false },
    Unit { name: "ppm/C", symbol: "ppm/°C", aliases: &["ppm/°C", "ppm/C", "ppm/K", "ppm"], prefixed: false },
    Unit { name: "C", symbol: "°C", aliases: &["°C", "C"], prefixed: false },
];

pub fn unit(name: &str) -> Option<&'static Unit> {
    UNITS.iter().find(|u| u.name == name)
}

const PREFIXES: &[(char, i32)] = &[
    ('p', -12),
    ('n', -9),
    ('u', -6),
    ('µ', -6),
    ('μ', -6),
    ('m', -3),
    ('k', 3),
    ('K', 3),
    ('M', 6),
    ('G', 9),
    ('T', 12),
];

fn prefix_exp(c: char) -> Option<i32> {
    PREFIXES.iter().find(|(p, _)| *p == c).map(|(_, e)| *e)
}

/// Parse user input into a base-unit value. Accepts plain numbers ("0.0001", "1e-7"),
/// SI prefixes ("100n", "10k", "2.2uF"), prefix-as-decimal-point ("4k7", "2n2", "4R7"),
/// and the unit symbol or its aliases ("100nF", "10kΩ", "10 kohm").
pub fn parse(input: &str, unit: &Unit) -> Result<f64, String> {
    let s: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() {
        return Err("empty value".into());
    }
    if let Ok(v) = s.parse::<f64>() {
        return finite(v, input);
    }
    // Strip a trailing unit (longest alias first). "4R7" keeps its R: it is not a suffix.
    let mut body = s.as_str();
    let mut aliases: Vec<&str> = unit.aliases.iter().copied().chain([unit.symbol]).collect();
    aliases.sort_by_key(|a| std::cmp::Reverse(a.len()));
    for a in aliases {
        if let Some(rest) = body.strip_suffix(a).filter(|r| !r.is_empty()) {
            body = rest;
            break;
        }
    }
    if let Ok(v) = body.parse::<f64>() {
        return finite(v, input);
    }
    if !unit.prefixed {
        return Err(format!("cannot read {input:?} as a number"));
    }
    // Find the single prefix letter (or R for ohms) and its position.
    let letters: Vec<(usize, char)> =
        body.char_indices().filter(|(_, c)| !c.is_ascii_digit() && *c != '.' && *c != '-' && *c != '+').collect();
    let [(pos, c)] = letters.as_slice() else {
        return Err(format!("cannot read {input:?} as a value in {}", unit.symbol));
    };
    let exp = if *c == 'R' || *c == 'r' {
        0
    } else {
        prefix_exp(*c).ok_or_else(|| format!("unknown prefix {c:?} in {input:?}"))?
    };
    let (head, tail) = (&body[..*pos], &body[*pos + c.len_utf8()..]);
    let number = if tail.is_empty() {
        head.to_string()
    } else if !tail.contains('.') && !head.contains('.') && tail.chars().all(|d| d.is_ascii_digit()) {
        format!("{}.{tail}", if head.is_empty() { "0" } else { head }) // 4k7 -> 4.7k
    } else {
        return Err(format!("cannot read {input:?}"));
    };
    number.parse::<f64>().map_err(|_| format!("cannot read {input:?}"))?;
    // Let the decimal parser apply the exponent: "100e-9" gives exactly the nearest double
    // to 1e-7, whereas 100.0 * 1e-9 would store 1.0000000000000002e-7 in part files.
    let v: f64 = format!("{number}e{exp}").parse().map_err(|_| format!("cannot read {input:?}"))?;
    finite(v, input)
}

fn finite(v: f64, input: &str) -> Result<f64, String> {
    if v.is_finite() { Ok(v) } else { Err(format!("{input:?} is not a finite number")) }
}

/// Round to `sig` significant digits and print without trailing zeros or exponent.
fn trim_number(v: f64, sig: i32) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let mag = v.abs().log10().floor() as i32;
    let decimals = (sig - 1 - mag).max(0) as usize;
    let mut s = format!("{:.*}", decimals, v);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" { "0".into() } else { s }
}

/// Format a base value: engineering notation with an SI prefix for prefixed units
/// ("4.7k", "100n"), plain otherwise ("1", "0.5"). `with_unit` appends the unit symbol.
/// Prefixes use ASCII `u` for micro, which KiCad's SPICE simulator also understands.
pub fn format(v: f64, unit: Option<&Unit>, with_unit: bool) -> String {
    format_sig(v, unit, with_unit, 4)
}

/// Like [`format`] but keeps up to 12 significant digits, so the text parses back to the
/// same stored value (used to pre-fill editors without losing precision).
pub fn format_exact(v: f64, unit: Option<&Unit>, with_unit: bool) -> String {
    format_sig(v, unit, with_unit, 12)
}

fn format_sig(v: f64, unit: Option<&Unit>, with_unit: bool, sig: i32) -> String {
    let symbol = if with_unit { unit.map_or("", |u| u.symbol) } else { "" };
    let prefixed = unit.is_some_and(|u| u.prefixed);
    if !prefixed || v == 0.0 {
        return format!("{}{symbol}", trim_number(v, sig.max(6)));
    }
    let mut exp3 = ((v.abs().log10() / 3.0).floor() as i32 * 3).clamp(-12, 12);
    let mut mantissa = v / 10f64.powi(exp3);
    // Rounding may carry into the next prefix (999.99k -> 1M).
    if trim_number(mantissa, sig).trim_start_matches('-').parse::<f64>().unwrap_or(0.0) >= 1000.0 && exp3 < 12 {
        exp3 += 3;
        mantissa = v / 10f64.powi(exp3);
    }
    let prefix = match exp3 {
        -12 => "p",
        -9 => "n",
        -6 => "u",
        -3 => "m",
        3 => "k",
        6 => "M",
        9 => "G",
        12 => "T",
        _ => "",
    };
    format!("{}{prefix}{symbol}", trim_number(mantissa, sig))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(n: &str) -> &'static Unit {
        unit(n).unwrap()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= b.abs() * 1e-12
    }

    #[test]
    fn parses_common_notations() {
        let cases: &[(&str, &str, f64)] = &[
            ("10k", "ohm", 10e3),
            ("10 kΩ", "ohm", 10e3),
            ("10kohm", "ohm", 10e3),
            ("4k7", "ohm", 4.7e3),
            ("4R7", "ohm", 4.7),
            ("0R", "ohm", 0.0),
            ("1M", "ohm", 1e6),
            ("1m", "ohm", 1e-3),
            ("100", "ohm", 100.0),
            ("100n", "F", 100e-9),
            ("100nF", "F", 100e-9),
            ("0.1uF", "F", 100e-9),
            ("0.1µF", "F", 100e-9),
            ("2n2", "F", 2.2e-9),
            ("1e-7", "F", 1e-7),
            ("2.2uH", "H", 2.2e-6),
            ("500mA", "A", 0.5),
            ("1/10", "W", f64::NAN),
            ("1%", "%", 1.0),
            ("0.5", "%", 0.5),
            ("100ppm/C", "ppm/C", 100.0),
            ("2.54mm", "m", 2.54e-3),
            ("50V", "V", 50.0),
        ];
        for (input, un, want) in cases {
            let got = parse(input, u(un));
            if want.is_nan() {
                assert!(got.is_err(), "{input} should fail, got {got:?}");
            } else {
                let got = got.unwrap_or_else(|e| panic!("{input}: {e}"));
                assert!(close(got, *want), "{input}: got {got}, want {want}");
            }
        }
    }

    #[test]
    fn parsed_values_are_the_exact_decimal() {
        assert_eq!(parse("100n", u("F")).unwrap(), 1e-7);
        assert_eq!(parse("0.1uF", u("F")).unwrap(), 1e-7);
        assert_eq!(parse("2n2", u("F")).unwrap(), 2.2e-9);
        assert_eq!(parse("4k7", u("ohm")).unwrap(), 4700.0);
    }

    #[test]
    fn rejects_garbage() {
        for bad in ["", "abc", "1k2k", "1x", "4.7k3"] {
            assert!(parse(bad, u("ohm")).is_err(), "{bad} should not parse");
        }
        assert!(parse("10k", u("%")).is_err());
    }

    #[test]
    fn formats_engineering() {
        let cases: &[(f64, &str, bool, &str)] = &[
            (10e3, "ohm", false, "10k"),
            (4.7e3, "ohm", true, "4.7kΩ"),
            (4.7, "ohm", true, "4.7Ω"),
            (0.0, "ohm", true, "0Ω"),
            (1e6, "ohm", false, "1M"),
            (100e-9, "F", true, "100nF"),
            (1e-7, "F", true, "100nF"),
            (2.2e-6, "H", true, "2.2uH"),
            (0.1, "W", true, "100mW"),
            (0.25, "W", true, "250mW"),
            (999_999.0, "ohm", false, "1M"),
            (1.0, "%", true, "1%"),
            (0.5, "%", true, "0.5%"),
            (2.54e-3, "m", true, "2.54mm"),
            (100.0, "ppm/C", true, "100ppm/°C"),
            (22e-12, "F", true, "22pF"),
            (-5.0, "V", true, "-5V"),
        ];
        for (v, un, with, want) in cases {
            assert_eq!(format(*v, Some(u(un)), *with), *want, "{v} {un}");
        }
        assert_eq!(format(12.0, None, true), "12");
    }

    #[test]
    fn exact_format_preserves_value() {
        for v in [12345.0, 4.7e3, 1e-7, 2.2e-9, 0.1, 33.333, 1.0] {
            let text = format_exact(v, Some(u("ohm")), true);
            assert_eq!(parse(&text, u("ohm")).unwrap(), v, "{v} -> {text}");
        }
        assert_eq!(format_exact(12345.0, Some(u("ohm")), true), "12.345kΩ");
        assert_eq!(format(12345.0, Some(u("ohm")), true), "12.35kΩ");
    }

    #[test]
    fn parse_format_roundtrip() {
        for s in ["10k", "4.7k", "100", "1M", "2.2", "33m", "470"] {
            let v = parse(s, u("ohm")).unwrap();
            assert_eq!(format(v, Some(u("ohm")), false), s);
        }
    }
}
