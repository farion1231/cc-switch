//! Format-preserving JSONC/JSON5 editing shared by config business layers.
//! File selection, locking, snapshots and rollback belong to the caller.
use crate::error::AppError;
use json_five::rt::parser::{
    ArrayValueContext as RtArrayValueContext, JSONArrayContext as RtJSONArrayContext,
    JSONArrayValue as RtJSONArrayValue, JSONKeyValuePair as RtJSONKeyValuePair,
    JSONObjectContext as RtJSONObjectContext, JSONText as RtJSONText, JSONValue as RtJSONValue,
    KeyValuePairContext as RtKeyValuePairContext,
};
use json_five::tokenize::{tokenize_rt_str, TokType};
use serde_json::Value;

pub(crate) struct JsoncDocument {
    original_source: String,
    original_value: Value,
    semantic: Value,
    text: RtJSONText,
    order_modified: bool,
}

impl JsoncDocument {
    pub(crate) fn parse(source: &str) -> Result<Self, AppError> {
        Self::parse_root(source, false)
    }

    pub(crate) fn parse_array(source: &str) -> Result<Self, AppError> {
        Self::parse_root(source, true)
    }

    fn parse_root(source: &str, array: bool) -> Result<Self, AppError> {
        let semantic: Value = json5::from_str(source)
            .map_err(|e| AppError::Config(format!("Failed to parse JSONC config: {e}")))?;
        if !(if array {
            semantic.is_array()
        } else {
            semantic.is_object()
        }) {
            return Err(AppError::Config(
                if array {
                    "JSONC config root must be a JSON array"
                } else {
                    "JSONC config root must be a JSON object"
                }
                .into(),
            ));
        }
        let text = parse_round_trip(source)?;
        Ok(Self {
            original_source: source.to_string(),
            original_value: semantic.clone(),
            semantic,
            text,
            order_modified: false,
        })
    }

    pub(crate) fn value(&self) -> &Value {
        &self.semantic
    }

    /// Remove selected root-array entries without reserializing the retained
    /// entries. Their comments and formatting stay attached to the same values.
    pub(crate) fn retain_array(&mut self, keep: impl Fn(&Value) -> bool) -> Result<(), AppError> {
        let (RtJSONValue::JSONArray { values, context }, Value::Array(current)) =
            (&mut self.text.value, &mut self.semantic)
        else {
            return Err(AppError::Config(
                "JSONC config root must be a JSON array".into(),
            ));
        };
        for index in (0..current.len()).rev() {
            if !keep(&current[index]) {
                remove_array_value_at(values, context, index);
                current.remove(index);
            }
        }
        Ok(())
    }

    pub(crate) fn original_source(&self) -> &str {
        &self.original_source
    }

    pub(crate) fn root_key_count(&self, name: &str) -> Result<usize, AppError> {
        let RtJSONValue::JSONObject {
            key_value_pairs, ..
        } = &self.text.value
        else {
            return Err(AppError::Config(
                "JSONC config root must be a JSON object".into(),
            ));
        };
        let mut count = 0;
        for pair in key_value_pairs {
            if json5_key_name(&pair.key)? == name {
                count += 1;
            }
        }
        Ok(count)
    }

    pub(crate) fn apply(&mut self, desired: &Value) -> Result<bool, AppError> {
        self.apply_with_ordered_objects(desired, |_| false)
    }

    pub(crate) fn apply_with_ordered_objects(
        &mut self,
        desired: &Value,
        is_ordered: impl Fn(&[String]) -> bool,
    ) -> Result<bool, AppError> {
        let array = self.semantic.is_array();
        if !(if array {
            desired.is_array()
        } else {
            desired.is_object()
        }) {
            return Err(AppError::Config(
                if array {
                    "JSONC config root must be a JSON array"
                } else {
                    "JSONC config root must be a JSON object"
                }
                .into(),
            ));
        }
        let line_ending = if self.original_source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut path = Vec::new();
        let changed = merge_rt_value(
            &mut self.text.value,
            &self.semantic,
            desired,
            "",
            line_ending,
            &mut path,
            &is_ordered,
        )?;
        self.semantic = desired.clone();
        self.order_modified =
            !values_equal_with_order(&self.original_value, &self.semantic, &is_ordered);
        Ok(changed)
    }

    pub(crate) fn validated_source(&self) -> Result<String, AppError> {
        let source = self.text.to_string();
        parse_round_trip(&source).map_err(|e| {
            AppError::Config(format!(
                "Refusing to write invalid JSONC config after round-trip serialization: {e}"
            ))
        })?;
        let reparsed: Value = json5::from_str(&source).map_err(|e| {
            AppError::Config(format!(
                "Refusing to write invalid JSONC config after round-trip serialization: {e}"
            ))
        })?;
        if reparsed != self.semantic {
            return Err(AppError::Config(
                "Refusing to write JSONC config: serialized output does not match the intended state".into()
            ));
        }
        if self.semantic == self.original_value && !self.order_modified {
            Ok(self.original_source.clone())
        } else {
            Ok(source)
        }
    }

    #[cfg(test)]
    pub(crate) fn corrupt_output_for_test(&mut self, parseable: bool) {
        self.text.value = if parseable {
            RtJSONValue::Null
        } else {
            RtJSONValue::Identifier("{".into())
        };
    }
}

pub(crate) fn parse_round_trip(source: &str) -> Result<RtJSONText, AppError> {
    let mut tokens = tokenize_rt_str(source)
        .map_err(|e| AppError::Config(format!("Failed to tokenize JSONC config: {e}")))?;
    // json-five 0.3.1 consumes the closing slash of a block comment but leaves
    // its exclusive end offset on that slash. Line comments ending at EOF or
    // U+2028/U+2029 can also end inside the last UTF-8 character. Repair only
    // these token boundaries; leave the source and already valid spans intact.
    for (start, kind, end) in &mut tokens.tok_spans {
        if *kind == TokType::BlockComment
            && source.as_bytes().get(*end) == Some(&b'/')
            && source
                .get(*start..*end)
                .is_some_and(|text| text.ends_with('*'))
        {
            *end += 1;
        }
        if *kind == TokType::LineComment {
            while *end < source.len() && !source.is_char_boundary(*end) {
                *end += 1;
            }
        }
    }
    json_five::rt::parser::from_tokens(&tokens).map_err(|e| {
        AppError::Config(format!(
            "Failed to parse round-trip JSONC config: {}",
            e.message
        ))
    })
}

fn json5_key_name(key: &RtJSONValue) -> Result<String, AppError> {
    // RT strings/identifiers contain source escapes, not decoded key names.
    // Let json5 decode all three key spellings, including Unicode escapes.
    let object: serde_json::Map<String, Value> = json5::from_str(&format!("{{{key}:null}}"))
        .map_err(|e| AppError::Config(format!("Failed to decode JSONC key: {e}")))?;
    object
        .into_iter()
        .next()
        .map(|(key, _)| key)
        .ok_or_else(|| AppError::Config("Missing JSONC key".into()))
}

fn extract_trailing_indent(separator_ws: &str) -> String {
    separator_ws
        .rsplit_once('\n')
        .map(|(_, tail)| {
            tail.chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect()
        })
        .unwrap_or_default()
}

fn ensure_object_context(context: &mut Option<RtJSONObjectContext>) -> &mut RtJSONObjectContext {
    context.get_or_insert_with(|| RtJSONObjectContext {
        wsc: (String::new(),),
    })
}

fn ensure_kvp_context(
    pair: &mut json_five::rt::parser::JSONKeyValuePair,
) -> &mut RtKeyValuePairContext {
    pair.context.get_or_insert_with(|| RtKeyValuePairContext {
        wsc: (String::new(), String::new(), String::new(), None),
    })
}

fn ensure_array_context(context: &mut Option<RtJSONArrayContext>) -> &mut RtJSONArrayContext {
    context.get_or_insert_with(|| RtJSONArrayContext {
        wsc: (String::new(),),
    })
}

fn ensure_array_value_context(value: &mut RtJSONArrayValue) -> &mut RtArrayValueContext {
    value.context.get_or_insert_with(|| RtArrayValueContext {
        wsc: (String::new(), None),
    })
}

fn object_layout(
    pairs: &[RtJSONKeyValuePair],
    context: &Option<RtJSONObjectContext>,
    parent_indent: &str,
) -> (bool, String) {
    let mut is_multiline = false;
    let mut child_indent = None;

    if let Some(context) = context {
        if context.wsc.0.contains('\n') {
            is_multiline = true;
            child_indent = Some(extract_trailing_indent(&context.wsc.0));
        }
    }
    for pair in pairs {
        if let Some(context) = &pair.context {
            is_multiline |= context.wsc.0.contains('\n')
                || context.wsc.1.contains('\n')
                || context.wsc.2.contains('\n')
                || context
                    .wsc
                    .3
                    .as_ref()
                    .is_some_and(|whitespace| whitespace.contains('\n'));
            if child_indent.is_none() {
                child_indent = context
                    .wsc
                    .3
                    .as_ref()
                    .filter(|whitespace| whitespace.contains('\n'))
                    .map(|whitespace| extract_trailing_indent(whitespace));
            }
        }
    }

    let child_indent = child_indent
        .filter(|indent| !indent.is_empty())
        .unwrap_or_else(|| format!("{parent_indent}  "));
    (is_multiline, child_indent)
}

fn array_layout(
    values: &[RtJSONArrayValue],
    context: &Option<RtJSONArrayContext>,
    parent_indent: &str,
) -> (bool, String) {
    let mut is_multiline = false;
    let mut child_indent = None;

    if let Some(context) = context {
        if context.wsc.0.contains('\n') {
            is_multiline = true;
            child_indent = Some(extract_trailing_indent(&context.wsc.0));
        }
    }
    for value in values {
        if let Some(context) = &value.context {
            is_multiline |= context.wsc.0.contains('\n')
                || context
                    .wsc
                    .1
                    .as_ref()
                    .is_some_and(|whitespace| whitespace.contains('\n'));
            if child_indent.is_none() {
                child_indent = context
                    .wsc
                    .1
                    .as_ref()
                    .filter(|whitespace| whitespace.contains('\n'))
                    .map(|whitespace| extract_trailing_indent(whitespace));
            }
        }
    }

    let child_indent = child_indent
        .filter(|indent| !indent.is_empty())
        .unwrap_or_else(|| format!("{parent_indent}  "));
    (is_multiline, child_indent)
}

fn remove_object_pair_at(
    pairs: &mut Vec<RtJSONKeyValuePair>,
    context: &mut Option<RtJSONObjectContext>,
    index: usize,
) {
    let removed = pairs.remove(index);
    let Some(removed_context) = removed.context else {
        return;
    };

    if index < pairs.len() {
        let after_comma = removed_context.wsc.3.unwrap_or_default();
        if index == 0 {
            let leading = &mut ensure_object_context(context).wsc.0;
            *leading = merge_gap(leading, &after_comma, Gap::Before);
        } else {
            let previous = ensure_kvp_context(&mut pairs[index - 1]);
            let separator = previous.wsc.3.take().unwrap_or_default();
            previous.wsc.3 = Some(merge_gap(&separator, &after_comma, Gap::Before));
        }
    } else if index == 0 {
        let object_context = ensure_object_context(context);
        object_context.wsc.0.push_str(&removed_context.wsc.2);
        if let Some(after_comma) = removed_context.wsc.3 {
            object_context.wsc.0.push_str(&after_comma);
        }
    } else {
        let previous = ensure_kvp_context(&mut pairs[index - 1]);
        let separator = previous.wsc.3.take().unwrap_or_default();
        if let Some(after_comma) = removed_context.wsc.3 {
            previous.wsc.3 = Some(merge_gap(&separator, &after_comma, Gap::After));
        } else {
            let tail = merge_gap(&separator, &removed_context.wsc.2, Gap::After);
            previous.wsc.2.push_str(&tail);
        }
    }
}

/// 删掉一个成员后，它前后的两段空白（含注释）合成一段。两段都只是空白时只留一段，
/// 不然换行加缩进会叠两遍、留下一行空格：删第一个或中间的成员留前一段（下一个成员原样缩进），
/// 删最后一个留后一段（收尾的括号缩进不变）。有注释的照旧拼接，不丢注释。
#[derive(Clone, Copy)]
enum Gap {
    Before,
    After,
}

fn merge_gap(before: &str, after: &str, keep: Gap) -> String {
    let blank = |text: &str| text.chars().all(char::is_whitespace);
    match (blank(before), blank(after)) {
        (true, true) => match keep {
            Gap::Before => before.to_string(),
            Gap::After => after.to_string(),
        },
        (true, false) => after.to_string(),
        (false, true) => before.to_string(),
        (false, false) => format!("{before}{after}"),
    }
}

fn remove_array_value_at(
    values: &mut Vec<RtJSONArrayValue>,
    context: &mut Option<RtJSONArrayContext>,
    index: usize,
) {
    let removed = values.remove(index);
    let Some(removed_context) = removed.context else {
        return;
    };

    if index < values.len() {
        let after_comma = removed_context.wsc.1.unwrap_or_default();
        if index == 0 {
            let leading = &mut ensure_array_context(context).wsc.0;
            *leading = merge_gap(leading, &after_comma, Gap::Before);
        } else {
            let previous = ensure_array_value_context(&mut values[index - 1]);
            let separator = previous.wsc.1.take().unwrap_or_default();
            previous.wsc.1 = Some(merge_gap(&separator, &after_comma, Gap::Before));
        }
    } else if index == 0 {
        let array_context = ensure_array_context(context);
        array_context.wsc.0.push_str(&removed_context.wsc.0);
        if let Some(after_comma) = removed_context.wsc.1 {
            array_context.wsc.0.push_str(&after_comma);
        }
    } else {
        let previous = ensure_array_value_context(&mut values[index - 1]);
        let separator = previous.wsc.1.take().unwrap_or_default();
        if let Some(after_comma) = removed_context.wsc.1 {
            previous.wsc.1 = Some(merge_gap(&separator, &after_comma, Gap::After));
        } else {
            let tail = merge_gap(&separator, &removed_context.wsc.0, Gap::After);
            previous.wsc.0.push_str(&tail);
        }
    }
}

fn append_object_pair(
    pairs: &mut Vec<RtJSONKeyValuePair>,
    context: &mut Option<RtJSONObjectContext>,
    key: &str,
    value: &Value,
    parent_indent: &str,
    line_ending: &str,
) -> Result<(), AppError> {
    let (is_multiline, child_indent) = object_layout(pairs, context, parent_indent);
    let separator = if is_multiline {
        format!("{line_ending}{child_indent}")
    } else {
        String::new()
    };
    let mut pair = RtJSONKeyValuePair {
        key: value_to_rt_value(&Value::String(key.to_string()), "", line_ending)?,
        value: value_to_rt_value(value, &child_indent, line_ending)?,
        context: Some(RtKeyValuePairContext {
            wsc: (String::new(), " ".to_string(), String::new(), None),
        }),
    };

    if let Some(previous) = pairs.last_mut() {
        let previous_context = ensure_kvp_context(previous);
        let trailing_comma = previous_context.wsc.3.is_some();
        let closing_ws = previous_context
            .wsc
            .3
            .take()
            .unwrap_or_else(|| std::mem::take(&mut previous_context.wsc.2));
        previous_context.wsc.3 = Some(separator);
        if trailing_comma {
            ensure_kvp_context(&mut pair).wsc.3 = Some(closing_ws);
        } else {
            ensure_kvp_context(&mut pair).wsc.2 = closing_ws;
        }
    } else {
        let object_context = ensure_object_context(context);
        let closing_ws = std::mem::take(&mut object_context.wsc.0);
        object_context.wsc.0 = separator;
        ensure_kvp_context(&mut pair).wsc.2 = closing_ws;
    }

    pairs.push(pair);
    Ok(())
}

fn append_array_value(
    values: &mut Vec<RtJSONArrayValue>,
    context: &mut Option<RtJSONArrayContext>,
    value: &Value,
    parent_indent: &str,
    line_ending: &str,
) -> Result<(), AppError> {
    let (is_multiline, child_indent) = array_layout(values, context, parent_indent);
    let separator = if is_multiline {
        format!("{line_ending}{child_indent}")
    } else {
        String::new()
    };
    let mut array_value = RtJSONArrayValue {
        value: value_to_rt_value(value, &child_indent, line_ending)?,
        context: Some(RtArrayValueContext {
            wsc: (String::new(), None),
        }),
    };

    if let Some(previous) = values.last_mut() {
        let previous_context = ensure_array_value_context(previous);
        let trailing_comma = previous_context.wsc.1.is_some();
        let closing_ws = previous_context
            .wsc
            .1
            .take()
            .unwrap_or_else(|| std::mem::take(&mut previous_context.wsc.0));
        previous_context.wsc.1 = Some(separator);
        if trailing_comma {
            ensure_array_value_context(&mut array_value).wsc.1 = Some(closing_ws);
        } else {
            ensure_array_value_context(&mut array_value).wsc.0 = closing_ws;
        }
    } else {
        let array_context = ensure_array_context(context);
        let closing_ws = std::mem::take(&mut array_context.wsc.0);
        array_context.wsc.0 = separator;
        ensure_array_value_context(&mut array_value).wsc.0 = closing_ws;
    }

    values.push(array_value);
    Ok(())
}

pub(crate) fn values_equal_with_order(
    a: &Value,
    b: &Value,
    is_ordered: impl Fn(&[String]) -> bool,
) -> bool {
    values_equal_with_order_at(a, b, &mut Vec::new(), &is_ordered)
}

fn values_equal_with_order_at(
    a: &Value,
    b: &Value,
    path: &mut Vec<String>,
    is_ordered: &dyn Fn(&[String]) -> bool,
) -> bool {
    if a != b {
        return false;
    }
    match (a, b) {
        (Value::Object(map_a), Value::Object(map_b)) => {
            if is_ordered(path) && !map_a.keys().eq(map_b.keys()) {
                return false;
            }
            for (key, value_a) in map_a {
                path.push(key.clone());
                let equal = values_equal_with_order_at(value_a, &map_b[key], path, is_ordered);
                path.pop();
                if !equal {
                    return false;
                }
            }
            true
        }
        (Value::Array(arr_a), Value::Array(arr_b)) => arr_a
            .iter()
            .zip(arr_b.iter())
            .all(|(va, vb)| values_equal_with_order_at(va, vb, path, is_ordered)),
        _ => true,
    }
}

fn has_comment_or_text(ws: &str) -> bool {
    !ws.chars().all(char::is_whitespace)
}

fn split_post_comma_comment(after_comma: &str) -> (String, String) {
    if let Some(newline_idx) = after_comma.find('\n') {
        let same_line = &after_comma[..newline_idx];
        let trimmed = same_line.trim_end_matches('\r');
        if has_comment_or_text(trimmed) {
            let line_end = if same_line.ends_with('\r') {
                newline_idx - 1
            } else {
                newline_idx
            };
            return (
                after_comma[..line_end].to_string(),
                after_comma[line_end..].to_string(),
            );
        }
    }
    (String::new(), after_comma.to_string())
}

fn split_closing_whitespace(after_value: &str) -> (String, String) {
    if let Some(last_nl) = after_value.rfind('\n') {
        let before = &after_value[..last_nl];
        let tail = &after_value[last_nl..];
        let nl_start = if before.ends_with('\r') {
            last_nl - 1
        } else {
            last_nl
        };
        let prefix = &after_value[..nl_start];
        if !has_comment_or_text(tail) && !prefix.contains("//") {
            return (prefix.to_string(), after_value[nl_start..].to_string());
        }
    }
    if !has_comment_or_text(after_value) {
        (String::new(), after_value.to_string())
    } else {
        (after_value.to_string(), String::new())
    }
}

fn join_post_comma_and_trivia(post: &str, trivia: &str, line_ending: &str) -> String {
    if post.is_empty() {
        return trivia.to_string();
    }
    if trivia.starts_with('\n') || trivia.starts_with("\r\n") {
        format!("{post}{trivia}")
    } else {
        format!("{post}{line_ending}{trivia}")
    }
}

fn reorder_object_pairs(
    pairs: &mut Vec<RtJSONKeyValuePair>,
    context: &mut Option<RtJSONObjectContext>,
    desired: &serde_json::Map<String, Value>,
    parent_indent: &str,
    line_ending: &str,
) -> Result<bool, AppError> {
    if pairs.len() <= 1 {
        return Ok(false);
    }

    let mut existing_keys = Vec::with_capacity(pairs.len());
    let mut seen = std::collections::HashSet::with_capacity(pairs.len());
    for pair in pairs.iter() {
        let key = json5_key_name(&pair.key)?;
        if !seen.insert(key.clone()) {
            return Err(AppError::Config(format!(
                "Cannot edit duplicate JSONC key: {key}"
            )));
        }
        existing_keys.push(key);
    }

    if existing_keys.len() == desired.len()
        && existing_keys
            .iter()
            .zip(desired.keys())
            .all(|(a, b)| a == b)
    {
        return Ok(false);
    }

    let (is_multiline, child_indent) = object_layout(pairs, context, parent_indent);
    let default_sep = if is_multiline {
        format!("{line_ending}{child_indent}")
    } else {
        " ".to_string()
    };
    let orig_first_leading = std::mem::take(&mut ensure_object_context(context).wsc.0);
    let default_first_leading = if !has_comment_or_text(&orig_first_leading) {
        orig_first_leading.clone()
    } else if is_multiline {
        format!("{line_ending}{child_indent}")
    } else {
        String::new()
    };

    let n = pairs.len();
    let had_trailing_comma = pairs[n - 1]
        .context
        .as_ref()
        .and_then(|c| c.wsc.3.as_ref())
        .is_some();

    let mut leadings = vec![String::new(); n];
    let mut post_commas = vec![String::new(); n];
    leadings[0] = orig_first_leading;

    for i in 0..n - 1 {
        let after_comma = ensure_kvp_context(&mut pairs[i])
            .wsc
            .3
            .take()
            .unwrap_or_default();
        let (post, next_lead) = split_post_comma_comment(&after_comma);
        post_commas[i] = post;
        leadings[i + 1] = next_lead;
    }

    let closing_ws = if had_trailing_comma {
        let raw_closing = ensure_kvp_context(&mut pairs[n - 1])
            .wsc
            .3
            .take()
            .unwrap_or_default();
        let (post, rest) = split_post_comma_comment(&raw_closing);
        post_commas[n - 1] = post;
        rest
    } else {
        let last_ctx = ensure_kvp_context(&mut pairs[n - 1]);
        let (inline, closing) = split_closing_whitespace(&last_ctx.wsc.2);
        last_ctx.wsc.2 = inline;
        closing
    };

    let mut by_key: std::collections::HashMap<String, (RtJSONKeyValuePair, String, String)> =
        existing_keys
            .into_iter()
            .zip(pairs.drain(..))
            .zip(leadings)
            .zip(post_commas)
            .map(|(((key, pair), lead), post)| (key, (pair, lead, post)))
            .collect();

    let mut reordered: Vec<(RtJSONKeyValuePair, String, String)> = Vec::with_capacity(n);
    for key in desired.keys() {
        if let Some(item) = by_key.remove(key) {
            reordered.push(item);
        }
    }
    for (_, item) in by_key {
        reordered.push(item);
    }

    let first_lead = if has_comment_or_text(&reordered[0].1) {
        reordered[0].1.clone()
    } else {
        default_first_leading
    };
    ensure_object_context(context).wsc.0 = first_lead;

    for i in 0..reordered.len() {
        let is_last = i + 1 == reordered.len();
        if !is_last {
            let next_lead = if has_comment_or_text(&reordered[i + 1].1) {
                reordered[i + 1].1.clone()
            } else {
                default_sep.clone()
            };
            let post = reordered[i].2.clone();
            ensure_kvp_context(&mut reordered[i].0).wsc.3 =
                Some(join_post_comma_and_trivia(&post, &next_lead, line_ending));
        } else {
            let post = reordered[i].2.clone();
            let last_ctx = ensure_kvp_context(&mut reordered[i].0);
            if had_trailing_comma || !post.is_empty() {
                last_ctx.wsc.3 = Some(join_post_comma_and_trivia(&post, &closing_ws, line_ending));
            } else {
                last_ctx.wsc.3 = None;
                last_ctx.wsc.2.push_str(&closing_ws);
            }
        }
    }

    *pairs = reordered.into_iter().map(|(pair, _, _)| pair).collect();
    Ok(true)
}

fn merge_rt_value(
    round_trip: &mut RtJSONValue,
    current: &Value,
    desired: &Value,
    parent_indent: &str,
    line_ending: &str,
    path: &mut Vec<String>,
    is_ordered: &dyn Fn(&[String]) -> bool,
) -> Result<bool, AppError> {
    if values_equal_with_order_at(current, desired, path, is_ordered) {
        return Ok(false);
    }

    match (round_trip, current, desired) {
        (
            RtJSONValue::JSONObject {
                key_value_pairs,
                context,
            },
            Value::Object(current),
            Value::Object(desired),
        ) => {
            let (_, child_indent) = object_layout(key_value_pairs, context, parent_indent);
            let mut changed = false;
            let mut seen = std::collections::HashSet::new();
            let mut index = 0;
            while index < key_value_pairs.len() {
                let key = json5_key_name(&key_value_pairs[index].key)?;
                let Some(desired_value) = desired.get(&key) else {
                    remove_object_pair_at(key_value_pairs, context, index);
                    changed = true;
                    continue;
                };
                if !seen.insert(key.clone()) {
                    if current.get(&key) == Some(desired_value) {
                        index += 1;
                        continue;
                    }
                    return Err(AppError::Config(format!(
                        "Cannot edit duplicate JSONC key: {key}"
                    )));
                }

                let current_value = current.get(&key).unwrap_or(&Value::Null);
                path.push(key);
                changed |= merge_rt_value(
                    &mut key_value_pairs[index].value,
                    current_value,
                    desired_value,
                    &child_indent,
                    line_ending,
                    path,
                    is_ordered,
                )?;
                path.pop();
                index += 1;
            }

            for (key, desired_value) in desired {
                if seen.contains(key) {
                    continue;
                }
                append_object_pair(
                    key_value_pairs,
                    context,
                    key,
                    desired_value,
                    parent_indent,
                    line_ending,
                )?;
                changed = true;
            }
            if is_ordered(path) {
                changed |= reorder_object_pairs(
                    key_value_pairs,
                    context,
                    desired,
                    parent_indent,
                    line_ending,
                )?;
            }
            Ok(changed)
        }
        (
            RtJSONValue::JSONArray { values, context },
            Value::Array(current),
            Value::Array(desired),
        ) => {
            let (_, child_indent) = array_layout(values, context, parent_indent);
            let common_len = values.len().min(current.len()).min(desired.len());
            let mut changed = false;
            for index in 0..common_len {
                changed |= merge_rt_value(
                    &mut values[index].value,
                    &current[index],
                    &desired[index],
                    &child_indent,
                    line_ending,
                    path,
                    is_ordered,
                )?;
            }
            while values.len() > desired.len() {
                let index = values.len() - 1;
                remove_array_value_at(values, context, index);
                changed = true;
            }
            while values.len() < desired.len() {
                let index = values.len();
                append_array_value(values, context, &desired[index], parent_indent, line_ending)?;
                changed = true;
            }
            Ok(changed)
        }
        (round_trip, _, desired) => {
            *round_trip = value_to_rt_value(desired, parent_indent, line_ending)?;
            Ok(true)
        }
    }
}

fn value_to_rt_value(
    value: &Value,
    parent_indent: &str,
    line_ending: &str,
) -> Result<RtJSONValue, AppError> {
    let source = serde_json::to_string_pretty(value)
        .map_err(|e| AppError::Config(format!("Failed to serialize JSONC value: {e}")))?;
    let adjusted = reindent_json5_block(&source, parent_indent, line_ending);
    let text = parse_round_trip(&adjusted)?;
    Ok(text.value)
}

fn reindent_json5_block(source: &str, parent_indent: &str, line_ending: &str) -> String {
    if !source.contains('\n') {
        return source.to_string();
    }

    let mut lines = source.lines();
    let Some(first_line) = lines.next() else {
        return String::new();
    };

    let mut result = String::from(first_line);
    for line in lines {
        result.push_str(line_ending);
        result.push_str(parent_indent);
        result.push_str(line);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn preserves_comments_and_unchanged_nodes_with_both_line_endings() {
        let original = r#"/* 顶部 */{
	// 模型说明
	"model": "keep /* literal */ // text",
	"provider": { /* 供应商 */ "demo": {"options": {"apiKey": "old", "keep": 1,},},},
	"nested": [/* 数组 */ {"unchanged": true},],
}/* 尾部 */
"#;
        for source in [original.to_string(), original.replace("\n", "\r\n")] {
            let mut doc = JsoncDocument::parse(&source).unwrap();
            assert!(!doc.apply(&doc.value().clone()).unwrap());
            assert_eq!(doc.validated_source().unwrap(), source);
            let mut desired = doc.value().clone();
            desired["provider"]["demo"]["options"]["apiKey"] = json!("new");
            assert!(doc.apply(&desired).unwrap());
            assert_eq!(
                doc.validated_source().unwrap(),
                source.replace("old", "new")
            );
        }
    }

    #[test]
    fn block_comment_boundaries_do_not_swallow_other_fields() {
        for source in [
            r#"{/*中文*/"keep":1,// tail */
"edit":0}/*end*/"#,
            r#"/**/{/*one*//*two*/"keep":1,"edit":0}/**/"#,
        ] {
            let mut doc = JsoncDocument::parse(source).unwrap();
            doc.apply(&json!({"keep":1,"edit":2})).unwrap();
            assert_eq!(doc.validated_source().unwrap(), source.replace(":0", ":2"));
        }
    }

    #[test]
    fn unicode_line_comments_preserve_bytes_before_and_after_editing() {
        for suffix in [
            "// 中文",
            "// 😀",
            "/* 中文 */ // 尾",
            "// ab\u{2028}",
            "// 中文\u{2028}",
            "// ab\u{2029}",
            "// 中文\u{2029}",
            "// 😀\u{2028}",
            "// 😀\u{2029}",
            "// 中文\n",
            "// 中文\r\n",
            "// ASCII",
        ] {
            let source = format!(r#"{{"provider":{{"demo":{{"name":"old"}}}}}} {suffix}"#);
            let mut doc = JsoncDocument::parse(&source).unwrap();
            assert!(!doc.apply(&doc.value().clone()).unwrap());
            assert_eq!(
                doc.validated_source().unwrap().as_bytes(),
                source.as_bytes()
            );

            let desired = json!({"provider": {"demo": {"name": "new"}}});
            assert!(doc.apply(&desired).unwrap());
            let output = doc.validated_source().unwrap();
            assert_eq!(output.as_bytes(), source.replace("old", "new").as_bytes());
            assert_eq!(json5::from_str::<Value>(&output).unwrap(), desired);
        }
    }

    #[test]
    fn unicode_line_separators_keep_the_following_field_outside_the_comment() {
        for separator in ['\u{2028}', '\u{2029}'] {
            for comment in ["ASCII", "中文", "😀"] {
                let source = format!("{{\"keep\":true,// {comment}{separator}\"edit\":0}}");
                let mut doc = JsoncDocument::parse(&source).unwrap();
                assert_eq!(doc.validated_source().unwrap(), source);
                let desired = json!({"keep":true,"edit":1});
                doc.apply(&desired).unwrap();
                let output = doc.validated_source().unwrap();
                assert_eq!(output, source.replace(":0", ":1"));
                assert_eq!(json5::from_str::<Value>(&output).unwrap(), desired);
            }
        }
    }

    #[test]
    fn escaped_keys_are_decoded_and_new_keys_are_escaped() {
        let source = r#"{"prov\u0069der":{"quote\"key":1,'single\'key':2,unquoted:3},"keep":true}"#;
        let mut doc = JsoncDocument::parse(source).unwrap();
        let mut desired = doc.value().clone();
        desired["provider"]["quote\"key"] = json!(4);
        desired["provider"]
            .as_object_mut()
            .unwrap()
            .remove("single'key");
        for key in ["new\"key", "back\\slash", "line\nkey", "中文键", "\u{0000}"] {
            desired["provider"][key] = json!({"nested": true});
        }
        doc.apply(&desired).unwrap();
        let output = doc.validated_source().unwrap();
        assert!(output.contains(r#""prov\u0069der""#));
        assert!(output.contains("unquoted:3"));
        assert_eq!(json5::from_str::<Value>(&output).unwrap(), desired);
    }

    #[test]
    fn edits_nested_arrays_and_adds_and_removes_object_members() {
        for source in [
            "{\n  /* keep */ \"items\": [1,2,3,], \"remove\": {},\n}",
            "{\r\n\t/* keep */ \"items\": [1,2,3], \"remove\": {}\r\n}",
        ] {
            let mut doc = JsoncDocument::parse(source).unwrap();
            for desired in [
                json!({"items":[1,4],"added":{"x":[1,2]}}),
                json!({"items":[]}),
                json!({}),
                json!({"after":1}),
            ] {
                doc.apply(&desired).unwrap();
                let output = doc.validated_source().unwrap();
                assert!(output.contains("/* keep */"));
                assert_eq!(json5::from_str::<Value>(&output).unwrap(), desired);
            }
        }
    }

    #[test]
    fn removing_members_leaves_no_blank_lines() {
        let source = "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2,\n    3\n  ],\n  \"c\": 3\n}\n";
        for (desired, expected) in [
            (
                json!({"b":[1,2,3],"c":3}),
                "{\n  \"b\": [\n    1,\n    2,\n    3\n  ],\n  \"c\": 3\n}\n",
            ),
            (
                json!({"a":1,"b":[1,2,3]}),
                "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2,\n    3\n  ]\n}\n",
            ),
            (
                json!({"a":1,"b":[2,3],"c":3}),
                "{\n  \"a\": 1,\n  \"b\": [\n    2,\n    3\n  ],\n  \"c\": 3\n}\n",
            ),
            (
                json!({"a":1,"b":[1,3],"c":3}),
                "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    3\n  ],\n  \"c\": 3\n}\n",
            ),
            (
                json!({"a":1,"b":[1,2],"c":3}),
                "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2\n  ],\n  \"c\": 3\n}\n",
            ),
        ] {
            let mut doc = JsoncDocument::parse(source).unwrap();
            doc.apply(&desired).unwrap();
            assert_eq!(doc.validated_source().unwrap(), expected);
        }
        // 中间那个成员带的注释照旧保留，下一个成员不会被行注释吞掉
        let mut doc =
            JsoncDocument::parse("{\n  \"a\": 1,\n  // about b\n  \"b\": 2,\n  \"c\": 3\n}")
                .unwrap();
        doc.apply(&json!({"a":1,"c":3})).unwrap();
        let output = doc.validated_source().unwrap();
        assert!(output.contains("// about b"));
        assert_eq!(
            json5::from_str::<Value>(&output).unwrap(),
            json!({"a":1,"c":3})
        );
        // 带尾逗号时删最后一个，收尾括号缩进不变
        let mut doc = JsoncDocument::parse("{\n  \"a\": 1,\n  \"b\": 2,\n}").unwrap();
        doc.apply(&json!({"a":1})).unwrap();
        assert_eq!(doc.validated_source().unwrap(), "{\n  \"a\": 1,\n}");
    }

    #[test]
    fn appending_keeps_trailing_commas_and_does_not_copy_comments_as_indentation() {
        let mut doc = JsoncDocument::parse("{\n\t/*keep*/ \"items\": [1,],\n}\n").unwrap();
        doc.apply(&json!({"items":[1,2],"new":true})).unwrap();
        assert_eq!(
            doc.validated_source().unwrap(),
            "{\n\t/*keep*/ \"items\": [1,2,],\n\t\"new\": true,\n}\n"
        );
    }

    #[test]
    fn rejects_invalid_roots_and_corrupted_output() {
        for source in ["{broken", "[]", "null", "42", "\"text\""] {
            assert!(JsoncDocument::parse(source).is_err());
        }
        let mut array = JsoncDocument::parse_array("[]").unwrap();
        assert!(matches!(
            array.apply(&json!({})),
            Err(AppError::Config(message)) if message == "JSONC config root must be a JSON array"
        ));
        for parseable in [false, true] {
            let mut doc = JsoncDocument::parse("{}").unwrap();
            doc.apply(&json!({"new":true})).unwrap();
            doc.corrupt_output_for_test(parseable);
            assert!(doc.validated_source().is_err());
        }
    }

    #[test]
    fn ordered_objects_persist_key_reordering_while_preserving_surrounding_comments() {
        let source = "{\n  // keep comment\n  \"provider\": {\n    \"demo\": {\n      \"models\": {\n        \"m\": {\n          \"variants\": {\n            \"high\": {\n              \"reasoningEffort\": \"high\"\n            },\n            \"low\": {\n              \"reasoningEffort\": \"low\"\n            }\n          }\n        }\n      }\n    }\n  }\n}\n";
        let is_variants = |path: &[String]| {
            path.len() == 5 && path[0] == "provider" && path[2] == "models" && path[4] == "variants"
        };

        let mut doc = JsoncDocument::parse(source).unwrap();
        let mut desired = doc.value().clone();
        let mut reordered = serde_json::Map::new();
        reordered.insert("low".into(), json!({"reasoningEffort": "low"}));
        reordered.insert("high".into(), json!({"reasoningEffort": "high"}));
        desired["provider"]["demo"]["models"]["m"]["variants"] = Value::Object(reordered);

        assert!(doc
            .apply_with_ordered_objects(&desired, is_variants)
            .unwrap());
        let output = doc.validated_source().unwrap();
        assert!(output.contains("// keep comment"));
        let low_pos = output.find("\"low\"").unwrap();
        let high_pos = output.find("\"high\"").unwrap();
        assert!(
            low_pos < high_pos,
            "expected 'low' before 'high' in:\n{output}"
        );

        // No-op when order and values already match.
        let mut second = JsoncDocument::parse(&output).unwrap();
        assert!(!second
            .apply_with_ordered_objects(&desired, is_variants)
            .unwrap());
        assert_eq!(second.validated_source().unwrap(), output);
    }

    #[test]
    fn ordered_object_keeps_inline_comments_when_key_order_is_unchanged() {
        let source = "{\n  \"variants\": {\n    // low comment\n    \"low\": {\n      \"reasoningEffort\": \"low\"\n    },\n    \"high\": {\n      \"reasoningEffort\": \"high\"\n    }\n  }\n}\n";
        let is_variants = |path: &[String]| path == ["variants"];

        let mut doc = JsoncDocument::parse(source).unwrap();
        let mut desired = doc.value().clone();
        desired["variants"]["low"]["reasoningSummary"] = json!("auto");

        assert!(doc
            .apply_with_ordered_objects(&desired, is_variants)
            .unwrap());
        let output = doc.validated_source().unwrap();
        assert!(output.contains("// low comment"));
        assert!(output.contains("\"reasoningSummary\": \"auto\""));
    }

    #[test]
    fn ordered_object_preserves_comments_on_append_and_prepend() {
        let source = "{\n  \"variants\": {\n    // 低延迟\n    \"low\": { /* 保留此注释 */ \"reasoningEffort\": \"low\" }\n  }\n}\n";
        let is_variants = |path: &[String]| path == ["variants"];

        // Appending `high` after `low` must preserve both leading and inner comments on `low`.
        let mut append_doc = JsoncDocument::parse(source).unwrap();
        let mut appended = serde_json::Map::new();
        appended.insert("low".into(), json!({"reasoningEffort": "low"}));
        appended.insert("high".into(), json!({"reasoningEffort": "high"}));
        assert!(append_doc
            .apply_with_ordered_objects(&json!({"variants": Value::Object(appended)}), is_variants)
            .unwrap());
        let append_output = append_doc.validated_source().unwrap();
        assert!(
            append_output.contains("// 低延迟"),
            "output:\n{append_output}"
        );
        assert!(
            append_output.contains("/* 保留此注释 */"),
            "output:\n{append_output}"
        );
        assert!(append_output.find("\"low\"").unwrap() < append_output.find("\"high\"").unwrap());

        // Prepending `none` before `low` must move `low` together with its comments.
        let mut prepend_doc = JsoncDocument::parse(source).unwrap();
        let mut prepended = serde_json::Map::new();
        prepended.insert("none".into(), json!({"reasoningEffort": "none"}));
        prepended.insert("low".into(), json!({"reasoningEffort": "low"}));
        assert!(prepend_doc
            .apply_with_ordered_objects(&json!({"variants": Value::Object(prepended)}), is_variants)
            .unwrap());
        let prepend_output = prepend_doc.validated_source().unwrap();
        assert!(
            prepend_output.contains("// 低延迟"),
            "output:\n{prepend_output}"
        );
        assert!(
            prepend_output.contains("/* 保留此注释 */"),
            "output:\n{prepend_output}"
        );
        assert!(prepend_output.find("\"none\"").unwrap() < prepend_output.find("\"low\"").unwrap());
    }

    #[test]
    fn ordered_object_rejects_ambiguous_duplicate_keys() {
        let source = "{\n  \"variants\": {\n    \"low\": { \"reasoningEffort\": \"low\" },\n    \"low\": { \"reasoningEffort\": \"minimal\" }\n  }\n}\n";
        let is_variants = |path: &[String]| path == ["variants"];

        // Editing the duplicate key must fail instead of silently collapsing it.
        let mut edit_doc = JsoncDocument::parse(source).unwrap();
        let err = edit_doc
            .apply_with_ordered_objects(
                &json!({"variants": {"low": {"reasoningEffort": "high"}}}),
                is_variants,
            )
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("Cannot edit duplicate JSONC key: low"));

        // Appending a new key alongside an existing duplicate key must also reject ambiguity.
        let mut append_doc = JsoncDocument::parse(source).unwrap();
        let mut desired = serde_json::Map::new();
        desired.insert("low".into(), json!({"reasoningEffort": "minimal"}));
        desired.insert("high".into(), json!({"reasoningEffort": "high"}));
        let err = append_doc
            .apply_with_ordered_objects(&json!({"variants": Value::Object(desired)}), is_variants)
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("Cannot edit duplicate JSONC key: low"));
    }
}
