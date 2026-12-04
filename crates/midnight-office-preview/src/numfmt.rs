//! Excel number formats for stored numeric cell values: the built-in format IDs and
//! the custom codes of `styles.xml`. Values are shown as a cell shows them, not as
//! stored: dates, times, percentages, separators, fixed decimals and literal text.
//!
//! The output uses the format code's own separators ("." decimal, "," thousands) and
//! English month and day names, because the workbook does not say which locale its
//! reader uses. The system short date (ID 14) and date-time (ID 22) are shown in ISO
//! order. Fractions and conditions beyond the first two sections fall back to General.
use crate::{
    OfficeError,
    package::Package,
    xml::{Namespace, Token},
};
use std::collections::BTreeMap;

/// Excel allows about 64,000 cell formats; more are not kept.
const MAX_CELL_FORMATS: usize = 65_536;
/// Custom number formats kept; Excel itself allows a few hundred per workbook.
const MAX_CUSTOM_FORMATS: usize = 4096;
/// Bytes of one custom format code; Excel limits a code to 255 characters.
const MAX_CODE: usize = 1024;
/// Largest serial Excel shows as a date: 31 December 9999.
const MAX_SERIAL: f64 = 2_958_465.0;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// The number format of every cell format (`cellXfs/xf`) and the date system.
#[derive(Default)]
pub(crate) struct NumberFormats {
    cell_formats: Vec<u32>,
    custom: BTreeMap<u32, String>,
    date1904: bool,
}

impl NumberFormats {
    pub fn new(date1904: bool) -> Self {
        Self {
            date1904,
            ..Self::default()
        }
    }

    /// Reads `numFmts/numFmt` and `cellXfs/xf/@numFmtId`; everything else in the
    /// style sheet (fonts, fills, borders, cell styles, extensions) is skipped whole.
    /// Definitions past the fixed counts are not kept, and such cells show General.
    pub fn load(package: &mut Package, part: &str, date1904: bool) -> Result<Self, OfficeError> {
        let mut formats = Self::new(date1904);
        let mut xml = package.xml(part)?;
        let mut stack: Vec<String> = Vec::new();
        let mut skipped = 0usize;
        loop {
            match xml.next()? {
                Token::Start(element) => {
                    if skipped > 0 {
                        skipped += 1;
                        continue;
                    }
                    let name = (element.ns == Namespace::Sheet).then_some(element.name.as_str());
                    match (stack.last().map(String::as_str), name) {
                        (None, Some("styleSheet")) => (),
                        (None, _) => return Err(OfficeError::Malformed("style sheet root")),
                        (Some("styleSheet"), Some("numFmts" | "cellXfs")) => (),
                        (Some("numFmts"), Some("numFmt")) => {
                            let id = element
                                .required("numFmtId")?
                                .parse::<u32>()
                                .map_err(|_| OfficeError::Malformed("number format ID"))?;
                            let code = element.required("formatCode")?;
                            if formats.custom.len() < MAX_CUSTOM_FORMATS && code.len() <= MAX_CODE {
                                formats.custom.insert(id, code.to_owned());
                            }
                            skipped = 1;
                            continue;
                        }
                        (Some("cellXfs"), Some("xf")) => {
                            // A missing ID is General (ECMA-376 CT_Xf).
                            let id = element
                                .attr("numFmtId")
                                .map(str::parse::<u32>)
                                .transpose()
                                .map_err(|_| OfficeError::Malformed("cell number format ID"))?
                                .unwrap_or(0);
                            if formats.cell_formats.len() < MAX_CELL_FORMATS {
                                formats.cell_formats.push(id);
                            }
                            skipped = 1;
                            continue;
                        }
                        _ => {
                            skipped = 1;
                            continue;
                        }
                    }
                    stack.push(element.name);
                }
                Token::End(_, _) => {
                    if skipped > 0 {
                        skipped -= 1;
                    } else {
                        stack.pop();
                    }
                }
                Token::Text(_) => (),
                Token::Eof => break,
            }
        }
        Ok(formats)
    }

    /// The text a numeric cell of cell format `style` shows; `None` keeps the stored
    /// text (not a finite number, or a date outside Excel's calendar).
    pub fn display(&self, style: u32, stored: &str) -> Option<String> {
        let value = stored
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())?;
        let id = self.cell_formats.get(style as usize).copied().unwrap_or(0);
        let code = self
            .custom
            .get(&id)
            .map(String::as_str)
            .or_else(|| builtin(id))
            .unwrap_or("General");
        format(value, code, self.date1904)
    }
}

/// Built-in format codes (ECMA-376 §18.8.30). Locale-dependent currency forms are
/// shown without a currency symbol, and the system dates in ISO order.
fn builtin(id: u32) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        5 | 37 => "#,##0 ;(#,##0)",
        6 | 38 => "#,##0 ;[Red](#,##0)",
        7 | 39 => "#,##0.00;(#,##0.00)",
        8 | 40 => "#,##0.00;[Red](#,##0.00)",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 | 27..=31 | 34..=36 | 50..=58 => "yyyy-mm-dd",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 | 32 => "h:mm",
        21 | 33 => "h:mm:ss",
        22 => "yyyy-mm-dd h:mm",
        41 | 42 => r#"_(* #,##0_);_(* \(#,##0\);_(* "-"_);_(@_)"#,
        43 | 44 => r#"_(* #,##0.00_);_(* \(#,##0.00\);_(* "-"??_);_(@_)"#,
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Literal(String),
    /// `0`, `#` or `?`.
    Digit(char),
    Point,
    Comma,
    Percent,
    /// `E+` (true) or `E-`.
    Exponent(bool),
    Year(usize),
    /// Month, or minutes after hours or before seconds.
    Month(usize),
    Minute(usize),
    Day(usize),
    Hour(usize),
    Second(usize),
    /// `[h]`, `[m]` or `[s]`, with the letter count.
    Elapsed(char, usize),
    /// `AM/PM` (true) or `A/P`.
    Meridiem(bool),
    General,
    Text,
}
impl Part {
    fn is_time(&self) -> bool {
        matches!(
            self,
            Self::Year(_)
                | Self::Month(_)
                | Self::Minute(_)
                | Self::Day(_)
                | Self::Hour(_)
                | Self::Second(_)
                | Self::Elapsed(..)
                | Self::Meridiem(_)
        )
    }
}

struct Section {
    parts: Vec<Part>,
    condition: Option<(String, f64)>,
}

/// Formats `value` with format `code`; `None` for a date Excel cannot show.
pub(crate) fn format(value: f64, code: &str, date1904: bool) -> Option<String> {
    let sections: Vec<Section> = split(code).iter().map(|text| section(text)).collect();
    let negative = value < 0.0;
    let (section, value, sign) = choose(&sections, value)?;
    if section.parts.iter().any(Part::is_time) {
        // Excel fills a cell with "#" for a negative date or time.
        return if negative {
            None
        } else {
            date(value, &section.parts, date1904)
        };
    }
    let fraction = section
        .parts
        .iter()
        .any(|part| matches!(part, Part::Literal(text) if text == "/"))
        && section
            .parts
            .iter()
            .any(|part| matches!(part, Part::Digit(_)));
    // An empty section hides the value, as in ";;;" or a zero section "0;-0;".
    let text = if section.parts.is_empty() {
        String::new()
    } else if section.parts == [Part::General] || fraction {
        general(value)
    } else {
        number(value, &section.parts)
    };
    let text = text.trim();
    Some(if sign && !text.is_empty() {
        format!("-{text}")
    } else {
        text.to_owned()
    })
}

/// Sections split at `;` outside quotes, escapes and brackets.
fn split(code: &str) -> Vec<String> {
    let mut sections = vec![String::new()];
    let mut characters = code.chars();
    let mut quoted = false;
    let mut bracket = false;
    while let Some(character) = characters.next() {
        let current = sections.last_mut().expect("one section");
        match character {
            '"' if !bracket => quoted = !quoted,
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            '\\' | '_' | '*' if !quoted && !bracket => {
                current.push(character);
                if let Some(next) = characters.next() {
                    current.push(next);
                }
                continue;
            }
            ';' if !quoted && !bracket => {
                if sections.len() == 4 {
                    break;
                }
                sections.push(String::new());
                continue;
            }
            _ => (),
        }
        current.push(character);
    }
    sections
}

/// Picks the section for `value`: positive; negative (shown without its sign); zero;
/// or the sections' own conditions. Returns the section, the value it formats and
/// whether a minus sign is added in front.
fn choose(sections: &[Section], value: f64) -> Option<(&Section, f64, bool)> {
    let first = sections.first()?;
    if first.condition.is_some() {
        let holds = |section: &Section| {
            section.condition.as_ref().is_none_or(|(operator, limit)| {
                let limit = *limit;
                match operator.as_str() {
                    "<" => value < limit,
                    "<=" => value <= limit,
                    ">" => value > limit,
                    ">=" => value >= limit,
                    "=" => value == limit,
                    "<>" => value != limit,
                    _ => false,
                }
            })
        };
        let section = sections
            .iter()
            .take(3)
            .find(|section| holds(section))
            .unwrap_or(first);
        return Some((section, value.abs(), value < 0.0));
    }
    let numeric: Vec<&Section> = sections.iter().take(3).collect();
    Some(match numeric.as_slice() {
        [first, negative, ..] if value < 0.0 => (*negative, -value, false),
        [_, _, zero] if value == 0.0 => (*zero, 0.0, false),
        _ => (first, value.abs(), value < 0.0),
    })
}

fn section(text: &str) -> Section {
    let mut parts = Vec::new();
    let mut condition = None;
    let characters: Vec<char> = text.chars().collect();
    let mut index = 0;
    let literal = |parts: &mut Vec<Part>, text: &str| match parts.last_mut() {
        Some(Part::Literal(previous)) => previous.push_str(text),
        _ => parts.push(Part::Literal(text.to_owned())),
    };
    while index < characters.len() {
        let character = characters[index];
        let run = characters[index..]
            .iter()
            .take_while(|other| other.eq_ignore_ascii_case(&character))
            .count();
        index += 1;
        match character {
            '"' => {
                let end = characters[index..]
                    .iter()
                    .position(|other| *other == '"')
                    .map_or(characters.len(), |end| index + end);
                literal(
                    &mut parts,
                    &characters[index..end].iter().collect::<String>(),
                );
                index = end + 1;
            }
            '\\' => {
                if let Some(next) = characters.get(index) {
                    literal(&mut parts, &next.to_string());
                }
                index += 1;
            }
            '_' => {
                literal(&mut parts, " ");
                index += 1;
            }
            '*' => index += 1,
            '[' => {
                let end = characters[index..]
                    .iter()
                    .position(|other| *other == ']')
                    .map_or(characters.len(), |end| index + end);
                let inner: String = characters[index..end].iter().collect();
                index = end + 1;
                let lower = inner.to_ascii_lowercase();
                if let Some(currency) = inner.strip_prefix('$') {
                    let symbol = currency.split('-').next().unwrap_or("");
                    if !symbol.is_empty() {
                        literal(&mut parts, symbol);
                    }
                } else if !lower.is_empty()
                    && lower.chars().all(|c| c == lower.as_bytes()[0] as char)
                    && matches!(lower.as_bytes()[0], b'h' | b'm' | b's')
                {
                    parts.push(Part::Elapsed(lower.as_bytes()[0] as char, lower.len()));
                } else if let Some(operator) = ["<>", "<=", ">=", "<", ">", "="]
                    .into_iter()
                    .find(|operator| inner.starts_with(operator))
                {
                    condition = inner[operator.len()..]
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .map(|limit| (operator.to_owned(), limit));
                }
                // Colours ([Red], [Color10]) and other bracketed codes show nothing.
            }
            '0' | '#' | '?' => parts.push(Part::Digit(character)),
            '.' => parts.push(Part::Point),
            ',' => parts.push(Part::Comma),
            '%' => parts.push(Part::Percent),
            '@' => parts.push(Part::Text),
            'E' | 'e' if matches!(characters.get(index), Some('+' | '-')) => {
                parts.push(Part::Exponent(characters[index] == '+'));
                index += 1;
            }
            'y' | 'Y' | 'm' | 'M' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' => {
                index += run - 1;
                parts.push(match character.to_ascii_lowercase() {
                    'y' => Part::Year(run),
                    'm' => Part::Month(run),
                    'd' => Part::Day(run),
                    'h' => Part::Hour(run),
                    _ => Part::Second(run),
                });
            }
            'A' | 'a' => {
                let long: String = characters[index - 1..].iter().take(5).collect();
                let short: String = characters[index - 1..].iter().take(3).collect();
                if long.eq_ignore_ascii_case("AM/PM") {
                    parts.push(Part::Meridiem(true));
                    index += 4;
                } else if short.eq_ignore_ascii_case("A/P") {
                    parts.push(Part::Meridiem(false));
                    index += 2;
                } else {
                    literal(&mut parts, &character.to_string());
                }
            }
            'G' | 'g' => {
                let rest: String = characters[index - 1..].iter().take(7).collect();
                if rest.eq_ignore_ascii_case("General") {
                    parts.push(Part::General);
                    index += 6;
                } else {
                    literal(&mut parts, &character.to_string());
                }
            }
            _ => literal(&mut parts, &character.to_string()),
        }
    }
    minutes(&mut parts);
    Section { parts, condition }
}

/// `m` after hours or before seconds is minutes, not the month.
fn minutes(parts: &mut [Part]) {
    let timed: Vec<usize> = (0..parts.len()).filter(|i| parts[*i].is_time()).collect();
    for (position, &index) in timed.iter().enumerate() {
        let Part::Month(count) = parts[index] else {
            continue;
        };
        if count > 2 {
            continue;
        }
        let after_hour = position.checked_sub(1).is_some_and(|previous| {
            matches!(
                parts[timed[previous]],
                Part::Hour(_) | Part::Elapsed('h', _)
            )
        });
        let before_second = timed
            .get(position + 1)
            .is_some_and(|next| matches!(parts[*next], Part::Second(_) | Part::Elapsed('s', _)));
        if after_hour || before_second {
            parts[index] = Part::Minute(count);
        }
    }
}

/// Excel's General format: up to ten significant digits, scientific notation for
/// numbers of twelve or more integer digits and for very small numbers.
fn general(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let magnitude = value.abs();
    let exponent: i32 = format!("{magnitude:.9e}")
        .split_once('e')
        .and_then(|(_, exponent)| exponent.parse().ok())
        .unwrap_or(0);
    if !(-9..11).contains(&exponent) {
        let text = format!("{magnitude:.5e}");
        let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        let exponent: i32 = exponent.parse().unwrap_or(0);
        let sign_e = if exponent < 0 { '-' } else { '+' };
        return format!("{sign}{mantissa}E{sign_e}{:02}", exponent.abs());
    }
    let decimals = (9 - exponent).max(0) as usize;
    let (integer, fraction) = decimal(magnitude, decimals);
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        format!("{sign}{integer}")
    } else {
        format!("{sign}{integer}.{fraction}")
    }
}

/// `value` (not negative) rounded half away from zero at `decimals`, from the 15
/// significant digits Excel keeps: its integer and fraction digits.
fn decimal(value: f64, decimals: usize) -> (String, String) {
    let decimals = decimals.min(30);
    let text = format!("{value:.14e}");
    let (mantissa, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let exponent: i64 = exponent.parse().unwrap_or(0);
    let digits: Vec<u8> = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|byte| byte - b'0')
        .collect();
    let kept = exponent + 1 + decimals as i64;
    let mut scaled: Vec<u8> = if kept <= 0 {
        Vec::new()
    } else {
        (0..kept as usize)
            .map(|index| digits.get(index).copied().unwrap_or(0))
            .collect()
    };
    let round_up = kept >= 0 && digits.get(kept as usize).is_some_and(|digit| *digit >= 5);
    if round_up {
        let mut carry = true;
        for digit in scaled.iter_mut().rev() {
            if *digit == 9 {
                *digit = 0;
            } else {
                *digit += 1;
                carry = false;
                break;
            }
        }
        if carry {
            scaled.insert(0, 1);
        }
    }
    let scaled: String = scaled
        .iter()
        .map(|digit| char::from(b'0' + digit))
        .collect();
    let scaled = format!("{scaled:0>width$}", width = decimals + 1);
    let (integer, fraction) = scaled.split_at(scaled.len() - decimals);
    let integer = integer.trim_start_matches('0');
    (
        if integer.is_empty() { "0" } else { integer }.to_owned(),
        fraction.to_owned(),
    )
}

fn group(integer: &str) -> String {
    let mut grouped = String::with_capacity(integer.len() + integer.len() / 3);
    for (index, digit) in integer.chars().enumerate() {
        if index > 0 && (integer.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn number(value: f64, parts: &[Part]) -> String {
    let point = parts.iter().position(|part| *part == Part::Point);
    let exponent_at = parts
        .iter()
        .position(|part| matches!(part, Part::Exponent(_)));
    let end = exponent_at.unwrap_or(parts.len());
    let integer_end = point.unwrap_or(end);
    let digit = |index: &usize| matches!(parts[*index], Part::Digit(_));
    let integer: Vec<usize> = (0..integer_end).filter(digit).collect();
    let fraction: Vec<usize> =
        point.map_or(Vec::new(), |point| (point + 1..end).filter(digit).collect());
    let exponent: Vec<usize> = exponent_at.map_or(Vec::new(), |at| {
        (at + 1..parts.len()).filter(digit).collect()
    });
    // Commas between integer digits group thousands; commas after them scale by 1000.
    let (first, last) = (
        integer.first().copied().unwrap_or(0),
        integer.last().copied().unwrap_or(0),
    );
    let mut grouping = false;
    let mut scale = 0;
    let mut layout_commas = Vec::new();
    for (index, part) in parts.iter().enumerate().take(integer_end) {
        if *part == Part::Comma && !integer.is_empty() && index > first {
            layout_commas.push(index);
            if index < last {
                grouping = true;
            } else {
                scale += 1;
            }
        }
    }
    let percent = parts.iter().filter(|part| **part == Part::Percent).count();
    let mut value = value * 100f64.powi(percent as i32) / 1000f64.powi(scale);
    let mut power = 0i32;
    if exponent_at.is_some() && value != 0.0 {
        let step = if integer.len() > 1 && matches!(parts[first], Part::Digit('#')) {
            integer.len() as i32
        } else {
            1
        };
        power = value.abs().log10().floor() as i32;
        power -= power.rem_euclid(step);
        if step == 1 {
            power -= integer.len().saturating_sub(1) as i32;
        }
        value /= 10f64.powi(power);
        // Rounding the mantissa can reach the next power of ten.
        let (whole, _) = decimal(value, fraction.len());
        if whole.len() > integer.len().max(1) {
            value /= 10.0;
            power += 1;
        }
    }
    let (mut whole, digits) = decimal(value, fraction.len());
    let zeros = integer
        .iter()
        .filter(|index| parts[**index] == Part::Digit('0'))
        .count();
    if whole == "0" && zeros == 0 {
        whole.clear();
    }
    let whole = format!("{whole:0>zeros$}");
    // Trailing fraction zeros vanish under `#` and become spaces under `?`.
    let mut shown: Vec<Option<char>> = digits.chars().map(Some).collect();
    for (position, index) in fraction.iter().enumerate().rev() {
        if shown.get(position) != Some(&Some('0')) {
            break;
        }
        match parts[*index] {
            Part::Digit('#') => shown[position] = None,
            Part::Digit('?') => shown[position] = Some(' '),
            _ => break,
        }
    }
    let mut output = String::new();
    let mut integer_seen = 0;
    let mut fraction_seen = 0;
    let mut exponent_done = false;
    for (index, part) in parts.iter().enumerate() {
        match part {
            Part::Digit(kind) if index < integer_end => {
                if grouping {
                    if integer_seen == 0 {
                        output.push_str(&group(&whole));
                    }
                } else {
                    // Digits fill placeholders from the right; the first takes the rest.
                    let from_right = integer.len() - 1 - integer_seen;
                    let length = whole.chars().count();
                    if integer_seen == 0 && length > from_right {
                        output.extend(whole.chars().take(length - from_right));
                    } else if length > from_right {
                        output.extend(whole.chars().nth(length - 1 - from_right));
                    } else if *kind == '?' {
                        output.push(' ');
                    }
                }
                integer_seen += 1;
            }
            Part::Digit(_) if exponent_at.is_some_and(|at| index > at) => {
                if !exponent_done {
                    let width = exponent.len();
                    output.push_str(&format!("{:0>width$}", power.abs()));
                    exponent_done = true;
                }
            }
            Part::Digit(_) => {
                if let Some(Some(character)) = shown.get(fraction_seen) {
                    output.push(*character);
                }
                fraction_seen += 1;
            }
            Part::Point => output.push('.'),
            Part::Comma if layout_commas.contains(&index) => (),
            Part::Comma => output.push(','),
            Part::Percent => output.push('%'),
            Part::Exponent(plus) => {
                output.push('E');
                if power < 0 {
                    output.push('-');
                } else if *plus {
                    output.push('+');
                }
            }
            Part::Literal(text) => output.push_str(text),
            Part::General | Part::Text => output.push_str(&general(value)),
            _ => (),
        }
    }
    output
}

/// A date and time from Excel's serial day count, 1900 or 1904 system.
fn date(serial: f64, parts: &[Part], date1904: bool) -> Option<String> {
    if !(0.0..=MAX_SERIAL).contains(&serial) {
        return None;
    }
    let after_seconds = parts
        .iter()
        .position(|part| matches!(part, Part::Second(_) | Part::Elapsed('s', _)));
    let subsecond = after_seconds
        .and_then(|seconds| {
            let rest = &parts[seconds + 1..];
            (rest.first() == Some(&Part::Point)).then(|| {
                rest[1..]
                    .iter()
                    .take_while(|part| **part == Part::Digit('0'))
                    .count()
                    .min(3)
            })
        })
        .unwrap_or(0);
    let units = 10i64.pow(subsecond as u32);
    let mut days = serial.floor() as i64;
    let mut ticks = ((serial - serial.floor()) * 86_400.0 * units as f64).round() as i64;
    if ticks >= 86_400 * units {
        days += 1;
        ticks = 0;
    }
    let seconds_total = ticks / units;
    let (hour, minute, second) = (
        seconds_total / 3600,
        seconds_total / 60 % 60,
        seconds_total % 60,
    );
    let (year, month, day, weekday) = calendar(days, date1904);
    let twelve = parts.iter().any(|part| matches!(part, Part::Meridiem(_)));
    let mut output = String::new();
    let mut index = 0;
    while index < parts.len() {
        match &parts[index] {
            Part::Year(count) if *count <= 2 => output.push_str(&format!("{:02}", year % 100)),
            Part::Year(_) => output.push_str(&format!("{year:04}")),
            Part::Month(1) => output.push_str(&month.to_string()),
            Part::Month(2) => output.push_str(&format!("{month:02}")),
            Part::Month(count) => {
                let name = MONTHS[(month as usize).clamp(1, 12) - 1];
                match count {
                    3 => output.push_str(&name[..3]),
                    4 => output.push_str(name),
                    _ => output.push_str(&name[..1]),
                }
            }
            Part::Day(1) => output.push_str(&day.to_string()),
            Part::Day(2) => output.push_str(&format!("{day:02}")),
            Part::Day(3) => output.push_str(&DAYS[weekday][..3]),
            Part::Day(_) => output.push_str(DAYS[weekday]),
            Part::Hour(count) => {
                let hour = if twelve { (hour + 11) % 12 + 1 } else { hour };
                output.push_str(&pad(hour, *count));
            }
            Part::Minute(count) => output.push_str(&pad(minute, *count)),
            Part::Second(count) => output.push_str(&pad(second, *count)),
            Part::Elapsed(unit, count) => {
                let total = match unit {
                    'h' => days * 24 + hour,
                    'm' => (days * 24 + hour) * 60 + minute,
                    _ => days * 86_400 + seconds_total,
                };
                output.push_str(&pad(total, *count));
            }
            Part::Meridiem(full) => output.push_str(match (hour < 12, full) {
                (true, true) => "AM",
                (false, true) => "PM",
                (true, false) => "A",
                (false, false) => "P",
            }),
            Part::Point if subsecond > 0 && Some(index) > after_seconds => {
                let fraction = ticks % units;
                output.push('.');
                output.push_str(&format!("{fraction:0>subsecond$}"));
                index += subsecond;
            }
            Part::Point => output.push('.'),
            Part::Comma => output.push(','),
            Part::Percent => output.push('%'),
            Part::Literal(text) => output.push_str(text),
            Part::Digit(character) => output.push(*character),
            _ => (),
        }
        index += 1;
    }
    Some(output.trim().to_owned())
}

fn pad(value: i64, count: usize) -> String {
    format!("{value:0>width$}", width = count.min(2))
}

/// (year, month, day, weekday from Sunday) of a serial day. The 1900 system keeps
/// Excel's day 0 (January 0) and 29 February 1900, which never existed.
fn calendar(days: i64, date1904: bool) -> (i64, i64, i64, usize) {
    if !date1904 && days == 0 {
        return (1900, 1, 0, 6);
    }
    if !date1904 && days == 60 {
        return (1900, 2, 29, 3);
    }
    let unix = if date1904 {
        days - 24_107
    } else if days < 60 {
        days - 25_568
    } else {
        days - 25_569
    };
    // Days to civil date (proleptic Gregorian), after Howard Hinnant's algorithm.
    let shifted = unix + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let weekday = (unix + 4).rem_euclid(7) as usize;
    (year, month, day, weekday)
}

#[cfg(test)]
#[path = "numfmt_tests.rs"]
mod tests;
