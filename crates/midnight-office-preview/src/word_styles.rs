//! Word paragraph styles and list numbering: which paragraphs are headings, and the
//! number or bullet in front of a list paragraph.
//!
//! Style IDs depend on the language of the Word that saved the document ("Heading1",
//! "Nadpis1", "berschrift1"); the style name of a built-in heading is always
//! "heading N", and other headings carry an outline level. List numbers follow
//! `numbering.xml`: each level's format, text and start, counted in document order.
//! Counters belong to the abstract list, unless an instance restarts it.
use crate::{
    OfficeError,
    document::ListItem,
    package::Package,
    xml::{Element, Namespace, Token},
};
use std::collections::BTreeMap;

/// Definitions past these counts are not kept; their paragraphs show a plain bullet.
const MAX_STYLES: usize = 8192;
const MAX_ABSTRACT_LISTS: usize = 4096;
const MAX_LISTS: usize = 16_384;
/// Characters of one level's text, such as "%1.%2." or a bullet.
const MAX_LEVEL_TEXT: usize = 64;
/// `basedOn` steps followed for one style.
const MAX_STYLE_CHAIN: usize = 16;
const LEVELS: usize = 9;

#[derive(Default)]
struct Style {
    heading: Option<u8>,
    /// `w:outlineLvl`: 0-8 are outline levels, 9 is body text.
    outline: Option<u8>,
    based_on: Option<String>,
    numbering: Numbered,
}

/// `w:numPr` of a style or paragraph; either part may be inherited.
#[derive(Clone, Copy, Default)]
pub(crate) struct Numbered {
    pub list: Option<u32>,
    pub level: Option<u8>,
}

#[derive(Default)]
pub(crate) struct Styles {
    styles: BTreeMap<String, Style>,
    default: Option<String>,
}

impl Styles {
    /// Reads `w:styles/w:style` of paragraph type: name, `basedOn`, `outlineLvl`
    /// and `numPr`. Everything else (fonts, latent styles, run formatting) is skipped.
    pub fn load(package: &mut Package, part: &str) -> Result<Self, OfficeError> {
        let mut result = Self::default();
        let mut xml = package.xml(part)?;
        let mut stack: Vec<String> = Vec::new();
        let mut skipped = 0usize;
        let mut current: Option<(String, Style)> = None;
        loop {
            match xml.next()? {
                Token::Start(element) => {
                    if skipped > 0 {
                        skipped += 1;
                        continue;
                    }
                    let name = (element.ns == Namespace::Word).then_some(element.name.as_str());
                    let parent = stack.last().map(String::as_str);
                    match (parent, name) {
                        (None, Some("styles")) => (),
                        (None, _) => return Err(OfficeError::Malformed("style definitions root")),
                        (Some("styles"), Some("style"))
                            if word(&element, "type") == Some("paragraph") =>
                        {
                            if let Some(id) = word(&element, "styleId")
                                && result.styles.len() < MAX_STYLES
                                && id.len() <= 256
                            {
                                if matches!(word(&element, "default"), Some("1" | "true" | "on")) {
                                    result.default = Some(id.to_owned());
                                }
                                current = Some((id.to_owned(), Style::default()));
                            }
                        }
                        (Some("style"), Some("name")) => {
                            if let Some((_, style)) = &mut current {
                                style.heading = word(&element, "val").and_then(heading_name);
                            }
                        }
                        (Some("style"), Some("basedOn")) => {
                            if let Some((_, style)) = &mut current {
                                style.based_on = word(&element, "val")
                                    .filter(|id| id.len() <= 256)
                                    .map(str::to_owned);
                            }
                        }
                        (Some("style"), Some("pPr")) | (Some("pPr"), Some("numPr")) => (),
                        (Some("pPr"), Some("outlineLvl")) => {
                            if let Some((_, style)) = &mut current {
                                style.outline = number(&element).map(|level| level.min(9) as u8);
                            }
                        }
                        (Some("numPr"), Some("numId" | "ilvl")) => {
                            if let Some((_, style)) = &mut current {
                                numbered(&element, &mut style.numbering);
                            }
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
                        continue;
                    }
                    if stack.pop().as_deref() == Some("style")
                        && let Some((id, style)) = current.take()
                    {
                        result.styles.insert(id, style);
                    }
                }
                Token::Text(_) => (),
                Token::Eof => break,
            }
        }
        Ok(result)
    }

    /// Styles from `id` up its `basedOn` chain; without an ID, the default style.
    fn chain<'a>(&'a self, id: Option<&'a str>) -> impl Iterator<Item = &'a Style> + 'a {
        let mut next = id.or(self.default.as_deref());
        std::iter::from_fn(move || {
            let style = self.styles.get(next?)?;
            next = style.based_on.as_deref();
            Some(style)
        })
        .take(MAX_STYLE_CHAIN)
    }

    /// Heading level 1-6 of a paragraph of style `id`, or 0. A paragraph's own
    /// outline level overrides its style's.
    pub fn heading(&self, id: Option<&str>, outline: Option<u8>) -> u8 {
        let level = match outline {
            Some(level) => Some(level),
            None => self
                .chain(id)
                .find_map(|style| style.heading.or(style.outline)),
        };
        // Without a definition, the English built-in IDs still name headings.
        let fallback = || {
            id.and_then(|id| id.strip_prefix("Heading"))
                .and_then(|level| level.parse::<u8>().ok())
                .filter(|level| (1..=9).contains(level))
                .map(|level| level - 1)
        };
        let undefined = id.is_some_and(|id| !self.styles.contains_key(id));
        match level.or_else(|| undefined.then(fallback).flatten()) {
            Some(level @ 0..=8) => (level + 1).min(6),
            _ => 0,
        }
    }

    /// The list of a paragraph of style `id`, completed by the paragraph's own numPr.
    pub fn numbering(&self, id: Option<&str>, own: Numbered) -> Numbered {
        let inherited = self
            .chain(id)
            .map(|style| style.numbering)
            .find(|numbering| numbering.list.is_some())
            .unwrap_or_default();
        Numbered {
            list: own.list.or(inherited.list),
            level: own.level.or(inherited.level),
        }
    }
}

/// "heading 1" … "heading 9" are outline levels 0-8, and "Title" a top heading.
fn heading_name(name: &str) -> Option<u8> {
    if name.eq_ignore_ascii_case("title") {
        return Some(0);
    }
    let level = name
        .get(..8)
        .filter(|prefix| prefix.eq_ignore_ascii_case("heading "))
        .and_then(|_| name[8..].trim().parse::<u8>().ok())?;
    (1..=9).contains(&level).then(|| level - 1)
}

fn word<'a>(element: &'a Element, name: &str) -> Option<&'a str> {
    element.attr_ns(Namespace::Word, name)
}

fn number(element: &Element) -> Option<u32> {
    word(element, "val")?.trim().parse().ok()
}

pub(crate) fn numbered(element: &Element, numbering: &mut Numbered) {
    match element.name.as_str() {
        "numId" => numbering.list = number(element),
        _ => numbering.level = number(element).map(|level| level.min(LEVELS as u32 - 1) as u8),
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Format {
    Decimal,
    DecimalZero,
    UpperRoman,
    LowerRoman,
    UpperLetter,
    LowerLetter,
    Ordinal,
    Bullet,
    None,
}

#[derive(Clone)]
struct Level {
    format: Format,
    text: String,
    start: u32,
    legal: bool,
}

struct List {
    definition: u32,
    /// `lvlOverride/startOverride`: this instance restarts its list.
    starts: [Option<u32>; LEVELS],
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Counter {
    Definition(u32),
    Instance(u32),
}

#[derive(Default)]
pub(crate) struct Numbering {
    definitions: BTreeMap<u32, Vec<Option<Level>>>,
    lists: BTreeMap<u32, List>,
}

/// List counters of one pass over the document, from its first paragraph.
#[derive(Default)]
pub(crate) struct Counters(BTreeMap<Counter, [Option<u32>; LEVELS]>);

impl Numbering {
    /// Reads `abstractNum/lvl` (start, numFmt, lvlText, isLgl) and `num` with its
    /// `abstractNumId` and `startOverride`; pictures and other markup are skipped.
    pub fn load(package: &mut Package, part: &str) -> Result<Self, OfficeError> {
        let mut result = Self::default();
        let mut xml = package.xml(part)?;
        let mut stack: Vec<String> = Vec::new();
        let mut skipped = 0usize;
        let mut definition: Option<(u32, Vec<Option<Level>>)> = None;
        let mut level: Option<(usize, Level)> = None;
        let mut list: Option<(u32, List)> = None;
        let mut override_level = None;
        loop {
            match xml.next()? {
                Token::Start(element) => {
                    if skipped > 0 {
                        skipped += 1;
                        continue;
                    }
                    let name = (element.ns == Namespace::Word).then_some(element.name.as_str());
                    match (stack.last().map(String::as_str), name) {
                        (None, Some("numbering")) => (),
                        (None, _) => return Err(OfficeError::Malformed("numbering root")),
                        (Some("numbering"), Some("abstractNum")) => {
                            definition = word(&element, "abstractNumId")
                                .and_then(|id| id.parse().ok())
                                .filter(|_| result.definitions.len() < MAX_ABSTRACT_LISTS)
                                .map(|id| (id, vec![None; LEVELS]));
                        }
                        (Some("abstractNum"), Some("lvl")) => {
                            level = word(&element, "ilvl")
                                .and_then(|index| index.parse::<usize>().ok())
                                .filter(|index| *index < LEVELS)
                                .map(|index| {
                                    let level = Level {
                                        format: Format::Decimal,
                                        text: String::new(),
                                        start: 1,
                                        legal: false,
                                    };
                                    (index, level)
                                });
                        }
                        (Some("lvl"), Some(field @ ("start" | "numFmt" | "lvlText" | "isLgl"))) => {
                            if let Some((_, level)) = &mut level {
                                let value = word(&element, "val");
                                match field {
                                    "start" => level.start = number(&element).unwrap_or(1),
                                    "numFmt" => level.format = format(value.unwrap_or("")),
                                    "lvlText" => {
                                        level.text = value
                                            .unwrap_or("")
                                            .chars()
                                            .take(MAX_LEVEL_TEXT)
                                            .collect();
                                    }
                                    _ => {
                                        level.legal = !matches!(value, Some("0" | "false" | "off"))
                                    }
                                }
                            }
                            skipped = 1;
                            continue;
                        }
                        (Some("numbering"), Some("num")) => {
                            list = word(&element, "numId")
                                .and_then(|id| id.parse().ok())
                                .filter(|_| result.lists.len() < MAX_LISTS)
                                .map(|id| {
                                    let list = List {
                                        definition: u32::MAX,
                                        starts: [None; LEVELS],
                                    };
                                    (id, list)
                                });
                        }
                        (Some("num"), Some("abstractNumId")) => {
                            if let Some((_, list)) = &mut list {
                                list.definition = number(&element).unwrap_or(u32::MAX);
                            }
                            skipped = 1;
                            continue;
                        }
                        (Some("num"), Some("lvlOverride")) => {
                            override_level = word(&element, "ilvl")
                                .and_then(|index| index.parse::<usize>().ok())
                                .filter(|index| *index < LEVELS);
                        }
                        (Some("lvlOverride"), Some("startOverride")) => {
                            if let (Some((_, list)), Some(index)) = (&mut list, override_level) {
                                list.starts[index] = Some(number(&element).unwrap_or(1));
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
                        continue;
                    }
                    match stack.pop().as_deref() {
                        Some("lvl") => {
                            if let (Some((_, levels)), Some((index, value))) =
                                (&mut definition, level.take())
                            {
                                levels[index] = Some(value);
                            }
                        }
                        Some("abstractNum") => {
                            if let Some((id, levels)) = definition.take() {
                                result.definitions.insert(id, levels);
                            }
                        }
                        Some("num") => {
                            if let Some((id, value)) = list.take() {
                                result.lists.insert(id, value);
                            }
                        }
                        _ => (),
                    }
                }
                Token::Text(_) => (),
                Token::Eof => break,
            }
        }
        Ok(result)
    }

    /// The next label of `numbering`, counting this paragraph. List 0 means "not a
    /// list"; a list without a usable definition shows a plain bullet.
    pub fn next(&self, counters: &mut Counters, numbering: Numbered) -> Option<ListItem> {
        let id = numbering.list.filter(|id| *id != 0)?;
        let index = usize::from(numbering.level.unwrap_or(0)).min(LEVELS - 1);
        let bullet = ListItem {
            label: "\u{2022}".to_owned(),
            level: index as u8,
        };
        let Some(list) = self.lists.get(&id) else {
            return Some(bullet);
        };
        let Some(levels) = self.definitions.get(&list.definition) else {
            return Some(bullet);
        };
        let Some(level) = levels[index].clone() else {
            return Some(bullet);
        };
        let key = if list.starts.iter().any(Option::is_some) {
            Counter::Instance(id)
        } else {
            Counter::Definition(list.definition)
        };
        let start = |position: usize| {
            list.starts[position]
                .or_else(|| levels[position].as_ref().map(|level| level.start))
                .unwrap_or(1)
        };
        let counters = counters.0.entry(key).or_insert([None; LEVELS]);
        counters[index] =
            Some(counters[index].map_or(start(index), |value| value.saturating_add(1)));
        // A level restarts after any higher level.
        for deeper in &mut counters[index + 1..] {
            *deeper = None;
        }
        let label = match level.format {
            Format::Bullet => bullet_symbol(&level.text),
            _ => {
                let mut label = String::new();
                let mut characters = level.text.chars().peekable();
                while let Some(character) = characters.next() {
                    let reference = characters
                        .peek()
                        .and_then(|digit| digit.to_digit(10))
                        .filter(|digit| (1..=LEVELS as u32).contains(digit));
                    match (character, reference) {
                        ('%', Some(digit)) => {
                            characters.next();
                            let position = digit as usize - 1;
                            let value = counters[position].unwrap_or_else(|| start(position));
                            let format = levels[position]
                                .as_ref()
                                .map_or(Format::Decimal, |level| level.format);
                            let format = if level.legal && position < index {
                                Format::Decimal
                            } else {
                                format
                            };
                            label.push_str(&counter(value, format));
                        }
                        _ => label.push(character),
                    }
                }
                label
            }
        };
        Some(ListItem {
            label,
            level: index as u8,
        })
    }
}

fn format(value: &str) -> Format {
    match value {
        "decimalZero" => Format::DecimalZero,
        "upperRoman" => Format::UpperRoman,
        "lowerRoman" => Format::LowerRoman,
        "upperLetter" => Format::UpperLetter,
        "lowerLetter" => Format::LowerLetter,
        "ordinal" => Format::Ordinal,
        "bullet" => Format::Bullet,
        "none" => Format::None,
        // Decimal, and the forms the preview spells as decimals (text, CJK, circled).
        _ => Format::Decimal,
    }
}

pub(crate) fn counter(value: u32, format: Format) -> String {
    match format {
        Format::Decimal => value.to_string(),
        Format::DecimalZero => format!("{value:02}"),
        Format::UpperRoman => roman(value),
        Format::LowerRoman => roman(value).to_lowercase(),
        Format::UpperLetter => letters(value),
        Format::LowerLetter => letters(value).to_lowercase(),
        Format::Ordinal => {
            let suffix = match (value % 10, value % 100) {
                (_, 11..=13) => "th",
                (1, _) => "st",
                (2, _) => "nd",
                (3, _) => "rd",
                _ => "th",
            };
            format!("{value}{suffix}")
        }
        Format::Bullet | Format::None => String::new(),
    }
}

/// Word repeats the letter: 27 is "AA", 28 "BB".
fn letters(value: u32) -> String {
    if value == 0 {
        return "0".to_owned();
    }
    let letter = char::from(b'A' + ((value - 1) % 26) as u8);
    std::iter::repeat_n(letter, ((value - 1) / 26 + 1).min(32) as usize).collect()
}

fn roman(value: u32) -> String {
    if value == 0 || value >= 4000 {
        return value.to_string();
    }
    let mut value = value;
    let mut text = String::new();
    for (amount, symbol) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while value >= amount {
            text.push_str(symbol);
            value -= amount;
        }
    }
    text
}

/// Symbol and Wingdings bullets are private-use characters that only those fonts
/// draw; they become the common Unicode shapes. "o" in Courier New is a circle.
pub(crate) fn bullet_symbol(text: &str) -> String {
    let mapped: String = text
        .chars()
        .map(|character| match character {
            '\u{f0b7}' | '\u{f06c}' | '\u{f09f}' => '\u{2022}',
            '\u{f0a7}' | '\u{f06e}' => '\u{25aa}',
            '\u{f0d8}' => '\u{27a2}',
            '\u{f076}' => '\u{2756}',
            '\u{f0fc}' => '\u{2713}',
            '\u{f0e8}' => '\u{2794}',
            '\u{f0a8}' | '\u{f06f}' => '\u{25a1}',
            '\u{f000}'..='\u{f0ff}' => '\u{2022}',
            other => other,
        })
        .collect();
    match mapped.trim() {
        "" => "\u{2022}".to_owned(),
        "o" => "\u{25e6}".to_owned(),
        other => other.to_owned(),
    }
}

#[cfg(test)]
#[path = "word_styles_tests.rs"]
mod tests;
