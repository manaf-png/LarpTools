//! What a tool is: its description, its options, and how it runs.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ctx::Ctx;
use crate::error::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Video,
    Audio,
    Images,
    Pdf,
    Download,
    Developer,
}

impl Category {
    pub const ALL: [Self; 6] =
        [Self::Video, Self::Audio, Self::Images, Self::Pdf, Self::Download, Self::Developer];

    pub fn name(self) -> &'static str {
        match self {
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Images => "Images",
            Self::Pdf => "PDF",
            Self::Download => "Download",
            Self::Developer => "Developer",
        }
    }

    /// Glyph in the Windows icon font.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Video => "\u{E714}",
            Self::Audio => "\u{E8D6}",
            Self::Images => "\u{E91B}",
            Self::Pdf => "\u{EA90}",
            Self::Download => "\u{E896}",
            Self::Developer => "\u{E943}",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// Exactly one file.
    One,
    /// Any number of files, each handled on its own.
    Each,
    /// At least `min` files that become one result, in list order.
    Combine { min: usize },
    /// Text in a two-pane page. `files` also allows files.
    Text { files: bool },
    /// A result pane only, for tools that need no input.
    Generate,
    /// Links that are looked up first. They travel in `Input::files`.
    Links,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preview {
    None,
    TrimVideo,
    TrimAudio,
    CropVideo,
    CropImage,
    /// Clickable page thumbnails.
    PdfPages,
    /// Page 1 as it will look.
    Watermark,
    Qr,
    /// Ten seconds before and after.
    AudioCompare,
}

pub struct ToolInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub category: Category,
    pub icon: &'static str,
    pub keywords: &'static [&'static str],
    /// Lower case, without the dot. Empty means any file.
    pub extensions: &'static [&'static str],
    pub input: InputKind,
    pub preview: Preview,
}

impl ToolInfo {
    /// A tool that takes any number of files, one at a time, with no preview.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        id: &'static str,
        name: &'static str,
        category: Category,
        icon: &'static str,
        extensions: &'static [&'static str],
        description: &'static str,
        keywords: &'static [&'static str],
    ) -> Self {
        let (input, preview) = (InputKind::Each, Preview::None);
        Self { id, name, description, category, icon, keywords, extensions, input, preview }
    }

    pub const fn input(mut self, input: InputKind) -> Self {
        self.input = input;
        self
    }

    pub const fn preview(mut self, preview: Preview) -> Self {
        self.preview = preview;
        self
    }

    pub fn accepts(&self, path: &std::path::Path) -> bool {
        match self.input {
            InputKind::Generate => false,
            InputKind::Links => path.to_str().is_some_and(crate::tools::download::is_link),
            // Only its text can be loaded, so an empty list means none here.
            InputKind::Text { files: false } if self.extensions.is_empty() => false,
            _ if self.extensions.is_empty() => true,
            _ => path.extension().is_some_and(|e| self.extensions.iter().any(|x| e.eq_ignore_ascii_case(x))),
        }
    }

    /// True when every word typed is in the name, description or keywords.
    pub fn matches(&self, query: &str) -> bool {
        let hay = format!(
            "{} {} {} {}",
            self.name,
            self.description,
            self.category.name(),
            self.keywords.join(" ")
        )
        .to_lowercase();
        query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
    }
}

/// Files and text for one run.
#[derive(Debug, Clone, Default)]
pub struct Input {
    pub files: Vec<PathBuf>,
    pub text: String,
    /// PDF passwords by file. Never saved or logged.
    pub passwords: HashMap<PathBuf, String>,
    /// First file of the batch, for options measured on it.
    pub first: Option<PathBuf>,
}

impl Input {
    pub fn files(files: impl IntoIterator<Item = PathBuf>) -> Self {
        let files: Vec<_> = files.into_iter().collect();
        Self { first: files.first().cloned(), files, ..Self::default() }
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    pub fn file(&self) -> Result<&PathBuf> {
        self.files.first().ok_or_else(|| crate::Error::msg("Add a file first."))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Output {
    pub files: Vec<PathBuf>,
    pub text: Option<String>,
    /// Something worth telling, such as "already smaller, kept the original".
    pub note: Option<String>,
    /// Results kept in memory until the user saves them: (extension, bytes).
    pub save: Vec<(&'static str, Vec<u8>)>,
    pub picture: Option<crate::preview::Picture>,
}

impl Output {
    pub fn file(path: PathBuf) -> Self {
        Self { files: vec![path], ..Self::default() }
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self { text: Some(text.into()), ..Self::default() }
    }

    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = Some(note.into());
        self
    }
}

pub struct Hint {
    pub text: String,
    /// Ask before starting.
    pub confirm: bool,
}

pub trait Tool: Send + Sync {
    fn info(&self) -> &ToolInfo;
    fn options(&self) -> Vec<OptionDef>;
    /// A readable reason when the options do not work together.
    fn validate(&self, _input: &Input, _options: &Options) -> std::result::Result<(), String> {
        Ok(())
    }
    /// An estimate or warning shown before Start. May read the files, so it runs off the UI thread.
    fn hint(&self, _input: &Input, _options: &Options, _ctx: &Ctx) -> Option<Hint> {
        None
    }
    /// How the result will look, for tools with a drawn preview.
    fn preview(&self, _input: &Input, _options: &Options, _ctx: &Ctx) -> Result<crate::preview::Picture> {
        Err(crate::Error::msg("No preview."))
    }
    fn run(&self, input: &Input, options: &Options, ctx: &Ctx) -> Result<Output>;
}

/// The checks every tool shares, then the tool's own.
pub fn validate(tool: &dyn Tool, input: &Input, options: &Options) -> std::result::Result<(), String> {
    let n = input.files.len();
    match tool.info().input {
        InputKind::One if n != 1 => return Err("Add one file to start.".into()),
        InputKind::Each if n == 0 => return Err("Add at least one file to start.".into()),
        InputKind::Combine { min } if n < min => {
            return Err(match min {
                1 => "Add at least one file to start.".into(),
                _ => format!("Add at least {min} files to start."),
            });
        }
        _ => {}
    }
    if let Some(bad) = input.files.iter().find(|f| !tool.info().accepts(f)) {
        let name = bad.file_name().unwrap_or_default().to_string_lossy();
        return Err(format!("{name} is not a type this tool can open. Remove it from the list."));
    }
    for def in tool.options().iter().filter(|d| d.visible(options)) {
        if let Kind::Number { min, max, .. } = def.kind {
            let v = options.number(def.id);
            if !(min..=max).contains(&v) {
                return Err(format!("{} must be between {min} and {max}.", def.label));
            }
        }
    }
    tool.validate(input, options)
}

/// A fixed list of choices as a real enum. Use the `choices!` macro.
pub trait Choice: Copy + PartialEq + 'static {
    /// (value, id saved in settings, label)
    const ALL: &'static [(Self, &'static str, &'static str)];
}

#[macro_export]
macro_rules! choices {
    ($name:ident { $($variant:ident = $label:expr),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($variant),+ }
        impl $crate::tool::Choice for $name {
            const ALL: &'static [(Self, &'static str, &'static str)] =
                &[$((Self::$variant, stringify!($variant), $label)),+];
        }
    };
}

#[derive(Debug, Clone)]
pub enum Kind {
    /// (id, label)
    Choice {
        choices: Vec<(String, String)>,
        default: String,
    },
    Number {
        min: f64,
        max: f64,
        step: f64,
        default: f64,
        unit: &'static str,
    },
    Toggle(bool),
    Text {
        default: &'static str,
        placeholder: &'static str,
    },
    Password,
    /// m:ss. Empty means "from the start" or "to the end".
    Time,
    PageRange {
        default: &'static str,
    },
    Color(&'static str),
}

#[derive(Debug, Clone)]
pub struct OptionDef {
    pub id: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    /// Show only while the other option has one of these ids ("true"/"false" for toggles).
    pub show_when: Option<(&'static str, &'static [&'static str])>,
}

impl OptionDef {
    pub fn new(id: &'static str, label: &'static str, kind: Kind) -> Self {
        Self { id, label, help: "", kind, show_when: None }
    }

    pub fn choice<T: Choice>(id: &'static str, label: &'static str, default: T) -> Self {
        let choices = T::ALL.iter().map(|c| (c.1.to_string(), c.2.to_string())).collect();
        let default = T::ALL.iter().find(|c| c.0 == default).map(|c| c.1.to_string()).unwrap_or_default();
        Self::new(id, label, Kind::Choice { choices, default })
    }

    pub fn number(
        id: &'static str,
        label: &'static str,
        (min, max, step): (f64, f64, f64),
        default: f64,
        unit: &'static str,
    ) -> Self {
        Self::new(id, label, Kind::Number { min, max, step, default, unit })
    }

    pub fn toggle(id: &'static str, label: &'static str, default: bool) -> Self {
        Self::new(id, label, Kind::Toggle(default))
    }

    pub fn text(id: &'static str, label: &'static str, placeholder: &'static str) -> Self {
        Self::new(id, label, Kind::Text { default: "", placeholder })
    }

    pub fn help(mut self, help: &'static str) -> Self {
        self.help = help;
        self
    }

    pub fn when(mut self, id: &'static str, any_of: &'static [&'static str]) -> Self {
        self.show_when = Some((id, any_of));
        self
    }

    pub fn default_value(&self) -> Value {
        match &self.kind {
            Kind::Choice { default, .. } => Value::Choice(default.clone()),
            Kind::Number { default, .. } => Value::Number(*default),
            Kind::Toggle(on) => Value::Toggle(*on),
            Kind::Text { default, .. } | Kind::PageRange { default } | Kind::Color(default) => {
                Value::Text((*default).into())
            }
            Kind::Password | Kind::Time => Value::Text(String::new()),
        }
    }

    /// Is a saved value still valid for this option?
    fn fits(&self, value: &Value) -> bool {
        match (&self.kind, value) {
            (Kind::Choice { choices, .. }, Value::Choice(v)) => choices.iter().any(|c| c.0 == *v),
            (Kind::Number { min, max, .. }, Value::Number(v)) => (*min..=*max).contains(v),
            (Kind::Toggle(_), Value::Toggle(_)) => true,
            (Kind::Text { .. } | Kind::Color(_), Value::Text(_)) => true,
            _ => false,
        }
    }

    pub fn visible(&self, options: &Options) -> bool {
        let Some((id, any_of)) = self.show_when else { return true };
        match options.0.get(id) {
            Some(Value::Choice(v)) => any_of.contains(&v.as_str()),
            Some(Value::Toggle(v)) => any_of.contains(&if *v { "true" } else { "false" }),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Value {
    Choice(String),
    Number(f64),
    Toggle(bool),
    Text(String),
}

/// Current option values of one tool.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Options(BTreeMap<String, Value>);

impl Options {
    /// Defaults, with saved values on top where they still fit.
    pub fn load(defs: &[OptionDef], saved: Option<&Options>) -> Self {
        let pick = |d: &OptionDef| {
            let old = saved.and_then(|s| s.0.get(d.id)).filter(|v| d.fits(v));
            (d.id.to_string(), old.cloned().unwrap_or_else(|| d.default_value()))
        };
        Self(defs.iter().map(pick).collect())
    }

    /// The part that may be written to disk.
    pub fn savable(&self, defs: &[OptionDef]) -> Self {
        let keep = |id: &str| defs.iter().any(|d| d.id == id && !d.is_private());
        Self(self.0.iter().filter(|(k, _)| keep(k)).map(|(k, v)| (k.clone(), v.clone())).collect())
    }

    pub fn set(&mut self, id: &str, value: Value) -> &mut Self {
        debug_assert!(self.0.contains_key(id), "unknown option {id}");
        self.0.insert(id.into(), value);
        self
    }

    pub fn set_choice<T: Choice>(&mut self, id: &str, value: T) -> &mut Self {
        let name = T::ALL.iter().find(|c| c.0 == value).map(|c| c.1).unwrap_or_default();
        self.set(id, Value::Choice(name.into()))
    }

    pub fn get(&self, id: &str) -> Option<&Value> {
        let v = self.0.get(id);
        debug_assert!(v.is_some(), "unknown option {id}");
        v
    }

    pub fn choice<T: Choice>(&self, id: &str) -> T {
        let name = self.choice_id(id);
        T::ALL.iter().find(|c| c.1 == name).unwrap_or(&T::ALL[0]).0
    }

    pub fn choice_id(&self, id: &str) -> &str {
        match self.get(id) {
            Some(Value::Choice(v)) => v,
            _ => "",
        }
    }

    pub fn number(&self, id: &str) -> f64 {
        match self.get(id) {
            Some(Value::Number(v)) => *v,
            _ => 0.0,
        }
    }

    pub fn on(&self, id: &str) -> bool {
        matches!(self.get(id), Some(Value::Toggle(true)))
    }

    pub fn text(&self, id: &str) -> &str {
        match self.get(id) {
            Some(Value::Text(v)) => v,
            _ => "",
        }
    }

    /// Seconds, or `None` when the field is empty.
    pub fn time(&self, id: &str) -> std::result::Result<Option<f64>, String> {
        parse_time(self.text(id))
    }
}

impl OptionDef {
    /// Passwords are never kept. Times and page ranges belong to one file.
    fn is_private(&self) -> bool {
        matches!(self.kind, Kind::Password | Kind::Time | Kind::PageRange { .. })
    }
}

/// Reads `90`, `1:30`, `1:02:03.5`. Empty is `None`.
pub fn parse_time(s: &str) -> std::result::Result<Option<f64>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let bad = || format!("\"{s}\" is not a time. Use minutes:seconds, such as 1:30.");
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() > 3 {
        return Err(bad());
    }
    let mut total = 0.0;
    for (i, p) in parts.iter().enumerate() {
        let v: f64 = p.parse().map_err(|_| bad())?;
        if !v.is_finite() || v < 0.0 || (i > 0 && v >= 60.0) {
            return Err(bad());
        }
        total = total * 60.0 + v;
    }
    Ok(Some(total))
}

/// `75.5` becomes `1:15.5`.
pub fn format_time(secs: f64) -> String {
    let tenths = (secs.max(0.0) * 10.0).round() as u64;
    let (t, frac) = (tenths / 10, tenths % 10);
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    let base = if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") };
    if frac > 0 { format!("{base}.{frac}") } else { base }
}

/// `#rrggbb`, with or without the `#`.
pub fn parse_color(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let hex = |i| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([hex(0)?, hex(2)?, hex(4)?])
}

pub fn format_size(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.0} KB", b / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", b / 1_048_576.0),
        _ => format!("{:.2} GB", b / 1_073_741_824.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(parse_time(" "), Ok(None));
        assert_eq!(parse_time("90"), Ok(Some(90.0)));
        assert_eq!(parse_time("1:02:03.5"), Ok(Some(3723.5)));
        for bad in ["1:75", "-3", "a", "1:2:3:4", "NaN", "inf"] {
            assert!(parse_time(bad).is_err(), "{bad}");
        }
        assert_eq!(format_time(3723.5), "1:02:03.5");
        assert_eq!(format_time(59.97), "1:00");
    }

    #[test]
    fn saved_options_drop_private_and_stale_values() {
        let defs = [
            OptionDef::number("n", "N", (1.0, 5.0, 1.0), 2.0, ""),
            OptionDef::new("pw", "Password", Kind::Password),
        ];
        let mut o = Options::load(&defs, None);
        o.set("n", Value::Number(9.0)).set("pw", Value::Text("secret".into()));
        let saved = o.savable(&defs);
        assert!(!serde_json::to_string(&saved).unwrap().contains("secret"));
        assert_eq!(Options::load(&defs, Some(&saved)).number("n"), 2.0);
    }
}
