//! Lightweight TOML <-> `serde_json::Value` codec for `config.toml`, keeping Smooth 100% offline-buildable.
use serde::Serialize;
use serde_json::{Map, Number, Value};

pub type Table = Map<String, Value>;

pub fn parse_table(input: &str) -> Result<Table, String> {
    let mut root = Table::new();
    let mut path: Vec<String> = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        skip_ws_and_comments(input, &mut i)?;
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'\n' || bytes[i] == b'\r' {
            i += 1;
            continue;
        }
        if bytes[i] == b'[' {
            i += 1;
            if i < bytes.len() && bytes[i] == b'[' {
                return Err("array of tables unsupported".into());
            }
            path.clear();
            loop {
                skip_inline_ws(input, &mut i);
                let key = parse_key(input, &mut i)?;
                path.push(key);
                skip_inline_ws(input, &mut i);
                if i < bytes.len() && bytes[i] == b'.' {
                    i += 1;
                    continue;
                }
                break;
            }
            if i >= bytes.len() || bytes[i] != b']' {
                return Err("unclosed section header".into());
            }
            i += 1;
            skip_line_end(input, &mut i)?;
            ensure_table(&mut root, &path)?;
        } else {
            let mut keys = Vec::new();
            loop {
                skip_inline_ws(input, &mut i);
                keys.push(parse_key(input, &mut i)?);
                skip_inline_ws(input, &mut i);
                if i < bytes.len() && bytes[i] == b'.' {
                    i += 1;
                    continue;
                }
                break;
            }
            if i >= bytes.len() || bytes[i] != b'=' {
                return Err("expected '='".into());
            }
            i += 1;
            skip_inline_ws(input, &mut i);
            let val = parse_value(input, &mut i)?;
            skip_line_end(input, &mut i)?;
            let mut full = path.clone();
            let last = keys.pop().ok_or_else(|| "empty key".to_string())?;
            full.extend(keys);
            let tbl = ensure_table(&mut root, &full)?;
            tbl.insert(last, val);
        }
    }
    Ok(root)
}

fn ensure_table<'a>(root: &'a mut Table, path: &[String]) -> Result<&'a mut Table, String> {
    let mut cur = root;
    for k in path {
        let entry = cur.entry(k.clone()).or_insert_with(|| Value::Object(Map::new()));
        cur = entry.as_object_mut().ok_or_else(|| format!("{k} is not a table"))?;
    }
    Ok(cur)
}

fn skip_inline_ws(s: &str, i: &mut usize) {
    let b = s.as_bytes();
    while *i < b.len() && matches!(b[*i], b' ' | b'\t') {
        *i += 1;
    }
}

fn skip_ws_and_comments(s: &str, i: &mut usize) -> Result<(), String> {
    let b = s.as_bytes();
    loop {
        skip_inline_ws(s, i);
        if *i < b.len() && b[*i] == b'#' {
            while *i < b.len() && b[*i] != b'\n' {
                *i += 1;
            }
        } else {
            break;
        }
    }
    Ok(())
}

fn skip_line_end(s: &str, i: &mut usize) -> Result<(), String> {
    skip_ws_and_comments(s, i)?;
    let b = s.as_bytes();
    if *i >= b.len() {
        return Ok(());
    }
    if b[*i] == b'\r' {
        *i += 1;
    }
    if *i < b.len() && b[*i] == b'\n' {
        *i += 1;
        return Ok(());
    }
    if *i >= b.len() {
        Ok(())
    } else {
        Err("unexpected trailing tokens on line".into())
    }
}

fn parse_key(s: &str, i: &mut usize) -> Result<String, String> {
    let b = s.as_bytes();
    if *i >= b.len() {
        return Err("unexpected EOF in key".into());
    }
    if b[*i] == b'"' || b[*i] == b'\'' {
        return parse_string(s, i);
    }
    let start = *i;
    while *i < b.len() && (b[*i].is_ascii_alphanumeric() || b[*i] == b'_' || b[*i] == b'-') {
        *i += 1;
    }
    if *i == start {
        return Err("invalid bare key".into());
    }
    Ok(s[start..*i].to_string())
}

fn parse_string(s: &str, i: &mut usize) -> Result<String, String> {
    let b = s.as_bytes();
    let quote = b[*i];
    *i += 1;
    let mut out = String::new();
    while *i < b.len() {
        let ch = s[*i..].chars().next().unwrap();
        *i += ch.len_utf8();
        if ch as u8 == quote {
            return Ok(out);
        }
        if ch == '\n' || ch == '\r' {
            return Err("unterminated string".into());
        }
        if quote == b'"' && ch == '\\' {
            if *i >= b.len() {
                return Err("unterminated escape".into());
            }
            let esc = s[*i..].chars().next().unwrap();
            *i += esc.len_utf8();
            match esc {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000C}'),
                'u' => {
                    if *i + 4 > b.len() {
                        return Err("bad unicode escape".into());
                    }
                    let code = u32::from_str_radix(&s[*i..*i + 4], 16).map_err(|_| "bad hex")?;
                    *i += 4;
                    out.push(char::from_u32(code).ok_or("bad scalar")?);
                }
                'U' => {
                    if *i + 8 > b.len() {
                        return Err("bad unicode escape".into());
                    }
                    let code = u32::from_str_radix(&s[*i..*i + 8], 16).map_err(|_| "bad hex")?;
                    *i += 8;
                    out.push(char::from_u32(code).ok_or("bad scalar")?);
                }
                _ => return Err("unknown escape".into()),
            }
        } else {
            out.push(ch);
        }
    }
    Err("unterminated string".into())
}

fn parse_value(s: &str, i: &mut usize) -> Result<Value, String> {
    let b = s.as_bytes();
    if *i >= b.len() {
        return Err("expected value".into());
    }
    match b[*i] {
        b'"' | b'\'' => Ok(Value::String(parse_string(s, i)?)),
        b'[' => {
            *i += 1;
            let mut arr = Vec::new();
            loop {
                skip_any_ws(s, i)?;
                if *i < b.len() && b[*i] == b']' {
                    *i += 1;
                    return Ok(Value::Array(arr));
                }
                arr.push(parse_value(s, i)?);
                skip_any_ws(s, i)?;
                if *i < b.len() && b[*i] == b',' {
                    *i += 1;
                    continue;
                }
                if *i < b.len() && b[*i] == b']' {
                    *i += 1;
                    return Ok(Value::Array(arr));
                }
                return Err("expected ',' or ']' in array".into());
            }
        }
        b'{' => {
            *i += 1;
            let mut map = Map::new();
            loop {
                skip_inline_ws(s, i);
                if *i < b.len() && b[*i] == b'}' {
                    *i += 1;
                    return Ok(Value::Object(map));
                }
                let k = parse_key(s, i)?;
                skip_inline_ws(s, i);
                if *i >= b.len() || b[*i] != b'=' {
                    return Err("expected '=' in inline table".into());
                }
                *i += 1;
                skip_inline_ws(s, i);
                let v = parse_value(s, i)?;
                map.insert(k, v);
                skip_inline_ws(s, i);
                if *i < b.len() && b[*i] == b',' {
                    *i += 1;
                    continue;
                }
                if *i < b.len() && b[*i] == b'}' {
                    *i += 1;
                    return Ok(Value::Object(map));
                }
                return Err("expected ',' or '}' in inline table".into());
            }
        }
        _ => {
            let start = *i;
            while *i < b.len() && !matches!(b[*i], b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}' | b'#') {
                *i += 1;
            }
            let raw = &s[start..*i];
            if raw == "true" {
                return Ok(Value::Bool(true));
            }
            if raw == "false" {
                return Ok(Value::Bool(false));
            }
            let clean = raw.replace('_', "");
            if !clean.contains(['.', 'e', 'E']) {
                if let Ok(n) = clean.parse::<i64>() {
                    return Ok(Value::Number(Number::from(n)));
                }
                if let Ok(n) = clean.parse::<u64>() {
                    return Ok(Value::Number(Number::from(n)));
                }
            }
            if let Ok(f) = clean.parse::<f64>() {
                if let Some(n) = Number::from_f64(f) {
                    return Ok(Value::Number(n));
                }
            }
            Err(format!("invalid TOML literal: {raw}"))
        }
    }
}

fn skip_any_ws(s: &str, i: &mut usize) -> Result<(), String> {
    let b = s.as_bytes();
    loop {
        while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\r' | b'\n') {
            *i += 1;
        }
        if *i < b.len() && b[*i] == b'#' {
            while *i < b.len() && b[*i] != b'\n' {
                *i += 1;
            }
        } else {
            break;
        }
    }
    Ok(())
}

pub fn to_string_pretty<T: Serialize>(value: &T) -> Result<String, String> {
    let v = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let obj = v.as_object().ok_or_else(|| "top-level TOML value must be a table".to_string())?;
    let mut out = String::new();
    write_table(&mut out, "", obj);
    Ok(out)
}

fn write_table(out: &mut String, prefix: &str, tbl: &Table) {
    let mut scalars = Vec::new();
    let mut subtables = Vec::new();
    for (k, v) in tbl {
        match v {
            Value::Null => {}
            Value::Object(sub) => subtables.push((k, sub)),
            _ => scalars.push((k, v)),
        }
    }
    if !prefix.is_empty() && (!scalars.is_empty() || subtables.is_empty()) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push('[');
        out.push_str(prefix);
        out.push_str("]\n");
    }
    for (k, v) in scalars {
        out.push_str(&format_key(k));
        out.push_str(" = ");
        out.push_str(&format_value(v));
        out.push('\n');
    }
    for (k, sub) in subtables {
        let next = if prefix.is_empty() { format_key(k) } else { format!("{prefix}.{}", format_key(k)) };
        write_table(out, &next, sub);
    }
}

fn format_key(k: &str) -> String {
    if !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        k.to_string()
    } else {
        format_string(k)
    }
}

fn format_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn format_value(v: &Value) -> String {
    match v {
        Value::Null => "\"\"".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format_string(s),
        Value::Array(arr) => {
            let items: Vec<String> = arr.iter().filter(|x| !x.is_null()).map(format_value).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(obj) => {
            let items: Vec<String> = obj.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| format!("{} = {}", format_key(k), format_value(v))).collect();
            format!("{{ {} }}", items.join(", "))
        }
    }
}
