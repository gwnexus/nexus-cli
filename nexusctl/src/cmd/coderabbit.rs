//! The review bot's repository config (`.coderabbit.yaml`): when the project
//! manages it (`git_config.pr_review.manage_config` with provider
//! `coderabbit`), `nexus pull` and `nexus init` set `reviews.auto_review` to
//! the project's review mode and leave the rest of the file as it is.
//!
//! The file is edited line by line, so comments, key order and every other
//! setting stay untouched; only `enabled` and `labels` under
//! `reviews.auto_review` change. Shapes the editor cannot change safely
//! (flow mappings, anchors, aliases, tags, quoted keys, tabs, several
//! documents) leave the file untouched with a note.
//!
//! Every result is checked with a YAML parser before it is written: it must
//! parse as one mapping, hold exactly the wanted `enabled` and `labels`, and
//! be equal to the original in everything else. A result that fails the
//! check is not written, so a shape the line editor misreads can never
//! damage the file.
//!
//! The written values match the hub's snippet for the same mode.

use std::path::{Path, PathBuf};

use nexus_core::api::{GitConfig, PrReview};
use yaml_rust2::{Yaml, YamlLoader};

/// The schema line of a file this module creates.
const SCHEMA_LINE: &str =
    "# yaml-language-server: $schema=https://coderabbit.ai/integrations/schema.v2.json";

/// `enabled` and `labels` for a review mode; `None` for an unknown mode.
pub(crate) fn wanted(mode: &str) -> Option<(bool, Option<&'static str>)> {
    match mode {
        "release_merges" => Some((true, Some(r#"["review"]"#))),
        "all_prs" => Some((true, Some(r#"["!skip-review"]"#))),
        "on_request" | "off" => Some((false, None)),
        _ => None,
    }
}

/// The review settings when this project manages the file.
pub(crate) fn managed(cfg: Option<&GitConfig>) -> Option<&PrReview> {
    cfg.and_then(|c| c.pr_review.as_ref())
        .filter(|r| r.manage_config == Some(true) && r.provider == "coderabbit")
}

/// What applying the mode did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    Created(String),
    Changed(String),
    Unchanged(String),
    /// Not written: why.
    Skipped(String),
}

impl Outcome {
    /// One pull output line.
    pub fn line(&self) -> String {
        match self {
            Outcome::Created(f) => format!("{f}: created with reviews.auto_review"),
            Outcome::Changed(f) => format!("{f}: reviews.auto_review updated"),
            Outcome::Unchanged(f) => format!("{f}: unchanged"),
            Outcome::Skipped(why) => format!("review bot config not changed: {why}"),
        }
    }
}

/// Print the outcome as a pull line.
pub(crate) fn print(outcome: &Outcome) {
    use console::style;
    let mark = match outcome {
        Outcome::Skipped(_) => style("!").bold().yellow(),
        _ => style("REVIEW").bold().blue(),
    };
    println!("   {mark} {}", outcome.line());
}

/// The config file of `root`: `.coderabbit.yaml`, else `.coderabbit.yml`,
/// else the `.yaml` to create.
fn config_path(root: &Path) -> PathBuf {
    let yml = root.join(".coderabbit.yml");
    // `symlink_metadata`: a `.yaml` entry of any kind, also a dangling link,
    // is the config; only a missing one falls back.
    let yaml_entry = root.join(".coderabbit.yaml").symlink_metadata().is_ok();
    if !yaml_entry && yml.symlink_metadata().is_ok() {
        yml
    } else {
        root.join(".coderabbit.yaml")
    }
}

/// [`apply`] on a blocking thread (it reads, syncs and renames files).
pub(crate) async fn apply_async(root: &Path, cfg: Option<&GitConfig>) -> Option<Outcome> {
    managed(cfg)?;
    let root = root.to_path_buf();
    let cfg = cfg.cloned();
    tokio::task::spawn_blocking(move || apply(&root, cfg.as_ref()))
        .await
        .unwrap_or_else(|e| Some(Outcome::Skipped(format!("the update stopped: {e}"))))
}

/// Apply the project's review mode to the config in `root`; `None` when the
/// project does not manage the file.
pub(crate) fn apply(root: &Path, cfg: Option<&GitConfig>) -> Option<Outcome> {
    let review = managed(cfg)?;
    let Some((enabled, labels)) = wanted(&review.mode) else {
        return Some(Outcome::Skipped(format!(
            "unknown review mode {:?}",
            review.mode
        )));
    };
    let path = config_path(root);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
    {
        return Some(Outcome::Skipped(format!("{name} is a symbolic link")));
    }
    let current = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Some(Outcome::Skipped(format!("{name} cannot be read: {e}"))),
    };
    let next = match current.as_deref() {
        None => {
            let text = fresh(enabled, labels);
            if let Err(why) = verify(None, &text, enabled, labels) {
                return Some(Outcome::Skipped(format!("{name}: {why}")));
            }
            text
        }
        Some(text) => match edit(text, enabled, labels) {
            Ok(Some(t)) => t,
            Ok(None) => return Some(Outcome::Unchanged(name)),
            Err(why) => return Some(Outcome::Skipped(format!("{name}: {why}"))),
        },
    };
    // The file changed while it was edited (an editor saved it): keep that
    // version; the next pull applies the mode to it.
    match unchanged_since(&path, current.as_deref()) {
        Ok(true) => {}
        Ok(false) => {
            return Some(Outcome::Skipped(format!(
                "{name} changed while it was edited; run the pull again"
            )))
        }
        Err(e) => return Some(Outcome::Skipped(format!("{name} cannot be read: {e}"))),
    }
    if let Err(e) = write_atomically(&path, &next) {
        return Some(Outcome::Skipped(format!("{name} cannot be written: {e}")));
    }
    Some(if current.is_some() {
        Outcome::Changed(name)
    } else {
        Outcome::Created(name)
    })
}

/// Whether `path` still holds `snapshot` (`None`: no file).
fn unchanged_since(path: &Path, snapshot: Option<&str>) -> std::io::Result<bool> {
    let now = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    Ok(now.as_deref() == snapshot)
}

/// Write `text` to a temporary file next to `path` and move it into place,
/// so a failed write keeps the original config.
fn write_atomically(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(text.as_bytes())?;
    tmp.as_file().sync_all()?;
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(tmp.path(), meta.permissions());
    }
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// A new file with only the block.
fn fresh(enabled: bool, labels: Option<&str>) -> String {
    let mut out = format!("{SCHEMA_LINE}\nreviews:\n  auto_review:\n    enabled: {enabled}\n");
    if let Some(l) = labels {
        out.push_str(&format!("    labels: {l}\n"));
    }
    out
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// A document marker (`---` or `...`), alone or followed by a comment.
fn is_marker(line: &str, marker: &str) -> bool {
    line.strip_prefix(marker).is_some_and(|rest| {
        let rest = rest.trim();
        rest.is_empty() || rest.starts_with('#')
    })
}

/// Blank or comment only.
fn is_filler(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

/// `key:` at the start of `line` (after its indent): the rest after the
/// colon, or `None` when the line is another key.
fn key_rest<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let t = line.trim_start_matches(' ');
    let rest = t.strip_prefix(key)?;
    let rest = rest.strip_prefix(':')?;
    (rest.is_empty() || rest.starts_with([' ', '\t'])).then_some(rest)
}

/// The value part after `key:` must be empty or a comment: a nested block.
fn opens_block(rest: &str) -> bool {
    let t = rest.trim();
    t.is_empty() || t.starts_with('#')
}

/// A key written in a form this editor does not follow (quoted, or with
/// spaces before the colon), which could be the same key.
fn odd_key(line: &str, key: &str) -> bool {
    let t = line.trim_start_matches(' ');
    let unquoted = t.trim_start_matches(['"', '\'']);
    unquoted.starts_with(key) && key_rest(line, key).is_none() && {
        let after = &unquoted[key.len()..];
        let after = after.trim_start_matches(['"', '\'']).trim_start();
        after.starts_with(':')
    }
}

/// The end (exclusive) of the block whose key is at `start` with indent
/// `ind`: the next content line indented `ind` or less.
fn block_end(lines: &[&str], start: usize, ind: usize) -> usize {
    let mut i = start + 1;
    while i < lines.len() {
        let l = lines[i];
        if !is_filler(l) && indent(l) <= ind {
            break;
        }
        i += 1;
    }
    i
}

/// The indent of the first content line in `lines[from..to]`.
fn child_indent(lines: &[&str], from: usize, to: usize) -> Option<usize> {
    lines[from..to]
        .iter()
        .find(|l| !is_filler(l))
        .map(|l| indent(l))
}

/// The line that holds `key` directly in the block `lines[from..to]` with
/// children at `ind`.
fn find_key(
    lines: &[&str],
    from: usize,
    to: usize,
    ind: usize,
    key: &str,
) -> Result<Option<usize>, String> {
    for (i, l) in lines.iter().enumerate().take(to).skip(from) {
        if is_filler(l) || indent(l) != ind {
            continue;
        }
        if key_rest(l, key).is_some() {
            return Ok(Some(i));
        }
        if odd_key(l, key) {
            return Err(format!("`{key}` is written in a form that is not edited"));
        }
    }
    Ok(None)
}

/// What follows a scalar value (its spacing and ` # ...` comment), kept
/// when the value changes.
fn trailing_comment(rest: &str) -> &str {
    let start = rest.len() - rest.trim_start().len();
    // No value on the line (a block list follows): all of it is comment.
    if rest[start..].starts_with('#') {
        return rest;
    }
    let value = rest[start..].split(" #").next().unwrap_or("").trim_end();
    let tail = &rest[start + value.len()..];
    if tail.contains('#') {
        tail
    } else {
        ""
    }
}

/// Set `enabled` and `labels` under `reviews.auto_review` in `text`, checked
/// with the YAML parser. `Ok(None)`: already as wanted. `Err`: a shape this
/// editor leaves alone, or a result that does not pass the check.
pub(crate) fn edit(
    text: &str,
    enabled: bool,
    labels: Option<&str>,
) -> Result<Option<String>, String> {
    if text.len() > MAX_CONFIG_BYTES {
        return Err("the file is larger than a review bot config should be".into());
    }
    if uses_alias(text) {
        return Err("the file uses YAML aliases".into());
    }
    let original = parse_mapping(text).map_err(|e| format!("not edited: {e}"))?;
    let result = edit_lines(text, enabled, labels)?;
    verify_parsed(
        &original,
        result.as_deref().unwrap_or(text),
        enabled,
        labels,
    )?;
    Ok(result)
}

/// The line edit behind [`edit`], without the parser check.
fn edit_lines(text: &str, enabled: bool, labels: Option<&str>) -> Result<Option<String>, String> {
    if text.contains('\t') {
        return Err("tabs in the file".into());
    }
    // One document: at most a leading `---` (also with a comment), no
    // `...` end marker, no further `---`.
    let markers: Vec<usize> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| is_marker(l, "---") || is_marker(l, "..."))
        .map(|(i, _)| i)
        .collect();
    let first_content = text.lines().position(|l| !is_filler(l));
    let leading_only = markers.len() == 1
        && Some(markers[0]) == first_content
        && text
            .lines()
            .nth(markers[0])
            .is_some_and(|l| is_marker(l, "---"));
    if !markers.is_empty() && !leading_only {
        return Err("several YAML documents or a document end marker".into());
    }
    // Keep the file's line ending; mixed endings are not edited.
    let eol = if text.contains("\r\n") {
        if text.replace("\r\n", "").contains('\n') {
            return Err("mixed line endings".into());
        }
        "\r\n"
    } else {
        "\n"
    };
    let trailing_newline = text.ends_with('\n') || text.is_empty();
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();

    // reviews:
    let reviews = find_key(&lines, 0, lines.len(), 0, "reviews")?;
    let Some(r) = reviews else {
        // No reviews block: append one.
        let mut add = vec![
            "reviews:".to_string(),
            "  auto_review:".to_string(),
            format!("    enabled: {enabled}"),
        ];
        if let Some(l) = labels {
            add.push(format!("    labels: {l}"));
        }
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.extend(add);
        return Ok(Some(join(out, true, eol)));
    };
    if !opens_block(key_rest(lines[r], "reviews").unwrap_or("")) {
        return Err("`reviews` is not a block mapping".into());
    }
    let r_end = block_end(&lines, r, 0);
    let unit = child_indent(&lines, r + 1, r_end).unwrap_or(2);
    if unit == 0 {
        return Err("`reviews` has no indented children".into());
    }

    // auto_review:
    let Some(a) = find_key(&lines, r + 1, r_end, unit, "auto_review")? else {
        let mut add = vec![
            format!("{}auto_review:", " ".repeat(unit)),
            format!("{}enabled: {enabled}", " ".repeat(unit * 2)),
        ];
        if let Some(l) = labels {
            add.push(format!("{}labels: {l}", " ".repeat(unit * 2)));
        }
        for (k, line) in add.into_iter().enumerate() {
            out.insert(r + 1 + k, line);
        }
        return Ok(Some(join(out, trailing_newline, eol)));
    };
    if !opens_block(key_rest(lines[a], "auto_review").unwrap_or("")) {
        return Err("`reviews.auto_review` is not a block mapping".into());
    }
    let a_end = block_end(&lines, a, unit);
    let ind = child_indent(&lines, a + 1, a_end).unwrap_or(unit * 2);
    if ind <= unit {
        return Err("`reviews.auto_review` has no indented children".into());
    }
    let pad = " ".repeat(ind);

    // Edits inside auto_review, applied bottom-up so indices stay valid.
    let enabled_at = find_key(&lines, a + 1, a_end, ind, "enabled")?;
    let labels_at = find_key(&lines, a + 1, a_end, ind, "labels")?;
    if let Some(i) = enabled_at {
        let rest = key_rest(lines[i], "enabled").unwrap_or("");
        if rest.trim_start().starts_with(['&', '*', '!']) {
            return Err("`enabled` uses an anchor, alias or tag".into());
        }
        if opens_block(rest) {
            return Err("the value of `enabled` continues on the next line".into());
        }
    }

    let mut edits: Vec<(usize, usize, Vec<String>)> = Vec::new();
    // labels: the key line and its continuation (block sequence items).
    let labels_line = labels.map(|l| format!("{pad}labels: {l}"));
    match (labels_at, &labels_line) {
        (Some(i), want) => {
            let rest = key_rest(lines[i], "labels").unwrap_or("");
            let value = rest.split(" #").next().unwrap_or("").trim();
            if has_node_property(value) {
                return Err("`labels` uses an anchor, alias or tag".into());
            }
            if value.starts_with(['[', '{']) && !balanced(value) {
                return Err("`labels` is a flow list over several lines".into());
            }
            let mut j = i + 1;
            while j < a_end {
                let l = lines[j];
                let item = indent(l) == ind && l.trim_start().starts_with("- ");
                if !is_filler(l) && indent(l) <= ind && !item {
                    break;
                }
                j += 1;
            }
            // Keep blank and comment lines that end the range.
            while j > i + 1 && is_filler(lines[j - 1]) {
                j -= 1;
            }
            if lines[i + 1..j].iter().any(|l| {
                let item = l.trim_start().trim_start_matches('-').trim_start();
                !is_filler(l) && has_node_property(item.split(" #").next().unwrap_or(""))
            }) {
                return Err("`labels` uses an anchor, alias or tag".into());
            }
            let same = match want {
                Some(w) => j == i + 1 && same_value(lines[i], w),
                None => false,
            };
            if !same {
                // Comments in the replaced range stay: the key line's own
                // after the new value (or on a line of its own when the key
                // goes), the others as comment lines.
                let key_comment = trailing_comment(rest);
                let mut replacement: Vec<String> = Vec::new();
                match want {
                    Some(w) => replacement.push(format!("{w}{key_comment}")),
                    None if !key_comment.is_empty() => {
                        replacement.push(format!("{pad}{}", key_comment.trim_start()))
                    }
                    None => {}
                }
                for l in &lines[i + 1..j] {
                    if l.trim_start().starts_with('#') {
                        replacement.push(l.to_string());
                    } else if let Some(pos) = l.find(" #") {
                        replacement.push(format!("{pad}{}", l[pos..].trim_start()));
                    }
                }
                edits.push((i, j, replacement));
            }
        }
        (None, Some(w)) => {
            let after = enabled_at.map(|e| e + 1).unwrap_or(a + 1);
            edits.push((after, after, vec![w.clone()]));
        }
        (None, None) => {}
    }
    match enabled_at {
        Some(i) => {
            let rest = key_rest(lines[i], "enabled").unwrap_or("");
            let value = rest.split(" #").next().unwrap_or("").trim();
            if value != enabled.to_string() {
                let comment = trailing_comment(rest);
                edits.push((i, i + 1, vec![format!("{pad}enabled: {enabled}{comment}")]));
            }
        }
        None => edits.push((a + 1, a + 1, vec![format!("{pad}enabled: {enabled}")])),
    }
    if edits.is_empty() {
        return Ok(None);
    }
    // Bottom-up; an insertion and a replacement at the same line keep order.
    edits.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.cmp(&x.1)));
    for (from, to, repl) in edits {
        out.splice(from..to, repl);
    }
    Ok(Some(join(out, trailing_newline, eol)))
}

/// Larger files are not edited (a review bot config is a few KiB).
const MAX_CONFIG_BYTES: usize = 256 * 1024;

/// Whether `text` uses a YAML alias (`*name`) outside quotes and comments.
/// Aliases are refused before parsing: the parser copies an anchored node
/// for every alias, so nested aliases could grow without bound.
fn uses_alias(text: &str) -> bool {
    text.lines().any(|line| {
        let Some(chars) = scan(line) else {
            // An unclosed quote on one line (a multi-line scalar): judge
            // the line by its raw text.
            return line.contains('*');
        };
        let mut prev = ' ';
        for (c, outside) in chars {
            if outside && c == '#' && prev == ' ' {
                return false;
            }
            if outside && c == '*' && matches!(prev, ' ' | '[' | ',' | '{' | ':' | '-') {
                return true;
            }
            prev = c;
        }
        false
    })
}

/// The characters of `value`, each marked whether it lies outside quotes.
/// Escapes in double quotes (`\"`) and doubled single quotes (`''`) stay
/// inside. `None` when a quote is not closed.
fn scan(value: &str) -> Option<Vec<(char, bool)>> {
    let mut out = Vec::new();
    let mut quote: Option<char> = None;
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some('"') if c == '\\' => {
                out.push((c, false));
                if let Some(n) = chars.next() {
                    out.push((n, false));
                }
            }
            Some('\'') if c == '\'' && chars.peek() == Some(&'\'') => {
                out.push((c, false));
                out.push((chars.next().unwrap_or(c), false));
            }
            Some(q) if c == q => {
                quote = None;
                out.push((c, false));
            }
            Some(_) => out.push((c, false)),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                out.push((c, false));
            }
            None => out.push((c, true)),
        }
    }
    quote.is_none().then_some(out)
}

/// An anchor, alias or tag at the start of a value or of a flow item (or a
/// value that cannot be scanned).
fn has_node_property(value: &str) -> bool {
    let Some(chars) = scan(value) else {
        return true;
    };
    let mut prev = ' ';
    for (c, outside) in chars {
        if outside && matches!(c, '&' | '*' | '!') && matches!(prev, ' ' | '[' | ',' | '{') {
            return true;
        }
        prev = c;
    }
    false
}

/// Whether the brackets of a flow value close on its line (quotes aside).
fn balanced(value: &str) -> bool {
    let Some(chars) = scan(value) else {
        return false;
    };
    let mut depth = 0i32;
    for (c, outside) in chars {
        match c {
            '[' | '{' if outside => depth += 1,
            ']' | '}' if outside => depth -= 1,
            _ => {}
        }
    }
    depth == 0
}

/// Whether a `labels:` line already holds `want`'s value, as the YAML parser
/// reads both (spacing, quote style and escapes aside).
fn same_value(line: &str, want: &str) -> bool {
    let value = |s: &str| {
        let v = key_rest(s.trim_start(), "labels").unwrap_or("");
        YamlLoader::load_from_str(&format!("labels: {}", v.trim()))
            .ok()
            .and_then(|docs| docs.into_iter().next())
            .map(|d| d["labels"].clone())
            .filter(|v| matches!(v, Yaml::Array(_)))
    };
    matches!((value(line), value(want)), (Some(a), Some(b)) if a == b)
}

// ---------------------------------------------------------------------------
// Parser check
// ---------------------------------------------------------------------------

/// `text` as one YAML mapping (an empty document counts as an empty one).
fn parse_mapping(text: &str) -> Result<Yaml, String> {
    let docs =
        YamlLoader::load_from_str(text).map_err(|e| format!("the file is not valid YAML ({e})"))?;
    match docs.as_slice() {
        [] => Ok(Yaml::Hash(Default::default())),
        [Yaml::Null] => Ok(Yaml::Hash(Default::default())),
        [doc @ Yaml::Hash(_)] => {
            if has_bad_value(doc) {
                Err("the file uses a value the parser cannot resolve".into())
            } else {
                Ok(doc.clone())
            }
        }
        [_] => Err("the top level is not a mapping".into()),
        _ => Err("several YAML documents".into()),
    }
}

fn has_bad_value(y: &Yaml) -> bool {
    match y {
        Yaml::BadValue | Yaml::Alias(_) => true,
        Yaml::Array(a) => a.iter().any(has_bad_value),
        Yaml::Hash(h) => h.iter().any(|(k, v)| has_bad_value(k) || has_bad_value(v)),
        _ => false,
    }
}

fn key(name: &str) -> Yaml {
    Yaml::String(name.into())
}

/// `after` must hold exactly the wanted values and equal `before` (`None`:
/// no file) in everything else.
fn verify(
    before: Option<&str>,
    after: &str,
    enabled: bool,
    labels: Option<&str>,
) -> Result<(), String> {
    let original = parse_mapping(before.unwrap_or(""))?;
    verify_parsed(&original, after, enabled, labels)
}

fn verify_parsed(
    original: &Yaml,
    after: &str,
    enabled: bool,
    labels: Option<&str>,
) -> Result<(), String> {
    const FAILED: &str = "the edit did not pass the YAML check, so the file is left as it is";
    let result = parse_mapping(after).map_err(|_| FAILED.to_string())?;
    let auto = &result["reviews"]["auto_review"];
    if auto["enabled"] != Yaml::Boolean(enabled) {
        return Err(FAILED.into());
    }
    let want_labels = match labels {
        Some(l) => YamlLoader::load_from_str(l)
            .ok()
            .and_then(|d| d.into_iter().next())
            .unwrap_or(Yaml::BadValue),
        None => Yaml::BadValue,
    };
    if auto["labels"] != want_labels {
        return Err(FAILED.into());
    }
    if without_managed(&result, Some(original)) != without_managed(original, None) {
        return Err(FAILED.into());
    }
    Ok(())
}

/// `doc` without `enabled` and `labels` under `reviews.auto_review`. With
/// `base`, a `reviews` or `auto_review` the edit added (empty once the two
/// keys are gone) is dropped as well.
fn without_managed(doc: &Yaml, base: Option<&Yaml>) -> Yaml {
    let mut doc = doc.clone();
    let had = |path: &[&str]| {
        base.is_none_or(|b| {
            let mut node = b;
            for p in path {
                node = &node[*p];
            }
            !matches!(node, Yaml::BadValue)
        })
    };
    if let Yaml::Hash(root) = &mut doc {
        if let Some(Yaml::Hash(reviews)) = root.get_mut(&key("reviews")) {
            let mut emptied = false;
            if let Some(Yaml::Hash(auto)) = reviews.get_mut(&key("auto_review")) {
                auto.remove(&key("enabled"));
                auto.remove(&key("labels"));
                emptied = auto.is_empty();
            }
            // An empty `auto_review` reads like a bare `auto_review:`.
            if emptied {
                if had(&["reviews", "auto_review"]) {
                    // In place: `insert` would move the key to the end.
                    if let Some(v) = reviews.get_mut(&key("auto_review")) {
                        *v = Yaml::Null;
                    }
                } else {
                    reviews.remove(&key("auto_review"));
                }
            }
            if reviews.is_empty() && !had(&["reviews"]) {
                root.remove(&key("reviews"));
            }
        }
    }
    doc
}

fn join(lines: Vec<String>, trailing_newline: bool, eol: &str) -> String {
    let mut s = lines.join(eol);
    if trailing_newline {
        s.push_str(eol);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(text: &str) -> Result<Option<String>, String> {
        edit(text, true, Some(r#"["review"]"#))
    }

    fn off(text: &str) -> Result<Option<String>, String> {
        edit(text, false, None)
    }

    #[test]
    fn test_modes_match_the_hub_snippet() {
        assert_eq!(
            wanted("release_merges"),
            Some((true, Some(r#"["review"]"#)))
        );
        assert_eq!(wanted("all_prs"), Some((true, Some(r#"["!skip-review"]"#))));
        assert_eq!(wanted("on_request"), Some((false, None)));
        assert_eq!(wanted("off"), Some((false, None)));
        assert_eq!(wanted("weekly"), None);
        assert_eq!(
            fresh(true, Some(r#"["review"]"#)),
            format!("{SCHEMA_LINE}\nreviews:\n  auto_review:\n    enabled: true\n    labels: [\"review\"]\n")
        );
        assert_eq!(
            fresh(false, None),
            format!("{SCHEMA_LINE}\nreviews:\n  auto_review:\n    enabled: false\n")
        );
    }

    #[test]
    fn test_sets_values_and_keeps_everything_else() {
        let text = "\
# top comment
language: en-US
reviews:
  profile: assertive # keep me
  auto_review:
    enabled: false   # toggled by Nexus
    drafts: false
    base_branches:
      - main
  path_filters:
    - \"!dist/**\"
chat:
  auto_reply: true
";
        let out = release(text).unwrap().unwrap();
        assert_eq!(
            out,
            "\
# top comment
language: en-US
reviews:
  profile: assertive # keep me
  auto_review:
    enabled: true   # toggled by Nexus
    labels: [\"review\"]
    drafts: false
    base_branches:
      - main
  path_filters:
    - \"!dist/**\"
chat:
  auto_reply: true
"
        );
        // A second run changes nothing.
        assert_eq!(release(&out).unwrap(), None);
    }

    #[test]
    fn test_disabling_drops_labels_in_any_form() {
        let flow = "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"review\"]\n    drafts: false\n";
        assert_eq!(
            off(flow).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: false\n    drafts: false\n"
        );
        let block = "reviews:\n  auto_review:\n    enabled: true\n    labels:\n      - review\n      - other\n    drafts: false\n";
        assert_eq!(
            off(block).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: false\n    drafts: false\n"
        );
        let same_level = "reviews:\n  auto_review:\n    labels:\n    - review\n    enabled: true\n";
        assert_eq!(
            off(same_level).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: false\n"
        );
        // Switching modes replaces a block list by the flow list.
        assert_eq!(
            edit(block, true, Some(r#"["!skip-review"]"#)).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"!skip-review\"]\n    drafts: false\n"
        );
    }

    #[test]
    fn test_adds_missing_blocks() {
        assert_eq!(
            release("language: en-US\n").unwrap().unwrap(),
            "language: en-US\n\nreviews:\n  auto_review:\n    enabled: true\n    labels: [\"review\"]\n"
        );
        assert_eq!(
            release("reviews:\n    profile: chill\n").unwrap().unwrap(),
            "reviews:\n    auto_review:\n        enabled: true\n        labels: [\"review\"]\n    profile: chill\n"
        );
        assert_eq!(
            release("reviews:\n  auto_review:\n    drafts: true\n").unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"review\"]\n    drafts: true\n"
        );
    }

    #[test]
    fn test_equal_value_in_other_quotes_is_unchanged() {
        let text = "reviews:\n  auto_review:\n    enabled: true\n    labels: [ 'review' ]\n";
        assert_eq!(release(text).unwrap(), None);
    }

    #[test]
    fn test_unsupported_shapes_are_left_alone() {
        for text in [
            "reviews: {auto_review: {enabled: false}}\n",
            "reviews:\n  auto_review: {enabled: false}\n",
            "\"reviews\":\n  auto_review:\n    enabled: false\n",
            "reviews:\n  \"auto_review\":\n    enabled: false\n",
            "reviews:\n\tauto_review:\n",
            "a: 1\n---\nreviews:\n  auto_review:\n    enabled: false\n",
            "reviews:\n  auto_review:\n    enabled: *on\n",
            "reviews: &r\n  auto_review:\n    enabled: false\n",
        ] {
            assert!(release(text).is_err(), "{text:?}");
        }
        // A leading document marker is fine.
        assert!(release("---\nreviews:\n  auto_review:\n    enabled: false\n").is_ok());
    }

    #[test]
    fn test_document_markers_and_root_shape() {
        for text in [
            "a: 1\n--- # second\nreviews:\n  auto_review:\n    enabled: false\n",
            "language: en\n...\n",
            "--- \nlanguage: en\n---\n",
            "{language: en-US}\n",
            "  language: en-US\n  reviews:\n    auto_review:\n      enabled: false\n",
            "- a\n- b\n",
        ] {
            assert!(release(text).is_err(), "{text:?}");
        }
        assert!(release("--- # config\nlanguage: en\n").unwrap().is_some());
        assert!(release("# c\n---\nlanguage: en\n").unwrap().is_some());
    }

    #[test]
    fn test_anchored_or_multiline_labels_are_left_alone() {
        for text in [
            "reviews:\n  auto_review:\n    enabled: true\n    labels: &shared [\"review\"]\n    base_branches: *shared\n",
            "reviews:\n  auto_review:\n    enabled: true\n    labels: *shared\n",
            "reviews:\n  auto_review:\n    enabled: true\n    labels:\n      - &l review\n",
            "reviews:\n  auto_review:\n    enabled: false\n    labels: [\n      \"old\"\n    ]\n    drafts: false\n",
        ] {
            assert!(off(text).is_err(), "{text:?}");
            assert!(release(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn test_escaped_quotes_and_odd_roots_are_left_alone() {
        for text in [
            "hello\n",
            "\"a: b\"\n",
            "reviews:\n  auto_review:\n    enabled: false\n    labels: [\"foo\\\"]bar\\\"\", old\n    ]\n    drafts: false\n",
            "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"a\\\"\", &shared \"b\\\"\"]\n    base_branches: [*shared]\n",
            "reviews:\n  auto_review:\n    enabled:\n      true\n",
        ] {
            assert!(off(text).is_err(), "{text:?}");
        }
        assert!(same_value(
            r#"labels: ["a\"b", 'it''s']"#,
            r#"labels: ['a"b', "it's"]"#
        ));
        assert!(release("\"language\": en\n").unwrap().is_some());
        assert!(release("key: \"a: b\"\n").unwrap().is_some());
    }

    #[test]
    fn test_parser_check_covers_what_the_lines_miss() {
        // An escape the line compare would read as "review".
        let text = "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"\\review\"]\n";
        assert_eq!(
            release(text).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"review\"]\n"
        );
        // A quote in the comment of the first line is no problem.
        assert!(release("language: en # user's preference\n")
            .unwrap()
            .is_some());
        // Invalid YAML or a non-mapping top level is never edited.
        for text in ["a: [1\n", "hello\n", "  a: 1\n  b: 2\n", "- x\n"] {
            assert!(release(text).is_err(), "{text:?}");
        }
        // An empty file gets the block.
        assert!(release("").unwrap().is_some());
        // A bare auto_review: is filled in.
        assert_eq!(
            off("reviews:\n  auto_review:\n  profile: chill\n")
                .unwrap()
                .unwrap(),
            "reviews:\n  auto_review:\n    enabled: false\n  profile: chill\n"
        );
        // The check itself: other keys may not change.
        let original = parse_mapping("a: 1\n").unwrap();
        let changed = "a: 2\nreviews:\n  auto_review:\n    enabled: false\n";
        assert!(verify_parsed(&original, changed, false, None).is_err());
        let kept = "a: 1\nreviews:\n  auto_review:\n    enabled: false\n";
        assert!(verify_parsed(&original, kept, false, None).is_ok());
    }

    #[test]
    fn test_label_comments_are_kept() {
        let text = "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"old\"] # repository policy\n";
        assert_eq!(
            release(text).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"review\"] # repository policy\n"
        );
        assert_eq!(
            off(text).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: false\n    # repository policy\n"
        );
        let block = "reviews:\n  auto_review:\n    enabled: true\n    labels:\n      # the release label\n      - old # was here\n      - other\n    drafts: false\n";
        assert_eq!(
            release(block).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"review\"]\n      # the release label\n    # was here\n    drafts: false\n"
        );
    }

    #[test]
    fn test_spaces_inside_quoted_labels_count() {
        let text = "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"re view\"]\n";
        assert!(release(text).unwrap().is_some());
        let unquoted = "reviews:\n  auto_review:\n    enabled: true\n    labels: [ review ]\n";
        assert_eq!(release(unquoted).unwrap(), None);
        assert!(same_value(
            r#"labels: ["a b", 'c' , d ]"#,
            r#"labels: ["a b", "c", "d"]"#
        ));
    }

    #[cfg(unix)]
    #[test]
    fn test_dangling_yaml_link_is_not_skipped_for_yml() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("missing", dir.path().join(".coderabbit.yaml")).unwrap();
        std::fs::write(dir.path().join(".coderabbit.yml"), "language: de\n").unwrap();
        let c = GitConfig {
            pr_review: Some(PrReview {
                provider: "coderabbit".into(),
                mode: "all_prs".into(),
                manage_config: Some(true),
            }),
            ..Default::default()
        };
        assert!(matches!(
            apply(dir.path(), Some(&c)),
            Some(Outcome::Skipped(_))
        ));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".coderabbit.yml")).unwrap(),
            "language: de\n"
        );
    }

    #[test]
    fn test_write_keeps_permissions_and_replaces_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".coderabbit.yaml");
        std::fs::write(&path, "old\n").unwrap();
        write_atomically(&path, "new\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new\n");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
            write_atomically(&path, "newer\n").unwrap();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o640);
        }
    }

    #[test]
    fn test_label_key_comment_is_kept() {
        let text = "reviews:\n  auto_review:\n    enabled: true\n    labels: # repository policy\n      - old\n";
        assert_eq!(
            release(text).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"review\"] # repository policy\n"
        );
        assert_eq!(
            off(text).unwrap().unwrap(),
            "reviews:\n  auto_review:\n    enabled: false\n    # repository policy\n"
        );
    }

    #[test]
    fn test_crlf_is_preserved_and_mixed_endings_refused() {
        let crlf = "language: en\r\nreviews:\r\n  auto_review:\r\n    enabled: false\r\n";
        assert_eq!(
            release(crlf).unwrap().unwrap(),
            "language: en\r\nreviews:\r\n  auto_review:\r\n    enabled: true\r\n    labels: [\"review\"]\r\n"
        );
        assert!(release("a: 1\r\nb: 2\n").is_err());
    }

    #[test]
    fn test_alias_is_refused_before_parsing() {
        // A star in quotes or comments is no alias.
        let bomb = "a: &a [x, x]\nb: &b [*a, *a]\nc: [*b, *b]\n";
        assert!(release(bomb).is_err());
        assert!(release("path_filters: [\"!dist/**\"] # all *.js\n")
            .unwrap()
            .is_some());
    }

    #[test]
    fn test_oversize_file_is_refused() {
        assert!(release(&"a: 1\n".repeat(60_000)).is_err());
    }

    #[test]
    fn test_unchanged_since_detects_a_concurrent_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".coderabbit.yaml");
        assert!(unchanged_since(&path, None).unwrap());
        std::fs::write(&path, "language: en\n").unwrap();
        assert!(!unchanged_since(&path, None).unwrap());
        assert!(unchanged_since(&path, Some("language: en\n")).unwrap());
        std::fs::write(&path, "language: de\n").unwrap();
        assert!(!unchanged_since(&path, Some("language: en\n")).unwrap());
    }

    #[test]
    fn test_apply_only_when_managed() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = |manage: Option<bool>, provider: &str, mode: &str| GitConfig {
            pr_review: Some(PrReview {
                provider: provider.into(),
                mode: mode.into(),
                manage_config: manage,
            }),
            ..Default::default()
        };
        let other = "reviews:\n  auto_review:\n    enabled: false # mine\n";
        std::fs::write(dir.path().join(".coderabbit.yaml"), other).unwrap();
        for c in [
            cfg(None, "coderabbit", "all_prs"),
            cfg(Some(false), "coderabbit", "all_prs"),
            cfg(Some(true), "none", "off"),
        ] {
            assert_eq!(apply(dir.path(), Some(&c)), None);
        }
        assert_eq!(apply(dir.path(), None), None);
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".coderabbit.yaml")).unwrap(),
            other
        );

        let managed = cfg(Some(true), "coderabbit", "release_merges");
        assert_eq!(
            apply(dir.path(), Some(&managed)),
            Some(Outcome::Changed(".coderabbit.yaml".into()))
        );
        assert_eq!(
            apply(dir.path(), Some(&managed)),
            Some(Outcome::Unchanged(".coderabbit.yaml".into()))
        );
        let on_request = cfg(Some(true), "coderabbit", "on_request");
        apply(dir.path(), Some(&on_request));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".coderabbit.yaml")).unwrap(),
            "reviews:\n  auto_review:\n    enabled: false # mine\n"
        );
    }

    #[test]
    fn test_apply_prefers_yaml_then_yml_then_creates() {
        let dir = tempfile::tempdir().unwrap();
        let c = GitConfig {
            pr_review: Some(PrReview {
                provider: "coderabbit".into(),
                mode: "all_prs".into(),
                manage_config: Some(true),
            }),
            ..Default::default()
        };
        std::fs::write(dir.path().join(".coderabbit.yml"), "language: de\n").unwrap();
        assert_eq!(
            apply(dir.path(), Some(&c)),
            Some(Outcome::Changed(".coderabbit.yml".into()))
        );
        assert!(!dir.path().join(".coderabbit.yaml").exists());

        let fresh_dir = tempfile::tempdir().unwrap();
        assert_eq!(
            apply(fresh_dir.path(), Some(&c)),
            Some(Outcome::Created(".coderabbit.yaml".into()))
        );
        let text = std::fs::read_to_string(fresh_dir.path().join(".coderabbit.yaml")).unwrap();
        assert!(text.starts_with(SCHEMA_LINE));
        assert!(text.contains("labels: [\"!skip-review\"]"));
    }
}
