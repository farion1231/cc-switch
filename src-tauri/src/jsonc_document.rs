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

type OrderedPredicate = std::sync::Arc<dyn Fn(&[String]) -> bool + Send + Sync>;

pub(crate) struct JsoncDocument {
    original_source: String,
    original_value: Value,
    semantic: Value,
    text: RtJSONText,
    ordered_predicate: Option<OrderedPredicate>,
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
            ordered_predicate: None,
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
        let existing = self.ordered_predicate.clone();
        self.apply_internal(desired, existing, |_, _| None)
    }

    #[cfg(test)]
    pub(crate) fn apply_with_ordered_objects(
        &mut self,
        desired: &Value,
        is_ordered: impl Fn(&[String]) -> bool + Send + Sync + 'static,
    ) -> Result<bool, AppError> {
        self.apply_with_ordered_objects_and_renames(desired, is_ordered, |_, _| None)
    }

    pub(crate) fn apply_with_ordered_objects_and_renames<'a>(
        &mut self,
        desired: &Value,
        is_ordered: impl Fn(&[String]) -> bool + Send + Sync + 'static,
        renamed_key: impl Fn(&[String], &str) -> Option<&'a str>,
    ) -> Result<bool, AppError> {
        self.apply_internal(desired, Some(std::sync::Arc::new(is_ordered)), renamed_key)
    }

    fn apply_internal<'a>(
        &mut self,
        desired: &Value,
        ordered_predicate: Option<OrderedPredicate>,
        renamed_key: impl Fn(&[String], &str) -> Option<&'a str>,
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
        let snapshot = self.text.to_string();
        let mut path = Vec::new();
        let always_false = |_: &[String]| false;
        let is_ordered: &dyn Fn(&[String]) -> bool = match &ordered_predicate {
            Some(pred) => pred.as_ref(),
            None => &always_false,
        };
        let changed = match merge_rt_value(
            &mut self.text.value,
            &self.semantic,
            desired,
            "",
            line_ending,
            &mut path,
            is_ordered,
            &renamed_key,
        ) {
            Ok(changed) => changed,
            Err(err) => {
                if let Ok(restored) = parse_round_trip(&snapshot) {
                    self.text = restored;
                }
                return Err(err);
            }
        };
        self.semantic = desired.clone();
        self.ordered_predicate = ordered_predicate;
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
        let matches_intended = match &self.ordered_predicate {
            Some(is_ordered) => {
                values_equal_with_order(&reparsed, &self.semantic, is_ordered.as_ref())
            }
            None => reparsed == self.semantic,
        };
        if !matches_intended {
            return Err(AppError::Config(
                "Refusing to write JSONC config: serialized output does not match the intended state".into()
            ));
        }
        let matches_original = match &self.ordered_predicate {
            Some(is_ordered) => {
                values_equal_with_order(&self.semantic, &self.original_value, is_ordered.as_ref())
            }
            None => self.semantic == self.original_value,
        };
        if matches_original {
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

    #[cfg(test)]
    pub(crate) fn swap_first_two_object_pairs_at_for_test(&mut self, target_path: &[&str]) {
        let mut node = &mut self.text.value;
        for segment in target_path {
            node = match node {
                RtJSONValue::JSONObject {
                    key_value_pairs, ..
                } => key_value_pairs
                    .iter_mut()
                    .find(|pair| json5_key_name(&pair.key).ok().as_deref() == Some(*segment))
                    .map(|pair| &mut pair.value)
                    .expect("target path segment not found"),
                _ => panic!("expected object along target path"),
            };
        }
        if let RtJSONValue::JSONObject {
            key_value_pairs, ..
        } = node
        {
            assert!(
                key_value_pairs.len() >= 2,
                "need at least two pairs to swap"
            );
            let (first, rest) = key_value_pairs.split_at_mut(1);
            std::mem::swap(&mut first[0].key, &mut rest[0].key);
            std::mem::swap(&mut first[0].value, &mut rest[0].value);
        } else {
            panic!("expected object at target path");
        }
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

fn new_object_pair(
    key: &str,
    value: &Value,
    child_indent: &str,
    line_ending: &str,
) -> Result<RtJSONKeyValuePair, AppError> {
    Ok(RtJSONKeyValuePair {
        key: value_to_rt_value(&Value::String(key.to_string()), "", line_ending)?,
        value: value_to_rt_value(value, child_indent, line_ending)?,
        context: Some(RtKeyValuePairContext {
            wsc: (String::new(), " ".to_string(), String::new(), None),
        }),
    })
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
    let mut pair = new_object_pair(key, value, &child_indent, line_ending)?;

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

// json-five stores the gap before a key on the previous comma (or the opening
// brace). Move that gap with the key, keeping same-line comments on the value
// they describe. The final gap and trailing-comma style belong to the object.
fn reorder_object_pairs(
    pairs: &mut Vec<RtJSONKeyValuePair>,
    context: &mut Option<RtJSONObjectContext>,
    desired: &serde_json::Map<String, Value>,
    parent_indent: &str,
    line_ending: &str,
) -> Result<(), AppError> {
    let (multiline, child_indent) = object_layout(pairs, context, parent_indent);
    let separator = if multiline {
        format!("{line_ending}{child_indent}")
    } else {
        String::new()
    };
    let mut leading = std::mem::take(&mut ensure_object_context(context).wsc.0);
    let mut existing = std::collections::HashMap::with_capacity(pairs.len());
    let mut trailing_comma = false;
    let count = pairs.len();
    for (index, mut pair) in pairs.drain(..).enumerate() {
        let key = json5_key_name(&pair.key)?;
        let wsc = &mut ensure_kvp_context(&mut pair).wsc;
        trailing_comma = wsc.3.is_some();
        let mut gap = wsc.3.take().unwrap_or_else(|| std::mem::take(&mut wsc.2));
        let mut inline = String::new();
        let end_of_line = gap.find(['\r', '\n']);
        if index + 1 == count
            && gap.trim_start_matches([' ', '\t']).starts_with("/*")
            && gap.trim_end().ends_with("*/")
        {
            // Keep a final block comment before the inserted comma so it
            // cannot become the next key's leading comment on a later edit.
            let end = gap.trim_end().len();
            wsc.2.push_str(&gap[..end]);
            gap.drain(..end);
        } else if let Some(end) = end_of_line {
            let first = gap[..end].trim();
            if first.starts_with("//") || (first.starts_with("/*") && first.ends_with("*/")) {
                inline = gap.drain(..end).collect();
            }
        }
        existing.insert(key, (leading, pair, inline));
        leading = gap;
    }

    let closing = leading;
    let mut previous_inline = String::new();
    for (key, value) in desired {
        let (before, pair, inline) = match existing.remove(key) {
            Some(member) => member,
            None => (
                separator.clone(),
                new_object_pair(key, value, &child_indent, line_ending)?,
                String::new(),
            ),
        };
        if let Some(previous) = pairs.last_mut() {
            ensure_kvp_context(previous).wsc.3 =
                Some(join_member_gap(previous_inline, &before, line_ending));
        } else {
            ensure_object_context(context).wsc.0 = before;
        }
        pairs.push(pair);
        previous_inline = inline;
    }
    if let Some(last) = pairs.last_mut() {
        let tail = join_member_gap(previous_inline, &closing, line_ending);
        let wsc = &mut ensure_kvp_context(last).wsc;
        if trailing_comma {
            wsc.3 = Some(tail);
        } else {
            wsc.2.push_str(&tail);
        }
    }
    Ok(())
}

fn join_member_gap(mut inline: String, following: &str, line_ending: &str) -> String {
    if inline.trim_start().starts_with("//") && !following.starts_with(['\r', '\n']) {
        inline.push_str(line_ending);
    }
    inline.push_str(following);
    inline
}

fn resolve_ordered_renames<'a>(
    decoded_keys: &[String],
    current: &serde_json::Map<String, Value>,
    desired: &serde_json::Map<String, Value>,
    path: &mut Vec<String>,
    is_ordered: &dyn Fn(&[String]) -> bool,
    renamed_key: &dyn Fn(&[String], &str) -> Option<&'a str>,
) -> std::collections::HashMap<String, String> {
    let removed: Vec<&str> = decoded_keys
        .iter()
        .map(String::as_str)
        .filter(|key| !desired.contains_key(*key))
        .collect();
    let added: Vec<&str> = desired
        .keys()
        .map(String::as_str)
        .filter(|key| !current.contains_key(*key))
        .collect();
    if removed.is_empty() || added.is_empty() {
        return std::collections::HashMap::new();
    }

    let added_set: std::collections::HashSet<&str> = added.iter().copied().collect();
    let mut claimed_added = std::collections::HashSet::new();
    let mut rename_map = std::collections::HashMap::new();

    // Pass 1: explicit rename correspondence from the caller.
    for &old_key in &removed {
        if let Some(new_key) = renamed_key(path, old_key) {
            if let Some(&target) = added_set.get(new_key) {
                if claimed_added.insert(target) {
                    rename_map.insert(old_key.to_string(), target.to_string());
                }
            }
        }
    }

    // Pass 2: unambiguous value-match fallback among remaining unmatched keys.
    let unmatched_removed: Vec<&str> = removed
        .into_iter()
        .filter(|key| !rename_map.contains_key(*key))
        .collect();
    let unmatched_added: Vec<&str> = added
        .into_iter()
        .filter(|key| !claimed_added.contains(key))
        .collect();

    if !unmatched_removed.is_empty() && !unmatched_added.is_empty() {
        let mut fallback_pairs = Vec::new();
        for &old_key in &unmatched_removed {
            let Some(old_value) = current.get(old_key) else {
                continue;
            };
            let removed_matches = unmatched_removed
                .iter()
                .filter(|other_key| {
                    current.get(**other_key).is_some_and(|other_value| {
                        path.push((**other_key).to_string());
                        let eq =
                            values_equal_with_order_at(old_value, other_value, path, is_ordered);
                        path.pop();
                        eq
                    })
                })
                .count();
            if removed_matches != 1 {
                continue;
            }
            let matching_added: Vec<&str> = unmatched_added
                .iter()
                .copied()
                .filter(|new_key| {
                    !claimed_added.contains(new_key)
                        && desired.get(*new_key).is_some_and(|new_value| {
                            path.push((*new_key).to_string());
                            let eq =
                                values_equal_with_order_at(old_value, new_value, path, is_ordered);
                            path.pop();
                            eq
                        })
                })
                .collect();
            if matching_added.len() == 1 {
                fallback_pairs.push((old_key, matching_added[0]));
            }
        }
        for (old_key, new_key) in fallback_pairs {
            if claimed_added.insert(new_key) {
                rename_map.insert(old_key.to_string(), new_key.to_string());
            }
        }
    }

    rename_map
}

#[allow(clippy::too_many_arguments)]
fn merge_rt_value<'a>(
    round_trip: &mut RtJSONValue,
    current: &Value,
    desired: &Value,
    parent_indent: &str,
    line_ending: &str,
    path: &mut Vec<String>,
    is_ordered: &dyn Fn(&[String]) -> bool,
    renamed_key: &dyn Fn(&[String], &str) -> Option<&'a str>,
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
            let ordered = is_ordered(path);
            let decoded_keys: Vec<String> = key_value_pairs
                .iter()
                .map(|pair| json5_key_name(&pair.key))
                .collect::<Result<_, _>>()?;
            let mut seen_check = std::collections::HashSet::with_capacity(decoded_keys.len());
            for key in &decoded_keys {
                if !seen_check.insert(key.as_str()) {
                    if ordered {
                        return Err(AppError::Config(format!(
                            "Cannot edit duplicate JSONC key: {key}"
                        )));
                    }
                    if let Some(desired_value) = desired.get(key) {
                        let unchanged = current.get(key).is_some_and(|current_value| {
                            path.push(key.clone());
                            let eq = values_equal_with_order_at(
                                current_value,
                                desired_value,
                                path,
                                is_ordered,
                            );
                            path.pop();
                            eq
                        });
                        if !unchanged {
                            return Err(AppError::Config(format!(
                                "Cannot edit duplicate JSONC key: {key}"
                            )));
                        }
                    }
                }
            }

            let rename_map = if ordered {
                resolve_ordered_renames(
                    &decoded_keys,
                    current,
                    desired,
                    path,
                    is_ordered,
                    renamed_key,
                )
            } else {
                std::collections::HashMap::new()
            };
            let has_unmapped_removals = ordered
                && decoded_keys
                    .iter()
                    .any(|key| !desired.contains_key(key) && !rename_map.contains_key(key));
            let rearrange = ordered
                && !key_value_pairs.is_empty()
                && !desired.is_empty()
                && (has_unmapped_removals
                    || decoded_keys.len() != desired.len()
                    || !decoded_keys
                        .iter()
                        .map(|key| rename_map.get(key).map_or(key.as_str(), String::as_str))
                        .eq(desired.keys().map(String::as_str)));
            let (_, child_indent) = object_layout(key_value_pairs, context, parent_indent);
            let mut changed = false;
            let mut seen = std::collections::HashSet::new();
            let mut index = 0;
            while index < key_value_pairs.len() {
                let key = json5_key_name(&key_value_pairs[index].key)?;
                let target_key = if desired.contains_key(&key) {
                    if !ordered && !seen.insert(key.clone()) {
                        // Pre-scan already verified this duplicate key is unchanged.
                        index += 1;
                        continue;
                    }
                    seen.insert(key.clone());
                    key.clone()
                } else if let Some(new_key) = rename_map.get(&key) {
                    key_value_pairs[index].key =
                        value_to_rt_value(&Value::String(new_key.clone()), "", line_ending)?;
                    changed = true;
                    seen.insert(new_key.clone());
                    new_key.clone()
                } else {
                    // Defer removals until the original gaps have been split.
                    // Otherwise adjacent comments can be merged onto the wrong key.
                    if rearrange {
                        index += 1;
                    } else {
                        remove_object_pair_at(key_value_pairs, context, index);
                        changed = true;
                    }
                    continue;
                };

                let current_value = current.get(&key).unwrap_or(&Value::Null);
                let desired_value = &desired[&target_key];
                path.push(target_key);
                changed |= merge_rt_value(
                    &mut key_value_pairs[index].value,
                    current_value,
                    desired_value,
                    &child_indent,
                    line_ending,
                    path,
                    is_ordered,
                    renamed_key,
                )?;
                path.pop();
                index += 1;
            }

            if rearrange {
                reorder_object_pairs(
                    key_value_pairs,
                    context,
                    desired,
                    parent_indent,
                    line_ending,
                )?;
                return Ok(true);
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
                    renamed_key,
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
    fn ordered_members_carry_leading_inline_and_nested_comments() {
        for eol in ["\n", "\r\n"] {
            for comma in ["", ","] {
                let source = format!(
                    r#"{{
  "variants": {{
    // low option
    "low": {{ /* inner */ "reasoningEffort": "low" }}, // cheap
    // high option
    "high": {{}}{comma} // slow
  }}
}}"#
                )
                .replace('\n', eol);
                let expected = format!(
                    r#"{{
  "variants": {{
    // high option
    "high": {{}}, // slow
    "medium": {{}},
    // low option
    "low": {{ /* inner */ "reasoningEffort": "low" }}{comma} // cheap
  }}
}}"#
                )
                .replace('\n', eol);
                let mut doc = JsoncDocument::parse(&source).unwrap();
                let desired =
                    json!({"variants":{"high":{}, "medium":{}, "low":{"reasoningEffort":"low"}}});
                let ordered = |path: &[String]| path == ["variants"];
                assert!(doc.apply_with_ordered_objects(&desired, ordered).unwrap());
                assert_eq!(doc.validated_source().unwrap(), expected);
                let mut reopened = JsoncDocument::parse(&expected).unwrap();
                assert!(!reopened
                    .apply_with_ordered_objects(&desired, ordered)
                    .unwrap());
                assert!(reopened
                    .apply_with_ordered_objects(&doc.original_value, ordered)
                    .unwrap());
                assert_eq!(reopened.validated_source().unwrap(), source);
            }
        }
    }

    #[test]
    fn ordered_object_keeps_a_final_block_comment_on_its_value() {
        for comma in ["", ","] {
            let source = format!(r#"{{"variants":{{"low":{{}}{comma} /* fast */}}}}"#);
            let mut doc = JsoncDocument::parse(&source).unwrap();
            let desired = json!({"variants":{"low":{}, "high":{}}});
            doc.apply_with_ordered_objects(&desired, |path| path == ["variants"])
                .unwrap();
            assert_eq!(
                doc.validated_source().unwrap(),
                format!(r#"{{"variants":{{"low":{{}} /* fast */,"high": {{}}{comma}}}}}"#)
            );
        }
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

        // A rename must not remove both declarations before checking duplicates.
        let mut rename_doc = JsoncDocument::parse(source).unwrap();
        let err = rename_doc
            .apply_with_ordered_objects(&json!({"variants":{"fast":{}}}), is_variants)
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("Cannot edit duplicate JSONC key: low"));
    }

    #[test]
    fn ordered_object_rejects_duplicate_parent_field_on_reorder_and_keeps_source() {
        let source = r#"{"models":{"m":{"variants":{"moderate":{"other":true}},"variants":{"low":{},"high":{}}}}}"#;
        let is_variants = |path: &[String]| path == ["models", "m", "variants"];

        let mut doc = JsoncDocument::parse(source).unwrap();
        let mut desired = doc.value().clone();
        let mut reordered = serde_json::Map::new();
        reordered.insert("high".into(), json!({}));
        reordered.insert("low".into(), json!({}));
        desired["models"]["m"]["variants"] = Value::Object(reordered);

        let err = doc
            .apply_with_ordered_objects(&desired, is_variants)
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("Cannot edit duplicate JSONC key: variants"));
        assert_eq!(doc.validated_source().unwrap(), source);
    }

    #[test]
    fn validated_source_rejects_ordered_object_key_order_mismatch() {
        let source = r#"{"variants":{"low":{},"high":{}}}"#;
        let is_variants = |path: &[String]| path == ["variants"];

        let mut doc = JsoncDocument::parse(source).unwrap();
        let desired = json!({"variants":{"high":{},"low":{}}});
        assert!(doc
            .apply_with_ordered_objects(&desired, is_variants)
            .unwrap());
        assert_eq!(
            doc.validated_source().unwrap(),
            r#"{"variants":{"high":{},"low":{}}}"#
        );

        doc.swap_first_two_object_pairs_at_for_test(&["variants"]);
        let err = doc.validated_source().unwrap_err();
        assert!(
            err.to_string()
                .contains("serialized output does not match the intended state"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn ordered_object_preserves_leading_and_inline_comments_across_rename_and_subsequent_reorder() {
        let source = "{\n  \"variants\": {\n    // low tier\n    \"low\": { /* inner */ \"reasoningEffort\": \"low\" }, // low inline\n    \"high\": { \"reasoningEffort\": \"high\" }\n  }\n}\n";
        let is_variants = |path: &[String]| path == ["variants"];

        // Step 1: rename `low` -> `fast` without changing order or value.
        let mut doc = JsoncDocument::parse(source).unwrap();
        let renamed_desired = json!({
            "variants": {
                "fast": { "reasoningEffort": "low" },
                "high": { "reasoningEffort": "high" }
            }
        });
        assert!(doc
            .apply_with_ordered_objects(&renamed_desired, is_variants)
            .unwrap());
        let renamed_output = doc.validated_source().unwrap();
        assert!(renamed_output.contains("// low tier"), "{renamed_output}");
        assert!(renamed_output.contains("/* inner */"), "{renamed_output}");
        assert!(renamed_output.contains("// low inline"), "{renamed_output}");
        assert!(!renamed_output.contains("\"low\":"));
        assert!(
            renamed_output.find("\"fast\"").unwrap() < renamed_output.find("\"high\"").unwrap()
        );

        // Step 2: reopen and reorder `fast` after `high`; comments must follow `fast`.
        let mut reopened = JsoncDocument::parse(&renamed_output).unwrap();
        let reordered_desired = json!({
            "variants": {
                "high": { "reasoningEffort": "high" },
                "fast": { "reasoningEffort": "low" }
            }
        });
        assert!(reopened
            .apply_with_ordered_objects(&reordered_desired, is_variants)
            .unwrap());
        let reordered_output = reopened.validated_source().unwrap();
        let high_pos = reordered_output.find("\"high\"").unwrap();
        let leading_pos = reordered_output.find("// low tier").unwrap();
        let fast_pos = reordered_output.find("\"fast\"").unwrap();
        let inner_pos = reordered_output.find("/* inner */").unwrap();
        let inline_pos = reordered_output.find("// low inline").unwrap();
        assert!(
            high_pos < leading_pos
                && leading_pos < fast_pos
                && fast_pos < inner_pos
                && inner_pos < inline_pos,
            "comments did not follow `fast` in:\n{reordered_output}"
        );
    }

    #[test]
    fn ordered_object_disambiguates_identical_value_renames_with_explicit_mapping() {
        let source = "{\n  \"variants\": {\n    // low lead\n    \"low\": {}, // low inline\n    // mid lead\n    \"mid\": {}, // mid inline\n    \"high\": {}\n  }\n}\n";
        let is_variants = |path: &[String]| path == ["variants"];

        // Delete `mid` while renaming `low` -> `fast` with explicit mapping.
        let mut delete_doc = JsoncDocument::parse(source).unwrap();
        let delete_desired = json!({
            "variants": {
                "fast": {},
                "high": {}
            }
        });
        assert!(delete_doc
            .apply_with_ordered_objects_and_renames(
                &delete_desired,
                is_variants,
                |path, old_key| {
                    if path == ["variants"] && old_key == "low" {
                        Some("fast")
                    } else {
                        None
                    }
                },
            )
            .unwrap());
        let delete_output = delete_doc.validated_source().unwrap();
        assert!(delete_output.contains("// low lead"), "{delete_output}");
        assert!(delete_output.contains("// low inline"), "{delete_output}");
        assert!(!delete_output.contains("// mid lead"), "{delete_output}");
        assert!(!delete_output.contains("// mid inline"), "{delete_output}");
        assert!(delete_output.find("\"fast\"").unwrap() < delete_output.find("\"high\"").unwrap());

        // Rename `low` -> `a` and `mid` -> `b`, and swap them to `b, a, high`.
        let mut swap_doc = JsoncDocument::parse(source).unwrap();
        let swap_desired = json!({
            "variants": {
                "b": {},
                "a": {},
                "high": {}
            }
        });
        assert!(swap_doc
            .apply_with_ordered_objects_and_renames(&swap_desired, is_variants, |path, old_key| {
                match (path, old_key) {
                    (p, "low") if p == ["variants"] => Some("a"),
                    (p, "mid") if p == ["variants"] => Some("b"),
                    _ => None,
                }
            },)
            .unwrap());
        let swap_output = swap_doc.validated_source().unwrap();
        let mid_lead = swap_output.find("// mid lead").unwrap();
        let b_pos = swap_output.find("\"b\"").unwrap();
        let mid_inline = swap_output.find("// mid inline").unwrap();
        let low_lead = swap_output.find("// low lead").unwrap();
        let a_pos = swap_output.find("\"a\"").unwrap();
        let low_inline = swap_output.find("// low inline").unwrap();
        let high_pos = swap_output.find("\"high\"").unwrap();
        assert!(
            mid_lead < b_pos
                && b_pos < mid_inline
                && mid_inline < low_lead
                && low_lead < a_pos
                && a_pos < low_inline
                && low_inline < high_pos,
            "unexpected comment ordering:\n{swap_output}"
        );
    }
}
